use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use easyhub_core_api::CoreError;
use easyhub_core_api::ids::ThreadId;
use easyhub_core_base::support::io_failure;
use easyhub_core_base::support::on_lane;
use easyhub_core_base::support::write_atomic;
use easyhub_mcp::hook_bus::TranscriptExport;
use easyhub_rt::CancellationToken;
use easyhub_rt::MaintenanceIo;
use easyhub_store::schema::record::Header;
use serde_json::Value;
use serde_json::json;

use super::SessionLanes;
use super::delete::is_session_id;
use super::run::read_context;
use super::seams::ThreadStore;

/// `SESSION_LOG_SUFFIX`.
const LOG_SUFFIX: &str = ".log.jsonl";

// WHY: Hard cap prevents unbounded memory allocation when projecting or rendering large session logs.
pub const MAX_EXPORT_MESSAGES: usize = 10_000;

// WHY: Hard 10 MiB ceiling bounds serialized HTML/JSON export size against DoS payloads.
pub const MAX_EXPORT_BYTES: usize = 10 * 1024 * 1024;

// WHY: Strict HTTP Content-Security-Policy header sandboxes exported transcripts against script execution and exfiltration.
pub const HTML_EXPORT_CSP_HEADER: &str = "sandbox; default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

// WHY: Embedded meta CSP reinforces sandbox/no-script isolation for locally opened static HTML files.
pub const HTML_EXPORT_CSP_META: &str =
    "sandbox; default-src 'none'; script-src 'none'; object-src 'none'; img-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

/// Error raised fail-closed when transcript projection or HTML export exceeds safety bounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    TooManyMessages { count: usize, max: usize },
    PayloadTooLarge { bytes: usize, max: usize },
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyMessages { count, max } => write!(f, "export message count {count} exceeds limit {max}"),
            Self::PayloadTooLarge { bytes, max } => write!(f, "export payload size {bytes} exceeds limit {max}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// Visible role of a projected transcript message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectedRole {
    User,
    Assistant,
    Tool,
}

impl ProjectedRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

/// Sanitized visible transcript entry (excluding internal prompts, hidden blocks, and summaries).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedMessage {
    pub id: String,
    pub role: ProjectedRole,
    pub tool_name: Option<String>,
    pub text: String,
}

/// Self-contained static HTML export together with its mandatory HTTP CSP header value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlExport {
    pub html: String,
    pub csp_header: &'static str,
    pub message_count: usize,
}

fn is_hidden_flag(obj: &serde_json::Map<String, Value>) -> bool {
    let flag_true = |map: &serde_json::Map<String, Value>| {
        map.get("hide_from_ui").and_then(Value::as_bool) == Some(true)
            || map.get("hideFromUi").and_then(Value::as_bool) == Some(true)
            || map.get("hidden").and_then(Value::as_bool) == Some(true)
    };
    if flag_true(obj) {
        return true;
    }
    for container in ["additional_kwargs", "meta"] {
        if obj.get(container).and_then(Value::as_object).is_some_and(flag_true) {
            return true;
        }
    }
    false
}

fn is_internal_source(source: &str) -> bool {
    matches!(
        source.to_ascii_lowercase().as_str(),
        "summary"
            | "compaction"
            | "compaction-summary"
            | "compaction_summary"
            | "compact-summary"
            | "compact_summary"
            | "compact-context"
            | "compact_context"
            | "durable-context"
            | "durable_context"
            | "runtime-control"
            | "runtime_control"
            | "tail-reminder"
            | "tail_reminder"
            | "system-reminder"
            | "system_reminder"
            | "active-turn-continuation"
            | "active_turn_continuation"
            | "compact-execution-recovery"
            | "compact_execution_recovery"
    )
}

fn is_internal_envelope(text: &str) -> bool {
    let trimmed = text.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("<easyhub-runtime")
        || lower.starts_with("<durable_context_data")
        || lower.starts_with("<durable_context_update")
        || lower.starts_with("<system-reminder")
        || lower.starts_with("[easyhub-runtime]")
}

fn flatten_visible_content(content: Option<&Value>) -> String {
    match content {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut out = Vec::new();
            for part in parts {
                match part {
                    Value::String(s) if !s.is_empty() => out.push(s.clone()),
                    Value::Object(map) => {
                        let visible_kind = match map.get("type").and_then(Value::as_str) {
                            None | Some("text" | "output_text" | "input_text") => true,
                            Some(_) => false,
                        };
                        if visible_kind && let Some(text) = map.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                            out.push(text.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            out.join("\n")
        }
        Some(other) => easyhub_js::json_stringify(other),
    }
}

fn entry_byte_len(entry: &ProjectedMessage) -> usize {
    entry.id.len().saturating_add(entry.tool_name.as_deref().map_or(0, str::len)).saturating_add(entry.text.len())
}

/// Projects raw stored messages into user-visible entries, stripping hidden, system,
/// runtime-envelope, and internal summary messages while deduplicating message IDs per role.
pub fn project_visible_transcript(messages: &[Value]) -> Result<Vec<ProjectedMessage>, ExportError> {
    if messages.len() > MAX_EXPORT_MESSAGES {
        return Err(ExportError::TooManyMessages { count: messages.len(), max: MAX_EXPORT_MESSAGES });
    }
    let mut projected: Vec<ProjectedMessage> = Vec::new();
    let mut positions: HashMap<(ProjectedRole, String), usize> = HashMap::new();
    let mut total_bytes = 0usize;

    for (index, raw) in messages.iter().enumerate() {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        if is_hidden_flag(obj) {
            continue;
        }
        if obj.get("name").and_then(Value::as_str) == Some("summary") {
            continue;
        }
        if obj.get("source").and_then(Value::as_str).is_some_and(is_internal_source) {
            continue;
        }
        let role_raw = obj.get("role").or_else(|| obj.get("type")).and_then(Value::as_str).unwrap_or("");
        let role = match role_raw {
            "user" | "human" => ProjectedRole::User,
            "assistant" | "ai" => ProjectedRole::Assistant,
            "tool" => ProjectedRole::Tool,
            _ => continue,
        };
        let text = flatten_visible_content(obj.get("content"));
        if text.trim().is_empty() || is_internal_envelope(&text) {
            continue;
        }

        let raw_id = obj
            .get("id")
            .or_else(|| obj.get("messageId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("message-{index}"), str::to_owned);
        let dedup_id = match role {
            ProjectedRole::User => raw_id.strip_suffix("__user").unwrap_or(&raw_id).to_owned(),
            ProjectedRole::Assistant | ProjectedRole::Tool => raw_id.clone(),
        };
        let tool_name = match role {
            ProjectedRole::Tool => Some(obj.get("name").or_else(|| obj.get("tool")).and_then(Value::as_str).unwrap_or("tool").to_owned()),
            ProjectedRole::User | ProjectedRole::Assistant => None,
        };

        let entry = ProjectedMessage { id: raw_id, role, tool_name, text };
        let entry_bytes = entry_byte_len(&entry);
        let key = (role, dedup_id);
        if let Some(&pos) = positions.get(&key) {
            total_bytes = total_bytes.saturating_sub(entry_byte_len(&projected[pos])).saturating_add(entry_bytes);
            projected[pos] = entry;
        } else {
            total_bytes = total_bytes.saturating_add(entry_bytes);
            positions.insert(key, projected.len());
            projected.push(entry);
        }
        if total_bytes > MAX_EXPORT_BYTES {
            return Err(ExportError::PayloadTooLarge { bytes: total_bytes, max: MAX_EXPORT_BYTES });
        }
    }
    Ok(projected)
}

/// Strictly escapes HTML special characters (`&`, `<`, `>`, `"`, `'`) to prevent markup or attribute injection.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders a sandboxed static HTML transcript with `Content-Security-Policy: sandbox`
/// meta and header values, excluding hidden/internal/summary messages.
pub fn render_html_export(title: &str, messages: &[Value]) -> Result<HtmlExport, ExportError> {
    if title.len() > MAX_EXPORT_BYTES {
        return Err(ExportError::PayloadTooLarge { bytes: title.len(), max: MAX_EXPORT_BYTES });
    }
    let visible = project_visible_transcript(messages)?;
    let safe_title = escape_html(if title.trim().is_empty() { "Shared conversation" } else { title.trim() });

    let mut html = String::with_capacity(1024 + visible.len() * 128);
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"");
    html.push_str(HTML_EXPORT_CSP_META);
    html.push_str("\">\n<meta name=\"referrer\" content=\"no-referrer\">\n<title>");
    html.push_str(&safe_title);
    html.push_str("</title>\n<style>body{font-family:system-ui,-apple-system,sans-serif;max-width:52rem;margin:2rem auto;padding:0 1rem;line-height:1.5}article{border:1px solid #d0d7de;border-radius:8px;padding:0.75rem 1rem;margin:0.75rem 0}header{font-size:0.85rem;font-weight:600;color:#57606a;margin-bottom:0.4rem}pre{white-space:pre-wrap;word-break:break-word;margin:0;font-family:inherit}</style>\n</head>\n<body>\n<h1>");
    html.push_str(&safe_title);
    html.push_str("</h1>\n");

    for msg in &visible {
        let role_label = match msg.role {
            ProjectedRole::User => "User".to_owned(),
            ProjectedRole::Assistant => "Assistant".to_owned(),
            ProjectedRole::Tool => format!("Tool ({})", msg.tool_name.as_deref().unwrap_or("tool")),
        };
        html.push_str("<article data-role=\"");
        html.push_str(msg.role.as_str());
        html.push_str("\" data-id=\"");
        html.push_str(&escape_html(&msg.id));
        html.push_str("\"><header>");
        html.push_str(&escape_html(&role_label));
        html.push_str("</header><pre>");
        html.push_str(&escape_html(&msg.text));
        html.push_str("</pre></article>\n");
        if html.len() > MAX_EXPORT_BYTES {
            return Err(ExportError::PayloadTooLarge { bytes: html.len(), max: MAX_EXPORT_BYTES });
        }
    }
    html.push_str("</body>\n</html>\n");
    if html.len() > MAX_EXPORT_BYTES {
        return Err(ExportError::PayloadTooLarge { bytes: html.len(), max: MAX_EXPORT_BYTES });
    }
    Ok(HtmlExport { html, csp_header: HTML_EXPORT_CSP_HEADER, message_count: visible.len() })
}

/// `<data>/sessions/<id>.log.jsonl`: the file a session's export is written to and delete
/// removes.
pub fn export_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("sessions").join(format!("{id}{LOG_SUFFIX}"))
}

/// The log's base form for `messages`: `encodeSessionRecord` and `encodeCompacted(1, …)`, every
/// message as `JSON.stringify` writes it.
pub fn render(log_id: &str, id: &str, header: &Header, messages: &[Value]) -> String {
    let session = json!({
        "t": "session", "s": 0, "v": 1, "logId": log_id, "id": id, "prev": null, "legacy": null, "header": header,
    });
    let messages: Vec<String> = messages.iter().map(easyhub_js::json_stringify).collect();
    format!("{}\n{{\"t\":\"compacted\",\"s\":1,\"len\":{},\"messages\":[{}]}}\n", easyhub_js::json_stringify(&session), messages.len(), messages.join(","))
}

/// The exports of the sessions the thread store holds.
pub struct TranscriptFiles {
    data_dir: PathBuf,
    store: Arc<dyn ThreadStore>,
    lanes: SessionLanes,
    writes: MaintenanceIo,
}

impl TranscriptFiles {
    pub fn new(data_dir: &Path, store: Arc<dyn ThreadStore>, lanes: SessionLanes, writes: MaintenanceIo) -> Self {
        Self { data_dir: data_dir.to_owned(), store, lanes, writes }
    }

    /// The stored session's log id, header and model context; `None` for an unknown session.
    async fn read(&self, thread: &ThreadId) -> Result<Option<(String, Header, Vec<Value>)>, CoreError> {
        let token = CancellationToken::new();
        self.store.unheld(thread).await;
        let (store, id) = (self.store.clone(), thread.clone());
        let header = match on_lane(self.lanes.io, &token, move |lane| store.read_header(lane, &id)).await? {
            Ok(header) => header,
            Err(CoreError::ThreadNotFound { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let (store, id) = (self.store.clone(), thread.clone());
        let log_id = on_lane(self.lanes.io, &token, move |lane| store.read_log_id(lane, &id)).await??;
        let rows = read_context(&self.store, &self.lanes, thread).await?;
        Ok(Some((
            log_id,
            header,
            rows.into_iter()
                .map(|(_, mut message)| {
                    easyhub_agent::interrupt::without_recovery_mark(&mut message);
                    message
                })
                .collect(),
        )))
    }

    /// Writes the export; false when the session has no model context to export.
    async fn refresh(&self, id: &str) -> Result<bool, CoreError> {
        let Some((log_id, header, messages)) = self.read(&ThreadId::from(id)).await? else { return Ok(false) };
        if messages.is_empty() {
            return Ok(false);
        }
        let text = render(&log_id, id, &header, &messages);
        let path = export_path(&self.data_dir, id);
        on_lane(self.writes, &CancellationToken::new(), move |lane| write_atomic(lane, &path, text.as_bytes(), false))
            .await?
            .map_err(|failure| io_failure("session", &failure))?;
        Ok(true)
    }
}

#[async_trait]
impl TranscriptExport for TranscriptFiles {
    async fn transcript_path(&self, session_id: &str) -> Value {
        if !is_session_id(session_id) {
            return Value::Null;
        }
        let exported = self.refresh(session_id).await.unwrap_or_else(|error| {
            tracing::warn!(?error, session_id, "hook transcript export failed");
            false
        });
        let shown = if exported { export_path(&self.data_dir, session_id) } else { self.data_dir.join("sessions").join(format!("{session_id}.json")) };
        json!(shown.to_string_lossy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_without_messages_renders_an_empty_base() {
        let header: Header = [("id".to_owned(), json!("sess_a"))].into_iter().collect();
        assert_eq!(
            render("0123456789abcdef01234567", "sess_a", &header, &[]),
            "{\"t\":\"session\",\"s\":0,\"v\":1,\"logId\":\"0123456789abcdef01234567\",\"id\":\"sess_a\",\"prev\":null,\"legacy\":null,\"header\":{\"id\":\"sess_a\"}}\n{\"t\":\"compacted\",\"s\":1,\"len\":0,\"messages\":[]}\n"
        );
    }

    #[test]
    fn html_export_filters_hidden_and_summary_messages_escapes_xss_and_emits_csp_sandbox() {
        let messages = vec![
            json!({"id": "sys-1", "role": "system", "content": "secret system prompt"}),
            json!({"id": "hid-1", "role": "user", "content": "internal", "additional_kwargs": {"hide_from_ui": true}}),
            json!({"id": "sum-1", "role": "user", "name": "summary", "content": "compacted summary"}),
            json!({"id": "dur-1", "role": "user", "content": "<durable_context_data>\nsecret\n</durable_context_data>"}),
            json!({"id": "m1__user", "role": "user", "content": "first draft"}),
            json!({"id": "m1", "role": "user", "content": "Hello <script>alert('xss')</script>"}),
            json!({"id": "m2", "role": "assistant", "content": [{"type": "text", "text": "Reply with \"quotes\" & <b>tags</b>"}]}),
        ];

        let export = render_html_export("<img src=x onerror=alert(1)>", &messages).expect("html export");
        assert_eq!(export.message_count, 2);
        assert!(export.csp_header.contains("sandbox"));
        assert!(export.html.contains("http-equiv=\"Content-Security-Policy\""));
        assert!(export.html.contains("sandbox; default-src 'none'"));

        // Hidden, system, summary, durable context, and superseded draft must not appear.
        assert!(!export.html.contains("secret system prompt"));
        assert!(!export.html.contains("compacted summary"));
        assert!(!export.html.contains("durable_context_data"));
        assert!(!export.html.contains("first draft"));

        // Raw XSS tags must be escaped.
        assert!(!export.html.contains("<script>"));
        assert!(!export.html.contains("<img src=x"));
        assert!(export.html.contains("&lt;script&gt;alert(&#39;xss&#39;)&lt;/script&gt;"));
        assert!(export.html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    }

    #[test]
    fn projection_fails_closed_when_message_count_exceeds_bound() {
        let too_many: Vec<Value> = (0..=MAX_EXPORT_MESSAGES).map(|i| json!({"id": format!("m{i}"), "role": "user", "content": "hi"})).collect();
        assert!(matches!(project_visible_transcript(&too_many), Err(ExportError::TooManyMessages { .. })));
    }

    #[test]
    fn projection_excludes_thinking_blocks_avoids_cross_role_clobber_and_escapes_closing_tags() {
        let messages = vec![
            json!({"id": "shared-1__user", "role": "user", "content": "User prompt </pre></title><script>evil()</script>"}),
            json!({
                "id": "shared-1",
                "role": "assistant",
                "content": [
                    {"type": "thinking", "text": "PRIVATE_CHAIN_OF_THOUGHT"},
                    {"type": "reasoning", "text": "PRIVATE_REASONING"},
                    {"type": "text", "text": "Public answer"}
                ]
            }),
        ];
        let export = render_html_export("Title</title><script>x</script>", &messages).expect("html export");
        assert_eq!(export.message_count, 2, "assistant with same id must not clobber user message");
        assert!(!export.html.contains("PRIVATE_CHAIN_OF_THOUGHT"));
        assert!(!export.html.contains("PRIVATE_REASONING"));
        assert!(export.html.contains("Public answer"));
        assert!(export.html.contains("User prompt &lt;/pre&gt;&lt;/title&gt;&lt;script&gt;evil()&lt;/script&gt;"));
        assert!(!export.html.contains("</title><script>"));
        assert!(export.html.contains("script-src 'none'"));

        // Oversized title rejected upfront without allocating escaped copy.
        let huge_title = "T".repeat(MAX_EXPORT_BYTES + 1);
        assert!(matches!(render_html_export(&huge_title, &[]), Err(ExportError::PayloadTooLarge { .. })));
    }
}

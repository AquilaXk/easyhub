//! Post-compaction context retention & old tool-body pruning.
//!
//! 1. Drops uncached old tool bodies exceeding [`OLD_TOOL_BODY_PRUNE_CHARS`] (2,000 chars)
//!    while preserving failure/error lines and file pointers.
//! 2. Retains an exploration index plus active files and active skills within remaining
//!    post-compaction token budget, using a bounded short read timeout that never fails
//!    compaction.

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use easyhub_core_api::domain::provider::Content;
use easyhub_core_api::domain::provider::Role;
use easyhub_js::token_estimate::estimate_tokens;

use crate::message::AgentMessage;
use crate::message::Source;

// WHY: uncached historical tool outputs beyond 2,000 characters dominate context pressure
// without adding fresh evidence once failure lines and file pointers are kept.
pub const OLD_TOOL_BODY_PRUNE_CHARS: usize = 2_000;
// WHY: caps how many failure lines are preserved from a pruned tool output so noisy crash
// logs cannot defeat truncation.
const MAX_FAILURE_LINES: usize = 12;
// WHY: caps how many file pointers are extracted from a pruned tool output.
const MAX_FILE_POINTERS: usize = 12;
// WHY: bounds active-context reads after compaction so slow disk/store reads never stall
// or fail a compaction pass.
pub const ACTIVE_CONTEXT_READ_TIMEOUT: Duration = Duration::from_millis(250);

/// Snapshot of exploration index, active files, and active skills retained after compaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActiveContextSnapshot {
    pub exploration_index: Vec<String>,
    pub active_files: Vec<String>,
    pub active_skills: Vec<String>,
}

/// Optional host reader for active context items; failures or timeouts are silently ignored
/// so compaction never fails.
#[async_trait]
pub trait ActiveContextReader: Send + Sync {
    async fn read_active_context(&self) -> Result<ActiveContextSnapshot, String>;
}

fn is_failure_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "error:",
        "error[",
        "failed",
        "failure",
        "panic",
        "panicked at",
        "exception",
        "traceback",
        "exit code",
        "exit status",
        "assertion",
        "denied",
        "refused",
        "fatal:",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn looks_like_file_pointer(token: &str) -> bool {
    let cleaned = token.trim_matches(|c: char| matches!(c, '\'' | '"' | '`' | '(' | ')' | '[' | ']' | ',' | ';'));
    if cleaned.len() < 3 || cleaned.len() > 240 || cleaned.starts_with("http://") || cleaned.starts_with("https://") {
        return false;
    }
    let has_sep = cleaned.contains('/');
    let has_ext = cleaned.rsplit('/').next().is_some_and(|base| base.contains('.'));
    has_sep && has_ext
}

fn extract_file_pointers(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut pointers = Vec::new();
    for line in text.lines() {
        for raw in line.split_whitespace() {
            let cleaned = raw.trim_matches(|c: char| matches!(c, '\'' | '"' | '`' | '(' | ')' | '[' | ']' | ',' | ';'));
            if looks_like_file_pointer(cleaned) && seen.insert(cleaned.to_owned()) {
                pointers.push(cleaned.to_owned());
                if pointers.len() >= MAX_FILE_POINTERS {
                    return pointers;
                }
            }
        }
    }
    pointers
}

fn compact_old_tool_body(text: &str) -> String {
    let total_chars = text.chars().count();
    let failure_lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty() && is_failure_line(line)).take(MAX_FAILURE_LINES).collect();
    let file_pointers = extract_file_pointers(text);
    let mut out = format!("[pruned old tool output: {total_chars} chars omitted]");
    if !failure_lines.is_empty() {
        out.push_str("\nFailure lines:\n");
        for line in failure_lines {
            out.push_str("- ");
            out.push_str(&line.chars().take(240).collect::<String>());
            out.push('\n');
        }
    }
    if !file_pointers.is_empty() {
        out.push_str("\nFile pointers:\n");
        for pointer in file_pointers {
            out.push_str("- ");
            out.push_str(&pointer);
            out.push('\n');
        }
    }
    out.trim_end().to_owned()
}

/// Drops uncached old tool result bodies over [`OLD_TOOL_BODY_PRUNE_CHARS`] while preserving
/// failure lines and file pointers. Messages within the trailing `protected_recent` entries
/// are left intact so the active working step is untouched.
pub fn prune_uncached_old_tool_bodies(messages: &mut [AgentMessage], protected_recent: usize) -> usize {
    let cutoff = messages.len().saturating_sub(protected_recent);
    let mut pruned = 0usize;
    for msg in messages.iter_mut().take(cutoff) {
        if msg.role() != Role::Tool {
            continue;
        }
        let text = msg.text();
        if text.chars().count() <= OLD_TOOL_BODY_PRUNE_CHARS {
            continue;
        }
        let compact = compact_old_tool_body(&text);
        msg.message.content = Content::Text(compact.into());
        pruned += 1;
    }
    pruned
}

/// Builds a compact exploration index from prior read/search/explore tool calls in `messages`.
pub fn extract_exploration_index(messages: &[AgentMessage]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for msg in messages {
        for call in msg.tool_calls() {
            if !matches!(call.name.as_str(), "read" | "grep" | "glob" | "find" | "list" | "explore" | "code_graph") {
                continue;
            }
            let target = call
                .arguments
                .get("file_path")
                .or_else(|| call.arguments.get("path"))
                .or_else(|| call.arguments.get("pattern"))
                .or_else(|| call.arguments.get("query"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(target) = target {
                let item = format!("{}: {}", call.name, target);
                if seen.insert(item.clone()) {
                    entries.push(item);
                }
            }
        }
    }
    entries
}

/// Reads active context under a short bounded timeout; never fails compaction on timeout or error.
pub async fn read_active_context_bounded(reader: Option<&dyn ActiveContextReader>, timeout: Duration) -> ActiveContextSnapshot {
    let Some(reader) = reader else {
        return ActiveContextSnapshot::default();
    };
    match easyhub_rt::time::timeout(timeout, reader.read_active_context()).await {
        Ok(Ok(snapshot)) => snapshot,
        Ok(Err(_)) | Err(_) => ActiveContextSnapshot::default(),
    }
}

/// Renders exploration index + active files + active skills into a synthetic user message
/// strictly bounded by `remaining_budget_tokens`. Returns `None` if nothing fits or snapshot is empty.
pub fn build_retained_active_context_message(snapshot: &ActiveContextSnapshot, remaining_budget_tokens: u64) -> Option<AgentMessage> {
    if remaining_budget_tokens < 64 {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut push_section = |heading: &str, items: &[String]| {
        if items.is_empty() {
            return;
        }
        lines.push(heading.to_owned());
        for item in items {
            let trimmed = item.trim();
            if !trimmed.is_empty() {
                lines.push(format!("- {trimmed}"));
            }
        }
    };
    push_section("## Exploration Index", &snapshot.exploration_index);
    push_section("## Active Files", &snapshot.active_files);
    push_section("## Active Skills", &snapshot.active_skills);
    if lines.is_empty() {
        return None;
    }

    let mut body = String::from("<retained-active-context>\n");
    for line in lines {
        let candidate = format!("{body}{line}\n</retained-active-context>");
        if estimate_tokens(&candidate) > remaining_budget_tokens {
            break;
        }
        body.push_str(&line);
        body.push('\n');
    }
    body.push_str("</retained-active-context>");
    if body == "<retained-active-context>\n</retained-active-context>" {
        return None;
    }
    Some(AgentMessage::sourced(Source::Hook, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_tool_bodies_over_2000_chars_drop_noise_but_keep_failures_and_file_pointers() {
        let mut noisy = String::new();
        for i in 0..120 {
            noisy.push_str(&format!("verbose log line {i} padding text padding text\n"));
        }
        noisy.push_str("error[E0308]: mismatched types at src/compact/guard.rs:42\n");
        noisy.push_str("see artifact /tmp/out/report.log for details\n");
        assert!(noisy.chars().count() > OLD_TOOL_BODY_PRUNE_CHARS);

        let mut old_msg = easyhub_core_api::domain::provider::Message::new(Role::Tool, Content::Text(noisy.into()));
        old_msg.tool_call_id = Some("c1".into());
        old_msg.is_error = true;
        let old_tool = AgentMessage::new(old_msg);
        let mut recent_msg = easyhub_core_api::domain::provider::Message::new(Role::Tool, Content::Text("x".repeat(2500).into()));
        recent_msg.tool_call_id = Some("c2".into());
        let recent_tool = AgentMessage::new(recent_msg);
        let mut msgs = vec![old_tool, recent_tool];

        let pruned = prune_uncached_old_tool_bodies(&mut msgs, 1);
        assert_eq!(pruned, 1);
        let text = msgs[0].text();
        assert!(text.contains("pruned old tool output"));
        assert!(text.contains("error[E0308]: mismatched types"));
        assert!(text.contains("src/compact/guard.rs:42"));
        assert!(text.contains("/tmp/out/report.log"));
        assert_eq!(msgs[1].text().len(), 2500, "protected recent tool body stays intact");
    }

    #[tokio::test]
    async fn bounded_active_context_read_never_fails_compaction_on_timeout() {
        struct SlowReader;
        #[async_trait]
        impl ActiveContextReader for SlowReader {
            async fn read_active_context(&self) -> Result<ActiveContextSnapshot, String> {
                easyhub_rt::time::sleep(Duration::from_secs(5)).await;
                Ok(ActiveContextSnapshot { active_files: vec!["late.rs".into()], ..Default::default() })
            }
        }
        let snapshot = read_active_context_bounded(Some(&SlowReader), Duration::from_millis(20)).await;
        assert_eq!(snapshot, ActiveContextSnapshot::default());

        let filled = ActiveContextSnapshot {
            exploration_index: vec!["read: src/lib.rs".into()],
            active_files: vec!["src/compact/background.rs".into()],
            active_skills: vec!["rust-code-style".into()],
        };
        let msg = build_retained_active_context_message(&filled, 256).expect("fits remaining budget");
        assert!(msg.text().contains("read: src/lib.rs"));
        assert!(msg.text().contains("src/compact/background.rs"));
        assert!(msg.text().contains("rust-code-style"));
    }
}

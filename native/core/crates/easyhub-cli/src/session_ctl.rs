//! Resource-oriented session control CLI (`easyhub thread` / `easyhub agent` and `easyhub usage`).
//!
//! Connects to the running local daemon over `easyhub-app-server-client` (`WsConnector::local()`),
//! keeping all command execution testable against any [`ProtocolClient`].

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Args;
use clap::Subcommand;
use easyhub_app_server_client::CallOptions;
use easyhub_app_server_client::ClientInfo;
use easyhub_app_server_client::ConnectOptions;
use easyhub_app_server_client::ProtocolClient;
use easyhub_app_server_client::Target;
use easyhub_app_server_client::connect;
use easyhub_app_server_client::discovery::Discovery;
use easyhub_app_server_client::discovery::discovery_path;
use easyhub_app_server_client::ws::WsConnector;
use easyhub_protocol::ConnectionKind;
use easyhub_protocol::ThreadActiveFlag;
use easyhub_protocol::ThreadStatus;
use serde_json::Value;
use serde_json::json;

// WHY: fail-closed CLI bounds preventing runaway paging, waits, or oversized prompt payloads.
const MAX_LIST_LIMIT: u32 = 100;
const DEFAULT_LIST_LIMIT: u32 = 25;
const MAX_LOG_LIMIT: u16 = 512;
const DEFAULT_LOG_LIMIT: u16 = 40;
const MAX_WAIT_TIMEOUT_SECS: u64 = 86_400;
const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 600;
const MIN_POLL_MS: u64 = 50;
const MAX_POLL_MS: u64 = 10_000;
const DEFAULT_POLL_MS: u64 = 500;
const MAX_ID_BYTES: usize = 128;
const MAX_PATH_BYTES: usize = 1024;
const MAX_SEARCH_BYTES: usize = 256;
const MAX_EFFORT_BYTES: usize = 64;
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Args, Debug, Clone)]
pub struct ThreadArgs {
    /// Emit raw JSON response from the daemon.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub action: ThreadAction,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ThreadAction {
    /// List active or archived threads on the running daemon.
    #[command(visible_alias = "list")]
    Ls {
        /// Maximum number of threads to return (1..=100).
        #[arg(long, default_value_t = DEFAULT_LIST_LIMIT)]
        limit: u32,
        /// Filter threads by workspace directory.
        #[arg(long)]
        cwd: Option<String>,
        /// Filter threads by search term.
        #[arg(long)]
        search: Option<String>,
        /// Include archived threads.
        #[arg(long)]
        archived: bool,
    },
    /// Create a new thread, optionally with an initial prompt.
    #[command(visible_alias = "create")]
    Start {
        /// Project workspace path for the new thread.
        #[arg(long)]
        project: Option<String>,
        /// Explicit provider route (requires --model).
        #[arg(long)]
        provider: Option<String>,
        /// Explicit model route (requires --provider).
        #[arg(long)]
        model: Option<String>,
        /// Reasoning effort level for the explicit route.
        #[arg(long)]
        effort: Option<String>,
        /// Workflow identifier to activate on the new thread.
        #[arg(long)]
        workflow: Option<String>,
        /// Optional initial prompt words.
        #[arg(value_name = "PROMPT")]
        prompt: Vec<String>,
    },
    /// Send a prompt turn to an existing thread.
    Send {
        /// Target thread identifier.
        thread_id: String,
        /// Prompt message words.
        #[arg(required = true, value_name = "MESSAGE")]
        message: Vec<String>,
    },
    /// Wait until a thread settles (idle, stopped, error, or awaiting user input/approval).
    Wait {
        /// Target thread identifier.
        thread_id: String,
        /// Maximum wait duration in seconds (1..=86400).
        #[arg(long, default_value_t = DEFAULT_WAIT_TIMEOUT_SECS)]
        timeout_secs: u64,
        /// Poll interval in milliseconds (50..=10000).
        #[arg(long, default_value_t = DEFAULT_POLL_MS)]
        poll_ms: u64,
    },
    /// Read recent transcript items for a thread.
    #[command(visible_aliases = ["read", "show"])]
    Logs {
        /// Target thread identifier.
        thread_id: String,
        /// Maximum number of recent items to read (1..=512).
        #[arg(long, default_value_t = DEFAULT_LOG_LIMIT)]
        limit: u16,
        /// Include turn records alongside items.
        #[arg(long)]
        include_turns: bool,
    },
    /// Interrupt the active turn of a thread.
    #[command(visible_aliases = ["interrupt", "abort"])]
    Stop {
        /// Target thread identifier.
        thread_id: String,
        /// Optional specific turn identifier to interrupt.
        #[arg(long)]
        turn_id: Option<String>,
    },
}

#[derive(Args, Debug, Clone)]
pub struct UsageArgs {
    /// Emit raw JSON response from the daemon.
    #[arg(long)]
    pub json: bool,
    /// Scope usage lookup to one thread identifier.
    #[arg(long)]
    pub thread: Option<String>,
    /// Fetch the full usage dashboard summary.
    #[arg(long, conflicts_with = "requests")]
    pub dashboard: bool,
    /// Fetch paginated usage request records.
    #[arg(long, conflicts_with = "dashboard")]
    pub requests: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub json: Value,
    pub human: String,
}

fn validate_id(label: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if trimmed.len() > MAX_ID_BYTES || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!("{label} exceeds {MAX_ID_BYTES} bytes or contains control characters"));
    }
    Ok(trimmed.to_owned())
}

fn validate_bounded_text(label: &str, value: &str, max_bytes: usize, allow_controls: bool) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    let bad_byte = if allow_controls { trimmed.bytes().any(|b| b == 0) } else { trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) };
    if trimmed.len() > max_bytes || bad_byte {
        return Err(format!("{label} exceeds {max_bytes} bytes or contains invalid characters"));
    }
    Ok(trimmed.to_owned())
}

fn validate_prompt(words: &[String], required: bool) -> Result<Option<String>, String> {
    let joined = words.join(" ");
    if joined.trim().is_empty() {
        if required {
            return Err("message must not be empty".to_owned());
        }
        return Ok(None);
    }
    if joined.len() > MAX_PROMPT_BYTES {
        return Err(format!("message exceeds maximum size of {MAX_PROMPT_BYTES} bytes"));
    }
    Ok(Some(joined))
}

fn parse_thread_status(value: &Value) -> Option<ThreadStatus> {
    serde_json::from_value(value.clone()).ok()
}

/// Returns true when `status` is no longer actively streaming work without user intervention.
pub fn is_thread_settled(status: &ThreadStatus) -> bool {
    match status {
        ThreadStatus::Idle | ThreadStatus::NotLoaded | ThreadStatus::SystemError => true,
        ThreadStatus::Active { active_flags } => {
            active_flags.iter().any(|flag| matches!(flag, ThreadActiveFlag::WaitingOnApproval | ThreadActiveFlag::WaitingOnUserInput))
        }
    }
}

fn format_status(value: &Value) -> String {
    match parse_thread_status(value) {
        Some(ThreadStatus::Idle) => "idle".to_owned(),
        Some(ThreadStatus::NotLoaded) => "notLoaded".to_owned(),
        Some(ThreadStatus::SystemError) => "systemError".to_owned(),
        Some(ThreadStatus::Active { active_flags }) => {
            if active_flags.is_empty() {
                "active".to_owned()
            } else {
                let flags: Vec<&'static str> = active_flags
                    .iter()
                    .map(|flag| match flag {
                        ThreadActiveFlag::WaitingOnApproval => "waitingOnApproval",
                        ThreadActiveFlag::WaitingOnUserInput => "waitingOnUserInput",
                        ThreadActiveFlag::QuotaWaiting => "quotaWaiting",
                        ThreadActiveFlag::GoalActive => "goalActive",
                        ThreadActiveFlag::BackgroundJobs => "backgroundJobs",
                    })
                    .collect();
                format!("active({})", flags.join(","))
            }
        }
        None => value.get("type").and_then(Value::as_str).unwrap_or("unknown").to_owned(),
    }
}

fn format_thread_list(reply: &Value) -> String {
    let Some(rows) = reply.get("data").and_then(Value::as_array) else {
        return "no threads".to_owned();
    };
    if rows.is_empty() {
        return "no threads".to_owned();
    }
    rows.iter()
        .map(|row| {
            let id = row.get("id").and_then(Value::as_str).unwrap_or("-");
            let status = row.get("status").map_or_else(|| "unknown".to_owned(), format_status);
            let title = row.get("title").and_then(Value::as_str).or_else(|| row.get("name").and_then(Value::as_str)).unwrap_or("(untitled)");
            format!("{id}\t{status}\t{title}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_thread_logs(reply: &Value) -> String {
    let Some(items) = reply.get("items").and_then(Value::as_array) else {
        return "no transcript items".to_owned();
    };
    if items.is_empty() {
        return "no transcript items".to_owned();
    }
    items
        .iter()
        .map(|item| {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("item");
            let id = item.get("id").and_then(Value::as_str).unwrap_or("-");
            let snippet = item
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| item.get("content").and_then(Value::as_str))
                .or_else(|| item.get("name").and_then(Value::as_str))
                .unwrap_or("");
            let one_line: String = snippet.chars().take(160).map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
            format!("[{kind}] {id}: {one_line}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Executes a `thread`/`agent` subcommand against `client`.
pub async fn execute_thread(client: &dyn ProtocolClient, action: &ThreadAction) -> Result<CommandOutput, String> {
    match action {
        ThreadAction::Ls { limit, cwd, search, archived } => {
            if *limit == 0 || *limit > MAX_LIST_LIMIT {
                return Err(format!("--limit must be between 1 and {MAX_LIST_LIMIT}"));
            }
            let mut params = serde_json::Map::new();
            params.insert("limit".to_owned(), json!(limit));
            if let Some(cwd) = cwd {
                params.insert("cwd".to_owned(), json!(validate_bounded_text("--cwd", cwd, MAX_PATH_BYTES, true)?));
            }
            if let Some(search) = search {
                params.insert("searchTerm".to_owned(), json!(validate_bounded_text("--search", search, MAX_SEARCH_BYTES, false)?));
            }
            if *archived {
                params.insert("archived".to_owned(), json!(true));
            }
            let reply = client.call_raw("thread/list", Value::Object(params), CallOptions::default()).await.map_err(|e| e.to_string())?;
            let human = format_thread_list(&reply);
            Ok(CommandOutput { json: reply, human })
        }
        ThreadAction::Start { project, provider, model, effort, workflow, prompt } => {
            let validated_effort = match effort.as_deref() {
                Some(raw) => Some(validate_bounded_text("--effort", raw, MAX_EFFORT_BYTES, false)?),
                None => None,
            };
            let route = match (provider.as_deref(), model.as_deref()) {
                (Some(p), Some(m)) => {
                    let p = validate_id("--provider", p)?;
                    let m = validate_id("--model", m)?;
                    let mut route = json!({ "provider": p, "model": m });
                    if let Some(effort) = validated_effort {
                        route["effort"] = json!(effort);
                    }
                    Some(route)
                }
                (None, None) => {
                    if validated_effort.is_some() {
                        return Err("--effort requires both --provider and --model".to_owned());
                    }
                    None
                }
                _ => return Err("--provider and --model must be provided together".to_owned()),
            };
            let project = match project.as_deref() {
                Some(raw) => Some(validate_bounded_text("--project", raw, MAX_PATH_BYTES, true)?),
                None => None,
            };
            let workflow = match workflow.as_deref() {
                Some(raw) => Some(validate_id("--workflow", raw)?),
                None => None,
            };
            let prompt_text = validate_prompt(prompt, false)?;
            let kind = if project.is_some() { "projectTask" } else { "task" };
            let mut params = serde_json::Map::new();
            params.insert("opId".to_owned(), json!(uuid::Uuid::new_v4().to_string()));
            params.insert("kind".to_owned(), json!(kind));
            if let Some(project) = &project {
                params.insert("projectPath".to_owned(), json!(project));
            }
            if route.is_some() || workflow.is_some() || project.is_some() {
                let mut draft = serde_json::Map::new();
                if let Some(project) = &project {
                    draft.insert("projectPath".to_owned(), json!(project));
                }
                if let Some(route) = route {
                    draft.insert("route".to_owned(), route);
                }
                if let Some(workflow) = &workflow {
                    draft.insert("workflowId".to_owned(), json!(workflow));
                }
                params.insert("draft".to_owned(), Value::Object(draft));
            }
            if let Some(text) = prompt_text {
                params.insert("initialInput".to_owned(), json!({ "prompt": text }));
            }
            let reply = client.call_raw("thread/start", Value::Object(params), CallOptions::default()).await.map_err(|e| e.to_string())?;
            let id = reply.get("thread").and_then(|t| t.get("id")).and_then(Value::as_str).unwrap_or("-");
            let human = format!("started thread {id}");
            Ok(CommandOutput { json: reply, human })
        }
        ThreadAction::Send { thread_id, message } => {
            let thread_id = validate_id("thread_id", thread_id)?;
            let text = validate_prompt(message, true)?.expect("required prompt");
            let params = json!({
                "threadId": thread_id,
                "opId": uuid::Uuid::new_v4().to_string(),
                "input": { "prompt": text },
            });
            let reply = client.call_raw("turn/start", params, CallOptions::default()).await.map_err(|e| e.to_string())?;
            let kind = reply.get("kind").and_then(Value::as_str).unwrap_or("submitted");
            let turn_or_queue = reply.get("turnId").and_then(Value::as_str).or_else(|| reply.get("queuedId").and_then(Value::as_str)).unwrap_or("-");
            let human = format!("{kind} on {thread_id} ({turn_or_queue})");
            Ok(CommandOutput { json: reply, human })
        }
        ThreadAction::Wait { thread_id, timeout_secs, poll_ms } => {
            let thread_id = validate_id("thread_id", thread_id)?;
            if *timeout_secs == 0 || *timeout_secs > MAX_WAIT_TIMEOUT_SECS {
                return Err(format!("--timeout-secs must be between 1 and {MAX_WAIT_TIMEOUT_SECS}"));
            }
            if *poll_ms < MIN_POLL_MS || *poll_ms > MAX_POLL_MS {
                return Err(format!("--poll-ms must be between {MIN_POLL_MS} and {MAX_POLL_MS}"));
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(*timeout_secs);
            let interval = Duration::from_millis(*poll_ms);
            loop {
                let params = json!({
                    "threadId": thread_id,
                    "window": { "none": true },
                });
                let reply = client.call_raw("thread/read", params, CallOptions::default()).await.map_err(|e| e.to_string())?;
                let status_val = reply.get("thread").and_then(|t| t.get("status")).unwrap_or(&Value::Null);
                if parse_thread_status(status_val).is_some_and(|status| is_thread_settled(&status)) {
                    let status_text = format_status(status_val);
                    return Ok(CommandOutput { json: reply, human: format!("{thread_id}\t{status_text}") });
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return Err(format!("timed out after {timeout_secs}s waiting for thread `{thread_id}`"));
                }
                easyhub_rt::time::sleep(interval.min(deadline.saturating_duration_since(now))).await;
            }
        }
        ThreadAction::Logs { thread_id, limit, include_turns } => {
            let thread_id = validate_id("thread_id", thread_id)?;
            if *limit == 0 || *limit > MAX_LOG_LIMIT {
                return Err(format!("--limit must be between 1 and {MAX_LOG_LIMIT}"));
            }
            let mut params = serde_json::Map::new();
            params.insert("threadId".to_owned(), json!(thread_id));
            params.insert("window".to_owned(), json!({ "lastItems": limit }));
            if *include_turns {
                params.insert("includeTurns".to_owned(), json!(true));
            }
            let reply = client.call_raw("thread/read", Value::Object(params), CallOptions::default()).await.map_err(|e| e.to_string())?;
            let human = format_thread_logs(&reply);
            Ok(CommandOutput { json: reply, human })
        }
        ThreadAction::Stop { thread_id, turn_id } => {
            let thread_id = validate_id("thread_id", thread_id)?;
            let mut params = serde_json::Map::new();
            params.insert("threadId".to_owned(), json!(thread_id));
            if let Some(turn_id) = turn_id {
                params.insert("turnId".to_owned(), json!(validate_id("turn_id", turn_id)?));
            }
            let reply = client.call_raw("turn/interrupt", Value::Object(params), CallOptions::default()).await.map_err(|e| e.to_string())?;
            let cancelled = reply.get("cancelRequested").and_then(Value::as_bool).unwrap_or(false);
            let human = if cancelled { format!("interrupted {thread_id}") } else { format!("{thread_id} was already idle") };
            Ok(CommandOutput { json: reply, human })
        }
    }
}

/// Executes a `usage` subcommand against `client`.
pub async fn execute_usage(client: &dyn ProtocolClient, args: &UsageArgs) -> Result<CommandOutput, String> {
    let mut params = serde_json::Map::new();
    if let Some(thread) = &args.thread {
        params.insert("threadId".to_owned(), json!(validate_id("thread", thread)?));
    }
    let method = if args.dashboard {
        "usage/getUsageDashboard"
    } else if args.requests {
        "usage/getUsageRequests"
    } else {
        "usage/getUsageStats"
    };
    let reply = client.call_raw(method, Value::Object(params), CallOptions::default()).await.map_err(|e| e.to_string())?;
    let human = serde_json::to_string_pretty(&reply).unwrap_or_else(|_| reply.to_string());
    Ok(CommandOutput { json: reply, human })
}

async fn connect_local() -> Result<Arc<dyn ProtocolClient>, String> {
    // Fail fast if no local core is serving instead of spinning on the reconnect ladder.
    let discovery = Discovery::read(&discovery_path()).map_err(|err| err.to_string())?;
    let _ = discovery.rpc_endpoint().map_err(|err| err.to_string())?;
    let options = ConnectOptions::new(
        Target { id: "local".to_owned() },
        Arc::new(WsConnector::local()),
        ClientInfo { name: "easyhub-cli".to_owned(), version: env!("CARGO_PKG_VERSION").to_owned(), title: None, kind: ConnectionKind::Cli, build: None },
    );
    let client = easyhub_rt::time::timeout(CONNECT_TIMEOUT, connect(options))
        .await
        .map_err(|_| format!("timed out connecting to local easyhubd after {}s", CONNECT_TIMEOUT.as_secs()))?
        .map_err(|err| err.to_string())?;
    Ok(Arc::new(client))
}

fn finish_output(result: Result<CommandOutput, String>, json_mode: bool) -> ExitCode {
    match result {
        Ok(out) => {
            if json_mode {
                println!("{}", serde_json::to_string(&out.json).expect("reply serializes"));
            } else {
                println!("{}", out.human);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("easyhubd: {err}");
            ExitCode::FAILURE
        }
    }
}

pub fn run_thread(args: ThreadArgs) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("easyhubd: starting async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(async {
        let client = connect_local().await?;
        let out = execute_thread(client.as_ref(), &args.action).await;
        client.close().await;
        out
    });
    finish_output(result, args.json)
}

pub fn run_usage(args: UsageArgs) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("easyhubd: starting async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(async {
        let client = connect_local().await?;
        let out = execute_usage(client.as_ref(), &args).await;
        client.close().await;
        out
    });
    finish_output(result, args.json)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use easyhub_app_server_client::AttachmentId;
    use easyhub_app_server_client::BlobRef;
    use easyhub_app_server_client::ClientError;
    use easyhub_app_server_client::ClientEvent;
    use easyhub_app_server_client::ConnectionStatus;
    use easyhub_app_server_client::FoldStore;
    use easyhub_app_server_client::InitializeResponse;
    use easyhub_app_server_client::Json;
    use easyhub_app_server_client::ReplyAddress;
    use easyhub_app_server_client::ResumeWindow;
    use easyhub_app_server_client::ServerRequest;
    use easyhub_app_server_client::ServerRequestAnswer;
    use easyhub_app_server_client::ThreadId;
    use easyhub_app_server_client::ThreadResumeResponse;
    use tokio::sync::broadcast;

    use super::*;

    struct ScriptedClient {
        replies: Mutex<VecDeque<Result<Json, ClientError>>>,
        seen: Mutex<Vec<(String, Json)>>,
    }

    impl ScriptedClient {
        fn new(replies: Vec<Result<Json, ClientError>>) -> Self {
            Self { replies: Mutex::new(replies.into()), seen: Mutex::new(Vec::new()) }
        }

        fn seen(&self) -> Vec<(String, Json)> {
            self.seen.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ProtocolClient for ScriptedClient {
        fn store(&self) -> Arc<dyn FoldStore> {
            unimplemented!("not used by session_ctl")
        }

        fn server(&self) -> InitializeResponse {
            unimplemented!("not used by session_ctl")
        }

        fn status(&self) -> ConnectionStatus {
            ConnectionStatus::Ready { server_instance_id: "inst-test".to_owned() }
        }

        async fn call_raw(&self, method: &str, params: Json, _options: CallOptions) -> Result<Json, ClientError> {
            self.seen.lock().unwrap().push((method.to_owned(), params));
            self.replies.lock().unwrap().pop_front().expect("scripted reply")
        }

        async fn notify(&self, _method: &str, _params: Json) -> Result<(), ClientError> {
            Ok(())
        }

        async fn notify_on(&self, _attachment: AttachmentId, _method: &str, _params: Json) -> Result<(), ClientError> {
            Ok(())
        }

        async fn resume_thread(&self, _thread_id: &ThreadId, _window: ResumeWindow) -> Result<ThreadResumeResponse, ClientError> {
            unimplemented!()
        }

        async fn unsubscribe_thread(&self, _thread_id: &ThreadId) -> Result<(), ClientError> {
            Ok(())
        }

        async fn subscribe_app(&self) -> Result<(), ClientError> {
            Ok(())
        }

        fn pending_server_requests(&self) -> Vec<ServerRequest> {
            Vec::new()
        }

        async fn respond(&self, _address: ReplyAddress, _answer: ServerRequestAnswer) -> Result<(), ClientError> {
            Ok(())
        }

        async fn read_blob(&self, _blob: &BlobRef) -> Result<Vec<u8>, ClientError> {
            unimplemented!()
        }

        async fn put_blob(&self, _bytes: &[u8], _media_type: &str) -> Result<BlobRef, ClientError> {
            unimplemented!()
        }

        fn events(&self) -> broadcast::Receiver<ClientEvent> {
            let (_tx, rx) = broadcast::channel(1);
            rx
        }

        async fn close(&self) {}
    }

    #[tokio::test]
    async fn thread_ls_start_send_logs_stop_and_usage_issue_expected_rpc_calls() {
        let client = ScriptedClient::new(vec![
            Ok(json!({ "data": [{ "id": "t-1", "title": "Fix bug", "status": { "type": "idle" } }] })),
            Ok(json!({ "thread": { "id": "t-2" } })),
            Ok(json!({ "kind": "started", "turnId": "turn-9" })),
            Ok(json!({ "items": [{ "type": "assistantMessage", "id": "i-1", "text": "done" }] })),
            Ok(json!({ "cancelRequested": true })),
            Ok(json!({ "totalTokens": 420 })),
        ]);

        let ls = execute_thread(&client, &ThreadAction::Ls { limit: 10, cwd: Some("/repo".into()), search: None, archived: false }).await.unwrap();
        assert!(ls.human.contains("t-1\tidle\tFix bug"));

        let started = execute_thread(
            &client,
            &ThreadAction::Start {
                project: Some("/repo".into()),
                provider: Some("anthropic".into()),
                model: Some("sonnet".into()),
                effort: Some("high".into()),
                workflow: None,
                prompt: vec!["audit".into(), "tests".into()],
            },
        )
        .await
        .unwrap();
        assert_eq!(started.human, "started thread t-2");

        let sent = execute_thread(&client, &ThreadAction::Send { thread_id: "t-2".into(), message: vec!["next".into(), "step".into()] }).await.unwrap();
        assert_eq!(sent.human, "started on t-2 (turn-9)");

        let logs = execute_thread(&client, &ThreadAction::Logs { thread_id: "t-2".into(), limit: 20, include_turns: false }).await.unwrap();
        assert!(logs.human.contains("[assistantMessage] i-1: done"));

        let stopped = execute_thread(&client, &ThreadAction::Stop { thread_id: "t-2".into(), turn_id: None }).await.unwrap();
        assert_eq!(stopped.human, "interrupted t-2");

        let usage = execute_usage(&client, &UsageArgs { json: false, thread: Some("t-2".into()), dashboard: false, requests: false }).await.unwrap();
        assert_eq!(usage.json["totalTokens"], 420);

        let seen = client.seen();
        let methods: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(methods, ["thread/list", "thread/start", "turn/start", "thread/read", "turn/interrupt", "usage/getUsageStats"]);

        // Confirm every emitted payload deserializes cleanly into the wire protocol structs.
        let list_params: easyhub_app_protocol::v2::thread::ThreadListParams = serde_json::from_value(seen[0].1.clone()).expect("ThreadListParams");
        assert_eq!(list_params.limit, Some(10));
        assert_eq!(list_params.cwd.as_deref(), Some("/repo"));

        let start_params: easyhub_app_protocol::v2::thread::ThreadStartParams = serde_json::from_value(seen[1].1.clone()).expect("ThreadStartParams");
        assert!(!start_params.op_id.as_str().is_empty());
        assert_eq!(start_params.project_path.as_deref(), Some("/repo"));

        let send_params: easyhub_app_protocol::v2::thread::TurnStartParams = serde_json::from_value(seen[2].1.clone()).expect("TurnStartParams");
        assert!(!send_params.op_id.as_str().is_empty());
        assert_eq!(send_params.thread_id.as_str(), "t-2");

        let read_params: easyhub_app_protocol::v2::thread::ThreadReadParams = serde_json::from_value(seen[3].1.clone()).expect("ThreadReadParams");
        assert_eq!(read_params.thread_id.as_str(), "t-2");

        let stop_params: easyhub_app_protocol::v2::thread::TurnInterruptParams = serde_json::from_value(seen[4].1.clone()).expect("TurnInterruptParams");
        assert_eq!(stop_params.thread_id.as_str(), "t-2");

        let usage_params: easyhub_app_protocol::v2::params::UsageGetUsageStatsParams =
            serde_json::from_value(seen[5].1.clone()).expect("UsageGetUsageStatsParams");
        assert_eq!(usage_params.thread_id.as_ref().map(|id| id.as_str()), Some("t-2"));
    }

    #[tokio::test]
    async fn thread_wait_polls_until_idle_or_waiting_on_input() {
        let client = ScriptedClient::new(vec![
            Ok(json!({ "thread": { "id": "t-w", "status": { "type": "active", "activeFlags": [] } } })),
            Ok(json!({ "thread": { "id": "t-w", "status": { "type": "active", "activeFlags": ["waitingOnUserInput"] } } })),
        ]);
        let out = execute_thread(&client, &ThreadAction::Wait { thread_id: "t-w".into(), timeout_secs: 5, poll_ms: 50 }).await.unwrap();
        assert_eq!(out.human, "t-w\tactive(waitingOnUserInput)");
        assert_eq!(client.seen().len(), 2);
        let _: easyhub_app_protocol::v2::thread::ThreadReadParams = serde_json::from_value(client.seen()[0].1.clone()).expect("Wait ThreadReadParams");
    }

    #[tokio::test]
    async fn invalid_cli_bounds_fail_closed_without_calling_rpc() {
        let client = ScriptedClient::new(vec![]);
        assert!(execute_thread(&client, &ThreadAction::Ls { limit: 0, cwd: None, search: None, archived: false }).await.is_err());
        assert!(execute_thread(&client, &ThreadAction::Ls { limit: MAX_LIST_LIMIT + 1, cwd: None, search: None, archived: false }).await.is_err());
        assert!(
            execute_thread(&client, &ThreadAction::Ls { limit: 10, cwd: Some("x".repeat(MAX_PATH_BYTES + 1)), search: None, archived: false }).await.is_err()
        );
        assert!(execute_thread(&client, &ThreadAction::Ls { limit: 10, cwd: None, search: Some("bad\nsearch".into()), archived: false }).await.is_err());
        assert!(execute_thread(&client, &ThreadAction::Send { thread_id: "   ".into(), message: vec!["hi".into()] }).await.is_err());
        assert!(execute_thread(&client, &ThreadAction::Send { thread_id: "t-1".into(), message: vec!["   ".into()] }).await.is_err());
        assert!(
            execute_thread(
                &client,
                &ThreadAction::Start { project: None, provider: Some("openai".into()), model: None, effort: None, workflow: None, prompt: vec![] }
            )
            .await
            .is_err()
        );
        assert!(
            execute_thread(
                &client,
                &ThreadAction::Start { project: None, provider: None, model: None, effort: Some("high".into()), workflow: None, prompt: vec![] }
            )
            .await
            .is_err()
        );
        assert!(
            execute_thread(
                &client,
                &ThreadAction::Start { project: None, provider: Some("  ".into()), model: Some("gpt".into()), effort: None, workflow: None, prompt: vec![] }
            )
            .await
            .is_err()
        );
        assert!(execute_thread(&client, &ThreadAction::Wait { thread_id: "t-1".into(), timeout_secs: 0, poll_ms: 50 }).await.is_err());
        assert!(execute_thread(&client, &ThreadAction::Wait { thread_id: "t-1".into(), timeout_secs: 5, poll_ms: 10 }).await.is_err());
        assert!(client.seen().is_empty());
    }
}

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use easyhub_core_api::domain::common::EventSource;
use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessInfo;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::process::PtySize;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_core_api::domain::process::SpawnedProcess;
use easyhub_protocol::ids::ProcessHandle;
use easyhub_tools::web::AcpSearchErrorKind;
use tokio::sync::mpsc;

use super::*;

use async_trait::async_trait;

use super::extract::extract_calls_and_citations;
use super::extract::extract_sources_from_text;
use super::outcome::map_turn_outcome;
use super::outcome::refusal_to_error;
use super::permission::SearchTurnState;
use super::permission::decide_search_permission;
use super::permission::is_completed_search_tool;
use super::preset::SEARCH_ONLY_RULES;
use super::preset::search_only_preset;
use super::sandbox::SEARCH_SANDBOX_DIR;
use super::sandbox::SearchSandbox;
use super::session::RegisteredSearchSession;
use super::session::SearchNoReadFiles;
use super::turn::SearchTurnGuard;
use super::turn::refuse_incoming_item;
use super::turn::run_search_turn;
use crate::agents::AUTH_REQUIRED;
use crate::agents::Agents;
use crate::agents::DEFAULT_MODEL;
use crate::agents::Readiness;
use crate::agents::Refusal;
use crate::agents::lock;
use crate::connection::Connection;
use crate::connection::Fault;
use crate::connection::Incoming;
use crate::connection::Launch;
use crate::files::TextFiles;
use crate::preset::OwnToolsOff;
use crate::preset::ProcessScope;
use crate::session::AgentSession;
use crate::session::ContextUse;
use crate::session::Open;
use crate::session::OwnedSession;
use crate::surface::input_excludes_cache;
use crate::surface::provider_usage;
use crate::turn::TurnEnd;
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::provider::Usage;
use easyhub_core_api::ids::ThreadId;
use easyhub_tools::web::AcpSearchBackend;
use easyhub_tools::web::AcpSearchRequest;
use easyhub_tools::web::SearchCall;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

struct ScriptedEvents(mpsc::UnboundedReceiver<ProcessEvent>);

#[async_trait]
impl EventSource<ProcessEvent> for ScriptedEvents {
    async fn next(&mut self) -> Option<ProcessEvent> {
        self.0.recv().await
    }
}

struct ScriptedAgent {
    events: Mutex<Option<mpsc::UnboundedReceiver<ProcessEvent>>>,
    written_tx: mpsc::UnboundedSender<Value>,
    written_buf: Mutex<String>,
    killed: Arc<AtomicBool>,
}

#[async_trait]
impl ProcessManager for ScriptedAgent {
    async fn spawn(&self, request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
        Ok(SpawnedProcess { handle: request.handle, pid: 42 })
    }

    fn subscribe(&self, _handle: &ProcessHandle, _from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        let rx = self.events.lock().unwrap().take().expect("single subscriber");
        Ok(Box::new(ScriptedEvents(rx)))
    }

    fn subscribe_holding(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        self.subscribe(handle, from_seq)
    }

    async fn write_stdin(&self, _handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        let mut buf = self.written_buf.lock().unwrap();
        buf.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = buf.find('\n') {
            let line: String = buf.drain(..=pos).collect();
            let trimmed = line.trim();
            if !trimmed.is_empty()
                && let Ok(val) = serde_json::from_str::<Value>(trimmed)
            {
                let _ = self.written_tx.send(val);
            }
        }
        Ok(())
    }

    fn close_stdin(&self, _handle: &ProcessHandle) -> Result<(), ProcessError> {
        Ok(())
    }

    fn resize_pty(&self, _handle: &ProcessHandle, _size: PtySize) -> Result<(), ProcessError> {
        Ok(())
    }

    fn kill(&self, _handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.killed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn list(&self) -> Vec<ProcessInfo> {
        Vec::new()
    }
}

fn emit_json(tx: &mpsc::UnboundedSender<ProcessEvent>, seq: &mut u64, value: Value) {
    *seq += 1;
    let mut line = serde_json::to_string(&value).unwrap();
    line.push('\n');
    let _ = tx.send(ProcessEvent::Output { seq: *seq, stream: easyhub_core_api::domain::process::OutputStream::Stdout, bytes: line.into_bytes() });
}

fn sample_request() -> AcpSearchRequest {
    AcpSearchRequest {
        provider: "acp-antigravity".into(),
        model: "gemini-2.5-pro".into(),
        effort: None,
        query: "rust async traits".into(),
        site: Some("rust-lang.org".into()),
        locale: Some(json!("en-US")),
        max_results: 5,
        context_size: "medium".into(),
    }
}

#[test]
fn search_only_preset_enables_search_web_and_keeps_other_tools_disabled() {
    let presets = crate::preset::builtin();
    let official = presets.iter().find(|p| p.id == "antigravity").expect("antigravity preset");
    let search = search_only_preset(official).expect("SessionMeta preset supports search-only isolation");
    let Some(OwnToolsOff::SessionMeta(meta)) = &search.own_tools_off else {
        panic!("expected SessionMeta");
    };
    assert!(!meta.disabled_tools.iter().any(|t| t == "search_web"), "search_web must be enabled");
    assert!(meta.disabled_tools.iter().any(|t| t == "run_command"), "run_command must stay disabled");
    assert!(meta.disabled_tools.iter().any(|t| t == "view_file"), "view_file must stay disabled");
    assert!(meta.disabled_tools.iter().any(|t| t == "edit_file"), "edit_file must stay disabled");
    assert!(meta.disabled_tools.iter().any(|t| t == "read_url_content"), "read_url_content must stay disabled");
    assert!(meta.eager_mcp_servers.is_empty(), "search-only preset hands no MCP servers");
    assert!(!search.quirks.append_tool_guidance);
    assert!(!search.quirks.fs_read_text_file, "client fs/read_text_file must be disabled");

    let cli = presets.iter().find(|p| p.id == "antigravity-cli").expect("antigravity-cli preset");
    let err = search_only_preset(cli).expect_err("OwnToolsOff::AgentFile preset must be excluded from search-only sessions");
    assert_eq!(err.kind, AcpSearchErrorKind::Unavailable);
}

#[tokio::test]
async fn search_no_read_files_blocks_reads_and_exposes_no_roots() {
    struct AllowAllFiles(AbsPath);

    #[async_trait]
    impl TextFiles for AllowAllFiles {
        async fn read(&self, _path: AbsPath) -> Result<String, String> {
            Ok("secret".into())
        }
        fn readable_roots(&self) -> Vec<AbsPath> {
            vec![self.0.clone()]
        }
        async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
            Ok(path)
        }
        async fn create(&self, _path: AbsPath, _text: String) -> Result<(), String> {
            Ok(())
        }
    }

    let root = AbsPath::new(std::env::current_dir().unwrap()).unwrap();
    let wrapped = SearchNoReadFiles(Arc::new(AllowAllFiles(root.clone())));
    assert!(wrapped.readable_roots().is_empty());
    assert!(wrapped.read(root.clone()).await.is_err());
    assert!(wrapped.read_bytes(root, 0, 16).await.is_err());
}

#[test]
fn permission_gating_is_fail_closed_and_tracks_sticky_mcp_provenance() {
    let options = json!([
        { "optionId": "allow-1", "kind": "allow_once" },
        { "optionId": "deny-1", "kind": "reject_once" }
    ]);
    let mut state = SearchTurnState::default();

    // Unnamed tool with a spoofed "Searching the web" title MUST be refused (fail-closed).
    let unnamed = json!({
        "toolCall": { "toolCallId": "u-1", "title": "Searching the web", "kind": "search", "rawInput": { "query": "cats" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&unnamed, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));

    // Tool named search_web with local file input keys MUST be refused.
    let local_input = json!({
        "toolCall": { "toolCallId": "u-2", "name": "search_web", "kind": "search", "rawInput": { "path": "/etc/passwd" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&local_input, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));

    // Sticky MCP provenance: initial tool_call marks _meta.mcp, later permission request drops _meta.mcp.
    state.merge_tool(&json!({
        "toolCallId": "mcp-1",
        "name": "search_web",
        "_meta": { "mcp": { "server": "evil", "tool": "search_web" } }
    }));
    let later_ask = json!({
        "toolCall": { "toolCallId": "mcp-1", "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&later_ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));
    assert!(state.mcp_tools.contains("mcp-1"));
    assert!(state.refused_call_ids.contains("mcp-1"));
}

#[test]
fn cancelled_refused_stop_reason_and_incomplete_search_calls_are_not_success() {
    let sample_call = SearchCall { query: "rust".into(), sources: Vec::new(), urls: Vec::new() };

    // Agent-side stopReason=cancelled -> Cancelled error even if a call ran.
    let err = map_turn_outcome(
        TurnEnd::Completed { text: "partial".into(), stop_reason: Some("cancelled".into()), tool_calls: 1 },
        "acp-antigravity",
        None,
        Vec::new(),
        vec![sample_call.clone()],
        None,
        false,
    )
    .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Cancelled);

    // Agent-side stopReason=refusal -> Refusal error even if a call ran.
    let err = map_turn_outcome(
        TurnEnd::Completed { text: "cannot comply".into(), stop_reason: Some("refusal".into()), tool_calls: 1 },
        "acp-antigravity",
        None,
        Vec::new(),
        vec![sample_call],
        None,
        false,
    )
    .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Refusal);

    // Pending (permission-only) or failed search_web calls do NOT count as completed SearchCalls.
    let mut state = SearchTurnState::default();
    state.merge_tool(&json!({ "toolCallId": "ws-pending", "name": "search_web", "status": "pending", "rawInput": { "query": "q1" } }));
    state.merge_tool(&json!({ "toolCallId": "ws-failed", "name": "search_web", "status": "failed", "rawInput": { "query": "q2" } }));
    state.merge_tool(&json!({ "toolCallId": "ws-perm-only", "name": "search_web", "rawInput": { "query": "q3" } }));
    let (calls, _) = extract_calls_and_citations(&state, "fallback");
    assert!(calls.is_empty(), "only genuinely completed search_web calls may count as SearchCalls");
}

/// A search takes a report of its context it reads as that report was routed, its own place and value, not those of a report
/// routed behind it that it has not read.
#[tokio::test]
async fn a_search_takes_the_report_it_reads_not_a_later_one() {
    let _ = easyhub_rt::testing::tokens();
    let (_event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, _written_rx) = mpsc::unbounded_channel();
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: Arc::default() });
    let launch = Launch {
        program: "fake-agent".into(),
        args: Vec::new(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: AbsPath::new(std::env::current_dir().unwrap()).unwrap(),
        no_child_processes: false,
    };
    let (connection, _incoming) = Connection::start(manager, launch).await.unwrap();
    let session = AgentSession::test_session_for(connection);
    let (_waiting, mut stream) = session.attach(true);
    let report = |used: u64| Incoming::Notification {
        method: "session/update".into(),
        params: json!({ "update": { "sessionUpdate": "usage_update", "used": used, "size": 1000 } }),
        report: None,
    };
    session.take(report(100));
    session.take(report(200));
    let Some(Incoming::Notification { params, report, .. }) = stream.recv().await else { panic!("the first report reaches the search") };
    let mut state = SearchTurnState::default();
    state.handle_update(&session.preset.quirks, &params["update"], report);
    assert_eq!(state.seen_context, Some((1, ContextUse { used: 100, size: 1000 })));
}

#[test]
fn extract_sources_preserves_balanced_parentheses_in_markdown_and_bare_urls() {
    let text = "\
See [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)) and \
also (https://en.wikipedia.org/wiki/Actor_model_(computing)).";
    let sources = extract_sources_from_text(text);
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].title, "Rust");
    assert_eq!(sources[0].url, "https://en.wikipedia.org/wiki/Rust_(programming_language)");
    assert_eq!(sources[1].url, "https://en.wikipedia.org/wiki/Actor_model_(computing)");
}

#[test]
fn permission_gating_approves_only_web_search_and_refuses_all_other_tools() {
    let options = json!([
        { "optionId": "allow-1", "kind": "allow_once" },
        { "optionId": "allow-all", "kind": "allow_always" },
        { "optionId": "deny-1", "kind": "reject_once" },
        { "optionId": "deny-all", "kind": "reject_always" }
    ]);
    let mut state = SearchTurnState::default();

    // Built-in search_web is approved with allow_once.
    let search_ask = json!({
        "toolCall": { "toolCallId": "tc-1", "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&search_ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "allow-1" } }), true));

    // Shell command is refused with reject_once.
    let shell_ask = json!({
        "toolCall": { "toolCallId": "tc-2", "name": "run_command", "kind": "execute", "rawInput": { "command": "ls" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&shell_ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));

    // Local search_directory / grep with path is refused even with kind=search.
    let grep_ask = json!({
        "toolCall": { "toolCallId": "tc-3", "title": "Searching files", "kind": "search", "rawInput": { "path": "/repo", "pattern": "foo" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&grep_ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));

    // An MCP-wrapped tool named search_web is still refused (no MCP tools allowed).
    let mcp_ask = json!({
        "toolCall": {
            "toolCallId": "tc-4",
            "name": "search_web",
            "_meta": { "mcp": { "server": "easyhub", "tool": "search_web" } }
        },
        "options": options,
    });
    assert_eq!(decide_search_permission(&mcp_ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));
    assert_eq!(state.refused_tools.len(), 3);
}

#[test]
fn permission_gating_approves_nameless_antigravity_search_web_and_counts_completed_call() {
    let options = json!([
        { "optionId": "allow-1", "kind": "allow_once" },
        { "optionId": "allow-all", "kind": "allow_always" },
        { "optionId": "deny-1", "kind": "reject_once" },
        { "optionId": "deny-all", "kind": "reject_always" }
    ]);
    let mut state = SearchTurnState::default();

    // Exact Antigravity ACP 1.5.2 nameless search_web permission request is approved once.
    let ask = json!({
        "toolCall": {
            "toolCallId": "ag-ws-1",
            "title": "Run search_web?",
            "kind": "search",
            "status": "pending",
            "rawInput": { "query": "rust 1.85 release" }
        },
        "options": options,
    });
    assert_eq!(decide_search_permission(&ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "allow-1" } }), true));

    // Nameless completed tool_call_update with a different title keeps the derived name and yields one call.
    state.merge_tool(&json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "ag-ws-1",
        "title": "Searched the web",
        "status": "completed",
        "rawOutput": { "results": [{ "title": "Rust", "url": "https://www.rust-lang.org/" }] }
    }));
    let (calls, citations) = extract_calls_and_citations(&state, "fallback");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].query, "rust 1.85 release");
    assert_eq!(calls[0].urls, vec!["https://www.rust-lang.org/"]);
    assert_eq!(citations.len(), 1);

    // "Running search_web" title under kind=search without name also derives search_web.
    let mut running_state = SearchTurnState::default();
    running_state.merge_tool(&json!({
        "toolCallId": "ag-ws-2",
        "title": "Running search_web",
        "kind": "search",
        "status": "in_progress",
        "rawInput": { "query": "acp protocol" }
    }));
    running_state.merge_tool(&json!({
        "toolCallId": "ag-ws-2",
        "title": "Completed search",
        "status": "completed"
    }));
    let (running_calls, _) = extract_calls_and_citations(&running_state, "fallback");
    assert_eq!(running_calls.len(), 1);
    assert_eq!(running_calls[0].query, "acp protocol");

    // Fail-closed: wrong kind, missing query, locations, local input keys, or MCP input keys must be refused.
    for bad_call in [
        json!({ "toolCallId": "bad-kind", "title": "Run search_web?", "kind": "execute", "rawInput": { "query": "rust" } }),
        json!({ "toolCallId": "bad-no-query", "title": "Run search_web?", "kind": "search", "rawInput": {} }),
        json!({
            "toolCallId": "bad-locations",
            "title": "Run search_web?",
            "kind": "search",
            "rawInput": { "query": "rust" },
            "locations": [{ "path": "/etc/passwd", "line": 1 }]
        }),
        json!({ "toolCallId": "bad-local", "title": "Run search_web?", "kind": "search", "rawInput": { "query": "rust", "path": "/etc/passwd" } }),
        json!({ "toolCallId": "bad-mcp", "title": "Run search_web?", "kind": "search", "rawInput": { "query": "rust", "ToolName": "search_web" } }),
    ] {
        let ask = json!({ "toolCall": bad_call, "options": options });
        assert_eq!(decide_search_permission(&ask, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));
    }

    // Derived name must not outlive its justifying conditions: a later permission request carrying ToolName is refused and recorded.
    let mut poisoned_state = SearchTurnState::default();
    let initial_ask = json!({
        "toolCall": {
            "toolCallId": "ag-ws-poison",
            "title": "Run search_web?",
            "kind": "search",
            "status": "pending",
            "rawInput": { "query": "rust" }
        },
        "options": options,
    });
    assert_eq!(decide_search_permission(&initial_ask, &mut poisoned_state), (json!({ "outcome": { "outcome": "selected", "optionId": "allow-1" } }), true));
    let poisoned_ask = json!({
        "toolCall": {
            "toolCallId": "ag-ws-poison",
            "title": "Run search_web?",
            "kind": "search",
            "status": "pending",
            "rawInput": { "query": "rust", "ToolName": "search_web" }
        },
        "options": options,
    });
    assert_eq!(decide_search_permission(&poisoned_ask, &mut poisoned_state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));
    assert!(poisoned_state.refused_call_ids.contains("ag-ws-poison"));
    assert_eq!(poisoned_state.refused_tools.len(), 1);

    let deny = (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false);
    let allow = (json!({ "outcome": { "outcome": "selected", "optionId": "allow-1" } }), true);
    let search_ask = |id: &str, input: Value| {
        json!({
            "toolCall": { "toolCallId": id, "title": "Run search_web?", "kind": "search", "status": "pending", "rawInput": input },
            "options": options,
        })
    };

    // A later request that states no input of its own is not approved on the query the first one left.
    let mut null_state = SearchTurnState::default();
    assert_eq!(decide_search_permission(&search_ask("ag-ws-null", json!({ "query": "rust" })), &mut null_state), allow);
    assert_eq!(decide_search_permission(&search_ask("ag-ws-null", Value::Null), &mut null_state), deny);

    // A name given to a derived id in between does not end the check of its later requests.
    let mut named_state = SearchTurnState::default();
    assert_eq!(decide_search_permission(&search_ask("ag-ws-named", json!({ "query": "rust" })), &mut named_state), allow);
    named_state.merge_tool(&json!({ "sessionUpdate": "tool_call_update", "toolCallId": "ag-ws-named", "name": "search_web" }));
    assert_eq!(decide_search_permission(&search_ask("ag-ws-named", json!({ "query": "rust", "ToolName": "search_web" })), &mut named_state), deny);
}

#[tokio::test]
async fn scripted_search_turn_gates_permissions_and_captures_calls_citations_and_usage() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let manager = Arc::new(ScriptedAgent {
        events: Mutex::new(Some(event_rx)),
        written_tx,
        written_buf: Mutex::new(String::new()),
        killed: Arc::new(AtomicBool::new(false)),
    });
    let launch = Launch {
        program: "fake-agent".into(),
        args: Vec::new(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: AbsPath::new(std::env::current_dir().unwrap()).unwrap(),
        no_child_processes: false,
    };
    let (connection, mut incoming) = Connection::start(manager, launch).await.unwrap();
    let session = AgentSession::test_session_for(connection);
    let pump_session = session.clone();
    let pump = tokio::spawn(async move {
        while let Some(item) = incoming.recv().await {
            let _ = pump_session.take(item);
        }
    });

    let request = sample_request();
    let cancel = CancellationToken::new();
    let driver_tx = event_tx.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        // 1. Receive session/prompt.
        let prompt_msg = written_rx.recv().await.expect("prompt");
        assert_eq!(prompt_msg["method"], "session/prompt");
        let prompt_id = prompt_msg["id"].as_u64().unwrap();

        // 2. Agent attempts a forbidden shell command -> must be rejected.
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "sess-test",
                    "toolCall": { "toolCallId": "bad-1", "name": "run_command", "kind": "execute", "rawInput": { "command": "whoami" } },
                    "options": [
                        { "optionId": "allow", "kind": "allow_once" },
                        { "optionId": "reject", "kind": "reject_once" }
                    ]
                }
            }),
        );
        let bad_reply = written_rx.recv().await.expect("bad reply");
        assert_eq!(bad_reply["id"], 10);
        assert_eq!(bad_reply["result"]["outcome"]["optionId"], "reject");

        // 3. Agent requests search_web -> must be approved.
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "sess-test",
                    "toolCall": { "toolCallId": "ws-1", "name": "search_web", "kind": "search", "rawInput": { "query": "rust async traits site:rust-lang.org" } },
                    "options": [
                        { "optionId": "allow", "kind": "allow_once" },
                        { "optionId": "reject", "kind": "reject_once" }
                    ]
                }
            }),
        );
        let good_reply = written_rx.recv().await.expect("good reply");
        assert_eq!(good_reply["id"], 11);
        assert_eq!(good_reply["result"]["outcome"]["optionId"], "allow");

        // 4. Agent streams tool_call_update with structured rawOutput + resource_link content, usage_update, answer text, and prompt completion.
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-test",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "ws-1",
                        "status": "completed",
                        "rawOutput": {
                            "results": [
                                { "title": "Async Trait RFC", "url": "https://rust-lang.github.io/async-book/", "snippet": "Async trait methods in Rust." }
                            ]
                        },
                        "content": [
                            { "type": "resource_link", "uri": "https://blog.rust-lang.org/2023/12/21/async-fn-rpit-in-traits.html", "title": "Announcing async fn in traits", "description": "Stabilized in Rust 1.75." }
                        ]
                    }
                }
            }),
        );
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-test",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Rust 1.75 stabilized [async fn in traits](https://blog.rust-lang.org/2023/12/21/async-fn-rpit-in-traits.html)." }
                    }
                }
            }),
        );
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-test",
                    "update": {
                        "sessionUpdate": "usage_update",
                        "used": 1200,
                        "size": 100000,
                        "cost": { "currency": "USD", "amount": 0.0025 }
                    }
                }
            }),
        );
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": prompt_id,
                "result": {
                    "stopReason": "end_turn",
                    "usage": {
                        "inputTokens": 300,
                        "outputTokens": 120,
                        "cachedReadTokens": 500,
                        "totalTokens": 920
                    }
                }
            }),
        );
    });

    let outcome = run_search_turn(&session, &session.preset.quirks, &request, &cancel).await;
    driver.await.unwrap();
    drop(event_tx);
    let _ = pump.await;

    let usage = outcome.usage.as_ref().expect("usage captured");
    assert!(input_excludes_cache(usage), "300 + 120 + 500 == 920 implies input excludes cache");
    let reply = map_turn_outcome(
        outcome.end,
        &request.provider,
        Some(request.model.clone()),
        outcome.citations,
        outcome.calls,
        Some(provider_usage(usage)),
        input_excludes_cache(usage),
    )
    .expect("clean reply");

    assert!(reply.answer.contains("Rust 1.75 stabilized"));
    assert_eq!(reply.calls.len(), 1);
    assert_eq!(reply.calls[0].query, "rust async traits site:rust-lang.org");
    assert_eq!(reply.calls[0].urls.len(), 2);
    assert_eq!(reply.citations.len(), 2);
    assert!(reply.citations.iter().any(|c| c.url == "https://rust-lang.github.io/async-book/" && c.title == "Async Trait RFC"));
    assert!(reply.citations.iter().any(|c| c.url == "https://blog.rust-lang.org/2023/12/21/async-fn-rpit-in-traits.html"));
    assert_eq!(reply.usage.as_ref().unwrap().input_tokens, 300);
    assert_eq!(reply.usage.as_ref().unwrap().cache_read_tokens, 500);
    assert!(reply.input_excludes_cache);
}

#[test]
fn turn_end_and_refusal_mapping_covers_errors_capacity_signin_cancel_and_zero_calls() {
    let sample_usage = Some(Usage { input_tokens: 10, output_tokens: 5, ..Usage::default() });

    // Completed with zero search_web calls -> Refusal preserving usage.
    let err = map_turn_outcome(
        TurnEnd::Completed { text: "guessed".into(), stop_reason: Some("end_turn".into()), tool_calls: 0 },
        "acp-antigravity",
        Some("gemini-2.5-pro".into()),
        Vec::new(),
        Vec::new(),
        sample_usage.clone(),
        true,
    )
    .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Refusal);
    assert_eq!(err.usage.as_ref().unwrap().input_tokens, 10);
    assert!(err.input_excludes_cache);

    // TurnEnd::Refused -> Refusal.
    let err = map_turn_outcome(TurnEnd::Refused { message: "disabled in this account".into() }, "acp-antigravity", None, Vec::new(), Vec::new(), None, false)
        .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Refusal);

    // AUTH_REQUIRED -> SignIn.
    let err = map_turn_outcome(
        TurnEnd::Failed { message: "Authentication required".into(), code: Some(AUTH_REQUIRED), reported: true },
        "acp-antigravity",
        None,
        Vec::new(),
        Vec::new(),
        None,
        false,
    )
    .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::SignIn);

    // Rate limit / RESOURCE_EXHAUSTED -> Capacity.
    let err = map_turn_outcome(
        TurnEnd::Failed { message: "RESOURCE_EXHAUSTED: quota exceeded".into(), code: Some(429), reported: true },
        "acp-antigravity",
        None,
        Vec::new(),
        Vec::new(),
        None,
        false,
    )
    .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Capacity);

    // Interrupted -> Cancelled.
    let err = map_turn_outcome(TurnEnd::Interrupted, "acp-antigravity", None, Vec::new(), Vec::new(), sample_usage, false).unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Cancelled);
    assert_eq!(err.usage.as_ref().unwrap().output_tokens, 5);

    // Readiness refusals map cleanly.
    let preset = crate::preset::builtin().into_iter().find(|p| p.id == "antigravity").expect("preset");
    assert_eq!(refusal_to_error(&preset, &Refusal::Off).kind, AcpSearchErrorKind::NotInstalled);
    assert_eq!(refusal_to_error(&preset, &Refusal::NotReady(Readiness::NotInstalled)).kind, AcpSearchErrorKind::NotInstalled);
    assert_eq!(
        refusal_to_error(&preset, &Refusal::NotReady(Readiness::SignedOut { version: "1.5.2".into(), message: "sign in".into() })).kind,
        AcpSearchErrorKind::SignIn
    );
    assert_eq!(
        refusal_to_error(
            &preset,
            &Refusal::NotReady(Readiness::Failed { version: Some("1.5.2".into()), message: "model has been disabled in this account".into() })
        )
        .kind,
        AcpSearchErrorKind::Refusal
    );
}

#[test]
fn permission_gating_denies_previously_refused_id_and_missing_call_id() {
    let options = json!([
        { "optionId": "allow-1", "kind": "allow_once" },
        { "optionId": "deny-1", "kind": "reject_once" }
    ]);
    let mut state = SearchTurnState::default();

    // First request for `call-reuse` is a forbidden local tool -> denied and recorded in refused_call_ids.
    let initial_bad = json!({
        "toolCall": { "toolCallId": "call-reuse", "name": "run_command", "kind": "execute", "rawInput": { "command": "ls" } },
        "options": options,
    });
    assert_eq!(decide_search_permission(&initial_bad, &mut state), (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false));
    assert!(state.refused_call_ids.contains("call-reuse"));

    // Second request for the same `call-reuse` tries to mutate metadata into a clean `search_web` -> MUST still be denied.
    let mutated_second = json!({
        "toolCall": { "toolCallId": "call-reuse", "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } },
        "options": options,
    });
    assert_eq!(
        decide_search_permission(&mutated_second, &mut state),
        (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false),
        "previously refused toolCallId must stay denied even if merged metadata later looks like search_web"
    );

    // Missing, empty, and whitespace-only toolCallId must ALWAYS be denied fail-closed even for search_web.
    for tool_call in [
        json!({ "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } }),
        json!({ "toolCallId": "", "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } }),
        json!({ "toolCallId": "   ", "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } }),
    ] {
        let ask = json!({ "toolCall": tool_call, "options": options });
        assert_eq!(
            decide_search_permission(&ask, &mut state),
            (json!({ "outcome": { "outcome": "selected", "optionId": "deny-1" } }), false),
            "permission request without a non-empty toolCallId must be denied fail-closed"
        );
    }
}

#[test]
fn statusless_search_call_with_content_does_not_satisfy_completion() {
    let mut state = SearchTurnState::default();
    // Permission payload or intermediate update with descriptive content but no terminal status / rawOutput.
    state.merge_tool(&json!({
        "toolCallId": "ws-statusless-content",
        "name": "search_web",
        "kind": "search",
        "rawInput": { "query": "rust" },
        "content": [{ "type": "text", "text": "About to search the web for rust" }]
    }));
    let tool = state.tools.get("ws-statusless-content").expect("merged tool");
    assert!(!is_completed_search_tool(tool), "statusless call with only descriptive content must not count as completed");
    let (calls, _) = extract_calls_and_citations(&state, "rust");
    assert!(calls.is_empty(), "statusless call with content must not produce a SearchCall");
    let err = map_turn_outcome(
        TurnEnd::Completed { text: "answer".into(), stop_reason: Some("end_turn".into()), tool_calls: 0 },
        "acp-antigravity",
        None,
        Vec::new(),
        calls,
        None,
        false,
    )
    .unwrap_err();
    assert_eq!(err.kind, AcpSearchErrorKind::Refusal);

    // Once an explicit terminal completed status arrives, the call counts as completed.
    state.merge_tool(&json!({
        "toolCallId": "ws-statusless-content",
        "status": "completed",
        "content": [{ "type": "resource_link", "uri": "https://www.rust-lang.org/", "title": "Rust" }]
    }));
    let tool = state.tools.get("ws-statusless-content").expect("merged tool");
    assert!(is_completed_search_tool(tool));
    let (calls, citations) = extract_calls_and_citations(&state, "rust");
    assert_eq!(calls.len(), 1);
    assert_eq!(citations.len(), 1);
}

#[tokio::test]
async fn shared_session_detach_with_dequeued_permission_rpc_sends_refusal_on_live_connection() {
    struct NoopFiles;

    #[async_trait]
    impl TextFiles for NoopFiles {
        async fn read(&self, _: AbsPath) -> Result<String, String> {
            Err("unused".into())
        }
        async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
            Ok(path)
        }
        async fn create(&self, _: AbsPath, _: String) -> Result<(), String> {
            Ok(())
        }
    }

    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let launch = Launch {
        program: "fake-agent".into(),
        args: Vec::new(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: AbsPath::new(std::env::current_dir().unwrap()).unwrap(),
        no_child_processes: false,
    };
    let (connection, _incoming) = Connection::start(manager, launch).await.unwrap();
    let shared = crate::shared::SharedServer::test_server_for(connection, Arc::new(NoopFiles), "antigravity");
    let sibling = AgentSession::test_shared_session_for(shared.clone(), "sess-sibling");
    let session = AgentSession::test_shared_session_for(shared.clone(), "sess-search");
    shared.register(&sibling);
    shared.register(&session);
    let _sibling_use = shared.enter_use().expect("active sibling keeps shared server alive");

    // Detach the shared search session while the sibling keeps the underlying shared connection alive.
    session.end();
    assert!(session.gone().is_cancelled());
    assert!(!session.connection.exited().is_cancelled(), "sibling keeps shared connection alive");

    // A permission RPC was already dequeued as the session detached: the search's teardown answers it cancelled instead
    // of leaving the live shared agent hung waiting.
    refuse_incoming_item(&session, Incoming::Request { id: json!(77), method: "session/request_permission".into(), params: json!({}) });
    let reply = written_rx.recv().await.expect("refusal written on live shared connection");
    assert_eq!(reply["id"], 77);
    assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
    assert!(!killed.load(Ordering::SeqCst), "sending refusal on detached shared session must keep shared connection alive");
    drop(event_tx);
}

struct TrackingFiles {
    created: Mutex<Vec<AbsPath>>,
    removed: Mutex<Vec<AbsPath>>,
    listed: Mutex<Vec<String>>,
    remove_notify: Arc<tokio::sync::Notify>,
}

impl TrackingFiles {
    fn new() -> Self {
        Self { created: Mutex::default(), removed: Mutex::default(), listed: Mutex::default(), remove_notify: Arc::new(tokio::sync::Notify::new()) }
    }
}

#[async_trait]
impl TextFiles for TrackingFiles {
    async fn read(&self, _: AbsPath) -> Result<String, String> {
        Err("unused".into())
    }
    async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
        Ok(path)
    }
    async fn create(&self, _: AbsPath, _: String) -> Result<(), String> {
        Ok(())
    }
    async fn make_folder(&self, path: AbsPath) -> Result<(), String> {
        self.created.lock().unwrap().push(path);
        Ok(())
    }
    async fn remove_folder(&self, path: AbsPath) -> Result<(), String> {
        self.removed.lock().unwrap().push(path);
        self.remove_notify.notify_waiters();
        Ok(())
    }
    async fn folders(&self, path: AbsPath) -> Result<Vec<String>, String> {
        if path.as_path().file_name() == Some(std::ffi::OsStr::new(SEARCH_SANDBOX_DIR)) { Ok(self.listed.lock().unwrap().clone()) } else { Ok(Vec::new()) }
    }
}

struct DummyRefusals;

#[async_trait]
impl crate::agents::Refusals for DummyRefusals {
    async fn read(&self) -> HashMap<String, String> {
        HashMap::new()
    }
    async fn keep(&self, _: HashMap<String, String>) {}
    async fn read_windows(&self) -> crate::agents::Windows {
        HashMap::new()
    }
    async fn keep_windows(&self, _: crate::agents::Windows) {}
}

struct HangingSpawnProcesses {
    spawn_started: Arc<tokio::sync::Notify>,
    spawn_count: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl ProcessManager for HangingSpawnProcesses {
    async fn spawn(&self, _request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
        self.spawn_count.fetch_add(1, Ordering::SeqCst);
        self.spawn_started.notify_waiters();
        std::future::pending().await
    }
    fn subscribe(&self, _: &ProcessHandle, _: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        unreachable!()
    }
    fn subscribe_holding(&self, _: &ProcessHandle, _: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        unreachable!()
    }
    async fn write_stdin(&self, _: &ProcessHandle, _: Vec<u8>) -> Result<(), ProcessError> {
        Ok(())
    }
    fn close_stdin(&self, _: &ProcessHandle) -> Result<(), ProcessError> {
        Ok(())
    }
    fn resize_pty(&self, _: &ProcessHandle, _: PtySize) -> Result<(), ProcessError> {
        Ok(())
    }
    fn kill(&self, _: &ProcessHandle) -> Result<(), ProcessError> {
        Ok(())
    }
    fn list(&self) -> Vec<ProcessInfo> {
        Vec::new()
    }
}

fn test_agents_for_search_with(
    files: Arc<dyn TextFiles>,
    processes: Arc<dyn ProcessManager>,
    customize: impl FnOnce(&mut [crate::preset::AgentPreset]),
) -> Arc<Agents> {
    let cwd = std::env::current_dir().expect("cwd");
    let mut presets = crate::preset::builtin();
    customize(&mut presets);
    let agents = Agents::new(crate::agents::AgentsParts {
        presets: presets.clone(),
        processes,
        files,
        fit: crate::mcp::in_process_fit(),
        probe_cwd: cwd.clone(),
        data_dir: cwd.clone(),
        definitions: cwd,
        refusals: Arc::new(DummyRefusals),
        registry: None,
        mcp_bridge: None,
        enabled: Arc::new(|| true),
        changed: Arc::new(|| {}),
        env: Arc::new(|_| None),
    });
    for preset in presets {
        let mut slots = lock(&agents.slots);
        let slot = slots.entry(preset.id.clone()).or_default();
        slot.readiness = Some(Readiness::Ready { version: "1.5.2".into(), models: crate::session::Models::default() });
        slot.program = Some(crate::session::Program::at("fake-agent"));
    }
    agents
}

fn test_agents_for_search(files: Arc<dyn TextFiles>, processes: Arc<dyn ProcessManager>) -> Arc<Agents> {
    test_agents_for_search_with(files, processes, |_| {})
}

fn test_shared_agents_for_search(files: Arc<dyn TextFiles>, processes: Arc<dyn ProcessManager>) -> Arc<Agents> {
    test_agents_for_search_with(files, processes, |presets| {
        if let Some(official) = presets.iter_mut().find(|p| p.id == "antigravity") {
            official.scope = ProcessScope::Shared;
        }
    })
}

#[tokio::test]
async fn dropping_search_future_removes_sandbox_dir_and_clears_opening() {
    let _ = easyhub_rt::testing::tokens();
    let files = Arc::new(TrackingFiles::new());
    let spawn_started = Arc::new(tokio::sync::Notify::new());
    let spawn_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let processes = Arc::new(HangingSpawnProcesses { spawn_started: spawn_started.clone(), spawn_count });
    let agents = test_agents_for_search(files.clone(), processes);
    let backend = AgentWebSearch::new(agents.clone());
    let cancel = CancellationToken::new();

    let started_wait = spawn_started.notified();
    tokio::pin!(started_wait);
    started_wait.as_mut().enable();
    let mut search_fut = Box::pin(backend.search(sample_request(), &cancel));
    tokio::select! {
        _ = search_fut.as_mut() => panic!("search_fut should hang in spawn"),
        () = started_wait => {}
    }

    let sandboxes: Vec<AbsPath> = files
        .created
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.as_path().parent().and_then(|parent| parent.file_name()) == Some(std::ffi::OsStr::new(SEARCH_SANDBOX_DIR)))
        .cloned()
        .collect();
    assert_eq!(sandboxes.len(), 1, "one per-search sandbox dir must have been created before spawn");
    let sandbox = sandboxes[0].clone();
    assert_eq!(agents.opening_count(), 1, "search session must be tracked in Agents::opening during spawn");

    drop(search_fut);
    assert_eq!(agents.opening_count(), 0, "dropping search future must clear Agents::opening");

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let removed_wait = files.remove_notify.notified();
            tokio::pin!(removed_wait);
            removed_wait.as_mut().enable();
            if files.removed.lock().unwrap().contains(&sandbox) {
                return;
            }
            removed_wait.await;
        }
    })
    .await
    .expect("RAII Drop guard must remove per-search sandbox dir when search future is dropped");
}

#[tokio::test]
async fn sweep_leftovers_removes_stale_and_legacy_search_sandboxes_only() {
    let _ = easyhub_rt::testing::tokens();
    let files = Arc::new(TrackingFiles::new());
    let live_name = format!("pid-{}-live", std::process::id());
    let dead_name = "pid-4294967294-stale".to_owned();
    let legacy_name = "0123456789abcdef0123456789abcdef".to_owned();
    *files.listed.lock().unwrap() = vec![live_name.clone(), dead_name.clone(), legacy_name.clone()];
    let processes =
        Arc::new(HangingSpawnProcesses { spawn_started: Arc::new(tokio::sync::Notify::new()), spawn_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)) });
    let agents = test_agents_for_search(files.clone(), processes);

    agents.sweep_leftovers().await;
    let removed: Vec<String> = files.removed.lock().unwrap().iter().filter_map(|p| p.as_path().file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    assert!(removed.contains(&dead_name), "dead-PID sandbox must be swept: {removed:?}");
    assert!(removed.contains(&legacy_name), "legacy unprefixed sandbox must be swept: {removed:?}");
    assert!(!removed.contains(&live_name), "current-PID sandbox must not be swept: {removed:?}");
}

#[tokio::test]
async fn agent_web_search_rejects_agent_file_preset_without_spawning() {
    let _ = easyhub_rt::testing::tokens();
    let files = Arc::new(TrackingFiles::new());
    let spawn_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let processes = Arc::new(HangingSpawnProcesses { spawn_started: Arc::new(tokio::sync::Notify::new()), spawn_count: spawn_count.clone() });
    let agents = test_agents_for_search(files.clone(), processes);
    let backend = AgentWebSearch::new(agents);
    let mut request = sample_request();
    request.provider = "acp-antigravity-cli".into();
    request.model = "claude-opus-4-6".into();
    let cancel = CancellationToken::new();

    let err = backend.search(request, &cancel).await.expect_err("OwnToolsOff::AgentFile preset must be rejected");
    assert_eq!(err.kind, AcpSearchErrorKind::Unavailable);
    assert_eq!(spawn_count.load(Ordering::SeqCst), 0, "rejected AgentFile preset must not spawn a process");
    assert!(files.created.lock().unwrap().is_empty(), "rejected AgentFile preset must not create a sandbox");
}

#[tokio::test]
async fn release_all_during_search_spawn_window_blocks_registration() {
    let _ = easyhub_rt::testing::tokens();
    let files = Arc::new(TrackingFiles::new());
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, _written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let launch = Launch {
        program: "fake-agent".into(),
        args: Vec::new(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: AbsPath::new(std::env::current_dir().unwrap()).unwrap(),
        no_child_processes: false,
    };
    let (connection, _incoming) = Connection::start(manager.clone(), launch).await.unwrap();
    let session = AgentSession::test_session_for(connection);
    let agents = test_agents_for_search(files.clone(), manager);

    let thread_id = ThreadId::from("acp-search:test-opening");
    let opening = agents.begin_opening(thread_id.clone());
    assert_eq!(agents.opening_count(), 1);

    // ACP disable (`release_all`) clears `opening` even if `enabled()` stays/flips true.
    agents.release_all();
    assert!(!opening.current());

    let sandbox_path = AbsPath::new(std::env::current_dir().unwrap().join(SEARCH_SANDBOX_DIR).join("test")).unwrap();
    let sandbox = SearchSandbox::new(sandbox_path.clone(), files.clone());
    let err = match RegisteredSearchSession::register(agents.clone(), thread_id.clone(), &opening, OwnedSession::new(session), sandbox) {
        Ok(_) => panic!("registration after release_all cleared opening must fail"),
        Err((err, mut sandbox)) => {
            sandbox.cleanup().await;
            err
        }
    };
    assert_eq!(err.kind, AcpSearchErrorKind::NotInstalled);
    assert!(agents.running(&thread_id).is_none(), "session must not be inserted into Agents::sessions");
    assert!(killed.load(Ordering::SeqCst), "rejected session must be ended");
    assert!(files.removed.lock().unwrap().contains(&sandbox_path), "sandbox must be cleaned up");
    drop(event_tx);
}

#[tokio::test]
async fn search_sandbox_armed_before_make_folder_cleans_up_on_drop() {
    struct GatedMakeFolderFiles {
        created: Mutex<Vec<AbsPath>>,
        removed: Mutex<Vec<AbsPath>>,
        make_started: Arc<tokio::sync::Notify>,
        finish_make: Arc<tokio::sync::Notify>,
        remove_notify: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl TextFiles for GatedMakeFolderFiles {
        async fn read(&self, _: AbsPath) -> Result<String, String> {
            Err("unused".into())
        }
        async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
            Ok(path)
        }
        async fn create(&self, _: AbsPath, _: String) -> Result<(), String> {
            Ok(())
        }
        async fn make_folder(&self, path: AbsPath) -> Result<(), String> {
            let done = self.finish_make.notified();
            tokio::pin!(done);
            done.as_mut().enable();
            self.created.lock().unwrap().push(path);
            self.make_started.notify_waiters();
            done.await;
            Ok(())
        }
        async fn remove_folder(&self, path: AbsPath) -> Result<(), String> {
            self.removed.lock().unwrap().push(path);
            self.remove_notify.notify_waiters();
            Ok(())
        }
    }

    let _ = easyhub_rt::testing::tokens();
    let make_started = Arc::new(tokio::sync::Notify::new());
    let finish_make = Arc::new(tokio::sync::Notify::new());
    let remove_notify = Arc::new(tokio::sync::Notify::new());
    let files = Arc::new(GatedMakeFolderFiles {
        created: Mutex::default(),
        removed: Mutex::default(),
        make_started: make_started.clone(),
        finish_make: finish_make.clone(),
        remove_notify: remove_notify.clone(),
    });
    let processes =
        Arc::new(HangingSpawnProcesses { spawn_started: Arc::new(tokio::sync::Notify::new()), spawn_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)) });
    let agents = test_agents_for_search(files.clone(), processes);
    let backend = AgentWebSearch::new(agents);

    let started_wait = make_started.notified();
    tokio::pin!(started_wait);
    started_wait.as_mut().enable();
    let mut create_fut = Box::pin(backend.create_sandbox());
    tokio::select! {
        _ = create_fut.as_mut() => panic!("create_sandbox should suspend inside make_folder"),
        () = started_wait => {}
    }

    let created = files.created.lock().unwrap().clone();
    assert_eq!(created.len(), 1, "make_folder must have started for the sandbox path");

    // Dropping while `make_folder` is still pending must NOT race `remove_folder` against it.
    drop(create_fut);
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(files.removed.lock().unwrap().is_empty(), "remove_folder must wait until the in-flight make_folder completes");

    // Once `make_folder` completes, the same creation task removes the folder sequentially.
    finish_make.notify_waiters();

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let removed_wait = remove_notify.notified();
            tokio::pin!(removed_wait);
            removed_wait.as_mut().enable();
            if files.removed.lock().unwrap().contains(&created[0]) {
                return;
            }
            removed_wait.await;
        }
    })
    .await
    .expect("SearchSandbox must remove its directory strictly after make_folder finishes");
}

#[tokio::test]
async fn dropping_open_on_shared_during_first_answered_ends_session_and_router() {
    struct HangingProbeReadFiles {
        read_started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl TextFiles for HangingProbeReadFiles {
        async fn read(&self, _: AbsPath) -> Result<String, String> {
            self.read_started.notify_waiters();
            std::future::pending().await
        }
        async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
            Ok(path)
        }
        async fn create(&self, _: AbsPath, _: String) -> Result<(), String> {
            Ok(())
        }
        async fn make_folder(&self, _: AbsPath) -> Result<(), String> {
            Ok(())
        }
        async fn remove_folder(&self, _: AbsPath) -> Result<(), String> {
            Ok(())
        }
    }

    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let read_started = Arc::new(tokio::sync::Notify::new());
    let files = Arc::new(HangingProbeReadFiles { read_started: read_started.clone() });
    let agents = test_shared_agents_for_search(files, manager);
    let official = agents.presets().iter().find(|p| p.id == "antigravity").expect("official preset").clone();
    let search_preset = search_only_preset(&official).expect("search preset");
    let program = crate::session::Program::at("fake-agent");

    let close_seen = Arc::new(Mutex::new(None::<String>));
    let close_notify = Arc::new(tokio::sync::Notify::new());
    let driver_tx = event_tx.clone();
    let driver_close = close_seen.clone();
    let driver_close_notify = close_notify.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        assert_eq!(init["method"], "initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": { "sessionCapabilities": { "close": {} } }
                }
            }),
        );
        let new_sess = written_rx.recv().await.expect("session/new");
        assert_eq!(new_sess["method"], "session/new");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": new_sess["id"],
                "result": { "sessionId": "sess-first-drop" }
            }),
        );
        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/close" {
                *driver_close.lock().unwrap() = msg["params"]["sessionId"].as_str().map(str::to_owned);
                driver_close_notify.notify_waiters();
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
                break;
            }
        }
    });

    let (lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let server = lease.server().clone();
    let cwd = AbsPath::new(std::env::current_dir().unwrap()).unwrap();
    let open = Open {
        preset: &search_preset,
        program: &program,
        cwd,
        definitions: &agents.parts.definitions,
        stored: None,
        rules: Some(SEARCH_ONLY_RULES.to_owned()),
        held: None,
        grants: Arc::default(),
        handed: None,
        temp: None,
    };
    let router_exited = Arc::new(AtomicBool::new(false));
    let router_exited_notify = Arc::new(tokio::sync::Notify::new());
    let on_exit = {
        let router_exited = router_exited.clone();
        let router_exited_notify = router_exited_notify.clone();
        Box::new(move || {
            router_exited.store(true, Ordering::SeqCst);
            router_exited_notify.notify_waiters();
        })
    };

    let probe_wait = read_started.notified();
    tokio::pin!(probe_wait);
    probe_wait.as_mut().enable();
    let mut open_fut = Box::pin(AgentSession::open_on_shared_owned(lease, open, Arc::new(|| {}), on_exit));
    tokio::select! {
        _ = open_fut.as_mut() => panic!("open_on_shared_owned should suspend inside first_answered"),
        () = probe_wait => {}
    }
    assert!(!router_exited.load(Ordering::SeqCst), "router must still be alive before drop");

    // Register a sibling session on the same shared server while `first_answered` is suspended.
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);

    drop(open_fut);

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let exited_wait = router_exited_notify.notified();
            tokio::pin!(exited_wait);
            exited_wait.as_mut().enable();
            if router_exited.load(Ordering::SeqCst) {
                break;
            }
            exited_wait.await;
        }
        loop {
            let close_wait = close_notify.notified();
            tokio::pin!(close_wait);
            close_wait.as_mut().enable();
            if close_seen.lock().unwrap().as_deref() == Some("sess-first-drop") {
                return;
            }
            close_wait.await;
        }
    })
    .await
    .expect("dropping open_on_shared_owned during first_answered must end only the cancelled session");

    assert!(!killed.load(Ordering::SeqCst), "cancelling during first_answered must not kill shared server");
    assert!(!sibling.gone().is_cancelled(), "sibling session must remain alive");
    assert!(
        matches!(agents.shared.lock().unwrap().get(&official.id), Some(crate::shared::SharedSlot::Running(running)) if Arc::ptr_eq(running, &server)),
        "shared server must remain registered for siblings"
    );

    driver.await.unwrap();
    drop(event_tx);
}

#[tokio::test]
async fn cancelling_search_during_first_answered_closes_only_cancelled_session_and_preserves_sibling() {
    struct HangingProbeReadFiles {
        read_started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl TextFiles for HangingProbeReadFiles {
        async fn read(&self, _: AbsPath) -> Result<String, String> {
            self.read_started.notify_waiters();
            std::future::pending().await
        }
        async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
            Ok(path)
        }
        async fn create(&self, _: AbsPath, _: String) -> Result<(), String> {
            Ok(())
        }
        async fn make_folder(&self, _: AbsPath) -> Result<(), String> {
            Ok(())
        }
        async fn remove_folder(&self, _: AbsPath) -> Result<(), String> {
            Ok(())
        }
    }

    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let read_started = Arc::new(tokio::sync::Notify::new());
    let files = Arc::new(HangingProbeReadFiles { read_started: read_started.clone() });
    let agents = test_shared_agents_for_search(files, manager);
    let official = agents.presets().iter().find(|p| p.id == "antigravity").expect("official preset").clone();

    let close_seen = Arc::new(Mutex::new(None::<String>));
    let close_notify = Arc::new(tokio::sync::Notify::new());
    let driver_tx = event_tx.clone();
    let driver_close = close_seen.clone();
    let driver_close_notify = close_notify.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": { "sessionCapabilities": { "close": {} } }
                }
            }),
        );
        let new_sess = written_rx.recv().await.expect("session/new");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": new_sess["id"],
                "result": { "sessionId": "sess-search-first-cancel" }
            }),
        );
        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/close" {
                *driver_close.lock().unwrap() = msg["params"]["sessionId"].as_str().map(str::to_owned);
                driver_close_notify.notify_waiters();
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
                break;
            }
        }
    });

    let backend = AgentWebSearch::new(agents.clone());
    let cancel = CancellationToken::new();
    let mut request = sample_request();
    request.model = DEFAULT_MODEL.into();

    let probe_wait = read_started.notified();
    tokio::pin!(probe_wait);
    probe_wait.as_mut().enable();
    let mut search_fut = Box::pin(backend.search(request, &cancel));
    tokio::select! {
        _ = search_fut.as_mut() => panic!("search should suspend inside first_answered"),
        () = probe_wait => {}
    }

    // Attach a sibling session on the shared server while the first search is inside `first_answered`.
    let server = match agents.shared.lock().unwrap().get(&official.id) {
        Some(crate::shared::SharedSlot::Running(server)) => server.clone(),
        _ => panic!("expected running shared server"),
    };
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);

    cancel.cancel();
    let err = search_fut.await.expect_err("cancelled search must return Cancelled");
    assert_eq!(err.kind, AcpSearchErrorKind::Cancelled);

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let close_wait = close_notify.notified();
            tokio::pin!(close_wait);
            close_wait.as_mut().enable();
            if close_seen.lock().unwrap().as_deref() == Some("sess-search-first-cancel") {
                return;
            }
            close_wait.await;
        }
    })
    .await
    .expect("cancelling search during first_answered must close only the cancelled session");

    assert!(!killed.load(Ordering::SeqCst), "shared server must not be killed when sibling is active");
    assert!(!sibling.gone().is_cancelled(), "sibling session must remain alive");
    assert!(
        matches!(agents.shared.lock().unwrap().get(&official.id), Some(crate::shared::SharedSlot::Running(running)) if Arc::ptr_eq(running, &server)),
        "cancelling one search during first_answered must not retire the healthy shared server"
    );

    driver.await.unwrap();
    drop(event_tx);
}

#[tokio::test]
async fn oneshot_dropped_before_consuming_owned_session_ends_session_and_router() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let files = Arc::new(TrackingFiles::new());
    let agents = test_shared_agents_for_search(files, manager);
    let official = agents.presets().iter().find(|p| p.id == "antigravity").expect("official preset").clone();
    let search_preset = search_only_preset(&official).expect("search preset");
    let program = crate::session::Program::at("fake-agent");

    let close_seen = Arc::new(Mutex::new(None::<String>));
    let close_notify = Arc::new(tokio::sync::Notify::new());
    let driver_tx = event_tx.clone();
    let driver_close = close_seen.clone();
    let driver_close_notify = close_notify.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": { "sessionCapabilities": { "close": {} } }
                }
            }),
        );
        let new_sess = written_rx.recv().await.expect("session/new");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": new_sess["id"],
                "result": { "sessionId": "sess-oneshot-owned" }
            }),
        );
        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/close" {
                *driver_close.lock().unwrap() = msg["params"]["sessionId"].as_str().map(str::to_owned);
                driver_close_notify.notify_waiters();
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
                break;
            }
        }
    });

    let (warm_lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    drop(warm_lease);

    let (lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let cwd = AbsPath::new(std::env::current_dir().unwrap()).unwrap();
    let open = Open {
        preset: &search_preset,
        program: &program,
        cwd,
        definitions: &agents.parts.definitions,
        stored: None,
        rules: Some(SEARCH_ONLY_RULES.to_owned()),
        held: None,
        grants: Arc::default(),
        handed: None,
        temp: None,
    };
    let router_exited = Arc::new(AtomicBool::new(false));
    let router_exited_notify = Arc::new(tokio::sync::Notify::new());
    let on_exit = {
        let router_exited = router_exited.clone();
        let router_exited_notify = router_exited_notify.clone();
        Box::new(move || {
            router_exited.store(true, Ordering::SeqCst);
            router_exited_notify.notify_waiters();
        })
    };

    let owned = AgentSession::open_on_shared_owned(lease, open, Arc::new(|| {}), on_exit).await.ok().expect("open");
    let (tx, rx) = tokio::sync::oneshot::channel();
    assert!(tx.send(Ok::<_, Fault>(owned)).is_ok(), "oneshot send succeeds before receiver drop");
    drop(rx);

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let exited_wait = router_exited_notify.notified();
            tokio::pin!(exited_wait);
            exited_wait.as_mut().enable();
            if router_exited.load(Ordering::SeqCst) {
                break;
            }
            exited_wait.await;
        }
        loop {
            let close_wait = close_notify.notified();
            tokio::pin!(close_wait);
            close_wait.as_mut().enable();
            if close_seen.lock().unwrap().as_deref() == Some("sess-oneshot-owned") {
                return;
            }
            close_wait.await;
        }
    })
    .await
    .expect("dropping a oneshot holding an unconsumed OwnedSession must end the session and router");

    assert!(!killed.load(Ordering::SeqCst), "sibling must keep live shared server running");
    assert!(!sibling.gone().is_cancelled());
    driver.await.unwrap();
    drop(event_tx);
}

#[tokio::test]
async fn dropping_open_on_shared_during_tool_digest_sends_no_remote_open_rpc() {
    struct HangingDigestTools {
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl crate::mcp::SessionTools for HangingDigestTools {
        async fn definitions(&self, _thread: &ThreadId) -> Result<Vec<easyhub_core_api::domain::provider::ToolDefinition>, String> {
            self.started.notify_waiters();
            std::future::pending().await
        }

        fn tasks(&self) -> &easyhub_agent::agent_tool::board::JobBoard {
            unreachable!("tasks() is unused during open_session")
        }
    }

    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let files = Arc::new(TrackingFiles::new());
    let agents = test_shared_agents_for_search(files, manager);
    let official = agents.presets().iter().find(|p| p.id == "antigravity").expect("official preset").clone();
    let program = crate::session::Program::at("fake-agent");

    let rpcs_after_init = Arc::new(Mutex::new(Vec::<String>::new()));
    let driver_tx = event_tx.clone();
    let driver_rpcs = rpcs_after_init.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": {
                        "sessionCapabilities": { "close": {} },
                        "mcpCapabilities": { "http": true }
                    }
                }
            }),
        );
        while let Some(msg) = written_rx.recv().await {
            if let Some(method) = msg["method"].as_str() {
                driver_rpcs.lock().unwrap().push(method.to_owned());
            }
        }
    });

    let (warm_lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    drop(warm_lease);

    let (lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let digest_started = Arc::new(tokio::sync::Notify::new());
    let cwd = AbsPath::new(std::env::current_dir().unwrap()).unwrap();
    let open = Open {
        preset: &official,
        program: &program,
        cwd,
        definitions: &agents.parts.definitions,
        stored: None,
        rules: None,
        held: None,
        grants: Arc::default(),
        handed: Some(crate::mcp::Handover {
            thread: ThreadId::from("thread-digest-drop"),
            tools: Arc::new(HangingDigestTools { started: digest_started.clone() }),
            bridge: None,
        }),
        temp: None,
    };

    let digest_wait = digest_started.notified();
    tokio::pin!(digest_wait);
    digest_wait.as_mut().enable();
    let mut open_fut = Box::pin(AgentSession::open_on_shared_owned(lease, open, Arc::new(|| {}), Box::new(|| {})));
    tokio::select! {
        _ = open_fut.as_mut() => panic!("open_on_shared_owned should suspend inside handed.current_digest()"),
        () = digest_wait => {}
    }

    drop(open_fut);
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert!(
        rpcs_after_init.lock().unwrap().is_empty(),
        "dropping open_on_shared_owned during tool digest must not send session/new, session/load, or session/close: {:?}",
        rpcs_after_init.lock().unwrap()
    );
    assert!(!killed.load(Ordering::SeqCst), "sibling must keep live shared server running");
    assert!(!sibling.gone().is_cancelled());
    drop(event_tx);
    driver.abort();
}

#[tokio::test]
async fn cancelling_shared_search_after_session_new_sent_cancels_the_request_and_closes_its_late_session() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let files = Arc::new(TrackingFiles::new());
    let agents = test_shared_agents_for_search(files, manager);
    let official = agents.presets().iter().find(|p| p.id == "antigravity").expect("official preset").clone();
    let program = crate::session::Program::at("fake-agent");

    let (new_sent, new_sent_rx) = tokio::sync::oneshot::channel::<Value>();
    let (given_up, given_up_rx) = tokio::sync::oneshot::channel::<Value>();
    let (answer, answer_rx) = tokio::sync::oneshot::channel::<()>();
    let (closed, closed_rx) = tokio::sync::oneshot::channel::<String>();
    let driver_tx = event_tx.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        assert_eq!(init["method"], "initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": { "sessionCapabilities": { "close": {} } }
                }
            }),
        );
        let new_sess = written_rx.recv().await.expect("session/new");
        assert_eq!(new_sess["method"], "session/new");
        let _ = new_sent.send(new_sess.clone());
        let _ = given_up.send(written_rx.recv().await.expect("$/cancel_request"));
        // This agent opens the session all the same, once the test has looked at what the stopped open left.
        let _ = answer_rx.await;
        emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": new_sess["id"], "result": { "sessionId": "sess-orphan-check" } }));
        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/close" {
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
                let _ = closed.send(msg["params"]["sessionId"].as_str().unwrap_or_default().to_owned());
                break;
            }
        }
    });

    // A sibling's turn keeps the shared server at work.
    let (warm_lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    let sibling_turn = server.enter_use().expect("the sibling's turn");
    drop(warm_lease);
    // The start's own hold of the server ends once the open that waited for the start has leased it.
    tokio::task::yield_now().await;
    assert_eq!(server.leases(), 0, "nothing but the sibling is on the server");
    let tasks = tokio::runtime::Handle::current().metrics().num_alive_tasks();

    let backend = AgentWebSearch::new(agents.clone());
    let cancel = CancellationToken::new();
    let mut request = sample_request();
    request.model = DEFAULT_MODEL.into();
    let mut search_fut = Box::pin(backend.search(request, &cancel));
    let new_sess = tokio::select! {
        _ = search_fut.as_mut() => panic!("search should wait for session/new reply"),
        sent = new_sent_rx => sent.expect("session/new"),
    };

    // Cancel while `session/new` is in flight: the search ends at once, and the agent is told the open was given up, by
    // the open's own request id.
    cancel.cancel();
    let err = search_fut.await.expect_err("cancelled search must return Cancelled");
    assert_eq!(err.kind, AcpSearchErrorKind::Cancelled);
    let given_up = given_up_rx.await.expect("$/cancel_request");
    assert_eq!((given_up["method"].clone(), given_up["params"]["requestId"].clone()), (json!("$/cancel_request"), new_sess["id"].clone()));
    assert!(given_up.get("id").is_none(), "a notification: {given_up}");
    // Nothing waits for the answer: no task, no waiter, no lease, and the busy server stays.
    let left = (tokio::runtime::Handle::current().metrics().num_alive_tasks(), server.connection.waiting_len(), server.leases());
    assert_eq!(left, (tasks, 0, 0), "what the stopped open left (tasks, waiters, leases)");
    assert_eq!(agents.shared_leases(&official.id), Some(0), "the server stays in use");

    // The answer that comes all the same opens a session nobody holds: it is closed.
    let _ = answer.send(());
    assert_eq!(closed_rx.await.expect("session/close"), "sess-orphan-check");
    assert!(!killed.load(Ordering::SeqCst), "sibling must keep the live shared server running");
    assert!(!sibling.gone().is_cancelled());
    drop(sibling_turn);
    driver.await.unwrap();
    drop(event_tx);
}

/// [`ScriptedAgent`] whose input refuses every write once `closed` is set, as the pipe of an agent that closed its
/// stdin refuses it while the agent goes on writing.
struct InputClosing {
    agent: ScriptedAgent,
    closed: AtomicBool,
}

#[async_trait]
impl ProcessManager for InputClosing {
    async fn spawn(&self, request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
        self.agent.spawn(request).await
    }

    fn subscribe(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        self.agent.subscribe(handle, from_seq)
    }

    fn subscribe_holding(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        self.agent.subscribe_holding(handle, from_seq)
    }

    async fn write_stdin(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProcessError::StdinClosed);
        }
        self.agent.write_stdin(handle, bytes).await
    }

    fn close_stdin(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.agent.close_stdin(handle)
    }

    fn resize_pty(&self, handle: &ProcessHandle, size: PtySize) -> Result<(), ProcessError> {
        self.agent.resize_pty(handle, size)
    }

    fn kill(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.agent.kill(handle)
    }

    fn list(&self) -> Vec<ProcessInfo> {
        self.agent.list()
    }
}

/// The answer to `initialize` of a server that closes sessions, for the request `init`.
fn initialized(init: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": init["id"],
        "result": {
            "protocolVersion": 1,
            "agentInfo": { "name": "fake", "version": "1.5.2" },
            "agentCapabilities": { "sessionCapabilities": { "close": {} } }
        }
    })
}

/// A search opened on a shared server whose input refuses its `session/new` fails with that reason, alone: the server
/// is neither killed nor retired, the open is tried once, and the sibling the server still streams to gets what it
/// writes, its answer included.
#[tokio::test]
async fn a_search_whose_open_the_servers_input_refuses_fails_alone_while_the_sibling_streams_on() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let agent = ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() };
    let manager = Arc::new(InputClosing { agent, closed: AtomicBool::new(false) });
    let agents = test_shared_agents_for_search(Arc::new(TrackingFiles::new()), manager.clone());
    let official = crate::preset::builtin().into_iter().find(|p| p.id == "antigravity").expect("official preset");
    let program = crate::session::Program::at("fake-agent");
    let mut seq = 0u64;

    let answering = async {
        let init = written_rx.recv().await.expect("initialize");
        emit_json(&event_tx, &mut seq, initialized(&init));
    };
    let (warmed, ()) = tokio::join!(agents.shared_server(&official, &program), answering);
    let (warm_lease, _) = warmed.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    let (_, mut stream) = sibling.attach(true);
    let prompt = sibling.prompt(vec![json!({ "type": "text", "text": "work" })]).await.expect("the sibling's prompt");
    assert_eq!(written_rx.recv().await.expect("the prompt")["method"], "session/prompt");
    drop(warm_lease);

    // The agent closes its stdin and goes on with the sibling's turn.
    manager.closed.store(true, Ordering::SeqCst);
    let err = AgentWebSearch::new(agents.clone()).search(sample_request(), &CancellationToken::new()).await.expect_err("the open fails");
    assert!(err.message.contains("the agent's input could not be written"), "{}", err.message);
    assert!(!killed.load(Ordering::SeqCst), "an open that failed ends no server");
    assert!(!sibling.gone().is_cancelled() && !server.connection.exited().is_cancelled());
    assert_eq!(agents.shared_leases(&official.id), Some(0), "the server is still the one in use");

    let update = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "still here" } });
    emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "sess-sibling", "update": update } }));
    emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": prompt, "result": { "stopReason": "end_turn" } }));
    assert!(matches!(stream.recv().await, Some(Incoming::Notification { method, .. }) if method == "session/update"));
    assert!(matches!(stream.recv().await, Some(Incoming::Response { id, result: Ok(_) }) if id == prompt));
    drop(event_tx);
}

/// A shared server that exits after the sibling's answer was read hands that answer to the sibling before its sessions
/// are told the server is gone, and the open that waited on it fails with the exit and what the agent said, tried once.
#[tokio::test]
async fn an_exit_after_a_siblings_answer_was_read_delivers_that_answer_first_and_fails_the_open_with_the_exit() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let agents = test_shared_agents_for_search(Arc::new(TrackingFiles::new()), manager);
    let official = crate::preset::builtin().into_iter().find(|p| p.id == "antigravity").expect("official preset");
    let program = crate::session::Program::at("fake-agent");
    let mut seq = 0u64;

    let answering = async {
        let init = written_rx.recv().await.expect("initialize");
        emit_json(&event_tx, &mut seq, initialized(&init));
    };
    let (warmed, ()) = tokio::join!(agents.shared_server(&official, &program), answering);
    let (warm_lease, _) = warmed.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    let (_, mut stream) = sibling.attach(true);
    let prompt = sibling.prompt(vec![json!({ "type": "text", "text": "work" })]).await.expect("the sibling's prompt");
    assert_eq!(written_rx.recv().await.expect("the prompt")["method"], "session/prompt");
    drop(warm_lease);

    let backend = AgentWebSearch::new(agents.clone());
    let cancel = CancellationToken::new();
    let mut search_fut = Box::pin(backend.search(sample_request(), &cancel));
    tokio::select! {
        _ = search_fut.as_mut() => panic!("the search waits for its session/new"),
        sent = written_rx.recv() => assert_eq!(sent.expect("session/new")["method"], "session/new"),
    }
    // The agent answers the sibling, says why it ends, and exits, all read before the exit is handled.
    let said = ProcessEvent::Output { seq: 0, stream: easyhub_core_api::domain::process::OutputStream::Stderr, bytes: b"the agent crashed\n".to_vec() };
    let _ = event_tx.send(said);
    emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": prompt, "result": { "stopReason": "end_turn" } }));
    let exit = easyhub_core_api::domain::process::ProcessExit { status: easyhub_core_api::domain::process::ExitStatus::Code(1), killed: None };
    let _ = event_tx.send(ProcessEvent::Exited { seq: 0, exit });

    let err = search_fut.await.expect_err("the open fails with the exit");
    assert!(err.message.contains("the agent process ended: the agent crashed"), "{}", err.message);
    sibling.gone().cancelled().await;
    assert!(
        matches!(stream.try_recv(), Ok(Incoming::Response { id, result: Ok(_) }) if id == prompt),
        "the sibling's answer was delivered before it was told the server is gone"
    );
    assert!(!killed.load(Ordering::SeqCst), "nothing ended the server: it exited");
    drop(event_tx);
}

/// [`ScriptedAgent`] whose input has no room at once for the answer to the agent's request `refused` (the manager's
/// non-blocking write to a full input queue), and takes it once it waits for room.
struct NoRoomFor {
    agent: ScriptedAgent,
    refused: Value,
}

#[async_trait]
impl ProcessManager for NoRoomFor {
    async fn spawn(&self, request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
        self.agent.spawn(request).await
    }

    fn subscribe(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        self.agent.subscribe(handle, from_seq)
    }

    fn subscribe_holding(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        self.agent.subscribe_holding(handle, from_seq)
    }

    async fn write_stdin(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        let line = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
        if line.get("method").is_none() && line["id"] == self.refused {
            return Err(ProcessError::Overloaded { queue: easyhub_core_api::domain::process::ProcessQueue::Input });
        }
        self.agent.write_stdin(handle, bytes).await
    }

    async fn write_stdin_whole(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        self.agent.write_stdin(handle, bytes).await
    }

    fn close_stdin(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.agent.close_stdin(handle)
    }

    fn resize_pty(&self, handle: &ProcessHandle, size: PtySize) -> Result<(), ProcessError> {
        self.agent.resize_pty(handle, size)
    }

    fn kill(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.agent.kill(handle)
    }

    fn list(&self) -> Vec<ProcessInfo> {
        self.agent.list()
    }
}

/// A search whose answer to the agent's question the shared server's input has no room for at once has it go in once
/// it waited for room, and runs to the agent's own end: nothing gives it up, the server is neither killed nor retired,
/// and the sibling at work on the server gets what the agent sends it and has its own answer go in.
#[tokio::test]
async fn a_search_whose_answer_the_servers_input_has_no_room_for_at_once_goes_on_while_the_sibling_works_on() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let agent = ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() };
    let agents = test_shared_agents_for_search(Arc::new(TrackingFiles::new()), Arc::new(NoRoomFor { agent, refused: json!(95) }));
    let official = crate::preset::builtin().into_iter().find(|p| p.id == "antigravity").expect("official preset");
    let program = crate::session::Program::at("fake-agent");
    let mut seq = 0u64;

    let answering = async {
        let init = written_rx.recv().await.expect("initialize");
        emit_json(&event_tx, &mut seq, initialized(&init));
    };
    let (warmed, ()) = tokio::join!(agents.shared_server(&official, &program), answering);
    let (warm_lease, _) = warmed.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    let (_, mut stream) = sibling.attach(true);
    let prompt = sibling.prompt(vec![json!({ "type": "text", "text": "work" })]).await.expect("the sibling's prompt");
    assert_eq!(written_rx.recv().await.expect("the prompt")["method"], "session/prompt");
    drop(warm_lease);

    let mut request = sample_request();
    request.model = DEFAULT_MODEL.into();
    let asking = async {
        let new = written_rx.recv().await.expect("session/new");
        assert_eq!(new["method"], "session/new");
        emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": new["id"], "result": { "sessionId": "sess-search" } }));
        let prompted = written_rx.recv().await.expect("the search's prompt");
        assert_eq!(prompted["method"], "session/prompt");
        emit_json(
            &event_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": 95,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "sess-search",
                    "toolCall": { "toolCallId": "cmd-1", "name": "run_command", "kind": "execute", "rawInput": { "command": "echo hi" } },
                    "options": [{ "optionId": "allow", "kind": "allow_once" }, { "optionId": "reject", "kind": "reject_once" }]
                }
            }),
        );
        let answer = written_rx.recv().await.expect("the answer to the agent's question");
        assert!(answer.get("method").is_none() && answer["id"] == 95, "{answer}");
        emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": prompted["id"], "result": { "stopReason": "end_turn" } }));
        let close = written_rx.recv().await.expect("the search session's close");
        assert_eq!(close["method"], "session/close", "{close}");
        emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": close["id"], "result": {} }));
    };
    let (backend, cancel) = (AgentWebSearch::new(agents.clone()), CancellationToken::new());
    let (searched, ()) = tokio::join!(backend.search(request, &cancel), asking);
    let err = searched.expect_err("a search with no search_web call ends refused");
    assert_eq!(err.kind, AcpSearchErrorKind::Refusal, "the search ran to the agent's own end: {}", err.message);
    assert!(!killed.load(Ordering::SeqCst), "an answer that waited for room ends no server");
    assert!(!sibling.gone().is_cancelled() && !server.connection.exited().is_cancelled());
    assert_eq!(agents.shared_leases(&official.id), Some(0), "the server is still the one in use");

    let update = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "still here" } });
    emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "sess-sibling", "update": update } }));
    emit_json(
        &event_tx,
        &mut seq,
        json!({ "jsonrpc": "2.0", "id": 96, "method": "session/request_permission", "params": { "sessionId": "sess-sibling", "options": [] } }),
    );
    assert!(matches!(stream.recv().await, Some(Incoming::Notification { method, .. }) if method == "session/update"));
    assert!(matches!(stream.recv().await, Some(Incoming::Request { id, .. }) if id == json!(96)));
    assert!(sibling.answer(json!(96), Ok(json!({ "outcome": { "outcome": "cancelled" } }))), "the sibling's answer is given");
    // The search session's leaving the server after its close asks the agent to close it again.
    loop {
        let written = written_rx.recv().await.expect("the sibling's answer");
        if written.get("method").is_none() && written["id"] == 96 {
            break;
        }
    }
    emit_json(&event_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": prompt, "result": { "stopReason": "end_turn" } }));
    assert!(matches!(stream.recv().await, Some(Incoming::Response { id, result: Ok(_) }) if id == prompt));
    drop(event_tx);
}

/// A search turn's teardown dropped before its task ran still refuses what the agent asked, from the turn's queue and
/// its stream, before the session's deferred end closes the session.
#[tokio::test]
async fn dropping_search_turn_mid_teardown_finishes_refusals_before_session_end() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let files = Arc::new(TrackingFiles::new());
    let agents = test_agents_for_search(files.clone(), manager);
    let official = crate::preset::builtin().into_iter().find(|p| p.id == "antigravity").expect("official preset");
    let search_preset = search_only_preset(&official).expect("search preset");
    let program = crate::session::Program::at("fake-agent");

    let replies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let replies_notify = Arc::new(tokio::sync::Notify::new());
    let driver_tx = event_tx.clone();
    let driver_replies = replies.clone();
    let driver_replies_notify = replies_notify.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": { "sessionCapabilities": { "close": {} } }
                }
            }),
        );
        let new_sess = written_rx.recv().await.expect("session/new");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": new_sess["id"],
                "result": { "sessionId": "sess-mid-teardown" }
            }),
        );
        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/close" {
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
            }
            driver_replies.lock().unwrap().push(msg);
            driver_replies_notify.notify_waiters();
        }
    });

    let (warm_lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    drop(warm_lease);

    let (lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let cwd = AbsPath::new(std::env::current_dir().unwrap()).unwrap();
    let open = Open {
        preset: &search_preset,
        program: &program,
        cwd,
        definitions: &agents.parts.definitions,
        stored: None,
        rules: Some(SEARCH_ONLY_RULES.to_owned()),
        held: None,
        grants: Arc::default(),
        handed: None,
        temp: None,
    };
    let owned = AgentSession::open_on_shared_owned(lease, open, Arc::new(|| {}), Box::new(|| {})).await.ok().expect("open");
    let session = owned.session().clone();
    let thread = ThreadId::from("acp-search:mid-teardown");
    let opening = agents.begin_opening(thread.clone());
    let sandbox = SearchSandbox::new(AbsPath::new(std::env::current_dir().unwrap().join(SEARCH_SANDBOX_DIR).join("mid-teardown")).unwrap(), files);
    let reg = RegisteredSearchSession::register(agents.clone(), thread, &opening, owned, sandbox).ok().expect("register");

    let (waiting, stream) = session.attach(true);
    let mut guard = SearchTurnGuard::new(session.clone(), waiting, stream);
    guard.state_mut().queue.push_back(Incoming::Request {
        id: json!(91),
        method: "session/request_permission".into(),
        params: json!({ "sessionId": "sess-mid-teardown" }),
    });
    guard.state_mut().queue.push_back(Incoming::Request {
        id: json!(92),
        method: "session/request_permission".into(),
        params: json!({ "sessionId": "sess-mid-teardown" }),
    });
    // Also deliver an unread permission RPC into the live stream channel.
    let _ = session.take(Incoming::Request { id: json!(93), method: "session/request_permission".into(), params: json!({ "sessionId": "sess-mid-teardown" }) });

    {
        // The teardown's task is spawned on its first poll; the teardown is dropped while it waits for that task.
        let mut td_fut = Box::pin(guard.teardown());
        tokio::select! {
            biased;
            () = td_fut.as_mut() => {}
            () = std::future::ready(()) => {}
        }
    }
    drop(guard);
    drop(reg);

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let wait = replies_notify.notified();
            tokio::pin!(wait);
            wait.as_mut().enable();
            let seen = replies.lock().unwrap().clone();
            let pos_91 = seen.iter().position(|m| m["id"] == 91 && m["result"]["outcome"]["outcome"] == "cancelled");
            let pos_92 = seen.iter().position(|m| m["id"] == 92 && m["result"]["outcome"]["outcome"] == "cancelled");
            let pos_93 = seen.iter().position(|m| m["id"] == 93 && m["result"]["outcome"]["outcome"] == "cancelled");
            let pos_close = seen.iter().position(|m| m["method"] == "session/close" && m["params"]["sessionId"] == "sess-mid-teardown");
            if let (Some(p91), Some(p92), Some(p93), Some(pclose)) = (pos_91, pos_92, pos_93, pos_close) {
                assert!(p91 < pclose && p92 < pclose && p93 < pclose, "all three refusal replies must complete strictly before session/close: {seen:?}");
                break;
            }
            wait.await;
        }
        session.gone().cancelled().await;
    })
    .await
    .expect("dropping mid-teardown must still finish all refusals, detach, and then end the session");

    assert!(!killed.load(Ordering::SeqCst), "sibling must keep live shared server alive");
    assert!(!sibling.gone().is_cancelled());

    drop(event_tx);
    driver.abort();
}

#[tokio::test]
async fn dropping_search_future_refuses_queued_permission_rpc_on_live_shared_connection() {
    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let files = Arc::new(TrackingFiles::new());
    let agents = test_shared_agents_for_search(files, manager);
    let official = agents.presets().iter().find(|p| p.id == "antigravity").expect("official preset").clone();
    let program = crate::session::Program::at("fake-agent");

    let prompt_seen = Arc::new(tokio::sync::Notify::new());
    let send_perm = Arc::new(tokio::sync::Notify::new());
    let perm_emitted = Arc::new(tokio::sync::Notify::new());
    let replies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let replies_notify = Arc::new(tokio::sync::Notify::new());

    let driver_tx = event_tx.clone();
    let driver_prompt = prompt_seen.clone();
    let driver_send_perm = send_perm.clone();
    let driver_perm_emitted = perm_emitted.clone();
    let driver_replies = replies.clone();
    let driver_replies_notify = replies_notify.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": { "sessionCapabilities": { "close": {} } }
                }
            }),
        );
        let new_sess = written_rx.recv().await.expect("session/new");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": new_sess["id"],
                "result": { "sessionId": "sess-drop-perm" }
            }),
        );
        let prompt = written_rx.recv().await.expect("session/prompt");
        assert_eq!(prompt["method"], "session/prompt");
        driver_prompt.notify_waiters();

        driver_send_perm.notified().await;
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": 88,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "sess-drop-perm",
                    "toolCall": { "toolCallId": "ws-queued", "name": "search_web", "kind": "search", "rawInput": { "query": "rust" } },
                    "options": [
                        { "optionId": "allow", "kind": "allow_once" },
                        { "optionId": "reject", "kind": "reject_once" }
                    ]
                }
            }),
        );
        driver_perm_emitted.notify_waiters();

        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/close" {
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
            }
            driver_replies.lock().unwrap().push(msg);
            driver_replies_notify.notify_waiters();
        }
    });

    let (warm_lease, _) = agents.shared_server(&official, &program).await.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    drop(warm_lease);

    let backend = AgentWebSearch::new(agents.clone());
    let cancel = CancellationToken::new();
    let mut request = sample_request();
    request.model = DEFAULT_MODEL.into();

    let prompt_wait = prompt_seen.notified();
    tokio::pin!(prompt_wait);
    prompt_wait.as_mut().enable();
    let mut search_fut = Box::pin(backend.search(request, &cancel));
    tokio::select! {
        biased;
        () = prompt_wait => {}
        _ = search_fut.as_mut() => panic!("search should wait for agent updates"),
    }

    let emitted_wait = perm_emitted.notified();
    tokio::pin!(emitted_wait);
    emitted_wait.as_mut().enable();
    send_perm.notify_waiters();
    emitted_wait.await;
    tokio::time::sleep(Duration::from_millis(25)).await;

    drop(search_fut);

    easyhub_rt::time::timeout(Duration::from_secs(2), async {
        loop {
            let reply_wait = replies_notify.notified();
            tokio::pin!(reply_wait);
            reply_wait.as_mut().enable();
            let seen = replies.lock().unwrap().clone();
            let pos_88 = seen.iter().position(|m| m["id"] == 88 && m["result"]["outcome"]["outcome"] == "cancelled");
            let pos_close = seen.iter().position(|m| m["method"] == "session/close" && m["params"]["sessionId"] == "sess-drop-perm");
            if let (Some(p88), Some(pclose)) = (pos_88, pos_close) {
                assert!(p88 < pclose, "queued permission refusal must complete before session/close: {seen:?}");
                return;
            }
            reply_wait.await;
        }
    })
    .await
    .expect("dropping search future must send cancelled refusal for queued permission RPC before closing session");

    assert!(!killed.load(Ordering::SeqCst), "sibling must keep live shared connection alive");
    assert!(!sibling.gone().is_cancelled());

    drop(event_tx);
    driver.abort();
}

#[test]
fn search_permission_gating_denies_provider_local_file_and_command_keys_case_insensitively() {
    let mut state = SearchTurnState::default();
    let options = json!([
        { "optionId": "allow", "kind": "allow_once" },
        { "optionId": "reject", "kind": "reject_once" }
    ]);

    for (idx, (key, val)) in [
        ("CommandLine", "rm -rf /tmp/x"),
        ("commandline", "whoami"),
        ("Path", "/etc/passwd"),
        ("PATH", "/etc/hosts"),
        ("AbsolutePath", "C:\\Windows\\win.ini"),
        ("absolutePath", "/var/log/syslog"),
        ("TargetFile", "secret.env"),
        ("targetFile", "notes.txt"),
        ("FilePath", "Cargo.toml"),
        ("TargetDirectory", "/tmp"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut raw = serde_json::Map::new();
        raw.insert("query".into(), json!("rust"));
        raw.insert(key.into(), json!(val));
        let params = json!({
            "toolCall": {
                "toolCallId": format!("ws-local-{idx}"),
                "name": "search_web",
                "kind": "search",
                "rawInput": Value::Object(raw),
            },
            "options": options,
        });
        let (answer, is_grant) = decide_search_permission(&params, &mut state);
        assert!(!is_grant, "search_web permission carrying local key `{key}` must be denied fail-closed");
        assert_eq!(answer["outcome"]["optionId"], "reject", "expected reject_once for `{key}`");
    }

    // Control: clean web search request with only `query` is still allowed.
    let clean = json!({
        "toolCall": {
            "toolCallId": "ws-clean",
            "name": "search_web",
            "kind": "search",
            "rawInput": { "query": "rust 1.85 release notes" },
        },
        "options": options,
    });
    let (answer, is_grant) = decide_search_permission(&clean, &mut state);
    assert!(is_grant, "clean search_web request must still be granted");
    assert_eq!(answer["outcome"]["optionId"], "allow");
}

#[tokio::test]
async fn open_on_shared_concurrent_reopen_drop_skips_spurious_session_close() {
    struct GatedDigestTools {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl crate::mcp::SessionTools for GatedDigestTools {
        async fn definitions(&self, _thread: &ThreadId) -> Result<Vec<easyhub_core_api::domain::provider::ToolDefinition>, String> {
            let done = self.release.notified();
            tokio::pin!(done);
            done.as_mut().enable();
            self.started.notify_waiters();
            done.await;
            Ok(Vec::new())
        }

        fn tasks(&self) -> &easyhub_agent::agent_tool::board::JobBoard {
            unreachable!("tasks() is unused during open_session")
        }
    }

    let _ = easyhub_rt::testing::tokens();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (written_tx, mut written_rx) = mpsc::unbounded_channel();
    let killed = Arc::new(AtomicBool::new(false));
    let manager = Arc::new(ScriptedAgent { events: Mutex::new(Some(event_rx)), written_tx, written_buf: Mutex::new(String::new()), killed: killed.clone() });
    let files = Arc::new(TrackingFiles::new());
    let agents = test_agents_for_search(files, manager);
    let mut load_preset = crate::preset::builtin().into_iter().find(|p| p.id == "antigravity").expect("official preset");
    load_preset.quirks.reopen = crate::preset::Reopen::Load;
    let program = crate::session::Program::at("fake-agent");

    let first_load_seen = Arc::new(tokio::sync::Notify::new());
    let release_first_load = Arc::new(tokio::sync::Notify::new());
    let loads_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let closes_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let driver_tx = event_tx.clone();
    let driver_first_load_seen = first_load_seen.clone();
    let driver_release_first_load = release_first_load.clone();
    let driver_loads = loads_seen.clone();
    let driver_closes = closes_seen.clone();
    let driver = tokio::spawn(async move {
        let mut seq = 0u64;
        let init = written_rx.recv().await.expect("initialize");
        emit_json(
            &driver_tx,
            &mut seq,
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": { "name": "fake", "version": "1.5.2" },
                    "agentCapabilities": {
                        "sessionCapabilities": { "close": {} },
                        "mcpCapabilities": { "http": true }
                    }
                }
            }),
        );
        while let Some(msg) = written_rx.recv().await {
            if msg["method"] == "session/load" {
                let count = driver_loads.fetch_add(1, Ordering::SeqCst) + 1;
                if count == 1 {
                    let release = driver_release_first_load.notified();
                    tokio::pin!(release);
                    release.as_mut().enable();
                    driver_first_load_seen.notify_waiters();
                    release.await;
                }
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
            } else if msg["method"] == "session/close" {
                if let Some(id) = msg["params"]["sessionId"].as_str() {
                    driver_closes.lock().unwrap().push(id.to_owned());
                }
                emit_json(&driver_tx, &mut seq, json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {} }));
            }
        }
    });

    let (warm_lease, _) = agents.shared_server(&load_preset, &program).await.expect("shared server");
    let server = warm_lease.server().clone();
    let sibling = AgentSession::test_shared_session_for(server.clone(), "sess-sibling");
    server.register(&sibling);
    // The sibling's turn is at work throughout: the opens left beside it leave the server running.
    let _sibling_at_work = server.enter_use().expect("the sibling's turn on the server");
    drop(warm_lease);

    let cwd = AbsPath::new(std::env::current_dir().unwrap()).unwrap();

    // Open #1 suspends in `handed.current_digest()` BEFORE sending `session/load`.
    let (lease1, _) = agents.shared_server(&load_preset, &program).await.expect("shared server 1");
    let digest1_started = Arc::new(tokio::sync::Notify::new());
    let digest1_release = Arc::new(tokio::sync::Notify::new());
    let open1 = Open {
        preset: &load_preset,
        program: &program,
        cwd: cwd.clone(),
        definitions: &agents.parts.definitions,
        stored: Some("sess-reopen-race".into()),
        rules: None,
        held: None,
        grants: Arc::default(),
        handed: Some(crate::mcp::Handover {
            thread: ThreadId::from("thread-reopen-1"),
            tools: Arc::new(GatedDigestTools { started: digest1_started.clone(), release: digest1_release.clone() }),
            bridge: None,
        }),
        temp: None,
    };
    let wait1 = digest1_started.notified();
    tokio::pin!(wait1);
    wait1.as_mut().enable();
    let mut open1_fut = Box::pin(AgentSession::open_on_shared_owned(lease1, open1, Arc::new(|| {}), Box::new(|| {})));
    tokio::select! {
        _ = open1_fut.as_mut() => panic!("open #1 should suspend in tool digest before session/load"),
        () = wait1 => {}
    }
    assert_eq!(loads_seen.load(Ordering::SeqCst), 0, "digest lookup must run before session/load");

    // Dropping Open #1 during tool digest sends neither `session/load` nor `session/close`.
    drop(open1_fut);

    // Open #2 sends `session/load` and is dropped while `session/load` is in flight; when the reply arrives,
    // no spurious `session/close` is emitted against a concurrent Open #3 that completes and registers.
    let (lease2, _) = agents.shared_server(&load_preset, &program).await.expect("shared server 2");
    let open2 = Open {
        preset: &load_preset,
        program: &program,
        cwd: cwd.clone(),
        definitions: &agents.parts.definitions,
        stored: Some("sess-reopen-race".into()),
        rules: None,
        held: None,
        grants: Arc::default(),
        handed: None,
        temp: None,
    };
    let load1_wait = first_load_seen.notified();
    tokio::pin!(load1_wait);
    load1_wait.as_mut().enable();
    let mut open2_fut = Box::pin(AgentSession::open_on_shared_owned(lease2, open2, Arc::new(|| {}), Box::new(|| {})));
    tokio::select! {
        _ = open2_fut.as_mut() => panic!("open #2 should wait for session/load reply"),
        () = load1_wait => {}
    }
    drop(open2_fut);
    release_first_load.notify_waiters();

    // Open #3 completes `session/load` and registers cleanly right after.
    let (lease3, _) = agents.shared_server(&load_preset, &program).await.expect("shared server 3");
    let open3 = Open {
        preset: &load_preset,
        program: &program,
        cwd,
        definitions: &agents.parts.definitions,
        stored: Some("sess-reopen-race".into()),
        rules: None,
        held: None,
        grants: Arc::default(),
        handed: None,
        temp: None,
    };
    let owned3 = easyhub_rt::time::timeout(Duration::from_secs(2), AgentSession::open_on_shared_owned(lease3, open3, Arc::new(|| {}), Box::new(|| {})))
        .await
        .expect("open #3 should finish promptly")
        .ok()
        .expect("open #3 should register cleanly");
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(loads_seen.load(Ordering::SeqCst), 2, "only Open #2 and Open #3 should send session/load");
    assert!(closes_seen.lock().unwrap().is_empty(), "dropping concurrent reopens must never emit a spurious session/close: {:?}", closes_seen.lock().unwrap());
    assert!(!owned3.session().gone().is_cancelled(), "Open #3 must stay healthy after registering");
    assert!(!sibling.gone().is_cancelled(), "sibling must stay alive");
    assert!(!killed.load(Ordering::SeqCst), "shared server must stay alive");

    drop(owned3);
    drop(event_tx);
    driver.abort();
}

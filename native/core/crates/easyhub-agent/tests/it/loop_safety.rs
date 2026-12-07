//! End-to-end integration tests for Batch 2 agent loop safety and cost controls:
//! - P0-2: abnormal stop tool-call suppression, `ContentFilter` termination,
//!   success-no-progress loop guard, error-signature diagnostics, and pre-write
//!   syntax checks.
//! - P0-3: `ask_user` / `handoff_user` sibling tool-call barrier.
//! - P1-1: deterministic structured offload synopses.
//! - P1-2: cumulative token budget soft warning (deferred) and hard stop.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use easyhub_agent::limits::TurnLimits;
use easyhub_agent::message::AgentMessage;
use easyhub_agent::message::Source;
use easyhub_agent::message::ToolKind;
use easyhub_agent::offload::Artifact;
use easyhub_agent::offload::ArtifactStore;
use easyhub_agent::offload::MAX_SYNOPSIS_INPUT_BYTES;
use easyhub_agent::response::Termination;
use easyhub_agent::tools::NO_PROGRESS_REPEAT_LIMIT;
use easyhub_core_api::domain::provider::Role;
use easyhub_core_api::domain::provider::StopReason;
use easyhub_core_api::domain::provider::StreamEvent;
use easyhub_core_api::domain::provider::ToolCall;
use easyhub_core_api::domain::provider::Usage;
use easyhub_core_api::domain::tool::Tool;
use easyhub_core_api::domain::tool::ToolAnnotations;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolError;
use easyhub_core_api::domain::tool::ToolErrorCode;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolOutput;
use easyhub_core_api::domain::tool::ToolPart;
use easyhub_core_api::domain::tool::ToolSpec;
use serde_json::Value;
use serde_json::json;

use super::*;

fn tool_ok(text: impl Into<String>) -> ToolOutcome {
    Ok(ToolOutput { parts: vec![ToolPart::Text(text.into())], ..ToolOutput::default() })
}

fn wire_text(msg: &easyhub_core_api::domain::provider::Message) -> String {
    match &msg.content {
        Content::Text(t) => t.to_string(),
        Content::Parts(parts) => parts
            .iter()
            .filter_map(|p| match p {
                easyhub_core_api::domain::provider::ContentPart::Text(t, _) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

struct CountingTool {
    spec: ToolSpec,
    runs: Arc<AtomicUsize>,
    reply: Box<dyn Fn(&Value, usize) -> ToolOutcome + Send + Sync>,
}

impl CountingTool {
    fn new(name: &str, read_only: bool, runs: Arc<AtomicUsize>, reply: impl Fn(&Value, usize) -> ToolOutcome + Send + Sync + 'static) -> Arc<dyn Tool> {
        Arc::new(Self {
            spec: ToolSpec {
                name: name.into(),
                title: None,
                trigger: None,
                public: true,
                aliases: Vec::new(),
                description: format!("{name} test tool"),
                input_schema: json!({ "type": "object" }),
                annotations: ToolAnnotations { read_only_hint: Some(read_only), ..ToolAnnotations::default() },
                parallel_safe: true,
                exclusive_with: Vec::new(),
            },
            runs,
            reply: Box::new(reply),
        })
    }
}

#[async_trait]
impl Tool for CountingTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn call(&self, _ctx: &ToolContext, args: Value) -> ToolOutcome {
        let idx = self.runs.fetch_add(1, Ordering::SeqCst);
        (self.reply)(&args, idx)
    }
}

fn usage_step(input_tokens: u64, output_tokens: u64) -> Step {
    Step::Event(StreamEvent::Usage(Usage { input_tokens, output_tokens, ..Usage::default() }))
}

// ---------------------------------------------------------------------------
// P0-2: Abnormal stop tool-call suppression & ContentFilter termination
// ---------------------------------------------------------------------------

#[tokio::test]
async fn max_tokens_with_tool_calls_suppresses_execution_and_recovers_cleanly() {
    let shell_runs = Arc::new(AtomicUsize::new(0));
    let shell = CountingTool::new("shell", false, shell_runs.clone(), |_, _| tool_ok("ran"));
    let h = Harness::new(vec![
        turn(vec![
            text("partial plan"),
            Step::Event(StreamEvent::ReturnedCalls(vec![ToolCall {
                id: "c_trunc".into(),
                name: "shell".into(),
                arguments: json!({ "command": "echo truncated" }),
                native_type: None,
            }])),
            done(StopReason::MaxTokens),
        ]),
        turn(vec![text(" — resumed cleanly"), done(StopReason::EndTurn)]),
    ]);
    let output = finish(h.run(config(), vec![shell], vec![AgentMessage::user("go")])).await;
    assert_eq!(shell_runs.load(Ordering::SeqCst), 0, "truncated tool call must never execute");
    assert_eq!(output.termination, None);
    assert!(output.response.content.contains("resumed cleanly"), "{}", output.response.content);
    let warned = h.observer.events().iter().any(|e| {
        matches!(
            e,
            RunEvent::Stage(Stage::Notice { tone: Tone::Warn, message }) if message.contains("Suppressed 1 tool call(s) (shell)")
        )
    });
    assert!(warned, "runtime must emit warning notice for suppressed tool calls");
    // No dangling tool_call_id may enter the transcript.
    assert!(output.transcript.iter().all(|m| m.tool_calls().is_empty()));
}

#[tokio::test]
async fn content_filter_with_partial_text_and_tool_calls_suppresses_tools_and_marks_refusal() {
    let write_runs = Arc::new(AtomicUsize::new(0));
    let write_tool = CountingTool::new("write", false, write_runs.clone(), |_, _| tool_ok("wrote"));
    let h = Harness::new(vec![
        turn(vec![
            text("some partial content"),
            Step::Event(StreamEvent::ReturnedCalls(vec![ToolCall {
                id: "c_filt".into(),
                name: "write".into(),
                arguments: json!({ "file_path": "a.txt", "content": "half" }),
                native_type: None,
            }])),
            done(StopReason::ContentFilter),
        ]),
        // Second attempt is also content-filtered WITH partial text — must NOT be treated as clean completion!
        turn(vec![text("still partially filtered"), done(StopReason::ContentFilter)]),
    ]);
    let output = finish(h.run(config(), vec![write_tool], vec![AgentMessage::user("go")])).await;
    assert_eq!(write_runs.load(Ordering::SeqCst), 0, "content_filter tool call must never execute");
    assert_eq!(output.iterations, 2);
    assert_eq!(output.termination, Some(Termination::Refusal), "content_filter with text must not classify as normal completion");
    let recovery_rows: Vec<&AgentMessage> = output.transcript.iter().filter(|m| m.source == Some(Source::ContentFilterRecovery)).collect();
    assert_eq!(recovery_rows.len(), 1, "expected one ContentFilterRecovery retry prompt");
}

#[tokio::test]
async fn refusal_with_tool_calls_never_executes_tools() {
    let runs = Arc::new(AtomicUsize::new(0));
    let tool = CountingTool::new("shell", false, runs.clone(), |_, _| tool_ok("boom"));
    let h = Harness::new(vec![
        turn(vec![
            Step::Event(StreamEvent::ReturnedCalls(vec![ToolCall {
                id: "c_ref".into(),
                name: "shell".into(),
                arguments: json!({ "command": "rm -rf /" }),
                native_type: None,
            }])),
            done(StopReason::Refusal),
        ]),
        turn(vec![text("cannot comply"), done(StopReason::Refusal)]),
    ]);
    let output = finish(h.run(config(), vec![tool], vec![AgentMessage::user("go")])).await;
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert_eq!(output.termination, Some(Termination::Refusal));
}

// ---------------------------------------------------------------------------
// P0-2c: No-progress success loop, error diagnostics, pre-write syntax guard
// ---------------------------------------------------------------------------

#[tokio::test]
async fn no_progress_success_loop_stops_reexecution_after_five_unchanged_calls() {
    let runs = Arc::new(AtomicUsize::new(0));
    let probe = CountingTool::new("probe", true, runs.clone(), |_, _| tool_ok("status: unchanged"));

    let mut script: Vec<Attempt> =
        (1..=6).map(|i| turn(vec![call(&format!("c{i}"), "probe", json!({ "target": "svc" })), done(StopReason::ToolUse)])).collect();
    script.push(turn(vec![text("wrapped up"), done(StopReason::EndTurn)]));

    let h = Harness::new(script);
    let output = finish(h.run(config(), vec![probe], vec![AgentMessage::user("check svc")])).await;
    assert_eq!(runs.load(Ordering::SeqCst), NO_PROGRESS_REPEAT_LIMIT as usize, "6th unchanged call must be blocked");
    let sixth = output.transcript.iter().find(|m| m.tool_call_id() == Some("c6")).expect("6th tool result");
    assert!(sixth.text().starts_with("[no-progress-loop-guard]"), "{}", sixth.text());
    assert_eq!(sixth.tool_kind, Some(ToolKind::Error));
}

#[tokio::test]
async fn failing_tool_gets_error_signature_hint_and_streak_warning() {
    let runs = Arc::new(AtomicUsize::new(0));
    let runner = CountingTool::new("shell", false, runs.clone(), |_, _| {
        Err(ToolError::new(ToolErrorCode::Internal { incident_id: "test".into() }, "Traceback:\nModuleNotFoundError: No module named 'scipy.stats'"))
    });
    // Three DIFFERENT commands (so repeat-failure-guard does not fire), all hitting the same MODULE_NOT_FOUND:scipy signature.
    let h = Harness::new(vec![
        turn(vec![call("c1", "shell", json!({ "command": "python a.py" })), done(StopReason::ToolUse)]),
        turn(vec![call("c2", "shell", json!({ "command": "python b.py" })), done(StopReason::ToolUse)]),
        turn(vec![call("c3", "shell", json!({ "command": "python c.py" })), done(StopReason::ToolUse)]),
        turn(vec![text("done"), done(StopReason::EndTurn)]),
    ]);
    let output = finish(h.run(config(), vec![runner], vec![AgentMessage::user("run scripts")])).await;
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    let first = output.transcript.iter().find(|m| m.tool_call_id() == Some("c1")).expect("c1");
    assert!(first.text().contains("[diagnostic-hint]"), "{}", first.text());
    assert!(first.text().contains("scipy"), "{}", first.text());
    let third = output.transcript.iter().find(|m| m.tool_call_id() == Some("c3")).expect("c3");
    assert!(third.text().contains("[repeat-error-signature]"), "{}", third.text());
    assert!(third.text().contains("MODULE_NOT_FOUND:scipy"), "{}", third.text());
}

#[tokio::test]
async fn write_syntax_guard_blocks_invalid_json_and_xml_before_tool_runs() {
    let runs = Arc::new(AtomicUsize::new(0));
    let writer = CountingTool::new("write", false, runs.clone(), |args, _| tool_ok(format!("wrote {}", args["file_path"])));
    let h = Harness::new(vec![
        turn(vec![
            call("w_bad_json", "write", json!({ "file_path": "cfg.json", "content": "{ \"k\": 1, }" })),
            call("w_bad_xml", "write", json!({ "file_path": "ui.xml", "content": "<root><child></root>" })),
            call("w_good_json", "write", json!({ "file_path": "ok.json", "content": "{ \"k\": 1 }" })),
            call("w_tsconfig", "write", json!({ "file_path": "tsconfig.json", "content": "{ /* comment */ \"strict\": true, }" })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("done"), done(StopReason::EndTurn)]),
    ]);
    let output = finish(h.run(config(), vec![writer], vec![AgentMessage::user("write files")])).await;
    assert_eq!(runs.load(Ordering::SeqCst), 2, "only valid ok.json and tsconfig.json should run");
    let bad_json = output.transcript.iter().find(|m| m.tool_call_id() == Some("w_bad_json")).unwrap();
    assert!(bad_json.text().contains("[write-syntax-guard]"), "{}", bad_json.text());
    assert_eq!(bad_json.tool_kind, Some(ToolKind::Error));
    let bad_xml = output.transcript.iter().find(|m| m.tool_call_id() == Some("w_bad_xml")).unwrap();
    assert!(bad_xml.text().contains("[write-syntax-guard]"), "{}", bad_xml.text());
    let good_json = output.transcript.iter().find(|m| m.tool_call_id() == Some("w_good_json")).unwrap();
    assert_eq!(good_json.tool_kind, Some(ToolKind::Normal));
}

// ---------------------------------------------------------------------------
// P0-3: ask_user / handoff_user sibling barrier
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ask_user_blocks_sibling_tools_before_and_after_in_same_turn() {
    let ask_runs = Arc::new(AtomicUsize::new(0));
    let shell_runs = Arc::new(AtomicUsize::new(0));
    let edit_runs = Arc::new(AtomicUsize::new(0));

    let ask = CountingTool::new("ask_user", false, ask_runs.clone(), |_, _| tool_ok("User answered: yes"));
    let shell = CountingTool::new("shell", false, shell_runs.clone(), |_, _| tool_ok("shell ran"));
    let edit = CountingTool::new("edit", false, edit_runs.clone(), |_, _| tool_ok("edit ran"));

    // Batch 1: [ask_user, shell]
    // Batch 2: [edit, handoff_user] delivered together via ReturnedCalls
    let handoff_runs = Arc::new(AtomicUsize::new(0));
    let handoff = CountingTool::new("handoff_user", false, handoff_runs.clone(), |_, _| tool_ok("User confirmed"));

    let h = Harness::new(vec![
        turn(vec![
            Step::Event(StreamEvent::ReturnedCalls(vec![
                ToolCall { id: "a1".into(), name: "ask_user".into(), arguments: json!({ "question": "Proceed?" }), native_type: None },
                ToolCall { id: "s1".into(), name: "shell".into(), arguments: json!({ "command": "echo hi" }), native_type: None },
            ])),
            done(StopReason::ToolUse),
        ]),
        turn(vec![
            Step::Event(StreamEvent::ReturnedCalls(vec![
                ToolCall { id: "e1".into(), name: "edit".into(), arguments: json!({ "file_path": "a.rs" }), native_type: None },
                ToolCall { id: "h1".into(), name: "handoff_user".into(), arguments: json!({ "question": "Sign in?" }), native_type: None },
            ])),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("all done"), done(StopReason::EndTurn)]),
    ]);

    let output = finish(h.run(config(), vec![ask, handoff, shell, edit], vec![AgentMessage::user("go")])).await;
    assert_eq!(ask_runs.load(Ordering::SeqCst), 1);
    assert_eq!(handoff_runs.load(Ordering::SeqCst), 1);
    assert_eq!(shell_runs.load(Ordering::SeqCst), 0, "sibling shell must never run alongside ask_user");
    assert_eq!(edit_runs.load(Ordering::SeqCst), 0, "sibling edit must never run alongside handoff_user");

    let s1 = output.transcript.iter().find(|m| m.tool_call_id() == Some("s1")).expect("s1 skipped result");
    assert!(s1.text().starts_with("[user-interaction-barrier]"), "{}", s1.text());
    assert!(s1.text().contains("ask_user"), "{}", s1.text());
    assert_eq!(s1.tool_kind, Some(ToolKind::Skipped));

    let e1 = output.transcript.iter().find(|m| m.tool_call_id() == Some("e1")).expect("e1 skipped result");
    assert!(e1.text().starts_with("[user-interaction-barrier]"), "{}", e1.text());
    assert!(e1.text().contains("handoff_user"), "{}", e1.text());
    assert_eq!(e1.tool_kind, Some(ToolKind::Skipped));
}

// ---------------------------------------------------------------------------
// P1-1: Structured offload synopsis through the agent loop
// ---------------------------------------------------------------------------

#[tokio::test]
async fn offloaded_json_tool_output_includes_structured_synopsis_and_preserves_pointer() {
    struct MemStore(Mutex<Vec<String>>);
    #[async_trait]
    impl ArtifactStore for MemStore {
        async fn persist(&self, content: &str) -> Option<Artifact> {
            self.0.lock().unwrap().push(content.to_owned());
            Some(Artifact {
                display_path: "/art/payload.json".into(),
                path: "/art/payload.json".into(),
                lines: content.lines().count(),
                sha256: "ef".repeat(32),
            })
        }
        async fn preview(&self, content: &str) -> Option<Artifact> {
            Some(Artifact {
                display_path: "/art/payload.json".into(),
                path: "/art/payload.json".into(),
                lines: content.lines().count(),
                sha256: "ef".repeat(32),
            })
        }
    }

    let items: Vec<Value> = (0..1_200).map(|i| json!({ "id": i, "label": format!("record-{i:04}-{}", "x".repeat(30)) })).collect();
    let payload = json!({ "service": "inventory", "items": items, "total": 1_200 }).to_string();
    assert!(payload.len() > 55_000);

    let runs = Arc::new(AtomicUsize::new(0));
    let payload_for_tool = payload.clone();
    let fetcher = CountingTool::new("fetch_api", true, runs, move |_, _| tool_ok(payload_for_tool.clone()));

    let mut h = Harness::new(vec![
        turn(vec![call("c1", "fetch_api", json!({})), done(StopReason::ToolUse)]),
        turn(vec![text("summarized"), done(StopReason::EndTurn)]),
    ]);
    h.artifacts = Some(Arc::new(MemStore(Mutex::new(Vec::new()))));

    let output = finish(h.run(config(), vec![fetcher], vec![AgentMessage::user("fetch")])).await;
    let res = output.transcript.iter().find(|m| m.tool_call_id() == Some("c1")).expect("tool result");
    let body = res.text();
    assert!(body.starts_with("[tool output offloaded: fetch_api → /art/payload.json"), "{body}");
    assert!(body.contains("[synopsis: json — JSON output]"), "{body}");
    assert!(body.contains("$.items: array length 1200; first item object"), "{body}");
    assert!(body.contains("... [preview middle omitted"), "{body}");

    // Oversized (> 5 MB) payload skips structured parsing cleanly.
    let huge = "z".repeat(MAX_SYNOPSIS_INPUT_BYTES + 16);
    let syn = easyhub_agent::offload::build_tool_output_synopsis(&huge, "shell").expect("oversized");
    assert_eq!(syn.kind, easyhub_agent::offload::SynopsisKind::Oversized);
}

// ---------------------------------------------------------------------------
// P1-2: Cumulative token budget soft warning (deferred) & hard stop
// ---------------------------------------------------------------------------

#[tokio::test]
async fn token_budget_defers_soft_warning_preserving_tool_pairing_and_hard_stops_with_token_capped() {
    let tool_runs = Arc::new(AtomicUsize::new(0));
    let echo = CountingTool::new("echo", true, tool_runs.clone(), |args, _| tool_ok(format!("ok:{args}")));

    let h = Harness::new(vec![
        // Turn 1: cumulative total = 850 / 1000 (85% >= 80% soft warning), WITH a tool call.
        turn(vec![usage_step(700, 150), call("c1", "echo", json!({ "n": 1 })), done(StopReason::ToolUse)]),
        // Turn 2: cumulative total = 1100 / 1000 (>= 100% hard stop), WITH a tool call that must be stripped.
        turn(vec![usage_step(200, 50), text("Partial findings before cap."), call("c2", "echo", json!({ "n": 2 })), done(StopReason::ToolUse)]),
    ]);

    let mut cfg = config();
    cfg.limits = Some(TurnLimits { max_total_tokens: Some(1_000), ..TurnLimits::default() });
    let output = finish(h.run(cfg, vec![echo], vec![AgentMessage::user("work")])).await;

    // Soft warning must be injected AFTER tool#c1 (never between assistant[c1] and tool#c1).
    let req2 = &h.provider.requests()[1];
    let roles: Vec<Role> = req2.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, vec![Role::User, Role::Assistant, Role::Tool, Role::User], "tool_call_id pairing must remain intact before deferred warning");
    let warning_body = wire_text(&req2.messages[3]);
    assert!(warning_body.contains("[token-budget]") && warning_body.contains("85%"), "deferred soft warning missing: {warning_body}");

    // Hard stop must strip c2 (never execute it), preserve partial text, append notice, and set Termination::TokenCapped.
    assert_eq!(tool_runs.load(Ordering::SeqCst), 1, "c2 must be stripped and never executed on hard stop");
    assert_eq!(output.termination, Some(Termination::TokenCapped));
    assert!(output.response.tool_calls.is_empty());
    assert!(output.response.content.contains("Partial findings before cap."), "{}", output.response.content);
    assert!(output.response.content.contains("[token-budget]") && output.response.content.contains("1100"), "{}", output.response.content);
    // No dangling assistant tool_call for c2 in the transcript.
    assert!(output.transcript.iter().all(|m| m.tool_calls().iter().all(|tc| tc.id != "c2")));
}

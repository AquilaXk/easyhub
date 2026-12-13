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

type ToolReply = Box<dyn Fn(&Value, usize) -> ToolOutcome + Send + Sync>;

struct CountingTool {
    spec: ToolSpec,
    runs: Arc<AtomicUsize>,
    reply: ToolReply,
}

impl CountingTool {
    fn arc(name: &str, read_only: bool, runs: Arc<AtomicUsize>, reply: impl Fn(&Value, usize) -> ToolOutcome + Send + Sync + 'static) -> Arc<dyn Tool> {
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
    let shell = CountingTool::arc("shell", false, shell_runs.clone(), |_, _| tool_ok("ran"));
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
    let write_tool = CountingTool::arc("write", false, write_runs.clone(), |_, _| tool_ok("wrote"));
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
    let tool = CountingTool::arc("shell", false, runs.clone(), |_, _| tool_ok("boom"));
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
    let probe = CountingTool::arc("probe", true, runs.clone(), |_, _| tool_ok("status: unchanged"));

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
    let runner = CountingTool::arc("shell", false, runs.clone(), |_, _| {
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
    let writer = CountingTool::arc("write", false, runs.clone(), |args, _| tool_ok(format!("wrote {}", args["file_path"])));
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

    let ask = CountingTool::arc("ask_user", false, ask_runs.clone(), |_, _| tool_ok("User answered: yes"));
    let shell = CountingTool::arc("shell", false, shell_runs.clone(), |_, _| tool_ok("shell ran"));
    let edit = CountingTool::arc("edit", false, edit_runs.clone(), |_, _| tool_ok("edit ran"));

    // Batch 1: [ask_user, shell]
    // Batch 2: [edit, handoff_user] delivered together via ReturnedCalls
    let handoff_runs = Arc::new(AtomicUsize::new(0));
    let handoff = CountingTool::arc("handoff_user", false, handoff_runs.clone(), |_, _| tool_ok("User confirmed"));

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
    let fetcher = CountingTool::arc("fetch_api", true, runs, move |_, _| tool_ok(payload_for_tool.clone()));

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
    let echo = CountingTool::arc("echo", true, tool_runs.clone(), |args, _| tool_ok(format!("ok:{args}")));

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

#[tokio::test]
async fn edit_and_write_alias_syntax_guard_end_to_end_with_file_service() {
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::fs::FileService;
    use easyhub_core_api::domain::fs::WritePrecondition;
    use easyhub_core_api::domain::fs::WriteRequest;

    let cwd = AbsPath::new(std::env::temp_dir().join("easyhub-loop-safety-work")).expect("abs cwd");
    let files = Arc::new(MockFileService::default());
    let tokens = easyhub_rt::testing::tokens();

    let seed = |rel: &str, body: &str| {
        let abs = AbsPath::new(cwd.as_path().join(rel)).expect("abs file");
        let files = files.clone();
        let lane = tokens.durability_io;
        let bytes = body.as_bytes().to_vec();
        async move {
            files.write(lane, WriteRequest { path: abs, content: bytes, precondition: WritePrecondition::Unconditional }).await.unwrap();
        }
    };
    seed("valid.json", "{\"a\": 1, \"b\": 1}").await;
    seed("already_broken.json", "{\"a\": 1,}").await;
    seed("expand.json", &format!("\"{}\"", "a".repeat(20_000))).await;

    let edit_runs = Arc::new(AtomicUsize::new(0));
    let write_runs = Arc::new(AtomicUsize::new(0));
    let edit_tool = CountingTool::arc("edit", false, edit_runs.clone(), |args, _| tool_ok(format!("edited {}", args["file_path"])));
    let write_tool = CountingTool::arc("write", false, write_runs.clone(), |args, _| tool_ok(format!("wrote {}", args["file_path"])));

    let mut h = Harness::new(vec![
        turn(vec![
            // 1. Valid JSON -> broken single edit: BLOCKED.
            call("e_bad", "edit", json!({ "file_path": "valid.json", "old_string": "\"a\": 1", "new_string": "\"a\": 1," })),
            // 2. Valid JSON -> broken replace_all using string "true": BLOCKED.
            call("e_bad_all", "edit", json!({ "file_path": "valid.json", "old_string": "1", "new_string": "1,", "replace_all": "true" })),
            // 3. Missing JSON -> edit creation (old_string == "") with broken JSON: BLOCKED.
            call("e_create_bad", "edit", json!({ "file_path": "new_bad.json", "old_string": "", "new_string": "{\"unclosed\": 1" })),
            // 4. Already-broken JSON -> partial edit: ALLOWED so the model can repair it incrementally.
            call("e_repair", "edit", json!({ "file_path": "already_broken.json", "old_string": "\"a\": 1,", "new_string": "\"a\": 2," })),
            // 5. Amplification DoS (20k 'a's * 200 bytes = 4 MB > 2 MiB cap): skipped safely without OOM and passes through.
            call("e_amp", "edit", json!({ "file_path": "expand.json", "old_string": "a", "new_string": "b".repeat(200), "replace_all": true })),
            // 6. Write using `contents` / `file_text` keys (WriteTool aliases): BLOCKED on invalid JSON.
            call("w_contents_bad", "write", json!({ "path": "c.json", "contents": "{\"bad\": }" })),
            call("w_file_text_bad", "write", json!({ "file_path": "d.json", "file_text": "{\"bad\": }" })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("done"), done(StopReason::EndTurn)]),
    ]);
    h.sandbox = Some((cwd, files));

    let output = finish(h.run(config(), vec![edit_tool, write_tool], vec![AgentMessage::user("edit json")])).await;
    assert_eq!(edit_runs.load(Ordering::SeqCst), 2, "only e_repair and e_amp should execute");
    assert_eq!(write_runs.load(Ordering::SeqCst), 0, "both invalid alias writes must be blocked");

    for blocked_id in ["e_bad", "e_bad_all", "e_create_bad", "w_contents_bad", "w_file_text_bad"] {
        let msg = output.transcript.iter().find(|m| m.tool_call_id() == Some(blocked_id)).expect(blocked_id);
        assert!(msg.text().contains("[write-syntax-guard]"), "{blocked_id}: {}", msg.text());
        assert_eq!(msg.tool_kind, Some(ToolKind::Error), "{blocked_id}");
    }
    for allowed_id in ["e_repair", "e_amp"] {
        let msg = output.transcript.iter().find(|m| m.tool_call_id() == Some(allowed_id)).expect(allowed_id);
        assert_eq!(msg.tool_kind, Some(ToolKind::Normal), "{allowed_id}: {}", msg.text());
    }
}

#[tokio::test]
async fn ask_user_streaming_start_and_done_prevent_eager_sibling_execution() {
    let ask_runs = Arc::new(AtomicUsize::new(0));
    let shell_runs = Arc::new(AtomicUsize::new(0));
    let ask = CountingTool::arc("ask_user", false, ask_runs.clone(), |_, _| tool_ok("User answered: yes"));
    let shell = CountingTool::arc("shell", false, shell_runs.clone(), |_, _| tool_ok("shell ran"));

    let h = Harness::new(vec![
        // Turn 1: streamed ToolCallDone(ask_user) followed by ToolCallDone(shell).
        turn(vec![
            call("a1", "ask_user", json!({ "question": "Confirm?" })),
            call("s1", "shell", json!({ "command": "echo first" })),
            done(StopReason::ToolUse),
        ]),
        // Turn 2: ToolCallStart(shell), then ToolCallStart(ask_user) BEFORE ToolCallDone(shell).
        turn(vec![
            Step::Event(StreamEvent::ToolCallStart { id: "s2".into(), name: "shell".into() }),
            Step::Event(StreamEvent::ToolCallStart { id: "a2".into(), name: "ask_user".into() }),
            call("s2", "shell", json!({ "command": "echo second" })),
            call("a2", "ask_user", json!({ "question": "Confirm again?" })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("done"), done(StopReason::EndTurn)]),
    ]);

    let output = finish(h.run(config(), vec![ask, shell], vec![AgentMessage::user("go")])).await;
    assert_eq!(ask_runs.load(Ordering::SeqCst), 2);
    assert_eq!(shell_runs.load(Ordering::SeqCst), 0, "streaming ask_user must prevent eager sibling shell execution");
    for skipped_id in ["s1", "s2"] {
        let msg = output.transcript.iter().find(|m| m.tool_call_id() == Some(skipped_id)).expect(skipped_id);
        assert!(msg.text().starts_with("[user-interaction-barrier]"), "{skipped_id}: {}", msg.text());
        assert_eq!(msg.tool_kind, Some(ToolKind::Skipped), "{skipped_id}");
    }
}

#[tokio::test]
async fn run_records_deterministic_tool_receipts_and_verifies_citations() {
    let read_runs = Arc::new(AtomicUsize::new(0));
    let fail_runs = Arc::new(AtomicUsize::new(0));
    let read_tool = CountingTool::arc("read", true, read_runs.clone(), |_, _| tool_ok("verified payload"));
    let fail_tool = CountingTool::arc("shell", false, fail_runs.clone(), |_, _| {
        Err(ToolError::new(ToolErrorCode::Internal { incident_id: "test".into() }, "exit status 1"))
    });

    let h = Harness::new(vec![
        turn(vec![call("tc_ok", "read", json!({ "path": "Cargo.toml" })), call("tc_err", "shell", json!({ "command": "false" })), done(StopReason::ToolUse)]),
        turn(vec![text("Observed [r1] succeeded and [r2] failed."), done(StopReason::EndTurn)]),
    ]);

    let output = finish(h.run(config(), vec![read_tool, fail_tool], vec![AgentMessage::user("check")])).await;
    assert_eq!(output.receipts.len(), 2, "expected 2 receipts, got {:?}", output.receipts);
    assert_eq!(output.receipts[0].id, "r1");
    assert_eq!(output.receipts[0].tool_call_id, "tc_ok");
    assert_eq!(output.receipts[0].tool_name, "read");
    assert_eq!(output.receipts[0].status, easyhub_tools::orch::receipts::ReceiptStatus::Success);
    assert_eq!(output.receipts[0].output_bytes, "verified payload".len());
    assert_eq!(output.receipts[0].args_sha256.len(), easyhub_tools::orch::receipts::RECEIPT_HASH_LEN);
    assert_eq!(output.receipts[0].output_sha256.len(), easyhub_tools::orch::receipts::RECEIPT_HASH_LEN);

    assert_eq!(output.receipts[1].id, "r2");
    assert_eq!(output.receipts[1].tool_call_id, "tc_err");
    assert_eq!(output.receipts[1].tool_name, "shell");
    assert_eq!(output.receipts[1].status, easyhub_tools::orch::receipts::ReceiptStatus::Error);

    let verification = easyhub_tools::orch::receipts::verify_receipt_citations("Observed [r1] succeeded and [r2] failed.", &output.receipts);
    assert!(!verification.citation_resolved, "citing an errored receipt must not resolve cleanly");
    assert_eq!(verification.resolved, vec!["r1".to_owned()]);
    assert_eq!(verification.failed.len(), 1);
    assert_eq!(verification.failed[0].id, "r2");
    assert!(verification.unknown.is_empty());
    assert_eq!(output.recorded_commands.len(), 1);
    assert_eq!(output.recorded_commands[0].command, "false");
}

#[tokio::test]
async fn agent_batch_with_cyclic_depends_on_is_rejected_fail_closed() {
    let spawn_runs = Arc::new(AtomicUsize::new(0));
    let agent_tool = CountingTool::arc("agent", false, spawn_runs.clone(), |_, _| tool_ok("spawned"));

    let h = Harness::new(vec![
        turn(vec![
            call("a1", "agent", json!({ "type": "spawn", "tag": "alpha", "depends_on": ["beta"] })),
            call("a2", "agent", json!({ "type": "spawn", "tag": "beta", "depends_on": ["alpha"] })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("Handled cycle."), done(StopReason::EndTurn)]),
    ]);

    let output = finish(h.run(config(), vec![agent_tool], vec![AgentMessage::user("delegate")])).await;
    assert_eq!(spawn_runs.load(Ordering::SeqCst), 0, "cyclic agent spawn batch must not launch any worker");
    for id in ["a1", "a2"] {
        let msg = output.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert!(msg.text().contains("[agent-batch-dag]") && msg.text().contains("cycle"), "{id}: {}", msg.text());
        assert_eq!(msg.tool_kind, Some(ToolKind::Error), "{id}");
    }
}

#[tokio::test]
async fn agent_batch_dag_filters_type_spawn_collects_mixed_errors_and_defers_streaming_eager() {
    // 1. Non-spawn operations (`status`/`read`) must NOT be treated as `spawn` nodes.
    let runs_ok = Arc::new(AtomicUsize::new(0));
    let agent_ok = CountingTool::arc("agent", false, runs_ok.clone(), |_, _| tool_ok("ok"));
    let h_ok = Harness::new(vec![
        turn(vec![
            call("st1", "agent", json!({ "type": "status", "tag": "alpha" })),
            call("rd1", "agent", json!({ "type": "read", "tag": "alpha" })),
            call("sp1", "agent", json!({ "type": "spawn", "tag": "alpha" })),
            call("sp2", "agent", json!({ "type": "spawn", "tag": "beta", "depends_on": ["alpha"] })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("Done."), done(StopReason::EndTurn)]),
    ]);
    let out_ok = finish(h_ok.run(config(), vec![agent_ok], vec![AgentMessage::user("status and spawn")])).await;
    assert_eq!(runs_ok.load(Ordering::SeqCst), 4, "valid non-spawn + acyclic spawn calls must all execute");
    for id in ["st1", "rd1", "sp1", "sp2"] {
        let msg = out_ok.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert_ne!(msg.tool_kind, Some(ToolKind::Error), "{id}: {}", msg.text());
    }

    // 2. Malformed `depends_on` on one spawn must not bypass cycle detection on siblings; entire batch fails closed.
    let runs_mixed = Arc::new(AtomicUsize::new(0));
    let agent_mixed = CountingTool::arc("agent", false, runs_mixed.clone(), |_, _| tool_ok("spawned"));
    let h_mixed = Harness::new(vec![
        turn(vec![
            call("bad", "agent", json!({ "type": "spawn", "tag": "gamma", "depends_on": 123 })),
            call("c1", "agent", json!({ "type": "spawn", "tag": "alpha", "depends_on": ["beta"] })),
            call("c2", "agent", json!({ "type": "spawn", "tag": "beta", "depends_on": ["alpha"] })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("Rejected mixed."), done(StopReason::EndTurn)]),
    ]);
    let out_mixed = finish(h_mixed.run(config(), vec![agent_mixed], vec![AgentMessage::user("mixed")])).await;
    assert_eq!(runs_mixed.load(Ordering::SeqCst), 0, "mixed malformed + cyclic spawn batch must launch 0 workers");
    let bad_msg = out_mixed.transcript.iter().find(|m| m.tool_call_id() == Some("bad")).expect("bad");
    assert!(bad_msg.text().contains("depends_on must be an array") && bad_msg.text().contains("cycle"), "bad: {}", bad_msg.text());
    for id in ["c1", "c2"] {
        let msg = out_mixed.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert!(msg.text().contains("cycle"), "{id}: {}", msg.text());
    }

    // 3. Streaming eager guard: a leading valid-looking spawn (`a1`) followed by a later duplicate/invalid
    //    spawn (`a2`) in the same streamed turn must NOT execute eagerly before the batch closes.
    let runs_stream = Arc::new(AtomicUsize::new(0));
    let agent_stream = CountingTool::arc("agent", false, runs_stream.clone(), |_, _| tool_ok("spawned"));
    let h_stream = Harness::new(vec![
        turn(vec![
            call("a1", "agent", json!({ "type": "spawn", "tag": "alpha" })),
            call("a2", "agent", json!({ "type": "spawn", "tag": "alpha", "depends_on": ["missing"] })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("Blocked eager."), done(StopReason::EndTurn)]),
    ]);
    let out_stream = finish(h_stream.run(config(), vec![agent_stream], vec![AgentMessage::user("stream")])).await;
    assert_eq!(runs_stream.load(Ordering::SeqCst), 0, "leading spawn must not launch eagerly before full DAG validation");
    for id in ["a1", "a2"] {
        let msg = out_stream.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert!(msg.text().contains("[agent-batch-dag]"), "{id}: {}", msg.text());
        assert_eq!(msg.tool_kind, Some(ToolKind::Error), "{id}");
    }
}

#[tokio::test]
async fn agent_batch_reorders_reversed_dag_spawns_and_allows_cross_turn_depends_on() {
    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let runs = Arc::new(AtomicUsize::new(0));
    let log_agent = order.clone();
    let agent_tool = CountingTool::arc("agent", false, runs.clone(), move |args, _| {
        let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or_default().to_owned();
        log_agent.lock().unwrap().push(format!("spawn:{tag}"));
        tool_ok(&format!("spawned {tag}"))
    });
    let shell_runs = Arc::new(AtomicUsize::new(0));
    let log_shell = order.clone();
    let shell_tool = CountingTool::arc("shell", false, shell_runs.clone(), move |_, _| {
        log_shell.lock().unwrap().push("shell".to_owned());
        tool_ok("shell ok")
    });

    // Turn 1 emits spawns in reverse topological order with an interleaved shell call;
    // Turn 2 references a tag (`wave-c`) from Turn 1 via external `depends_on`.
    let h = Harness::new(vec![
        turn(vec![
            call("c0", "agent", json!({ "type": "spawn", "tag": "wave-c", "depends_on": ["wave-b"] })),
            call("sh", "shell", json!({ "command": "echo hi" })),
            call("c1", "agent", json!({ "type": "spawn", "tag": "wave-b", "depends_on": ["wave-a"] })),
            call("c2", "agent", json!({ "type": "spawn", "tag": "wave-a" })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![call("c3", "agent", json!({ "type": "spawn", "tag": "wave-d", "depends_on": ["wave-c"] })), done(StopReason::ToolUse)]),
        turn(vec![text("All waves dispatched."), done(StopReason::EndTurn)]),
    ]);

    let out = finish(h.run(config(), vec![agent_tool, shell_tool], vec![AgentMessage::user("run waves")])).await;
    assert_eq!(runs.load(Ordering::SeqCst), 4);
    assert_eq!(shell_runs.load(Ordering::SeqCst), 1);
    assert_eq!(*order.lock().unwrap(), vec!["spawn:wave-a", "spawn:wave-b", "spawn:wave-c", "shell", "spawn:wave-d"]);
    for id in ["c0", "sh", "c1", "c2", "c3"] {
        let msg = out.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert_ne!(msg.tool_kind, Some(ToolKind::Error), "{id}: {}", msg.text());
    }
}

#[tokio::test]
async fn agent_batch_aborts_downstream_spawns_fail_closed_when_intra_batch_upstream_fails_or_hits_budget() {
    // 1. Intra-batch upstream failure (`wave-a` fails) cascades fail-closed across reversed `wave-c -> wave-b -> wave-a`
    //    so neither `wave-b` nor `wave-c` executes.
    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let runs = Arc::new(AtomicUsize::new(0));
    let log = order.clone();
    let agent_tool = CountingTool::arc("agent", false, runs.clone(), move |args, _| {
        let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or_default().to_owned();
        log.lock().unwrap().push(tag.clone());
        if tag == "wave-a" {
            Err(ToolError::new(ToolErrorCode::Internal { incident_id: "test".into() }, "upstream spawn failed"))
        } else {
            tool_ok(&format!("spawned {tag}"))
        }
    });

    let h_fail = Harness::new(vec![
        turn(vec![
            call("c0", "agent", json!({ "type": "spawn", "tag": "wave-c", "depends_on": ["wave-b"] })),
            call("c1", "agent", json!({ "type": "spawn", "tag": "wave-b", "depends_on": ["wave-a"] })),
            call("c2", "agent", json!({ "type": "spawn", "tag": "wave-a" })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("Handled batch failure."), done(StopReason::EndTurn)]),
    ]);
    let out_fail = finish(h_fail.run(config(), vec![agent_tool], vec![AgentMessage::user("cascade fail")])).await;
    assert_eq!(runs.load(Ordering::SeqCst), 1, "only wave-a may execute when it fails");
    assert_eq!(*order.lock().unwrap(), vec!["wave-a"]);
    for id in ["c0", "c1"] {
        let msg = out_fail.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert_eq!(msg.tool_kind, Some(ToolKind::Error), "{id}");
        assert!(msg.text().contains("[agent-batch-dag]"), "{id}: {}", msg.text());
    }

    // 2. Budget cap (`max_tool_calls = 2`) cuts off later-emitted upstream `wave-a` (index 2):
    //    reversed dependents `wave-c` (index 0) and `wave-b` (index 1) must abort fail-closed without executing.
    let cap_runs = Arc::new(AtomicUsize::new(0));
    let cap_tool = CountingTool::arc("agent", false, cap_runs.clone(), |_, _| tool_ok("spawned"));
    let mut cfg = config();
    cfg.limits = Some(TurnLimits { max_tool_calls: Some(2), ..TurnLimits::default() });
    let h_cap = Harness::new(vec![
        turn(vec![
            call("b0", "agent", json!({ "type": "spawn", "tag": "wave-c", "depends_on": ["wave-b"] })),
            call("b1", "agent", json!({ "type": "spawn", "tag": "wave-b", "depends_on": ["wave-a"] })),
            call("b2", "agent", json!({ "type": "spawn", "tag": "wave-a" })),
            done(StopReason::ToolUse),
        ]),
        turn(vec![text("Budget reached."), done(StopReason::EndTurn)]),
    ]);
    let out_cap = finish(h_cap.run(cfg, vec![cap_tool], vec![AgentMessage::user("budget cap")])).await;
    assert_eq!(cap_runs.load(Ordering::SeqCst), 0, "dependents must not execute when upstream is refused by tool budget");
    for id in ["b0", "b1"] {
        let msg = out_cap.transcript.iter().find(|m| m.tool_call_id() == Some(id)).expect(id);
        assert_eq!(msg.tool_kind, Some(ToolKind::Error), "{id}");
        assert!(msg.text().contains("[agent-batch-dag]"), "{id}: {}", msg.text());
    }
}

#[tokio::test]
async fn recorded_shell_command_preserves_head_and_tail_for_large_test_output() {
    let shell_runs = Arc::new(AtomicUsize::new(0));
    let huge_output = format!("HEAD-BANNER\n{}\ntest result: ok. 9 passed; 0 failed; 0 ignored\n", "log line padding\n".repeat(5000));
    assert!(huge_output.len() > 64 * 1024);
    let payload = huge_output.clone();
    let shell_tool = CountingTool::arc("shell", false, shell_runs.clone(), move |_, _| tool_ok(&payload));

    let h = Harness::new(vec![
        turn(vec![call("sh1", "shell", json!({ "command": "cargo test -p big" })), done(StopReason::ToolUse)]),
        turn(vec![text("Tests passed [r1]."), done(StopReason::EndTurn)]),
    ]);
    let output = finish(h.run(config(), vec![shell_tool], vec![AgentMessage::user("run big tests")])).await;
    assert_eq!(output.recorded_commands.len(), 1);
    let recorded = &output.recorded_commands[0];
    assert!(recorded.output.len() <= 64 * 1024, "output must remain bounded <= 64 KiB, got {}", recorded.output.len());
    assert!(recorded.output.contains("HEAD-BANNER"), "head must be preserved");
    assert!(recorded.output.contains("9 passed; 0 failed"), "trailing test summary must be preserved");

    let dir = easyhub_testkit::target_tmpdir();
    let verdict = easyhub_tools::orch::acceptance::check_acceptance_criteria(
        &easyhub_fsio::Unlaned,
        &dir,
        &["tests_passed:cargo test -p big".to_owned()],
        &output.recorded_commands,
    );
    assert!(verdict.all_hold, "trailing test summary must satisfy tests_passed criterion: {verdict:?}");
}

#[tokio::test]
async fn turn_runner_attaches_receipt_and_acceptance_verdicts_on_completion() {
    use easyhub_agent::agent_tool::board::JobBoard;
    use easyhub_agent::agent_tool::board::JobMeta;
    use easyhub_agent::agent_tool::board::JobOwner;
    use easyhub_agent::agent_tool::board::NewJob;
    use easyhub_agent::agent_tool::flow::early::EarlyNotice;
    use easyhub_agent::agent_tool::flow::notify::NotifyContext;
    use easyhub_agent::agent_tool::flow::reconcile::JobHandle;
    use easyhub_agent::agent_tool::flow::seams::AssistantText;
    use easyhub_agent::agent_tool::flow::seams::OwnerNotify;
    use easyhub_agent::agent_tool::flow::seams::ReviewHandle;
    use easyhub_agent::agent_tool::flow::seams::SubagentEvents;
    use easyhub_agent::agent_tool::flow::seams::TurnError;
    use easyhub_agent::agent_tool::flow::seams::TurnKind;
    use easyhub_agent::agent_tool::flow::seams::TurnRequest;
    use easyhub_agent::agent_tool::flow::seams::TurnResult;
    use easyhub_agent::agent_tool::flow::seams::TurnReviews;
    use easyhub_agent::agent_tool::flow::seams::TurnSessions;
    use easyhub_agent::agent_tool::flow::seams::WorkerInbox;
    use easyhub_agent::agent_tool::flow::turn::TurnPlan;
    use easyhub_agent::agent_tool::flow::turn::TurnRunner;
    use easyhub_agent::agent_tool::flow::worker_turns::Claim;
    use easyhub_agent::agent_tool::flow::worker_turns::TurnOwner;
    use easyhub_agent::env::Clock;
    use easyhub_tools::exec::TaskNotifier;
    use easyhub_tools::orch::acceptance::AcceptanceVerdict;
    use easyhub_tools::orch::acceptance::RecordedCommand;
    use easyhub_tools::orch::acceptance::check_acceptance_criteria;
    use easyhub_tools::orch::agent::TaskResult;
    use easyhub_tools::orch::receipts::ReceiptLedger;
    use easyhub_tools::orch::receipts::ReceiptStatus;

    struct VerifyingSessions {
        result: TurnResult,
        job_for_hook_check: Arc<JobHandle>,
        status_after_terminal_hook: Arc<std::sync::Mutex<Option<String>>>,
    }

    #[async_trait]
    impl TurnSessions for VerifyingSessions {
        async fn message_count(&self, _session_id: &str) -> usize {
            0
        }
        async fn assistant_texts(&self, _session_id: &str, _start: usize) -> Vec<AssistantText> {
            Vec::new()
        }
        fn not_done_report(&self, _session_id: &str) -> String {
            String::new()
        }
        async fn run_turn(&self, request: TurnRequest) -> Result<TurnResult, TurnError> {
            // Simulate production session behavior: invoke `on_terminal_result` before returning.
            if let Some(hook) = &request.hooks.on_terminal_result {
                hook(&self.result);
            }
            *self.status_after_terminal_hook.lock().unwrap() = self.job_for_hook_check.status();
            Ok(self.result.clone())
        }
        fn unload_runtime(&self, _session_id: &str, _reason: &str) {}
        async fn check_acceptance(&self, cwd: &str, criteria: &[String], recorded_commands: &[RecordedCommand]) -> Option<AcceptanceVerdict> {
            Some(check_acceptance_criteria(&easyhub_fsio::Unlaned, std::path::Path::new(cwd), criteria, recorded_commands))
        }
    }

    struct NoOwner;
    impl TurnOwner for NoOwner {
        fn claim(&self, _session_id: &str, _job: Option<Arc<JobHandle>>) -> Claim {
            Claim::custom("sub-1".into(), Box::new(|_| {}))
        }
        fn observe(&self, _session_id: &str) -> bool {
            true
        }
    }
    struct NoReview;
    impl ReviewHandle for NoReview {
        fn complete(&self, _patches: Vec<String>) {}
    }
    struct NoReviews;
    impl TurnReviews for NoReviews {
        fn begin(&self, _: &str, _: &str, _: &str, _: &str) -> Box<dyn ReviewHandle> {
            Box::new(NoReview)
        }
    }
    struct NoEvents;
    impl SubagentEvents for NoEvents {
        fn start(&self, _: &str, _: &str, _: &str) {}
        fn stop(&self, _: &str, _: &str, _: &str, _: &str) {}
    }
    struct NoInbox;
    impl WorkerInbox for NoInbox {
        fn enqueue_completion(&self, _: &str, _: &str, _: &Value) -> bool {
            false
        }
    }
    struct CountingOwnerNotify(Arc<AtomicUsize>);
    impl OwnerNotify for CountingOwnerNotify {
        fn notify(&self, _: &str, _: &str, _: &Value) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            true
        }
    }
    struct CountingTaskNotifier {
        count: Arc<AtomicUsize>,
        notified: Arc<tokio::sync::Notify>,
    }
    #[async_trait]
    impl TaskNotifier for CountingTaskNotifier {
        async fn finished(&self, _session_id: &easyhub_protocol::ThreadId, _surface: &str, _task_id: &str, _status: &str, _text: String) {
            self.count.fetch_add(1, Ordering::SeqCst);
            self.notified.notify_one();
        }
    }
    struct FixedClock;
    impl Clock for FixedClock {
        fn now_ms(&self) -> i64 {
            1_700_000_000_000
        }
    }

    struct ScratchDir(std::path::PathBuf);
    impl Drop for ScratchDir {
        fn drop(&mut self) {
            easyhub_testkit::remove_dir_all(&self.0);
        }
    }
    let dir = ScratchDir(easyhub_testkit::target_tmpdir().join(format!("turn-runner-verify-{}", std::process::id())));
    easyhub_testkit::create_dir_all(&dir.0);
    easyhub_testkit::write(dir.0.join("deliverable.json"), r#"{"status": "ready"}"#);

    let mut ledger = ReceiptLedger::new();
    ledger.record("c1", "write", ReceiptStatus::Success, &json!({"path": "deliverable.json"}), "ok", 10);
    let result = TurnResult {
        content: "Created deliverable [r1 write].".into(),
        iterations: 1,
        tool_calls_total: 1,
        receipts: ledger.into_vec(),
        recorded_commands: vec![RecordedCommand {
            command: "cargo test -p demo".into(),
            status: ReceiptStatus::Success,
            output: "test result: ok. 3 passed; 0 failed".into(),
        }],
        ..TurnResult::default()
    };

    let _tokens = easyhub_rt::testing::tokens();
    let board_notifies = Arc::new(AtomicUsize::new(0));
    let board_notify_done = Arc::new(tokio::sync::Notify::new());
    let early_notifies = Arc::new(AtomicUsize::new(0));
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let board = JobBoard::new(clock.clone(), Some(Arc::new(CountingTaskNotifier { count: board_notifies.clone(), notified: board_notify_done.clone() })), None);
    let task_id = board
        .register(NewJob {
            operation: "spawn".into(),
            label: Some("v1".into()),
            owner: JobOwner { caller_session_id: Some("lead".into()), owner_session_id: Some("lead".into()), host_pid: None },
            meta: JobMeta { session_id: Some("sess_v1".into()), tag: Some("v1".into()), agent: Some("worker".into()), ..JobMeta::default() },
            ..NewJob::default()
        })
        .expect("register job");
    let job = Arc::new(JobHandle::new(board, task_id, "spawn".into(), None));
    let status_after_terminal_hook = Arc::new(std::sync::Mutex::new(None));

    let runner = TurnRunner::new(
        Arc::new(VerifyingSessions { result, job_for_hook_check: job.clone(), status_after_terminal_hook: status_after_terminal_hook.clone() }),
        Arc::new(NoOwner),
        Arc::new(NoReviews),
        Arc::new(NoEvents),
        Arc::new(NoInbox),
        Arc::new(EarlyNotice::new(Arc::new(CountingOwnerNotify(early_notifies.clone())), clock)),
    );
    let plan = TurnPlan {
        kind: TurnKind::Spawn,
        session_id: "sess_v1".into(),
        parent_session_id: Some("lead".into()),
        session_owner_id: Some("lead".into()),
        tag: "v1".into(),
        agent: "worker".into(),
        identity: serde_json::Map::new(),
        prompt: "build deliverable".into(),
        attachments: Vec::new(),
        context: None,
        cwd: dir.0.display().to_string(),
        skill_selection: None,
        canonical: false,
        acceptance_criteria: vec![r#"file:deliverable.json json-keys:["status"]"#.into(), "tests_passed:cargo test -p demo".into()],
    };
    let notify_ctx = NotifyContext { caller_session_id: Some("lead".into()), owner_session_id: Some("lead".into()), ..NotifyContext::default() };

    let worker = runner.run(plan, Some(notify_ctx), Some(job.clone())).await.expect("worker turn completes");
    easyhub_rt::time::timeout(std::time::Duration::from_secs(5), board_notify_done.notified()).await.expect("board completion notification");
    tokio::task::yield_now().await;
    assert_eq!(worker.value["receiptVerdict"]["citation_resolved"], json!(true));
    assert_eq!(worker.value["acceptanceVerdict"]["all_hold"], json!(true));
    assert!(worker.value["acceptanceSummary"].as_str().unwrap().contains("2/2 hold"));

    // Production `Some(job)` board invariant: TerminalHook must NOT mark the job completed before
    // `check_acceptance` finishes, and the single final board completion must retain acceptance verdicts.
    assert_eq!(
        status_after_terminal_hook.lock().unwrap().as_deref(),
        Some("running"),
        "TerminalHook must defer board completion while acceptance_criteria await evaluation"
    );
    assert_eq!(job.status().as_deref(), Some("completed"));
    assert_eq!(board_notifies.load(Ordering::SeqCst), 1, "board completion notification must fire exactly once");
    assert_eq!(early_notifies.load(Ordering::SeqCst), 1, "early preview notification must fire exactly once");
    let snap = job.snapshot().expect("job snapshot");
    let Some(TaskResult::Json(board_value)) = snap.result else {
        panic!("expected TaskResult::Json on completed board row, got {:?}", snap.result);
    };
    assert_eq!(board_value["receiptVerdict"]["citation_resolved"], json!(true));
    assert_eq!(board_value["acceptanceVerdict"]["all_hold"], json!(true));
    assert!(board_value["acceptanceSummary"].as_str().unwrap().contains("2/2 hold"));

    // Post-terminal error path: when `acceptance_criteria` defers TerminalHook and `run_turn`
    // throws after invoking `on_terminal_result` (e.g. session save failure), `reconcile_failed`
    // must record the actual error message on the board instead of losing it in `reconcile_finally`.
    struct PostHookErrorSessions(TurnResult);
    #[async_trait]
    impl TurnSessions for PostHookErrorSessions {
        async fn message_count(&self, _session_id: &str) -> usize {
            0
        }
        async fn assistant_texts(&self, _session_id: &str, _start: usize) -> Vec<AssistantText> {
            Vec::new()
        }
        fn not_done_report(&self, _session_id: &str) -> String {
            String::new()
        }
        async fn run_turn(&self, request: TurnRequest) -> Result<TurnResult, TurnError> {
            if let Some(hook) = &request.hooks.on_terminal_result {
                hook(&self.0);
            }
            Err(TurnError::new("session save failed: disk full"))
        }
        fn unload_runtime(&self, _session_id: &str, _reason: &str) {}
    }

    let err_notifies = Arc::new(AtomicUsize::new(0));
    let err_notify_done = Arc::new(tokio::sync::Notify::new());
    let err_early = Arc::new(AtomicUsize::new(0));
    let err_clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let err_board =
        JobBoard::new(err_clock.clone(), Some(Arc::new(CountingTaskNotifier { count: err_notifies.clone(), notified: err_notify_done.clone() })), None);
    let err_task_id = err_board
        .register(NewJob {
            operation: "spawn".into(),
            label: Some("v2".into()),
            owner: JobOwner { caller_session_id: Some("lead".into()), owner_session_id: Some("lead".into()), host_pid: None },
            meta: JobMeta { session_id: Some("sess_v2".into()), tag: Some("v2".into()), agent: Some("worker".into()), ..JobMeta::default() },
            ..NewJob::default()
        })
        .expect("register err job");
    let err_job = Arc::new(JobHandle::new(err_board, err_task_id, "spawn".into(), None));
    let err_runner = TurnRunner::new(
        Arc::new(PostHookErrorSessions(TurnResult { content: "Draft answer.".into(), iterations: 1, tool_calls_total: 0, ..TurnResult::default() })),
        Arc::new(NoOwner),
        Arc::new(NoReviews),
        Arc::new(NoEvents),
        Arc::new(NoInbox),
        Arc::new(EarlyNotice::new(Arc::new(CountingOwnerNotify(err_early.clone())), err_clock)),
    );
    let err_plan = TurnPlan {
        kind: TurnKind::Spawn,
        session_id: "sess_v2".into(),
        parent_session_id: Some("lead".into()),
        session_owner_id: Some("lead".into()),
        tag: "v2".into(),
        agent: "worker".into(),
        identity: serde_json::Map::new(),
        prompt: "build deliverable".into(),
        attachments: Vec::new(),
        context: None,
        cwd: dir.0.display().to_string(),
        skill_selection: None,
        canonical: false,
        acceptance_criteria: vec!["file:deliverable.json exists".into()],
    };
    let err_outcome = err_runner
        .run(
            err_plan,
            Some(NotifyContext { caller_session_id: Some("lead".into()), owner_session_id: Some("lead".into()), ..NotifyContext::default() }),
            Some(err_job.clone()),
        )
        .await;
    assert!(err_outcome.is_err());
    easyhub_rt::time::timeout(std::time::Duration::from_secs(5), err_notify_done.notified()).await.expect("board failure notification");
    tokio::task::yield_now().await;
    assert_eq!(err_job.status().as_deref(), Some("failed"));
    assert_eq!(err_notifies.load(Ordering::SeqCst), 1, "failure notification must fire exactly once");
    assert_eq!(err_early.load(Ordering::SeqCst), 0, "deferred hook must not emit early success preview before failure");
    let err_snap = err_job.snapshot().expect("err job snapshot");
    assert!(
        err_snap.error.as_deref().is_some_and(|e| e.contains("session save failed: disk full")),
        "board failure row must retain post-hook error message, got {:?}",
        err_snap.error
    );
}

#[tokio::test]
async fn pii_redaction_preserves_live_transcript_and_prefix_guard_and_fails_closed_on_empty_secret() {
    use easyhub_agent::compact::pii::PiiRedactionConfig;

    let read_runs = Arc::new(AtomicUsize::new(0));
    let read_tool = CountingTool::arc("read", true, read_runs.clone(), |_, _| tool_ok("contact: bob@corp.io / 010-2222-3333"));

    let h = Harness::new(vec![
        turn(vec![call("t1", "read", json!({ "path": "contacts.txt" })), done(StopReason::ToolUse)]),
        turn(vec![text("Handled cleanly."), done(StopReason::EndTurn)]),
    ]);

    let mut cfg = config();
    cfg.pii_redaction = Some(PiiRedactionConfig::enabled("e2e-pii-secret").expect("valid secret"));

    let output = finish(h.run(cfg, vec![read_tool], vec![AgentMessage::user("Email alice@example.com about 010-1234-5678")])).await;

    // Live stored transcript keeps original raw user & tool text untouched.
    assert!(output.transcript[0].text().contains("alice@example.com"));
    assert!(output.transcript[0].text().contains("010-1234-5678"));
    let tool_msg = output.transcript.iter().find(|m| m.tool_call_id() == Some("t1")).expect("tool msg");
    assert!(tool_msg.text().contains("bob@corp.io"));

    // Wire requests sent to the provider MUST have PII redacted AND share byte-identical turn-1 prefix.
    let reqs = h.provider.requests();
    assert_eq!(reqs.len(), 2);
    let r1_user = wire_text(&reqs[0].messages[0]);
    let r2_user = wire_text(&reqs[1].messages[0]);
    assert!(!r1_user.contains("alice@example.com"));
    assert!(!r1_user.contains("010-1234-5678"));
    assert!(r1_user.contains("[EMAIL_"));
    assert!(r1_user.contains("[PHONE_"));
    assert_eq!(r1_user, r2_user, "turn-1 prefix must stay byte-identical across turns for Prefix Cache");

    let r2_tool = reqs[1].messages.iter().find(|m| m.role == Role::Tool).map(wire_text).expect("wire tool msg");
    assert!(!r2_tool.contains("bob@corp.io"));
    assert!(!r2_tool.contains("010-2222-3333"));
    assert!(r2_tool.contains("[EMAIL_"));
    assert!(r2_tool.contains("[PHONE_"));

    // Enabled PII redaction with an empty secret MUST fail closed before contacting the provider.
    let bad_h = Harness::new(vec![turn(vec![text("should never run"), done(StopReason::EndTurn)])]);
    let mut bad_cfg = config();
    bad_cfg.pii_redaction = Some(PiiRedactionConfig { enabled: true, token_secret: String::new(), ..PiiRedactionConfig::default() });
    let err = bad_h.run(bad_cfg, vec![], vec![AgentMessage::user("alice@example.com")]).run().await.expect_err("must fail closed");
    assert!(bad_h.provider.requests().is_empty(), "provider must not be called when PII redaction fails closed");
    assert!(err.error.to_string().contains("PII redaction failed closed"), "unexpected error: {}", err.error);
}

#[tokio::test]
async fn compaction_summary_redacts_pii_preserves_live_transcript_and_fails_closed_even_in_agent_mode() {
    use easyhub_agent::boundary::CompactSettings;
    use easyhub_agent::compact::compactor::{FreshCompactor, FreshParts, SessionCompactor, TriggerSeams};
    use easyhub_agent::compact::estimate::{MediaMeter, PartMeter};
    use easyhub_agent::compact::pii::{MAX_PII_JSON_DEPTH, MAX_PII_SCAN_BYTES, PiiRedactionConfig};
    use easyhub_agent::compact::summary_run::{
        ForkRequest, ForkSource, RouteResolver, RouteStep, SummaryCall, SummaryFailure, SummaryMode, SummaryResponse, SummaryRoute, SummarySender,
    };
    use easyhub_agent::compact::triggers::ToolMediaMeter;
    use easyhub_agent::message::Source;
    use easyhub_core_api::domain::provider::{BinarySource, Content, ContentPart, DocumentSource};

    struct TextOnly;
    impl MediaMeter for TextOnly {
        fn part(&self, _part: &ContentPart) -> PartMeter {
            PartMeter { text: String::new(), tokens: 10 }
        }
    }

    struct NoToolMedia;
    impl ToolMediaMeter for NoToolMedia {
        fn bytes(&self, _: &Content, _: bool) -> u64 {
            0
        }
        fn count(&self, _: &Content, _: bool) -> u64 {
            0
        }
    }

    struct WarmTrapFork;
    #[async_trait]
    impl ForkSource for WarmTrapFork {
        fn warm(&self) -> bool {
            // Deliberately claim warm so the test proves PII mode bypasses unredacted prefix forks.
            true
        }
        fn request(&self) -> Option<ForkRequest> {
            Some(ForkRequest { provider_name: "p".into(), model: "m".into(), prompt_tokens: 100, shared_prefix_messages: 1 })
        }
        async fn send(&self, _: &SummaryRoute) -> Result<SummaryResponse, SummaryFailure> {
            panic!("warm fork must not be used while PII redaction is active");
        }
    }

    #[derive(Default)]
    struct CapturingSummarySender {
        prompts: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl SummarySender for CapturingSummarySender {
        async fn send(&self, _system: &str, prompt: &str, _call: &SummaryCall) -> Result<SummaryResponse, SummaryFailure> {
            self.prompts.lock().unwrap().push(prompt.to_owned());
            Ok(SummaryResponse {
                text: "## Goal\nReview redacted contacts.\n## Progress\nDone.\n## Decisions\nKeep masked.\n## Open Items\nProceed.".into(),
                tool_call: false,
                stop: Some(StopReason::EndTurn),
                usage: None,
                input_excludes_cache: false,
            })
        }
    }

    struct FixedSummaryResolver {
        sender: Arc<CapturingSummarySender>,
    }

    #[async_trait]
    impl RouteResolver for FixedSummaryResolver {
        async fn resolve(&self, step: RouteStep) -> Result<Option<SummaryRoute>, SummaryFailure> {
            Ok(Some(SummaryRoute {
                step,
                provider_name: "p".into(),
                model: "m".into(),
                context_window: 200_000,
                calibration: 1.0,
                fast: false,
                effort: None,
                sender: self.sender.clone(),
            }))
        }
    }

    struct MediaAwareRows;
    impl easyhub_agent::compact::execution_tail::MessageRows for MediaAwareRows {
        fn row(&self, m: &AgentMessage) -> serde_json::Value {
            json!({ "role": format!("{:?}", m.role()), "text": m.text() })
        }
    }

    let make_compactor = |sender: Arc<CapturingSummarySender>| {
        let compact_settings = CompactSettings {
            auto: true,
            context_window: Some(20_000),
            explicit_boundary: Some(6_000),
            request_reserve_tokens: 100,
            configured_reserve_tokens: 100,
            token_calibration: 1.0,
            ..CompactSettings::default()
        };
        let compactor = FreshCompactor::for_session(SessionCompactor {
            settings: compact_settings.clone(),
            parts: Arc::new(FreshParts {
                media: Arc::new(TextOnly),
                replay_owner: crate::compact_support::replay_owner(),
                rows: Arc::new(MediaAwareRows),
                archive: Arc::new(crate::compact_support::PreviewArchive { session: "sess_pii_compact".into() }),
                attachments: Arc::new(crate::compact_support::NoAttachments),
                redactor: Arc::new(crate::compact_support::NoRedaction),
                blobs: Arc::new(crate::compact_support::NoBlobs),
                skills: None,
            }),
            triggers: TriggerSeams { tool_media: Arc::new(NoToolMedia), native_pdf: false },
            fork: Arc::new(WarmTrapFork),
            resolver: Arc::new(FixedSummaryResolver { sender }),
            summary_mode: SummaryMode::Smart,
            conversation_threshold_tokens: Some(1),
        })
        .expect("compactor");
        (compact_settings, compactor)
    };

    // 1. Happy path: compaction summary model receives ONLY masked PII tokens while live transcript stays raw.
    let summary_sender = Arc::new(CapturingSummarySender::default());
    let (compact_settings, compactor) = make_compactor(summary_sender.clone());
    let mut h = Harness::new(vec![turn(vec![text("Compacted and answered."), done(StopReason::EndTurn)])]);
    h.real_compactor = Some(compactor);

    let mut cfg = config();
    cfg.agent_mode = true;
    cfg.compact = Some(compact_settings.clone());
    cfg.pii_redaction = Some(PiiRedactionConfig::enabled("compaction-pii-secret").expect("valid secret"));

    // Exceed SUMMARY_OUTPUT_TOKENS (4,096) + explicit_boundary (6,000) so `reduces()` arms compaction.
    let filler = "details ".repeat(1_600);
    let mut attached_user = AgentMessage::user("");
    attached_user.message.content = Content::Parts(vec![
        ContentPart::Text(format!("Contact alice@example.com or 010-1234-5678 about {filler}"), None),
        ContentPart::Document {
            source: DocumentSource::Base64 { media_type: "application/pdf".into(), data: "JVBERi0xLjQ=".into() },
            title: Some("doc-erin@vendor.io.pdf".into()),
        },
        ContentPart::File {
            source: BinarySource::Base64("JVBERi0xLjQ=".into()),
            mime_type: "application/pdf".into(),
            filename: Some("file-010-4444-5555.pdf".into()),
            text: None,
        },
    ]);
    let initial_messages = vec![
        AgentMessage::sourced(Source::CompactSummary, "Prior summary referencing dave@oldcorp.io and 010-8888-7777".to_owned()),
        attached_user,
        AgentMessage::assistant(
            format!("Looking up contact records. {filler}"),
            vec![ToolCall { id: "c1".into(), name: "lookup".into(), arguments: json!({ "email": "bob@corp.io" }), native_type: None }],
        ),
        AgentMessage::tool_text("c1", format!("Found phone 010-2222-3333 {filler}"), ToolKind::Normal),
        AgentMessage::user("Now follow up with carol@acme.org".to_owned()),
    ];

    let output = finish(h.run(cfg, vec![], initial_messages)).await;

    let prompts = summary_sender.prompts.lock().unwrap().clone();
    assert!(!prompts.is_empty(), "summary model must have been invoked during compaction");
    let joined_prompts = prompts.join("\n");
    for raw_pii in [
        "alice@example.com",
        "bob@corp.io",
        "carol@acme.org",
        "dave@oldcorp.io",
        "erin@vendor.io",
        "010-1234-5678",
        "010-2222-3333",
        "010-4444-5555",
        "010-8888-7777",
    ] {
        assert!(!joined_prompts.contains(raw_pii), "raw PII `{raw_pii}` leaked into compaction summary prompt: {joined_prompts}");
    }
    assert!(joined_prompts.contains("[EMAIL_"), "expected masked email token in summary prompt");
    assert!(joined_prompts.contains("[PHONE_"), "expected masked phone token in summary prompt");

    // Live transcript kept verbatim (latest user message) MUST remain unmutated with raw PII.
    assert!(
        output.transcript.iter().any(|m| m.role() == Role::User && m.text().contains("carol@acme.org")),
        "live transcript must preserve raw latest user message without mutating it: {:?}",
        output.transcript
    );
    // Outgoing provider wire request MUST still redact PII on the kept live message.
    let wire_reqs = h.provider.requests();
    assert_eq!(wire_reqs.len(), 1);
    let all_wire_text: String = wire_reqs[0].messages.iter().map(wire_text).collect::<Vec<_>>().join("\n");
    assert!(!all_wire_text.contains("carol@acme.org"), "raw PII leaked to main provider wire request");
    assert!(all_wire_text.contains("[EMAIL_"), "expected masked email on wire request");

    // 2. Fail-closed under agent_mode=true on empty secret: MUST NOT be swallowed as QuietFailure.
    let bad_sender = Arc::new(CapturingSummarySender::default());
    let (bad_compact, bad_compactor) = make_compactor(bad_sender.clone());
    let mut bad_h = Harness::new(vec![turn(vec![text("must never run"), done(StopReason::EndTurn)])]);
    bad_h.real_compactor = Some(bad_compactor);
    let mut bad_cfg = config();
    bad_cfg.agent_mode = true;
    bad_cfg.compact = Some(bad_compact);
    bad_cfg.pii_redaction = Some(PiiRedactionConfig { enabled: true, token_secret: String::new(), ..PiiRedactionConfig::default() });
    let bad_err = bad_h
        .run(
            bad_cfg,
            vec![],
            vec![
                AgentMessage::user(format!("Contact alice@example.com {filler}")),
                AgentMessage::assistant(format!("Ack {filler}"), Vec::new()),
                AgentMessage::user("Next step".to_owned()),
            ],
        )
        .run()
        .await
        .expect_err("empty PII secret in agent_mode compaction must fail closed");
    assert!(bad_sender.prompts.lock().unwrap().is_empty(), "summary model must not be called on invalid PII config");
    assert!(bad_h.provider.requests().is_empty(), "main provider must not be called after fail-closed compaction");
    assert!(bad_err.error.to_string().contains("PII redaction failed closed"), "unexpected error: {}", bad_err.error);

    // 3. Fail-closed under agent_mode=true on scan bound exceeded (> MAX_PII_SCAN_BYTES): MUST NOT be swallowed as QuietFailure.
    let over_sender = Arc::new(CapturingSummarySender::default());
    let (over_compact, over_compactor) = make_compactor(over_sender.clone());
    let mut over_h = Harness::new(vec![turn(vec![text("must never run"), done(StopReason::EndTurn)])]);
    over_h.real_compactor = Some(over_compactor);
    let mut over_cfg = config();
    over_cfg.agent_mode = true;
    over_cfg.compact = Some(over_compact);
    over_cfg.pii_redaction = Some(PiiRedactionConfig::enabled("bound-secret").expect("valid secret"));
    let oversized = "a".repeat(MAX_PII_SCAN_BYTES + 16);
    let over_err = over_h
        .run(
            over_cfg,
            vec![],
            vec![AgentMessage::user(oversized), AgentMessage::assistant("Ack".to_owned(), Vec::new()), AgentMessage::user("Continue".to_owned())],
        )
        .run()
        .await
        .expect_err("oversized compaction input in agent_mode must fail closed");
    assert!(over_sender.prompts.lock().unwrap().is_empty(), "summary model must not be called when PII scan bound exceeded");
    assert!(over_h.provider.requests().is_empty(), "main provider must not be called after fail-closed compaction");
    assert!(over_err.error.to_string().contains("PII redaction failed closed"), "unexpected error: {}", over_err.error);

    // 4. Fail-closed under agent_mode=true on deeply nested JSON tool arguments (> MAX_PII_JSON_DEPTH).
    let deep_sender = Arc::new(CapturingSummarySender::default());
    let (deep_compact, deep_compactor) = make_compactor(deep_sender.clone());
    let mut deep_h = Harness::new(vec![turn(vec![text("must never run"), done(StopReason::EndTurn)])]);
    deep_h.real_compactor = Some(deep_compactor);
    let mut deep_cfg = config();
    deep_cfg.agent_mode = true;
    deep_cfg.compact = Some(deep_compact);
    deep_cfg.pii_redaction = Some(PiiRedactionConfig::enabled("depth-secret").expect("valid secret"));
    let mut nested = json!("alice@example.com");
    for _ in 0..=MAX_PII_JSON_DEPTH {
        nested = json!([nested]);
    }
    let deep_err = deep_h
        .run(
            deep_cfg,
            vec![],
            vec![
                AgentMessage::user(format!("Start {filler}")),
                AgentMessage::assistant(
                    format!("Calling {filler}"),
                    vec![ToolCall { id: "d1".into(), name: "deep".into(), arguments: nested, native_type: None }],
                ),
                AgentMessage::tool_text("d1", format!("Done {filler}"), ToolKind::Normal),
                AgentMessage::user("Continue".to_owned()),
            ],
        )
        .run()
        .await
        .expect_err("deeply nested tool arguments in agent_mode compaction must fail closed");
    assert!(deep_sender.prompts.lock().unwrap().is_empty(), "summary model must not be called when PII JSON depth exceeded");
    assert!(deep_h.provider.requests().is_empty(), "main provider must not be called after fail-closed compaction");
    assert!(deep_err.error.to_string().contains("PII redaction failed closed"), "unexpected error: {}", deep_err.error);
}

#[tokio::test]
async fn run_threads_filtered_recent_user_messages_through_policy_gate_to_pre_approval_reviewer() {
    use easyhub_agent::env::{BoundAccount, GateCall, GateSession, PolicyGate, PolicyGateParts};
    use easyhub_agent::project::{MAX_REVIEWER_USER_MESSAGES, MAX_REVIEWER_USER_MESSAGES_BYTES};
    use easyhub_core_api::domain::mock::MockApprovalGate;
    use easyhub_protocol::ThreadId;
    use easyhub_tools::policy::reviewer::{AuthorizationBasis, PreApprovalReviewer, ReviewOutcome, ReviewRequest, ReviewVerdict, RiskLevel};
    use easyhub_tools::policy::{
        ConnectorPermissions, MemoryGrantStore, PolicySettings, RunKind, SessionFacts, SessionGrants, SessionSurface, ToolPolicy, ToolResolver,
    };

    #[derive(Default)]
    struct RecordingReviewer {
        seen: Mutex<Vec<ReviewRequest>>,
        outcome: Mutex<Option<ReviewVerdict>>,
    }

    #[async_trait]
    impl PreApprovalReviewer for RecordingReviewer {
        async fn review_call(&self, request: &ReviewRequest) -> ReviewVerdict {
            self.seen.lock().unwrap().push(request.clone());
            self.outcome.lock().unwrap().clone().unwrap_or_else(|| ReviewVerdict {
                outcome: ReviewOutcome::Allow,
                risk: RiskLevel::Low,
                authorization: AuthorizationBasis::Explicit,
                reason: "ok".to_owned(),
            })
        }
    }

    struct StaticSession {
        run: Option<RunKind>,
    }

    #[async_trait]
    impl GateSession for StaticSession {
        fn connector_agent_id(&self) -> String {
            "lead".to_owned()
        }
        async fn facts(&self) -> SessionFacts {
            SessionFacts {
                agent_id: "lead".to_owned(),
                connector_agent_id: "lead".to_owned(),
                life: Some("life".to_owned()),
                run: self.run,
                ..SessionFacts::default()
            }
        }
        fn surface(&self) -> SessionSurface {
            SessionSurface::default()
        }
        fn settings(&self) -> PolicySettings {
            PolicySettings::default()
        }
        async fn account(&self, _: &GateCall) -> Result<Option<BoundAccount>, String> {
            Ok(None)
        }
    }

    #[derive(Default)]
    struct EmptyConnectors;

    #[async_trait]
    impl ConnectorPermissions for EmptyConnectors {
        fn needs_approval(&self, _: &str, _: &str) -> bool {
            false
        }
        fn disabled(&self, _: &str, _: &str) -> bool {
            false
        }
        fn project_disabled(&self, _: &ThreadId, _: &str) -> bool {
            false
        }
        async fn allow_always(&self, _: &str, _: &str) -> bool {
            false
        }
        async fn refresh(&self, _: &str, _: Option<&str>) {}
    }

    struct EmptyResolver;

    impl ToolResolver for EmptyResolver {
        fn resolve(&self, _: Option<&str>, _: &str) -> Option<Arc<dyn Tool>> {
            None
        }
    }

    let reviewer = Arc::new(RecordingReviewer::default());
    let policy = Arc::new(ToolPolicy::new(Arc::new(MemoryGrantStore::default()), Arc::new(EmptyConnectors)).with_reviewer(reviewer.clone()));
    let runs = Arc::new(AtomicUsize::new(0));
    let tool = CountingTool::arc("inspect", true, runs.clone(), |_, _| tool_ok("inspected"));

    let mut h = Harness::new(vec![
        turn(vec![call("c1", "inspect", json!({ "path": "Cargo.toml" })), done(StopReason::ToolUse)]),
        turn(vec![text("Done."), done(StopReason::EndTurn)]),
    ]);
    h.gate = Arc::new(PolicyGate::new(PolicyGateParts {
        policy: policy.clone(),
        connectors: Arc::new(EmptyConnectors),
        session: Arc::new(StaticSession { run: None }),
        tools: Arc::new(EmptyResolver),
        grants: Arc::new(SessionGrants::default()),
        approvals: Arc::new(MockApprovalGate::default()),
        observer: Arc::new(NullObserver),
        guards: Arc::new(NoGuards),
        thread_id: ThreadId::from("t-rev"),
        cwd: std::env::temp_dir(),
        cancel: CancellationToken::new(),
    }));

    // Seed 10 user instructions mixed with system/synthetic user rows and verify filtering + 8-message / 16 KiB cap.
    let mut initial = vec![
        AgentMessage::new(easyhub_core_api::domain::provider::Message::new(
            Role::System,
            Content::Text("System prompt that must not reach user_messages".into()),
        )),
        AgentMessage::sourced(Source::CompactSummary, "Synthetic summary prompt"),
        AgentMessage::sourced(
            Source::TaskNotification,
            "<task-notification>\n<task-id>1</task-id>\n<status>completed</status>\n<summary>Shell task done</summary>\n</task-notification>",
        ),
        AgentMessage::sourced(Source::GoalContinuation, "Synthetic goal continuation"),
    ];
    for idx in 1..=10 {
        initial.push(AgentMessage::user(format!("real-user-prompt-{idx:02}")));
    }
    finish(h.run(config(), vec![tool.clone()], initial)).await;
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    {
        let seen = reviewer.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].user_messages.len(), MAX_REVIEWER_USER_MESSAGES);
        assert_eq!(
            seen[0].user_messages,
            vec![
                "real-user-prompt-03",
                "real-user-prompt-04",
                "real-user-prompt-05",
                "real-user-prompt-06",
                "real-user-prompt-07",
                "real-user-prompt-08",
                "real-user-prompt-09",
                "real-user-prompt-10",
            ]
        );
    }

    // Verify UTF-8 safe byte cap (<= 16 KiB) and non-interactive Ask -> fail-closed denial.
    let mut sched_h = Harness::new(vec![
        turn(vec![call("c2", "inspect", json!({ "path": "secrets.txt" })), done(StopReason::ToolUse)]),
        turn(vec![text("Stopped."), done(StopReason::EndTurn)]),
    ]);
    *reviewer.outcome.lock().unwrap() = Some(ReviewVerdict::fallback_ask("unclear blast radius"));
    reviewer.seen.lock().unwrap().clear();
    let sched_runs = Arc::new(AtomicUsize::new(0));
    let sched_tool = CountingTool::arc("inspect", true, sched_runs.clone(), |_, _| tool_ok("should not run"));
    sched_h.gate = Arc::new(PolicyGate::new(PolicyGateParts {
        policy,
        connectors: Arc::new(EmptyConnectors),
        session: Arc::new(StaticSession { run: Some(RunKind::Schedule) }),
        tools: Arc::new(EmptyResolver),
        grants: Arc::new(SessionGrants::default()),
        approvals: Arc::new(MockApprovalGate::default()),
        observer: Arc::new(NullObserver),
        guards: Arc::new(NoGuards),
        thread_id: ThreadId::from("t-sched"),
        cwd: std::env::temp_dir(),
        cancel: CancellationToken::new(),
    }));
    let huge_kr = "가".repeat(MAX_REVIEWER_USER_MESSAGES_BYTES); // 3 bytes per char -> 48 KiB
    let sched_out = finish(sched_h.run(config(), vec![sched_tool], vec![AgentMessage::user(huge_kr)])).await;
    assert_eq!(sched_runs.load(Ordering::SeqCst), 0, "tool must NOT execute on non-interactive Ask fail-closed");
    let seen = reviewer.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let total_bytes: usize = seen[0].user_messages.iter().map(String::len).sum();
    assert!(total_bytes <= MAX_REVIEWER_USER_MESSAGES_BYTES, "bytes {total_bytes} exceeded cap");
    let tool_denial = sched_out.transcript.iter().find(|m| m.tool_call_id() == Some("c2")).expect("tool refusal row");
    assert!(
        tool_denial.text().contains("interactive approval unavailable in non-interactive run"),
        "expected non-interactive denial, got: {}",
        tool_denial.text()
    );
}

#[tokio::test]
async fn durable_context_disabled_unchanged_and_enabled_multiturn_restart_consolidation_and_pii_preserve_prefix_cache() {
    use easyhub_agent::compact::pii::PiiRedactionConfig;
    use easyhub_agent::durable_context::{DATA_BLOCK_OPEN, DurableContextInput, DurableContextSource, UPDATE_BLOCK_OPEN, UPDATE_CONSOLIDATION_LIMIT};
    use easyhub_agent::run::RunCarry;

    struct MutableDurableSource(Mutex<DurableContextInput>);

    #[async_trait]
    impl DurableContextSource for MutableDurableSource {
        async fn collect(&self) -> DurableContextInput {
            self.0.lock().unwrap().clone()
        }
    }

    // 1. Default disabled leaves requests byte-identical.
    let disabled_source = Arc::new(MutableDurableSource(Mutex::new(DurableContextInput {
        active_goal_objective: Some("Should never inject when disabled".into()),
        summary_text: Some("Ignored summary".into()),
        ..DurableContextInput::default()
    })));
    let h_off = Harness::new(vec![turn(vec![text("Plain reply."), done(StopReason::EndTurn)])]);
    let mut cfg_off = config();
    cfg_off.durable_context_source = Some(disabled_source);
    assert!(!cfg_off.durable_context_enabled, "durable_context_enabled must default to false");
    let out_off = finish(h_off.run(cfg_off, vec![], vec![AgentMessage::user("hello")])).await;
    let req_off = &h_off.provider.requests()[0];
    assert_eq!(req_off.messages.len(), 1);
    assert_eq!(wire_text(&req_off.messages[0]), "hello");
    assert!(out_off.carry.durable_snapshot.is_none());
    assert!(out_off.carry.durable_prefix.is_none());

    // 2. Enabled multi-turn flow + restart persistence roundtrip + ZERO PrefixMutation errors.
    let state = Arc::new(MutableDurableSource(Mutex::new(DurableContextInput {
        active_goal_objective: Some("Deliver P2-2 cleanly for alice@example.com".into()),
        summary_text: Some("Initial summary v0".into()),
        ..DurableContextInput::default()
    })));
    let pii_cfg = PiiRedactionConfig::enabled("durable-context-pii-secret").expect("valid secret");

    // Turn 1: cold freeze of leading prefix (<active_goal> + summary + authority contract), PII redacted!
    let h1 = Harness::new(vec![turn(vec![text("Ack turn 1"), done(StopReason::EndTurn)])]);
    let mut cfg1 = config();
    cfg1.durable_context_enabled = true;
    cfg1.durable_context_source = Some(state.clone());
    cfg1.pii_redaction = Some(pii_cfg.clone());
    let out1 = finish(h1.run(cfg1.clone(), vec![], vec![AgentMessage::user("Turn 1 prompt")])).await;
    assert!(out1.carry.guard_events.is_empty(), "expected zero prefix guard events on turn 1: {:?}", out1.carry.guard_events);
    let r1 = &h1.provider.requests()[0];
    let r1_prefix_texts: Vec<String> = r1.messages[..2].iter().map(wire_text).collect();
    assert!(r1_prefix_texts[0].contains("Durable context authority contract"));
    assert!(r1_prefix_texts[1].contains(DATA_BLOCK_OPEN));
    assert!(r1_prefix_texts[1].contains("<active_goal>"));
    assert!(!r1_prefix_texts[1].contains("alice@example.com"), "PII leaked inside durable anchor: {}", r1_prefix_texts[1]);
    assert!(r1_prefix_texts[1].contains("[EMAIL_"), "expected masked email inside durable anchor");
    assert!(!out1.transcript.iter().any(|m| m.source == Some(Source::DurableContext)), "turn 1 should freeze prefix only without extra tail delta");

    // Persist carry across simulated daemon restart and mutate summary for Turn 2.
    let saved_carry = out1.carry.to_saved();
    let mut reloaded_carry = RunCarry::from_saved(&saved_carry);
    assert!(reloaded_carry.durable_snapshot.is_some());
    assert!(reloaded_carry.durable_prefix.is_some());

    {
        let mut s = state.0.lock().unwrap();
        s.summary_text = Some("Updated summary v1 with 010-1234-5678".into());
    }
    let mut t2_msgs = out1.transcript.clone();
    t2_msgs.push(AgentMessage::user("Turn 2 prompt"));
    let h2 = Harness::new(vec![turn(vec![text("Ack turn 2"), done(StopReason::EndTurn)])]);
    // Carry in-memory prefix guard snapshot from turn 1 too so PrefixGuard verifies 0 prefix mutation!
    reloaded_carry.prefix_guard = out1.carry.prefix_guard.clone();
    let out2 = finish(Run::new(easyhub_agent::RunInputs {
        env: h2.run_env(),
        cancel: h2.cancel.clone(),
        provider: h2.provider.clone(),
        tools: ToolSet::new(Vec::new()),
        tool_env: h2.tool_env(),
        config: cfg1.clone(),
        messages: t2_msgs,
        carry: reloaded_carry,
    }))
    .await;
    assert!(out2.carry.guard_events.is_empty(), "turn 2 delta update must cause ZERO prefix mutation events: {:?}", out2.carry.guard_events);
    let r2 = &h2.provider.requests()[0];
    assert_eq!(wire_text(&r2.messages[0]), r1_prefix_texts[0], "frozen contract prefix must stay byte-identical");
    assert_eq!(wire_text(&r2.messages[1]), r1_prefix_texts[1], "frozen anchor prefix must stay byte-identical");
    let r2_all = r2.messages.iter().map(wire_text).collect::<Vec<_>>().join("\n");
    assert!(r2_all.contains(UPDATE_BLOCK_OPEN), "turn 2 must append delta block");
    assert!(!r2_all.contains("010-1234-5678"), "PII phone leaked in durable delta block");
    assert!(r2_all.contains("[PHONE_"), "expected masked phone in durable delta block");

    // 3. Multi-turn consolidation at UPDATE_CONSOLIDATION_LIMIT (8 updates -> 9th emits Refresh) with ZERO PrefixMutation.
    let mut carry = out2.carry.clone();
    let mut transcript = out2.transcript.clone();
    let mut saw_refresh_consolidation = false;
    for step in 2..=(UPDATE_CONSOLIDATION_LIMIT + 3) {
        {
            let mut s = state.0.lock().unwrap();
            s.summary_text = Some(format!("Summary update #{step}"));
        }
        transcript.push(AgentMessage::user(format!("Prompt #{step}")));
        let reply = format!("Reply #{step}");
        let h_step = Harness::new(vec![turn(vec![text(&reply), done(StopReason::EndTurn)])]);
        let run = Run::new(easyhub_agent::RunInputs {
            env: h_step.run_env(),
            cancel: h_step.cancel.clone(),
            provider: h_step.provider.clone(),
            tools: ToolSet::new(Vec::new()),
            tool_env: h_step.tool_env(),
            config: cfg1.clone(),
            messages: transcript,
            carry,
        });
        let out_step = finish(run).await;
        assert!(out_step.carry.guard_events.is_empty(), "step {step} must never trigger PrefixGuard break: {:?}", out_step.carry.guard_events);
        if step >= UPDATE_CONSOLIDATION_LIMIT + 1 {
            let durable_tail: Vec<_> = out_step.transcript.iter().filter(|m| m.source == Some(Source::DurableContext)).collect();
            if durable_tail.last().is_some_and(|m| m.text().contains(DATA_BLOCK_OPEN)) {
                saw_refresh_consolidation = true;
            }
        }
        carry = out_step.carry;
        transcript = out_step.transcript;
    }
    assert!(saw_refresh_consolidation, "exceeding 8 updates must consolidate into a <durable_context_data> refresh");

    // 4. Turn 1 empty -> Turn 2 populated appends safely at tail with ZERO PrefixMutation errors.
    let late_state = Arc::new(MutableDurableSource(Mutex::new(DurableContextInput::default())));
    let mut cfg_late = config();
    cfg_late.durable_context_enabled = true;
    cfg_late.durable_context_source = Some(late_state.clone());
    let h_empty = Harness::new(vec![turn(vec![text("Empty durable turn"), done(StopReason::EndTurn)])]);
    let out_empty = finish(h_empty.run(cfg_late.clone(), vec![], vec![AgentMessage::user("First prompt")])).await;
    assert_eq!(h_empty.provider.requests()[0].messages.len(), 1);

    *late_state.0.lock().unwrap() = DurableContextInput {
        active_goal_objective: Some("Late goal activated".into()),
        summary_text: Some("Late summary".into()),
        ..DurableContextInput::default()
    };
    let mut late_msgs = out_empty.transcript.clone();
    late_msgs.push(AgentMessage::user("Second prompt"));
    let h_pop = Harness::new(vec![turn(vec![text("Populated turn"), done(StopReason::EndTurn)])]);
    let run_pop = Run::new(easyhub_agent::RunInputs {
        env: h_pop.run_env(),
        cancel: h_pop.cancel.clone(),
        provider: h_pop.provider.clone(),
        tools: ToolSet::new(Vec::new()),
        tool_env: h_pop.tool_env(),
        config: cfg_late.clone(),
        messages: late_msgs,
        carry: out_empty.carry.clone(),
    });
    let out_pop = finish(run_pop).await;
    assert!(out_pop.carry.guard_events.is_empty(), "empty-to-populated transition must never trigger PrefixMutation");
    let pop_wire = h_pop.provider.requests()[0].messages.iter().map(wire_text).collect::<Vec<_>>().join("\n");
    assert!(pop_wire.contains("Durable context authority contract"));
    assert!(pop_wire.contains("<active_goal>\nLate goal activated\n</active_goal>"));

    // 5. Combined P1-6 + P2-2 invalid PII secret fails closed without contacting provider.
    let mut bad_cfg = config();
    bad_cfg.durable_context_enabled = true;
    bad_cfg.durable_context_source = Some(state);
    bad_cfg.pii_redaction = Some(PiiRedactionConfig { enabled: true, token_secret: "short".into(), ..PiiRedactionConfig::default() });
    let h_bad = Harness::new(vec![turn(vec![text("must never execute"), done(StopReason::EndTurn)])]);
    let err = h_bad.run(bad_cfg, vec![], vec![AgentMessage::user("hello")]).run().await.expect_err("invalid secret must fail closed");
    assert!(h_bad.provider.requests().is_empty());
    assert!(err.error.to_string().contains("PII redaction failed closed"), "unexpected err: {}", err.error);
}

#[tokio::test]
async fn durable_context_compaction_rescues_active_blocks_drops_superseded_and_resets_prefix_cleanly() {
    use easyhub_agent::boundary::CompactSettings;
    use easyhub_agent::compact::compactor::{FreshCompactor, FreshParts, SessionCompactor, TriggerSeams};
    use easyhub_agent::compact::estimate::{MediaMeter, MessageMeter, PartMeter};
    use easyhub_agent::compact::fresh::{FreshContext, FreshOptions, fresh_context_compact_messages};
    use easyhub_agent::compact::summary_run::{
        ForkRequest, ForkSource, RouteResolver, RouteStep, SummaryCall, SummaryFailure, SummaryMode, SummaryResponse, SummaryRoute, SummarySender,
    };
    use easyhub_agent::compact::triggers::ToolMediaMeter;
    use easyhub_agent::durable_context::{DATA_BLOCK_OPEN, DurableContextInput, DurableContextSource};
    use easyhub_core_api::domain::provider::ContentPart;

    struct ZeroMedia;
    impl MediaMeter for ZeroMedia {
        fn part(&self, _part: &ContentPart) -> PartMeter {
            PartMeter { text: String::new(), tokens: 10 }
        }
    }
    struct ZeroToolMedia;
    impl ToolMediaMeter for ZeroToolMedia {
        fn bytes(&self, _: &Content, _: bool) -> u64 {
            0
        }
        fn count(&self, _: &Content, _: bool) -> u64 {
            0
        }
    }
    struct CompactRows;
    impl easyhub_agent::compact::execution_tail::MessageRows for CompactRows {
        fn row(&self, m: &AgentMessage) -> Value {
            json!({ "role": format!("{:?}", m.role()), "text": m.text() })
        }
    }
    struct NoFork;
    #[async_trait]
    impl ForkSource for NoFork {
        fn warm(&self) -> bool {
            false
        }
        fn request(&self) -> Option<ForkRequest> {
            None
        }
        async fn send(&self, _: &SummaryRoute) -> Result<SummaryResponse, SummaryFailure> {
            unreachable!()
        }
    }
    struct StaticSummarySender;
    #[async_trait]
    impl SummarySender for StaticSummarySender {
        async fn send(&self, _system: &str, _prompt: &str, _call: &SummaryCall) -> Result<SummaryResponse, SummaryFailure> {
            Ok(SummaryResponse {
                text: "## Goal\nRetain durable context.\n## Progress\nDone.\n## Decisions\nKeep.\n## Open Items\nNext.".into(),
                tool_call: false,
                stop: Some(StopReason::EndTurn),
                usage: None,
                input_excludes_cache: false,
            })
        }
    }
    struct FixedResolver;
    #[async_trait]
    impl RouteResolver for FixedResolver {
        async fn resolve(&self, step: RouteStep) -> Result<Option<SummaryRoute>, SummaryFailure> {
            Ok(Some(SummaryRoute {
                step,
                provider_name: "p".into(),
                model: "m".into(),
                context_window: 200_000,
                calibration: 1.0,
                fast: false,
                effort: None,
                sender: Arc::new(StaticSummarySender),
            }))
        }
    }

    // 1. Direct fresh_context_compact_messages rescues ONLY post-refresh durable blocks and drops superseded ones.
    let media = ZeroMedia;
    let replay_owner = crate::compact_support::replay_owner();
    let meter = MessageMeter { media: &media, replay_owner: &replay_owner };
    let rows = CompactRows;
    let archive = crate::compact_support::PreviewArchive { session: "sess_durable_compact".into() };
    let attachments = crate::compact_support::NoAttachments;
    let redactor = crate::compact_support::NoRedaction;
    let ctx = FreshContext {
        tail: easyhub_agent::compact::execution_tail::TailContext { meter: &meter, rows: &rows, archive: &archive, redactor: &redactor, preview: true },
        attachments: &attachments,
    };

    let msgs = vec![
        AgentMessage::user("Earlier prompt"),
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_update>\n## Conversation summary so far\nSuperseded delta 1\n</durable_context_update>",
        ),
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_update>\n## Conversation summary so far\nSuperseded delta 2\n</durable_context_update>",
        ),
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_data>\n## Conversation summary so far\nRescued consolidation baseline\n</durable_context_data>",
        ),
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_update>\n## Task working notes\n{\"step\":\"active-delta\"}\n</durable_context_update>",
        ),
        AgentMessage::user("Latest instruction"),
    ];
    let compacted = fresh_context_compact_messages(
        &ctx,
        &msgs,
        20_000,
        &FreshOptions { handoff_text: "Compact summary text".into(), force: true, ..FreshOptions::default() },
    )
    .await
    .expect("compaction succeeds");

    let durable_texts: Vec<String> = compacted.messages.iter().filter(|m| m.source == Some(Source::DurableContext)).map(AgentMessage::text).collect();
    assert_eq!(durable_texts.len(), 2, "must drop the 2 superseded updates and keep refresh + active delta: {durable_texts:?}");
    assert!(durable_texts[0].contains("Rescued consolidation baseline"));
    assert!(durable_texts[1].contains("active-delta"));
    assert!(!durable_texts.iter().any(|t| t.contains("Superseded delta")));

    // 2. Full Run compaction pass rescues durable blocks, sets durable_history_start = 0, and ensures
    // post-compaction goal changes/clears emit AFTER rescued blocks so newer state always wins.
    let dynamic_goal: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(Some("Finish compaction cleanly".into())));
    let dynamic_summary: Arc<std::sync::Mutex<String>> = Arc::new(std::sync::Mutex::new("Post-compaction fresh state".into()));
    struct DynamicDurableSource {
        goal: Arc<std::sync::Mutex<Option<String>>>,
        summary: Arc<std::sync::Mutex<String>>,
    }
    #[async_trait]
    impl DurableContextSource for DynamicDurableSource {
        async fn collect(&self) -> DurableContextInput {
            DurableContextInput {
                active_goal_objective: self.goal.lock().unwrap().clone(),
                summary_text: Some(self.summary.lock().unwrap().clone()),
                ..DurableContextInput::default()
            }
        }
    }

    let compact_settings = CompactSettings {
        auto: true,
        context_window: Some(20_000),
        explicit_boundary: Some(6_000),
        request_reserve_tokens: 100,
        configured_reserve_tokens: 100,
        token_calibration: 1.0,
        ..CompactSettings::default()
    };
    let compactor = FreshCompactor::for_session(SessionCompactor {
        settings: compact_settings.clone(),
        parts: Arc::new(FreshParts {
            media: Arc::new(ZeroMedia),
            replay_owner: crate::compact_support::replay_owner(),
            rows: Arc::new(CompactRows),
            archive: Arc::new(crate::compact_support::PreviewArchive { session: "sess_durable_run".into() }),
            attachments: Arc::new(crate::compact_support::NoAttachments),
            redactor: Arc::new(crate::compact_support::NoRedaction),
            blobs: Arc::new(crate::compact_support::NoBlobs),
            skills: None,
        }),
        triggers: TriggerSeams { tool_media: Arc::new(ZeroToolMedia), native_pdf: false },
        fork: Arc::new(NoFork),
        resolver: Arc::new(FixedResolver),
        summary_mode: SummaryMode::Smart,
        conversation_threshold_tokens: Some(1),
    })
    .expect("compactor");

    let mut cfg = config();
    cfg.durable_context_enabled = true;
    cfg.durable_context_source = Some(Arc::new(DynamicDurableSource { goal: Arc::clone(&dynamic_goal), summary: Arc::clone(&dynamic_summary) }));
    cfg.compact = Some(compact_settings);

    let filler = "details ".repeat(1_600);
    let h = Harness::new(vec![turn(vec![text("After compact answer."), done(StopReason::EndTurn)])]);
    let mut h = h;
    h.real_compactor = Some(compactor);

    let run_msgs = vec![
        AgentMessage::user(format!("Old turn 1 {filler}")),
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_update>\n## Conversation summary so far\nDropped pre-refresh\n</durable_context_update>",
        ),
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_data>\n<active_goal>\nOld rescued goal\n</active_goal>\n\n## Conversation summary so far\nKept pre-compact baseline\n</durable_context_data>",
        ),
        AgentMessage::assistant(format!("Old reply {filler}"), Vec::new()),
        AgentMessage::user("Final question"),
    ];
    let out = finish(h.run(cfg.clone(), vec![], run_msgs)).await;
    assert!(out.carry.guard_events.is_empty(), "compaction + re-freeze must NOT emit unexpected prefix breaks: {:?}", out.carry.guard_events);
    let kept_durable: Vec<String> = out.transcript.iter().filter(|m| m.source == Some(Source::DurableContext)).map(AgentMessage::text).collect();
    assert!(kept_durable.iter().any(|t| t.contains("Kept pre-compact baseline")), "compacted transcript must keep rescued refresh: {kept_durable:?}");
    assert!(!kept_durable.iter().any(|t| t.contains("Dropped pre-refresh")));
    let req_wire = h.provider.requests()[0].messages.iter().map(wire_text).collect::<Vec<_>>().join("\n");
    assert!(req_wire.contains(DATA_BLOCK_OPEN));
    assert!(req_wire.contains("Post-compaction fresh state"));

    // 3. Regression: Simulate post-compaction Run restart (is_rewrite_intent + rescued durable block in history +
    // stale saved carry fields), then clear <active_goal>: trailing refresh MUST follow the rescued block
    // so newer cleared state overrides the rescued stale goal, and cleared carry keys are listed for unset.
    let stale_saved = serde_json::json!({
        "durableContextSnapshot": { "content": "<durable_context_data/>", "sectionDigests": {} },
        "durableContextPrefix": { "authorityContract": "old", "leadingAnchor": "old", "contractInTail": false },
        "durableContextHistoryStart": 99
    });
    let stale_carry = RunCarry::from_saved(stale_saved.as_object().unwrap());
    *dynamic_goal.lock().unwrap() = None;
    *dynamic_summary.lock().unwrap() = "Post-compaction goal cleared".into();

    let mut cfg_restart = cfg.clone();
    cfg_restart.compact = None;
    cfg_restart.cache_break_intent = Some("manual_compaction".into());
    let h_restart = Harness::new(vec![turn(vec![text("Goal cleared confirmed."), done(StopReason::EndTurn)])]);
    let rescued_msgs = vec![
        AgentMessage::sourced(
            Source::DurableContext,
            "<durable_context_data>\n<active_goal>\nStale rescued goal\n</active_goal>\n\n## Conversation summary so far\nRescued before restart\n</durable_context_data>",
        ),
        AgentMessage::user("Continue after compaction"),
    ];
    let out_restart = finish(Run::new(easyhub_agent::RunInputs {
        env: h_restart.run_env(),
        cancel: h_restart.cancel.clone(),
        provider: h_restart.provider.clone(),
        tools: ToolSet::new(Vec::new()),
        tool_env: h_restart.tool_env(),
        config: cfg_restart,
        messages: rescued_msgs,
        carry: stale_carry,
    }))
    .await;
    let restart_wire = h_restart.provider.requests()[0].messages.iter().map(wire_text).collect::<Vec<_>>().join("\n");
    let rescued_pos = restart_wire.rfind("Stale rescued goal").expect("rescued block present");
    let cleared_pos = restart_wire.rfind("Post-compaction goal cleared").expect("trailing cleared block present");
    assert!(cleared_pos > rescued_pos, "newer cleared state MUST appear AFTER rescued block so it wins under later-block-wins: {restart_wire}");
    let last_block = restart_wire[cleared_pos..].to_owned();
    assert!(!last_block.contains("<active_goal>"), "trailing cleared block must omit <active_goal>: {last_block}");
    assert!(!out_restart.carry.to_saved().contains_key("durableContextHistoryStart") || out_restart.carry.durable_history_start == 0);

    // Cleared RunCarry returns all 3 durableContext* header keys for explicit HeaderChange unset.
    let empty_carry = RunCarry::default();
    let unset = empty_carry.cleared_saved_keys();
    assert!(unset.iter().any(|k| k == "durableContextSnapshot"));
    assert!(unset.iter().any(|k| k == "durableContextPrefix"));
    assert!(unset.iter().any(|k| k == "durableContextHistoryStart"));
}

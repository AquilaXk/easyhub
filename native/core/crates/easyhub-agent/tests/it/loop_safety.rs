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

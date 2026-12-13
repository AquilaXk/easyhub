//! End-to-end integration tests spawning the real `codemode_worker_fixture` binary inside
//! OS-native `SandboxPolicy::ZeroAccess` confinement.

#![cfg(feature = "test-support")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use async_trait::async_trait;
use easyhub_codemode::CodemodeRunner;
use easyhub_codemode::ExecutionLimits;
use easyhub_codemode::HostToolExecutor;
use easyhub_codemode::NestedCallEvent;
use easyhub_codemode::NestedCallObserver;
use easyhub_codemode::NestedCallRecorder;
use easyhub_codemode::OutputBlock;
use easyhub_codemode::RecorderLimits;
use easyhub_codemode::RunRequest;
use easyhub_codemode::SandboxedProcessRunner;
use easyhub_codemode::ToolDescriptor;
use easyhub_codemode::WorkerBinary;
use easyhub_codemode::WorkerErrorCode;
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::mock::MockApprovalGate;
use easyhub_core_api::domain::mock::MockFileService;
use easyhub_core_api::domain::mock::MockProgress;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::tool::CallOptions;
use easyhub_core_api::domain::tool::SurfaceKind;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolError;
use easyhub_core_api::domain::tool::ToolErrorCode;
use easyhub_core_api::domain::tool::ToolIo;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolOutput;
use easyhub_core_api::domain::tool::ToolPart;
use easyhub_protocol::ThreadId;
use easyhub_protocol::ToolCallId;
use easyhub_protocol::TurnId;
use serde_json::Value;
use serde_json::json;
use tokio_util::sync::CancellationToken;

struct EchoAndDenyExecutor;

#[async_trait]
impl HostToolExecutor for EchoAndDenyExecutor {
    async fn execute(&self, _ctx: &ToolContext, tool: &str, args: Value) -> ToolOutcome {
        if tool == "blocked" {
            return Err(ToolError::new(ToolErrorCode::DeniedByPolicy { rule: "deny_blocked".into() }, "blocked by policy"));
        }
        Ok(ToolOutput {
            parts: vec![ToolPart::Json(json!({ "tool": tool, "echo": args }))],
            meta: Some(json!({ "usage": { "inputTokens": 15, "outputTokens": 10, "costUsd": 0.0005 } })),
            ..ToolOutput::default()
        })
    }
}

struct EventCollector(Mutex<Vec<NestedCallEvent>>);

impl NestedCallObserver for EventCollector {
    fn on_event(&self, event: NestedCallEvent) {
        self.0.lock().unwrap().push(event);
    }
}

fn make_ctx(cwd: &std::path::Path, pm: Arc<dyn ProcessManager>) -> ToolContext {
    let tokens = easyhub_rt::testing::tokens();
    ToolContext {
        call_id: ToolCallId::from("call-parent-e2e"),
        thread_id: ThreadId::from("thread-e2e"),
        turn_id: TurnId::from("turn-e2e"),
        tool: "codemode".into(),
        cwd: AbsPath::new(cwd.to_path_buf()).expect("abs cwd"),
        surface: SurfaceKind::Lead,
        cancel: CancellationToken::new(),
        deadline: None,
        progress: Arc::new(MockProgress::default()),
        io: ToolIo { interactive: tokens.interactive_io, durability: tokens.durability_io, maintenance: tokens.maintenance_io },
        approvals: Arc::new(MockApprovalGate::default()),
        files: Arc::new(MockFileService::default()),
        processes: pm,
        options: CallOptions::default(),
        review: None,
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn real_macos_seatbelt_worker_runs_parallel_nested_tools_and_records_events() {
    if !easyhub_testkit::exists(std::path::Path::new(easyhub_sandboxing::seatbelt::SEATBELT_EXECUTABLE)) {
        return;
    }
    let fixture = PathBuf::from(env!("CARGO_BIN_EXE_codemode_worker_fixture"));
    let temp = tempfile::tempdir().expect("temp");
    let cwd = easyhub_testkit::canonical(temp.path());
    let tokens = easyhub_rt::testing::tokens();
    let pm = Arc::new(easyhub_spawn::LocalProcessManager::new(tokens.spawn_io, easyhub_spawn::ProcessConfig::default()));
    let ctx = make_ctx(&cwd, pm);

    let observer = Arc::new(EventCollector(Mutex::new(Vec::new())));
    let recorder = Arc::new(NestedCallRecorder::new(&ctx.call_id, RecorderLimits::default(), Some(observer.clone())));
    let runner = SandboxedProcessRunner::new(WorkerBinary { program: fixture, args: Vec::new() });

    let req = RunRequest {
        script: r#"
            const [a, b] = await Promise.all([
                tools.demo({ value: 20 }),
                tools.demo({ value: 22 }),
            ]);
            let denied = "";
            try {
                await tools.blocked({});
            } catch (err) {
                denied = err.message;
            }
            store("sum", a.echo.value + b.echo.value);
            text(`sum=${load("sum")} denied=${denied}`);
            return { sum: load("sum"), denied };
        "#
        .into(),
        tools: vec![
            ToolDescriptor { id: "demo".into(), name: "demo".into(), description: "Demo".into(), input_schema: json!({"type":"object"}) },
            ToolDescriptor { id: "blocked".into(), name: "blocked".into(), description: "Blocked".into(), input_schema: json!({"type":"object"}) },
        ],
        initial_store: BTreeMap::new(),
        limits: ExecutionLimits::default(),
    };

    let result = runner.run(&ctx, req, Arc::new(EchoAndDenyExecutor), recorder).await.expect("sandboxed worker run succeeds");
    assert_eq!(result.outcome.return_value, Some(json!({ "sum": 42, "denied": "blocked by policy" })));
    assert_eq!(result.outcome.blocks, vec![OutputBlock::Text { text: "sum=42 denied=blocked by policy".into() }]);
    assert_eq!(result.outcome.store.get("sum"), Some(&json!(42)));
    assert_eq!(result.nested.parent_tool_call_id, "call-parent-e2e");
    assert_eq!(result.nested.total_calls, 3);
    assert_eq!(result.nested.failed_calls, 1);
    assert_eq!(result.nested.nested_usage.input_tokens, 30);
    assert_eq!(result.nested.nested_usage.output_tokens, 20);
    assert!((result.nested.nested_usage.cost_usd - 0.001).abs() < 1e-9);

    let events = observer.0.lock().unwrap();
    assert_eq!(events.len(), 6);
    assert!(events.iter().all(|e| match e {
        NestedCallEvent::Started { parent_tool_call_id, .. } | NestedCallEvent::Finished { parent_tool_call_id, .. } => {
            parent_tool_call_id == "call-parent-e2e"
        }
    }));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn real_macos_seatbelt_worker_blocks_malicious_loops_deadlocks_and_oom() {
    if !easyhub_testkit::exists(std::path::Path::new(easyhub_sandboxing::seatbelt::SEATBELT_EXECUTABLE)) {
        return;
    }
    let fixture = PathBuf::from(env!("CARGO_BIN_EXE_codemode_worker_fixture"));
    let temp = tempfile::tempdir().expect("temp");
    let cwd = easyhub_testkit::canonical(temp.path());
    let tokens = easyhub_rt::testing::tokens();
    let pm = Arc::new(easyhub_spawn::LocalProcessManager::new(tokens.spawn_io, easyhub_spawn::ProcessConfig::default()));
    let ctx = make_ctx(&cwd, pm);
    let runner = SandboxedProcessRunner::new(WorkerBinary { program: fixture, args: Vec::new() });

    // 1. while (true) await null -> TimedOut
    let mut spin_req =
        RunRequest { script: "while (true) { await null; }".into(), tools: Vec::new(), initial_store: BTreeMap::new(), limits: ExecutionLimits::default() };
    spin_req.limits.timeout_ms = 150;
    let rec1 = Arc::new(NestedCallRecorder::new(&ctx.call_id, RecorderLimits::default(), None));
    let err1 = runner.run(&ctx, spin_req, Arc::new(EchoAndDenyExecutor), rec1).await.unwrap_err();
    assert_eq!(err1.code, WorkerErrorCode::TimedOut, "got {err1:?}");

    // 2. Unresolved promise -> Stalled immediately
    let stall_req =
        RunRequest { script: "await new Promise(() => {});".into(), tools: Vec::new(), initial_store: BTreeMap::new(), limits: ExecutionLimits::default() };
    let rec2 = Arc::new(NestedCallRecorder::new(&ctx.call_id, RecorderLimits::default(), None));
    let err2 = runner.run(&ctx, stall_req, Arc::new(EchoAndDenyExecutor), rec2).await.unwrap_err();
    assert_eq!(err2.code, WorkerErrorCode::Stalled, "got {err2:?}");

    // 3. Memory bomb -> MemoryLimitExceeded (or isolated worker exit) without harming host process
    let mut oom_req = RunRequest {
        script: "const a = []; while (true) { a.push('x'.repeat(256 * 1024)); }".into(),
        tools: Vec::new(),
        initial_store: BTreeMap::new(),
        limits: ExecutionLimits::default(),
    };
    oom_req.limits.memory_limit_bytes = 8 * 1024 * 1024;
    let rec3 = Arc::new(NestedCallRecorder::new(&ctx.call_id, RecorderLimits::default(), None));
    let err3 = runner.run(&ctx, oom_req, Arc::new(EchoAndDenyExecutor), rec3).await.unwrap_err();
    assert_eq!(err3.code, WorkerErrorCode::MemoryLimitExceeded, "got {err3:?}");
}

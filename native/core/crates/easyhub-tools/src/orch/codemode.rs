//! Opt-in `codemode` orchestration tool: runs model-generated JS inside the dual-isolated
//! `easyhub-codemode` sandboxed worker (`rquickjs` + OS `ZeroAccess` sandbox) and routes nested
//! `tools.<id>(args)` calls through [`ToolDispatcher`] (policy, approvals, hooks) while keeping
//! nested calls out of LLM history and recording bounded UI metadata in [`NestedCallRecorder`].

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use easyhub_codemode::CodemodeRunner;
use easyhub_codemode::DEFAULT_MAX_DTS_BYTES;
use easyhub_codemode::ExecutionLimits;
use easyhub_codemode::HostToolExecutor;
use easyhub_codemode::NestedCallObserver;
use easyhub_codemode::NestedCallRecorder;
use easyhub_codemode::OutputBlock;
use easyhub_codemode::RecorderLimits;
use easyhub_codemode::RunRequest;
use easyhub_codemode::ToolDescriptor;
use easyhub_codemode::WorkerError;
use easyhub_codemode::WorkerErrorCode;
use easyhub_codemode::assign_tool_ids;
use easyhub_codemode::render_typescript_declarations;
use easyhub_core_api::domain::tool::ImageData;
use easyhub_core_api::domain::tool::Tool;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolError;
use easyhub_core_api::domain::tool::ToolErrorCode;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolOutput;
use easyhub_core_api::domain::tool::ToolPart;
use easyhub_core_api::domain::tool::ToolSpec;
use easyhub_protocol::JsonValue;
use easyhub_protocol::ThreadId;
use serde_json::Value;
use serde_json::json;

use super::bridge::CatalogView;
use super::bridge::ToolDispatcher;
use super::util::spec_from_def;

// WHY: Prevents recursive VM spawning (`codemode` -> `codemode`) and pointless bridge meta-tool indirection.
const FORBIDDEN_NESTED_TOOLS: [&str; 4] = ["codemode", "load_tool", "call_tool", "tool_search"];

/// Opt-in `codemode` tool front end bridging `CatalogView` + `ToolDispatcher` to [`CodemodeRunner`].
pub struct CodemodeTool {
    spec: ToolSpec,
    catalog: Arc<dyn CatalogView>,
    dispatcher: Arc<dyn ToolDispatcher>,
    runner: Arc<dyn CodemodeRunner>,
    observer: Option<Arc<dyn NestedCallObserver>>,
    default_limits: ExecutionLimits,
}

impl CodemodeTool {
    pub fn new(catalog: Arc<dyn CatalogView>, dispatcher: Arc<dyn ToolDispatcher>, runner: Arc<dyn CodemodeRunner>) -> Self {
        Self {
            spec: spec_from_def(include_str!("defs/codemode.json"), false, &[]),
            catalog,
            dispatcher,
            runner,
            observer: None,
            default_limits: ExecutionLimits::default(),
        }
    }

    #[must_use]
    pub fn with_observer(mut self, observer: Arc<dyn NestedCallObserver>) -> Self {
        self.observer = Some(observer);
        self
    }

    #[must_use]
    pub fn with_limits(mut self, limits: ExecutionLimits) -> Self {
        self.default_limits = limits;
        self
    }

    /// Computes the exposed, non-blocked, non-recursive tool descriptors for `thread`.
    pub fn exposed_descriptors(&self, thread: &ThreadId) -> Vec<ToolDescriptor> {
        let docs: Vec<_> = self
            .catalog
            .available(thread)
            .into_iter()
            .filter(|doc| !is_forbidden_nested_tool(&doc.name) && self.catalog.block_reason(thread, &doc.name).is_none())
            .collect();
        let names: Vec<&str> = docs.iter().map(|d| d.name.as_str()).collect();
        let ids = assign_tool_ids(&names);
        docs.into_iter().zip(ids).map(|(doc, id)| ToolDescriptor { id, name: doc.name, description: doc.description, input_schema: doc.input_schema }).collect()
    }

    /// Renders compact TypeScript declarations summarizing the tools callable inside `codemode`.
    pub fn typescript_declarations(&self, thread: &ThreadId) -> String {
        let descriptors = self.exposed_descriptors(thread);
        render_typescript_declarations(&descriptors, DEFAULT_MAX_DTS_BYTES)
    }
}

fn is_forbidden_nested_tool(name: &str) -> bool {
    FORBIDDEN_NESTED_TOOLS.iter().any(|forbidden| name.eq_ignore_ascii_case(forbidden))
}

struct DispatcherExecutor {
    dispatcher: Arc<dyn ToolDispatcher>,
    allowed_tools: HashSet<String>,
}

#[async_trait]
impl HostToolExecutor for DispatcherExecutor {
    async fn execute(&self, ctx: &ToolContext, tool: &str, args: Value) -> ToolOutcome {
        if is_forbidden_nested_tool(tool) || !self.allowed_tools.contains(tool) {
            return Err(ToolError::new(
                ToolErrorCode::DeniedByPolicy { rule: "codemode_allowlist".to_owned() },
                format!("Error: CODEMODE_TOOL_DENIED: tool \"{tool}\" is not callable from codemode."),
            ));
        }
        self.dispatcher.dispatch(ctx, tool, args).await
    }
}

#[async_trait]
impl Tool for CodemodeTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn call(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        let Some(obj) = args.as_object() else {
            return Err(ToolError::new(
                ToolErrorCode::InvalidArgs { field: "code".to_owned(), reason: "codemode arguments must be a JSON object".to_owned() },
                "Error: INVALID_ARGUMENTS: codemode requires { code }.",
            ));
        };
        let extra: Vec<&str> = obj.keys().map(String::as_str).filter(|k| !matches!(*k, "code" | "store" | "timeout_ms")).collect();
        if !extra.is_empty() {
            let msg = format!("Error: INVALID_ARGUMENTS: codemode does not accept: {}.", extra.join(", "));
            return Err(ToolError::new(ToolErrorCode::InvalidArgs { field: extra[0].to_owned(), reason: msg.clone() }, msg));
        }
        let Some(code) = obj.get("code").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            return Err(ToolError::new(
                ToolErrorCode::InvalidArgs { field: "code".to_owned(), reason: "code must be a non-empty string".to_owned() },
                "Error: INVALID_ARGUMENTS: codemode requires a non-empty `code` string.",
            ));
        };

        let mut initial_store = BTreeMap::new();
        if let Some(raw_store) = obj.get("store") {
            let Some(map) = raw_store.as_object() else {
                return Err(ToolError::new(
                    ToolErrorCode::InvalidArgs { field: "store".to_owned(), reason: "store must be a JSON object".to_owned() },
                    "Error: INVALID_ARGUMENTS: `store` must be a JSON object.",
                ));
            };
            for (k, v) in map {
                initial_store.insert(k.clone(), v.clone());
            }
        }

        let mut limits = self.default_limits;
        if let Some(raw_timeout) = obj.get("timeout_ms") {
            let Some(ms) = raw_timeout.as_u64() else {
                return Err(ToolError::new(
                    ToolErrorCode::InvalidArgs { field: "timeout_ms".to_owned(), reason: "timeout_ms must be a positive integer".to_owned() },
                    "Error: INVALID_ARGUMENTS: `timeout_ms` must be a positive integer.",
                ));
            };
            limits.timeout_ms = ms;
        }

        let descriptors = self.exposed_descriptors(&ctx.thread_id);
        let allowed_tools: HashSet<String> = descriptors.iter().map(|d| d.name.clone()).collect();
        let request = RunRequest { script: code.to_owned(), tools: descriptors, initial_store, limits };
        if let Err(err) = request.validate() {
            return Err(map_worker_error(err));
        }

        let recorder = Arc::new(NestedCallRecorder::new(&ctx.call_id, RecorderLimits::default(), self.observer.clone()));
        let executor: Arc<dyn HostToolExecutor> = Arc::new(DispatcherExecutor { dispatcher: Arc::clone(&self.dispatcher), allowed_tools });

        let run_result = self.runner.run(ctx, request, executor, Arc::clone(&recorder)).await.map_err(map_worker_error)?;

        let mut parts = Vec::new();
        for block in &run_result.outcome.blocks {
            match block {
                OutputBlock::Text { text } => parts.push(ToolPart::Text(text.clone())),
                OutputBlock::Image { mime_type, data_base64 } => {
                    let bytes = BASE64_STANDARD.decode(data_base64).map_err(|e| {
                        ToolError::new(
                            ToolErrorCode::Failed { reason: format!("invalid image base64 from worker: {e}") },
                            format!("Error: invalid image output: {e}"),
                        )
                    })?;
                    parts.push(ToolPart::Image { mime: mime_type.clone(), data: ImageData::Bytes(bytes), width: None, height: None });
                }
            }
        }
        if parts.is_empty() {
            let rendered = match &run_result.outcome.return_value {
                Some(Value::String(s)) => s.clone(),
                Some(other) => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
                None => "(codemode completed with no output)".to_owned(),
            };
            parts.push(ToolPart::Text(rendered));
        }

        let meta = json!({
            "codemode": {
                "parentToolCallId": run_result.nested.parent_tool_call_id,
                "totalCalls": run_result.nested.total_calls,
                "failedCalls": run_result.nested.failed_calls,
                "argBytesRecorded": run_result.nested.arg_bytes_recorded,
                "nestedUsage": run_result.nested.nested_usage,
                "calls": run_result.nested.calls,
                "exited": run_result.outcome.exited,
                "promiseJobs": run_result.outcome.promise_jobs,
                "storeKeys": run_result.outcome.store.keys().cloned().collect::<Vec<_>>(),
            }
        });

        Ok(ToolOutput { parts, meta: Some(meta), explicit_success: true, ..ToolOutput::default() })
    }
}

fn map_worker_error(err: WorkerError) -> ToolError {
    let text = format!("Error: CODEMODE_{}: {}", err.code.as_str().to_ascii_uppercase(), err.message);
    let code = match err.code {
        WorkerErrorCode::InvalidInput | WorkerErrorCode::ArgLimitExceeded | WorkerErrorCode::StoreLimitExceeded => {
            ToolErrorCode::InvalidArgs { field: "code".to_owned(), reason: text.clone() }
        }
        WorkerErrorCode::TimedOut => ToolErrorCode::DeadlineExceeded { partial: false },
        WorkerErrorCode::Cancelled => ToolErrorCode::Cancelled,
        WorkerErrorCode::SandboxUnavailable => ToolErrorCode::Unavailable { capability: "codemode_sandbox".to_owned(), reason: text.clone() },
        WorkerErrorCode::OutputLimitExceeded => ToolErrorCode::TooLarge { limit: 0, actual: 0 },
        WorkerErrorCode::ToolCallLimitExceeded => ToolErrorCode::DeniedByPolicy { rule: "codemode_max_calls".to_owned() },
        WorkerErrorCode::ScriptError
        | WorkerErrorCode::MemoryLimitExceeded
        | WorkerErrorCode::StackOverflow
        | WorkerErrorCode::Stalled
        | WorkerErrorCode::ProtocolError
        | WorkerErrorCode::WorkerExited => ToolErrorCode::Failed { reason: text.clone() },
    };
    ToolError::new(code, text)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use easyhub_codemode::CodemodeRunResult;
    use easyhub_codemode::NestedCallEvent;
    use easyhub_codemode::ScriptOutcome;
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::mock::MockApprovalGate;
    use easyhub_core_api::domain::mock::MockFileService;
    use easyhub_core_api::domain::mock::MockProcessManager;
    use easyhub_core_api::domain::mock::MockProgress;
    use easyhub_core_api::domain::tool::CallOptions;
    use easyhub_core_api::domain::tool::SurfaceKind;
    use easyhub_core_api::domain::tool::ToolIo;
    use easyhub_protocol::ToolCallId;
    use easyhub_protocol::TurnId;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::orch::bridge::CallResolution;
    use crate::orch::bridge::ToolDoc;

    struct StubCatalog(Vec<ToolDoc>);

    #[async_trait]
    impl CatalogView for StubCatalog {
        fn available(&self, _: &ThreadId) -> Vec<ToolDoc> {
            self.0.clone()
        }
        fn is_eager(&self, _: &ThreadId, _: &str) -> bool {
            true
        }
        fn block_reason(&self, _: &ThreadId, name: &str) -> Option<String> {
            (name == "shell").then(|| "readonly mode".to_owned())
        }
        fn alias_members(&self, _: &str) -> Vec<String> {
            Vec::new()
        }
        fn mcp_server_members(&self, _: &ThreadId, _: &str) -> Vec<String> {
            Vec::new()
        }
        fn instructions_for(&self, _: &ThreadId, _: &[String]) -> String {
            String::new()
        }
        async fn announce(&self, _: &ThreadId, _: &[String]) {}
        fn resolve_call(&self, _: &ThreadId, name: &str) -> CallResolution {
            CallResolution::Direct(name.to_owned())
        }
    }

    struct RecordingDispatcher(Mutex<Vec<(String, Value)>>);

    #[async_trait]
    impl ToolDispatcher for RecordingDispatcher {
        async fn dispatch(&self, _ctx: &ToolContext, name: &str, arguments: Value) -> ToolOutcome {
            self.0.lock().unwrap().push((name.to_owned(), arguments.clone()));
            Ok(ToolOutput {
                parts: vec![ToolPart::Text(format!("ran:{name}"))],
                meta: Some(json!({ "usage": { "inputTokens": 25, "outputTokens": 10, "costUsd": 0.001 } })),
                ..ToolOutput::default()
            })
        }
    }

    /// Fake runner that invokes `executor` directly (verifying recursion/policy enforcement and recorder meta).
    struct DirectTestRunner;

    #[async_trait]
    impl CodemodeRunner for DirectTestRunner {
        async fn run(
            &self,
            ctx: &ToolContext,
            request: RunRequest,
            executor: Arc<dyn HostToolExecutor>,
            recorder: Arc<NestedCallRecorder>,
        ) -> Result<CodemodeRunResult, WorkerError> {
            let tok = recorder.begin_call("read", &json!({ "path": "a.rs" }))?;
            let out = executor
                .execute(ctx, "read", json!({ "path": "a.rs" }))
                .await
                .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, e.message_for_model))?;
            let usage = easyhub_codemode::NestedUsage::from_tool_meta(out.meta.as_ref());
            recorder.finish_call(tok, false, None, usage);

            // Attempt forbidden recursive `codemode` call -> must be denied fail-closed.
            let forged_err = executor.execute(ctx, "codemode", json!({ "code": "1" })).await.unwrap_err();
            assert!(forged_err.message_for_model.contains("CODEMODE_TOOL_DENIED"));

            // Attempt blocked `shell` call -> must be denied fail-closed.
            let blocked_err = executor.execute(ctx, "shell", json!({ "command": "ls" })).await.unwrap_err();
            assert!(blocked_err.message_for_model.contains("CODEMODE_TOOL_DENIED"));

            Ok(CodemodeRunResult {
                outcome: ScriptOutcome {
                    blocks: vec![OutputBlock::Text { text: format!("ran {} tools", request.tools.len()) }],
                    return_value: None,
                    exited: false,
                    store: request.initial_store,
                    tool_calls: 1,
                    promise_jobs: 2,
                },
                nested: recorder.summary(),
            })
        }
    }

    struct CollectObserver(Mutex<Vec<NestedCallEvent>>);
    impl NestedCallObserver for CollectObserver {
        fn on_event(&self, event: NestedCallEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn test_ctx() -> ToolContext {
        let tokens = easyhub_rt::testing::tokens();
        ToolContext {
            call_id: ToolCallId::from("call-cm-1"),
            thread_id: ThreadId::from("thread-cm-1"),
            turn_id: TurnId::from("turn-cm-1"),
            tool: "codemode".into(),
            cwd: AbsPath::new(std::env::temp_dir()).expect("abs"),
            surface: SurfaceKind::Lead,
            cancel: CancellationToken::new(),
            deadline: None,
            progress: Arc::new(MockProgress::default()),
            io: ToolIo { interactive: tokens.interactive_io, durability: tokens.durability_io, maintenance: tokens.maintenance_io },
            approvals: Arc::new(MockApprovalGate::default()),
            files: Arc::new(MockFileService::default()),
            processes: Arc::new(MockProcessManager::default()),
            options: CallOptions::default(),
            review: None,
        }
    }

    #[tokio::test]
    async fn codemode_tool_enforces_allowlist_recursion_guard_and_emits_bounded_meta() {
        let catalog = Arc::new(StubCatalog(vec![
            ToolDoc {
                name: "read".into(),
                description: "Read file".into(),
                input_schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
                annotations: json!({}),
            },
            ToolDoc { name: "shell".into(), description: "Run shell".into(), input_schema: json!({"type":"object"}), annotations: json!({}) },
            ToolDoc { name: "codemode".into(), description: "Self".into(), input_schema: json!({"type":"object"}), annotations: json!({}) },
            ToolDoc { name: "call_tool".into(), description: "Bridge".into(), input_schema: json!({"type":"object"}), annotations: json!({}) },
        ]));
        let dispatcher = Arc::new(RecordingDispatcher(Mutex::new(Vec::new())));
        let observer = Arc::new(CollectObserver(Mutex::new(Vec::new())));
        let tool = CodemodeTool::new(catalog, dispatcher.clone(), Arc::new(DirectTestRunner)).with_observer(observer.clone());

        let dts = tool.typescript_declarations(&ThreadId::from("thread-cm-1"));
        assert!(dts.contains("readonly read:"));
        assert!(!dts.contains("shell"));
        assert!(!dts.contains("codemode"));
        assert!(!dts.contains("call_tool"));

        let out = tool.call(&test_ctx(), json!({ "code": "await tools.read({ path: 'a.rs' });", "store": { "k": 1 } })).await.expect("codemode ok");
        assert_eq!(out.parts, vec![ToolPart::Text("ran 1 tools".into())]);
        let meta = out.meta.expect("meta attached");
        assert_eq!(meta["codemode"]["parentToolCallId"], "call-cm-1");
        assert_eq!(meta["codemode"]["totalCalls"], 1);
        assert_eq!(meta["codemode"]["nestedUsage"]["inputTokens"], 25);
        assert_eq!(meta["codemode"]["storeKeys"], json!(["k"]));
        assert_eq!(dispatcher.0.lock().unwrap().len(), 1);
        assert_eq!(observer.0.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn codemode_tool_rejects_unknown_fields_and_empty_code() {
        let catalog = Arc::new(StubCatalog(Vec::new()));
        let dispatcher = Arc::new(RecordingDispatcher(Mutex::new(Vec::new())));
        let tool = CodemodeTool::new(catalog, dispatcher, Arc::new(DirectTestRunner));
        let ctx = test_ctx();

        assert!(tool.call(&ctx, json!({ "code": "   " })).await.is_err());
        assert!(tool.call(&ctx, json!({ "code": "1", "evil": true })).await.is_err());
        assert!(tool.call(&ctx, json!({ "code": "1", "timeout_ms": 1 })).await.is_err());
    }
}

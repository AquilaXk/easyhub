//! Dual-isolated sandboxed JavaScript tool orchestration (`codemode`) for EasyHub.
//!
//! Runs model-generated JavaScript inside a capability-restricted `rquickjs` (QuickJS-NG, MIT) VM
//! hosted in an OS-sandboxed child worker (`easyhubd codemode-worker` under `SandboxPolicy::ZeroAccess`,
//! zero filesystem and network permissions), communicating over `easyhub-exthost`-compatible binary
//! stdio frames. Nested `tools.<id>(args)` invocations route back through EasyHub's ordinary tool
//! policy, approval, and hook pipeline while staying excluded from LLM transcript history and
//! tracked via bounded [`NestedCallRecorder`].

pub mod dts;
pub mod frame;
pub mod host;
pub mod protocol;
pub mod recorder;
pub mod vm;
pub mod worker;

pub use dts::DEFAULT_MAX_DTS_BYTES;
pub use dts::assign_tool_ids;
pub use dts::render_typescript_declarations;
pub use dts::sanitize_tool_id;
pub use host::CodemodeRunResult;
pub use host::CodemodeRunner;
pub use host::HostToolExecutor;
pub use host::SandboxedProcessRunner;
pub use host::WorkerBinary;
pub use protocol::ExecutionLimits;
pub use protocol::HostCallError;
pub use protocol::HostCallRequest;
pub use protocol::HostCallResponse;
pub use protocol::OutputBlock;
pub use protocol::RunRequest;
pub use protocol::ScriptOutcome;
pub use protocol::ToolDescriptor;
pub use protocol::WorkerError;
pub use protocol::WorkerErrorCode;
pub use recorder::DEFAULT_MAX_ARG_BYTES_PER_CALL;
pub use recorder::DEFAULT_MAX_ARG_BYTES_TOTAL;
pub use recorder::DEFAULT_MAX_CALLS;
pub use recorder::DEFAULT_MAX_ERROR_CHARS;
pub use recorder::NestedCallEvent;
pub use recorder::NestedCallObserver;
pub use recorder::NestedCallRecord;
pub use recorder::NestedCallRecorder;
pub use recorder::NestedCallSummary;
pub use recorder::NestedCallToken;
pub use recorder::NestedUsage;
pub use recorder::RecorderLimits;

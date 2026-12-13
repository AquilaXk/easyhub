//! Wire protocol types, capability limits, and fail-closed validation for `easyhub-codemode`.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

// WHY: Default QuickJS heap cap per script execution (64 MiB) prevents runaway allocations while supporting real multi-tool payloads.
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
// WHY: Hard upper ceiling for configurable QuickJS heap cap (256 MiB) so callers cannot disable memory bounding.
pub const MAX_MEMORY_LIMIT_BYTES: usize = 256 * 1024 * 1024;
// WHY: Minimum viable heap cap (2 MiB) so QuickJS intrinsics can initialize cleanly.
pub const MIN_MEMORY_LIMIT_BYTES: usize = 2 * 1024 * 1024;

// WHY: Default QuickJS call stack cap (1 MiB) catches unbounded recursion well before OS stack overflow.
pub const DEFAULT_MAX_STACK_BYTES: usize = 1024 * 1024;
// WHY: Hard upper ceiling on QuickJS call stack (4 MiB).
pub const MAX_STACK_BYTES: usize = 4 * 1024 * 1024;
// WHY: Minimum viable stack size (64 KiB) for evaluating scripts and async wrappers.
pub const MIN_STACK_BYTES: usize = 64 * 1024;

// WHY: Default wall-clock execution limit (30 seconds) bounds runaway JS loops and stalled tool chains.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
// WHY: Hard wall-clock ceiling (5 minutes) prevents unbounded worker lifetimes.
pub const MAX_TIMEOUT_MS: u64 = 300_000;
// WHY: Minimum meaningful timeout (50 ms) avoids zero-timeout misconfigurations.
pub const MIN_TIMEOUT_MS: u64 = 50;

// WHY: Bounds microtask promise-job spinning (e.g. `while (true) await null`) even under fast CPUs.
pub const DEFAULT_MAX_PROMISE_JOBS: u64 = 100_000;
// WHY: Hard upper cap on promise-job steps per execution.
pub const MAX_PROMISE_JOBS: u64 = 1_000_000;

// WHY: Bounds script source size accepted across IPC and into QuickJS compilation.
pub const MAX_SCRIPT_BYTES: usize = 256 * 1024;
// WHY: Bounds exposed tool catalog entries bound onto the JS `tools` namespace and `ALL_TOOLS`.
pub const MAX_TOOLS: usize = 512;

// COUPLING: Matches `NestedCallRecorder::DEFAULT_MAX_CALLS` (256 calls per codemode run).
pub const DEFAULT_MAX_TOOL_CALLS: u32 = 256;
// WHY: Bounds concurrent `Promise.all([tools.*])` tool dispatches from one script.
pub const DEFAULT_MAX_IN_FLIGHT_CALLS: usize = 16;
// WHY: Bounds serialized JSON argument bytes for a single `tools.<id>(args)` invocation.
pub const DEFAULT_MAX_CALL_ARG_BYTES: usize = 64 * 1024;

// WHY: Bounds total emitted `text()` / `image()` output blocks per script execution.
pub const MAX_OUTPUT_BLOCKS: usize = 64;
// WHY: Bounds total emitted text bytes across `text()` calls and return values (512 KiB).
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 512 * 1024;
// WHY: Bounds `image()` blocks per script execution to prevent context blowup.
pub const MAX_IMAGES: usize = 8;
// WHY: Bounds decoded byte length of a single `image()` block (4 MiB).
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
// WHY: Bounds total decoded image bytes across all `image()` blocks in one run (8 MiB).
pub const MAX_TOTAL_IMAGE_BYTES: usize = 8 * 1024 * 1024;

// WHY: Bounds synchronous `store`/`load` key-value state carried in the VM and returned across IPC.
pub const MAX_STORE_ENTRIES: usize = 128;
pub const MAX_STORE_KEY_BYTES: usize = 256;
pub const MAX_STORE_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_STORE_TOTAL_BYTES: usize = 256 * 1024;

// WHY: Bounds JSON nesting depth when converting values between QuickJS and `serde_json::Value`.
pub const MAX_JSON_DEPTH: usize = 32;

// WHY: Closed allowlist of raster image MIME types accepted by `image()` and validated on both worker and host.
pub const ALLOWED_IMAGE_MIMES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// Resource and safety limits enforced fail-closed by both host and worker.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionLimits {
    pub memory_limit_bytes: usize,
    pub max_stack_size_bytes: usize,
    pub timeout_ms: u64,
    pub max_promise_jobs: u64,
    pub max_tool_calls: u32,
    pub max_in_flight_calls: usize,
    pub max_call_arg_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for ExecutionLimits {
    fn default() -> Self {
        Self {
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            max_stack_size_bytes: DEFAULT_MAX_STACK_BYTES,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            max_promise_jobs: DEFAULT_MAX_PROMISE_JOBS,
            max_tool_calls: DEFAULT_MAX_TOOL_CALLS,
            max_in_flight_calls: DEFAULT_MAX_IN_FLIGHT_CALLS,
            max_call_arg_bytes: DEFAULT_MAX_CALL_ARG_BYTES,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

impl ExecutionLimits {
    /// Validates every limit fail-closed so neither host nor worker accepts unbounded or zero ceilings.
    pub fn validate(&self) -> Result<(), WorkerError> {
        if !(MIN_MEMORY_LIMIT_BYTES..=MAX_MEMORY_LIMIT_BYTES).contains(&self.memory_limit_bytes) {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("memory_limit_bytes {} is out of bounds ({MIN_MEMORY_LIMIT_BYTES}..={MAX_MEMORY_LIMIT_BYTES})", self.memory_limit_bytes),
            ));
        }
        if !(MIN_STACK_BYTES..=MAX_STACK_BYTES).contains(&self.max_stack_size_bytes) {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("max_stack_size_bytes {} is out of bounds ({MIN_STACK_BYTES}..={MAX_STACK_BYTES})", self.max_stack_size_bytes),
            ));
        }
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("timeout_ms {} is out of bounds ({MIN_TIMEOUT_MS}..={MAX_TIMEOUT_MS})", self.timeout_ms),
            ));
        }
        if self.max_promise_jobs == 0 || self.max_promise_jobs > MAX_PROMISE_JOBS {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("max_promise_jobs {} is out of bounds (1..={MAX_PROMISE_JOBS})", self.max_promise_jobs),
            ));
        }
        if self.max_tool_calls == 0 || self.max_tool_calls > DEFAULT_MAX_TOOL_CALLS {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("max_tool_calls {} is out of bounds (1..={DEFAULT_MAX_TOOL_CALLS})", self.max_tool_calls),
            ));
        }
        if self.max_in_flight_calls == 0 || self.max_in_flight_calls > DEFAULT_MAX_IN_FLIGHT_CALLS {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("max_in_flight_calls {} is out of bounds (1..={DEFAULT_MAX_IN_FLIGHT_CALLS})", self.max_in_flight_calls),
            ));
        }
        if self.max_call_arg_bytes == 0 || self.max_call_arg_bytes > DEFAULT_MAX_CALL_ARG_BYTES * 4 {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("max_call_arg_bytes {} is out of bounds (1..={})", self.max_call_arg_bytes, DEFAULT_MAX_CALL_ARG_BYTES * 4),
            ));
        }
        if self.max_output_bytes == 0 || self.max_output_bytes > DEFAULT_MAX_OUTPUT_BYTES * 4 {
            return Err(WorkerError::new(
                WorkerErrorCode::InvalidInput,
                format!("max_output_bytes {} is out of bounds (1..={})", self.max_output_bytes, DEFAULT_MAX_OUTPUT_BYTES * 4),
            ));
        }
        Ok(())
    }
}

/// One tool exposed to the sandboxed script via `tools.<id>(args)` and `ALL_TOOLS`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptor {
    /// Sanitized JS identifier bound on `tools.<id>`.
    pub id: String,
    /// Canonical EasyHub tool name dispatched through `ToolDispatcher`.
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Output blocks emitted by `text()` and `image()` inside the sandboxed script.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OutputBlock {
    Text { text: String },
    Image { mime_type: String, data_base64: String },
}

/// Payload of a `RUN` frame sent from host to worker.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub script: String,
    pub tools: Vec<ToolDescriptor>,
    #[serde(default)]
    pub initial_store: BTreeMap<String, Value>,
    #[serde(default)]
    pub limits: ExecutionLimits,
}

impl RunRequest {
    /// Validates script length, catalog size, initial store caps, and execution limits fail-closed.
    pub fn validate(&self) -> Result<(), WorkerError> {
        self.limits.validate()?;
        if self.script.is_empty() {
            return Err(WorkerError::new(WorkerErrorCode::InvalidInput, "script must not be empty"));
        }
        if self.script.len() > MAX_SCRIPT_BYTES {
            return Err(WorkerError::new(WorkerErrorCode::InvalidInput, format!("script byte length {} exceeds limit {MAX_SCRIPT_BYTES}", self.script.len())));
        }
        if self.tools.len() > MAX_TOOLS {
            return Err(WorkerError::new(WorkerErrorCode::InvalidInput, format!("tool count {} exceeds limit {MAX_TOOLS}", self.tools.len())));
        }
        if self.initial_store.len() > MAX_STORE_ENTRIES {
            return Err(WorkerError::new(
                WorkerErrorCode::StoreLimitExceeded,
                format!("initial store entry count {} exceeds limit {MAX_STORE_ENTRIES}", self.initial_store.len()),
            ));
        }
        let mut total_bytes: usize = 0;
        for (key, value) in &self.initial_store {
            if key.is_empty() || key.len() > MAX_STORE_KEY_BYTES {
                return Err(WorkerError::new(
                    WorkerErrorCode::StoreLimitExceeded,
                    format!("store key length {} is out of bounds (1..={MAX_STORE_KEY_BYTES})", key.len()),
                ));
            }
            let encoded_len = serde_json::to_vec(value).map_or(usize::MAX, |v| v.len());
            if encoded_len > MAX_STORE_VALUE_BYTES {
                return Err(WorkerError::new(
                    WorkerErrorCode::StoreLimitExceeded,
                    format!("store value for key \"{key}\" ({encoded_len} bytes) exceeds limit {MAX_STORE_VALUE_BYTES}"),
                ));
            }
            total_bytes = total_bytes.saturating_add(key.len()).saturating_add(encoded_len);
            if total_bytes > MAX_STORE_TOTAL_BYTES {
                return Err(WorkerError::new(
                    WorkerErrorCode::StoreLimitExceeded,
                    format!("initial store total bytes {total_bytes} exceeds limit {MAX_STORE_TOTAL_BYTES}"),
                ));
            }
        }
        Ok(())
    }
}

/// Payload of a `TOOL_CALL` frame sent from worker to host.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCallRequest {
    pub tool: String,
    pub args: Value,
}

/// Error returned inside a `TOOL_RESULT` frame when a nested host tool call fails or is denied.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCallError {
    pub code: String,
    pub message: String,
}

/// Payload of a `TOOL_RESULT` frame sent from host to worker.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCallResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<HostCallError>,
}

impl HostCallResponse {
    pub fn ok(value: Value) -> Self {
        Self { ok: Some(value), err: None }
    }

    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { ok: None, err: Some(HostCallError { code: code.into(), message: message.into() }) }
    }
}

/// Successful execution outcome emitted in a `RESULT` frame.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptOutcome {
    pub blocks: Vec<OutputBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_value: Option<Value>,
    pub exited: bool,
    #[serde(default)]
    pub store: BTreeMap<String, Value>,
    pub tool_calls: u32,
    pub promise_jobs: u64,
}

impl ScriptOutcome {
    /// Host-side fail-closed validation of an untrusted worker's `RESULT` payload against
    /// all output, image, store, and tool-call ceilings.
    pub fn validate(&self, limits: &ExecutionLimits) -> Result<(), WorkerError> {
        if self.tool_calls > limits.max_tool_calls {
            return Err(WorkerError::new(
                WorkerErrorCode::ProtocolError,
                format!("worker reported {} tool calls exceeding limit {}", self.tool_calls, limits.max_tool_calls),
            ));
        }
        if self.blocks.len() > MAX_OUTPUT_BLOCKS {
            return Err(WorkerError::new(
                WorkerErrorCode::OutputLimitExceeded,
                format!("worker output block count {} exceeds limit {MAX_OUTPUT_BLOCKS}", self.blocks.len()),
            ));
        }
        let mut text_bytes: usize = 0;
        let mut image_count: usize = 0;
        let mut image_bytes: usize = 0;
        let max_b64_len = (MAX_IMAGE_BYTES / 3 + 2) * 4;
        for block in &self.blocks {
            match block {
                OutputBlock::Text { text } => {
                    text_bytes = text_bytes.saturating_add(text.len());
                    if text_bytes > limits.max_output_bytes {
                        return Err(WorkerError::new(
                            WorkerErrorCode::OutputLimitExceeded,
                            format!("worker output text bytes ({text_bytes}) exceed limit ({})", limits.max_output_bytes),
                        ));
                    }
                }
                OutputBlock::Image { mime_type, data_base64 } => {
                    if !ALLOWED_IMAGE_MIMES.contains(&mime_type.as_str()) {
                        return Err(WorkerError::new(WorkerErrorCode::ProtocolError, format!("worker emitted unsupported image mimeType \"{mime_type}\"")));
                    }
                    image_count += 1;
                    if image_count > MAX_IMAGES {
                        return Err(WorkerError::new(
                            WorkerErrorCode::OutputLimitExceeded,
                            format!("worker image block count ({image_count}) exceeds limit ({MAX_IMAGES})"),
                        ));
                    }
                    if data_base64.is_empty() || data_base64.len() > max_b64_len {
                        return Err(WorkerError::new(
                            WorkerErrorCode::OutputLimitExceeded,
                            format!("worker image base64 length ({}) is out of bounds", data_base64.len()),
                        ));
                    }
                    let decoded = BASE64_STANDARD
                        .decode(data_base64)
                        .map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, format!("worker emitted invalid image base64: {e}")))?;
                    if decoded.is_empty() || decoded.len() > MAX_IMAGE_BYTES {
                        return Err(WorkerError::new(
                            WorkerErrorCode::OutputLimitExceeded,
                            format!("worker image decoded bytes ({}) out of bounds (1..={MAX_IMAGE_BYTES})", decoded.len()),
                        ));
                    }
                    image_bytes = image_bytes.saturating_add(decoded.len());
                    if image_bytes > MAX_TOTAL_IMAGE_BYTES {
                        return Err(WorkerError::new(
                            WorkerErrorCode::OutputLimitExceeded,
                            format!("worker total decoded image bytes ({image_bytes}) exceed limit ({MAX_TOTAL_IMAGE_BYTES})"),
                        ));
                    }
                }
            }
        }
        if let Some(ref val) = self.return_value {
            let encoded_len = serde_json::to_vec(val).map_or(usize::MAX, |b| b.len());
            if text_bytes.saturating_add(encoded_len) > limits.max_output_bytes {
                return Err(WorkerError::new(
                    WorkerErrorCode::OutputLimitExceeded,
                    format!("worker return value pushes total output past limit ({} bytes)", limits.max_output_bytes),
                ));
            }
        }
        if self.store.len() > MAX_STORE_ENTRIES {
            return Err(WorkerError::new(
                WorkerErrorCode::StoreLimitExceeded,
                format!("worker store entry count {} exceeds limit {MAX_STORE_ENTRIES}", self.store.len()),
            ));
        }
        let mut total_store_bytes: usize = 0;
        for (key, value) in &self.store {
            if key.is_empty() || key.len() > MAX_STORE_KEY_BYTES {
                return Err(WorkerError::new(
                    WorkerErrorCode::StoreLimitExceeded,
                    format!("worker store key length {} is out of bounds (1..={MAX_STORE_KEY_BYTES})", key.len()),
                ));
            }
            let encoded_len = serde_json::to_vec(value).map_or(usize::MAX, |v| v.len());
            if encoded_len > MAX_STORE_VALUE_BYTES {
                return Err(WorkerError::new(
                    WorkerErrorCode::StoreLimitExceeded,
                    format!("worker store value ({encoded_len} bytes) exceeds limit {MAX_STORE_VALUE_BYTES}"),
                ));
            }
            total_store_bytes = total_store_bytes.saturating_add(key.len()).saturating_add(encoded_len);
            if total_store_bytes > MAX_STORE_TOTAL_BYTES {
                return Err(WorkerError::new(
                    WorkerErrorCode::StoreLimitExceeded,
                    format!("worker store total bytes ({total_store_bytes}) exceed limit {MAX_STORE_TOTAL_BYTES}"),
                ));
            }
        }
        Ok(())
    }
}

/// Closed set of fail-closed worker/execution error codes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerErrorCode {
    InvalidInput,
    ScriptError,
    TimedOut,
    MemoryLimitExceeded,
    StackOverflow,
    Stalled,
    Cancelled,
    ToolCallLimitExceeded,
    OutputLimitExceeded,
    ArgLimitExceeded,
    StoreLimitExceeded,
    ProtocolError,
    SandboxUnavailable,
    WorkerExited,
}

impl WorkerErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid_input",
            Self::ScriptError => "script_error",
            Self::TimedOut => "timed_out",
            Self::MemoryLimitExceeded => "memory_limit_exceeded",
            Self::StackOverflow => "stack_overflow",
            Self::Stalled => "stalled",
            Self::Cancelled => "cancelled",
            Self::ToolCallLimitExceeded => "tool_call_limit_exceeded",
            Self::OutputLimitExceeded => "output_limit_exceeded",
            Self::ArgLimitExceeded => "arg_limit_exceeded",
            Self::StoreLimitExceeded => "store_limit_exceeded",
            Self::ProtocolError => "protocol_error",
            Self::SandboxUnavailable => "sandbox_unavailable",
            Self::WorkerExited => "worker_exited",
        }
    }
}

/// Typed error returned by the codemode worker or host supervisor.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerError {
    pub code: WorkerErrorCode,
    pub message: String,
}

impl WorkerError {
    pub fn new(code: WorkerErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl fmt::Display for WorkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for WorkerError {}

/// Payload of a `RESULT` frame sent from worker to host.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultEnvelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<ScriptOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<WorkerError>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn empty_outcome() -> ScriptOutcome {
        ScriptOutcome { blocks: Vec::new(), return_value: None, exited: false, store: BTreeMap::new(), tool_calls: 0, promise_jobs: 0 }
    }

    #[test]
    fn validates_untrusted_worker_outcome_fail_closed() {
        let limits = ExecutionLimits::default();
        assert!(empty_outcome().validate(&limits).is_ok());

        // Disallowed image MIME from compromised worker must fail closed.
        let mut bad_mime = empty_outcome();
        bad_mime.blocks.push(OutputBlock::Image { mime_type: "text/html".into(), data_base64: BASE64_STANDARD.encode(b"<script>") });
        assert_eq!(bad_mime.validate(&limits).unwrap_err().code, WorkerErrorCode::ProtocolError);

        // Invalid base64 from compromised worker must fail closed.
        let mut bad_b64 = empty_outcome();
        bad_b64.blocks.push(OutputBlock::Image { mime_type: "image/png".into(), data_base64: "!!!not-base64!!!".into() });
        assert_eq!(bad_b64.validate(&limits).unwrap_err().code, WorkerErrorCode::ProtocolError);

        // Excessive text blocks exceed MAX_OUTPUT_BLOCKS.
        let mut too_many_blocks = empty_outcome();
        for _ in 0..=MAX_OUTPUT_BLOCKS {
            too_many_blocks.blocks.push(OutputBlock::Text { text: "a".into() });
        }
        assert_eq!(too_many_blocks.validate(&limits).unwrap_err().code, WorkerErrorCode::OutputLimitExceeded);

        // Oversized return_value exceeds limits.max_output_bytes.
        let mut tight = limits;
        tight.max_output_bytes = 64;
        let mut big_ret = empty_outcome();
        big_ret.return_value = Some(json!("x".repeat(128)));
        assert_eq!(big_ret.validate(&tight).unwrap_err().code, WorkerErrorCode::OutputLimitExceeded);

        // Excessive store entries exceed MAX_STORE_ENTRIES.
        let mut big_store = empty_outcome();
        for i in 0..=MAX_STORE_ENTRIES {
            big_store.store.insert(format!("k{i}"), json!(1));
        }
        assert_eq!(big_store.validate(&limits).unwrap_err().code, WorkerErrorCode::StoreLimitExceeded);
    }
}

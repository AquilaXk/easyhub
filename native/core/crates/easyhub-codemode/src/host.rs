//! Host-side OS-sandboxed `codemode` worker supervisor.
//!
//! Spawns `easyhubd codemode-worker` (or a configured worker binary) through [`ProcessManager`]
//! under [`SandboxPolicy::ZeroAccess`] (macOS Seatbelt, Linux Landlock+seccomp-bpf, Windows
//! AppContainer+Job Object — FS/Net 0 permissions, no child processes), exchanges binary frames
//! over stdio, and routes nested `tools.<id>` calls through [`HostToolExecutor`] and
//! [`NestedCallRecorder`].

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use easyhub_core_api::domain::process::CommandSpec as ProcessCommandSpec;
use easyhub_core_api::domain::process::EnvSpec;
use easyhub_core_api::domain::process::LinuxLandlockAccess;
use easyhub_core_api::domain::process::LinuxLandlockRule;
use easyhub_core_api::domain::process::LinuxProcessSandbox;
use easyhub_core_api::domain::process::OutputMode;
use easyhub_core_api::domain::process::OutputStream;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::ProcessSandbox;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_core_api::domain::process::WindowsJobLimitsSpec;
use easyhub_core_api::domain::process::WindowsProcessSandbox;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolOutput;
use easyhub_core_api::domain::tool::ToolPart;
use easyhub_core_api::domain::tool::ToolProgress;
use easyhub_protocol::ProcessHandle;
use easyhub_protocol::ToolCallId;
#[cfg(unix)]
use easyhub_rt::LaneToken as _;
use easyhub_rt::TaskClass;
use easyhub_sandboxing::CommandSpec as SandboxCommandSpec;
use easyhub_sandboxing::HostPlatform;
use easyhub_sandboxing::OsSandboxPolicy;
use easyhub_sandboxing::SandboxManager;
use easyhub_sandboxing::SandboxPolicy;
use easyhub_sandboxing::linux::LandlockAccess;
use serde_json::Value;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::frame;
use crate::frame::FrameError;
use crate::frame::WorkerFrameDecoder;
use crate::frame::WorkerToHost;
use crate::protocol::HostCallResponse;
use crate::protocol::RunRequest;
use crate::protocol::ScriptOutcome;
use crate::protocol::WorkerError;
use crate::protocol::WorkerErrorCode;
use crate::recorder::NestedCallRecorder;
use crate::recorder::NestedCallSummary;
use crate::recorder::NestedUsage;

// WHY: Gives the worker process a short startup/shutdown window beyond the JS wall-clock deadline before OS-level kill.
const WORKER_GRACE: Duration = Duration::from_secs(3);

// WHY: Bounds how long the host waits for the worker's initial `READY` frame before failing closed.
const READY_TIMEOUT: Duration = Duration::from_secs(10);

// WHY: Bounds graceful `BYE` stdin flush during shutdown so a hung worker never delays `kill_tree`.
const SHUTDOWN_BYE_TIMEOUT: Duration = Duration::from_millis(250);

// WHY: Bounds consecutive rejected `TOOL_CALL` frames from a misbehaving worker before failing closed with `ProtocolError`.
const MAX_REJECTED_TOOL_CALLS: u32 = 32;

// WHY: Bounds stderr bytes retained for diagnostic error reporting if a worker crashes.
const MAX_STDERR_BYTES: usize = 8 * 1024;

/// Worker executable specification (defaults to `current_exe() codemode-worker`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WorkerBinary {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl WorkerBinary {
    pub fn current_exe_worker() -> std::io::Result<Self> {
        Ok(Self { program: std::env::current_exe()?, args: vec!["codemode-worker".to_owned()] })
    }
}

/// Callback implemented by `easyhub-tools` to dispatch nested `tools.<id>` calls through the
/// ordinary policy/approval/hook pipeline without polluting LLM history.
#[async_trait]
pub trait HostToolExecutor: Send + Sync {
    async fn execute(&self, ctx: &ToolContext, tool: &str, args: Value) -> ToolOutcome;
}

/// Result of one sandboxed `codemode` execution together with its bounded nested-call summary.
#[derive(Clone, Debug)]
pub struct CodemodeRunResult {
    pub outcome: ScriptOutcome,
    pub nested: NestedCallSummary,
}

/// Abstract runner trait so callers and unit tests can swap or inspect execution backends cleanly.
#[async_trait]
pub trait CodemodeRunner: Send + Sync {
    async fn run(
        &self,
        ctx: &ToolContext,
        request: RunRequest,
        executor: Arc<dyn HostToolExecutor>,
        recorder: Arc<NestedCallRecorder>,
    ) -> Result<CodemodeRunResult, WorkerError>;
}

/// Production runner: spawns a fresh OS-sandboxed (`SandboxPolicy::ZeroAccess`) worker process
/// per execution and drives the framed stdio protocol.
pub struct SandboxedProcessRunner {
    worker: WorkerBinary,
}

impl SandboxedProcessRunner {
    pub fn new(worker: WorkerBinary) -> Self {
        Self { worker }
    }

    /// Builds the OS-sandboxed [`SpawnRequest`] for the current (or explicit) host platform.
    /// Fails closed on any unsupported platform or invalid executable path.
    pub fn build_spawn_request(
        &self,
        ctx: &ToolContext,
        handle: ProcessHandle,
        time_limit: Duration,
        platform: HostPlatform,
    ) -> Result<SpawnRequest, WorkerError> {
        let policy = SandboxPolicy::zero_access(&self.worker.program);
        let program_str =
            self.worker.program.to_str().ok_or_else(|| WorkerError::new(WorkerErrorCode::SandboxUnavailable, "codemode worker path is not valid UTF-8"))?;
        let sandbox_cmd = SandboxCommandSpec {
            program: OsString::from(program_str),
            args: self.worker.args.iter().map(OsString::from).collect(),
            cwd: ctx.cwd.as_path().to_path_buf(),
            env: BTreeMap::new(),
        };
        let transformed = SandboxManager
            .try_transform_for_platform(sandbox_cmd, &policy, platform)
            .map_err(|e| WorkerError::new(WorkerErrorCode::SandboxUnavailable, e.to_string()))?;

        let (command, sandbox) = match transformed.os_policy {
            Some(OsSandboxPolicy::MacOsSeatbelt(_)) => {
                let new_program = transformed
                    .command
                    .program
                    .into_string()
                    .map_err(|_| WorkerError::new(WorkerErrorCode::SandboxUnavailable, "sandboxed program path is not UTF-8"))?;
                let mut new_args = Vec::with_capacity(transformed.command.args.len());
                for arg in transformed.command.args {
                    let s = arg.into_string().map_err(|_| WorkerError::new(WorkerErrorCode::SandboxUnavailable, "sandboxed argument is not UTF-8"))?;
                    new_args.push(s);
                }
                (ProcessCommandSpec::Argv { program: new_program, args: new_args }, None)
            }
            Some(OsSandboxPolicy::LinuxLandlockSeccomp(lp)) => (
                ProcessCommandSpec::Argv { program: program_str.to_owned(), args: self.worker.args.clone() },
                Some(ProcessSandbox::LinuxLandlockSeccomp(LinuxProcessSandbox {
                    min_landlock_abi: lp.min_landlock_abi,
                    no_new_privs: lp.no_new_privs,
                    allow_network: lp.allow_network,
                    no_child_processes: lp.no_child_processes,
                    rules: lp
                        .rules
                        .into_iter()
                        .map(|r| LinuxLandlockRule {
                            path: r.path,
                            access: match r.access {
                                LandlockAccess::ReadOnly => LinuxLandlockAccess::ReadOnly,
                                LandlockAccess::ReadOnlyNoExec => LinuxLandlockAccess::ReadOnlyNoExec,
                                LandlockAccess::ReadWrite => LinuxLandlockAccess::ReadWrite,
                            },
                        })
                        .collect(),
                    denied_syscalls: lp.denied_syscalls.into_iter().map(str::to_owned).collect(),
                })),
            ),
            Some(OsSandboxPolicy::WindowsAppContainerJob(wp)) => (
                ProcessCommandSpec::Argv { program: program_str.to_owned(), args: self.worker.args.clone() },
                Some(ProcessSandbox::WindowsAppContainerJob(WindowsProcessSandbox {
                    profile_name: wp.profile_name,
                    allow_network_capability: wp.allow_network_capability,
                    read_only_roots: wp.read_only_roots,
                    writable_roots: wp.writable_roots,
                    job_limits: WindowsJobLimitsSpec {
                        kill_on_job_close: wp.job_limits.kill_on_job_close,
                        disallow_breakaway: wp.job_limits.disallow_breakaway,
                        active_process_limit: wp.job_limits.active_process_limit,
                        memory_limit_bytes: wp.job_limits.memory_limit_bytes,
                    },
                })),
            ),
            None => {
                return Err(WorkerError::new(WorkerErrorCode::SandboxUnavailable, "zero-access sandbox policy produced no OS confinement descriptor"));
            }
        };

        Ok(SpawnRequest {
            handle,
            command,
            cwd: ctx.cwd.clone(),
            // Minimal scrubbed environment: do not leak host API keys or secrets into the untrusted JS worker.
            env: EnvSpec { inherit: false, set: Vec::new(), remove: Vec::new() },
            pty: None,
            stdin_piped: true,
            output: OutputMode::Separate,
            owner: ProcessOwner::Tool { thread_id: ctx.thread_id.clone(), tool_call_id: ctx.call_id.clone() },
            time_limit: Some(time_limit),
            no_child_processes: true,
            sandbox,
        })
    }
}

#[async_trait]
impl CodemodeRunner for SandboxedProcessRunner {
    async fn run(
        &self,
        ctx: &ToolContext,
        request: RunRequest,
        executor: Arc<dyn HostToolExecutor>,
        recorder: Arc<NestedCallRecorder>,
    ) -> Result<CodemodeRunResult, WorkerError> {
        request.validate()?;
        if ctx.cancel.is_cancelled() {
            return Err(WorkerError::new(WorkerErrorCode::Cancelled, "codemode call cancelled"));
        }

        let timeout_duration = Duration::from_millis(request.limits.timeout_ms);
        let os_time_limit = timeout_duration.saturating_add(WORKER_GRACE);
        static NEXT_WORKER_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = NEXT_WORKER_SEQ.fetch_add(1, Ordering::Relaxed);
        let handle = ProcessHandle::from(format!("codemode-{}-{}-{seq}", ctx.call_id.as_str(), std::process::id()));
        // On Unix, canonicalize symlinked worker executables on the interactive I/O lane so
        // literal OS sandbox rules (macOS Seatbelt / Linux Landlock) match the kernel-resolved target.
        let resolved_runner = resolve_worker_binary(ctx, &self.worker).await;
        let spawn_req = resolved_runner.build_spawn_request(ctx, handle.clone(), os_time_limit, HostPlatform::current())?;

        let (spawned, mut events) = ctx
            .processes
            .spawn_subscribed_cancellable(spawn_req, ctx.cancel.clone())
            .await
            .map_err(|e| WorkerError::new(WorkerErrorCode::SandboxUnavailable, format!("failed to spawn sandboxed codemode worker: {e}")))?;

        let run_outcome = drive_worker_session(ctx, &spawned.handle, &mut events, request, executor, Arc::clone(&recorder)).await;

        // Send BYE with a tight timeout only after a clean session; always close stdin and kill the worker tree.
        if run_outcome.is_ok() {
            let _ = easyhub_rt::time::timeout(SHUTDOWN_BYE_TIMEOUT, ctx.processes.write_stdin_whole(&spawned.handle, frame::encode_bye().to_vec())).await;
        }
        let _ = ctx.processes.close_stdin(&spawned.handle);
        let _ = ctx.processes.kill_tree(&spawned.handle).await;

        match run_outcome {
            Ok(outcome) => Ok(CodemodeRunResult { outcome, nested: recorder.summary() }),
            Err(err) => Err(err),
        }
    }
}

async fn resolve_worker_binary(ctx: &ToolContext, worker: &WorkerBinary) -> SandboxedProcessRunner {
    #[cfg(unix)]
    {
        let program = worker.program.clone();
        if let Ok(job) = ctx.io.interactive.submit(&ctx.cancel, move |lane| easyhub_fsio::canonicalize(lane, &program))
            && let Ok(Ok(canonical)) = job.await
        {
            return SandboxedProcessRunner::new(WorkerBinary { program: canonical, args: worker.args.clone() });
        }
    }
    let _ = ctx;
    SandboxedProcessRunner::new(worker.clone())
}

struct CancelOnDrop(CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct CompletedToolCall {
    host_call_id: u32,
    response: HostCallResponse,
}

async fn drive_worker_session(
    ctx: &ToolContext,
    handle: &ProcessHandle,
    events: &mut Box<dyn easyhub_core_api::domain::common::EventSource<ProcessEvent>>,
    request: RunRequest,
    executor: Arc<dyn HostToolExecutor>,
    recorder: Arc<NestedCallRecorder>,
) -> Result<ScriptOutcome, WorkerError> {
    let mut decoder = WorkerFrameDecoder::new();
    let mut stderr_tail = Vec::new();
    let max_in_flight = request.limits.max_in_flight_calls;
    let total_timeout = Duration::from_millis(request.limits.timeout_ms).saturating_add(WORKER_GRACE);

    // 1. Wait for READY frame (bounded by READY_TIMEOUT).
    let ready_res = easyhub_rt::time::timeout(READY_TIMEOUT, async {
        loop {
            if let Some(frame) = decoder.next_frame().map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))? {
                return match frame {
                    WorkerToHost::Ready => Ok(()),
                    other => Err(WorkerError::new(WorkerErrorCode::ProtocolError, format!("expected READY frame from worker, got {other:?}"))),
                };
            }
            tokio::select! {
                _ = ctx.cancel.cancelled() => return Err(WorkerError::new(WorkerErrorCode::Cancelled, "codemode call cancelled")),
                ev = events.next() => match ev {
                    Some(ProcessEvent::Output { stream: OutputStream::Stdout, bytes, .. }) => {
                        decoder.push(&bytes).map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?;
                    }
                    Some(ProcessEvent::Output { stream: OutputStream::Stderr | OutputStream::Pty, bytes, .. }) => {
                        append_stderr(&mut stderr_tail, &bytes);
                    }
                    Some(ProcessEvent::Exited { exit, .. }) => {
                        let detail = String::from_utf8_lossy(&stderr_tail);
                        return Err(WorkerError::new(
                            WorkerErrorCode::WorkerExited,
                            format!("codemode worker exited before READY ({:?}){}", exit.status, format_stderr_suffix(&detail)),
                        ));
                    }
                    None => {
                        return Err(WorkerError::new(WorkerErrorCode::WorkerExited, "codemode worker stream closed before READY"));
                    }
                }
            }
        }
    })
    .await;

    match ready_res {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return Err(err),
        Err(_) => return Err(WorkerError::new(WorkerErrorCode::TimedOut, "codemode worker timed out waiting for READY")),
    }

    // 2. Send RUN frame (call_id = 1).
    let call_id = 1u32;
    let run_bytes = frame::encode_run(call_id, &request).map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?;
    ctx.processes
        .write_stdin_whole(handle, run_bytes.to_vec())
        .await
        .map_err(|e| WorkerError::new(WorkerErrorCode::WorkerExited, format!("failed writing RUN frame to worker: {e}")))?;

    // 3. Drive bidirectional TOOL_CALL <-> TOOL_RESULT loop until RESULT frame arrives.
    // Cancel all in-flight spawned nested tool tasks automatically on ANY session exit path.
    let session_cancel = ctx.cancel.child_token();
    let _cancel_guard = CancelOnDrop(session_cancel.clone());
    let limits = request.limits;
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<CompletedToolCall>();
    let mut active_call_ids: HashSet<u32> = HashSet::new();
    let mut rejected_calls: u32 = 0;

    let session_fut = async {
        loop {
            while let Some(frame) = decoder.next_frame().map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))? {
                match frame {
                    WorkerToHost::Ready => {
                        return Err(WorkerError::new(WorkerErrorCode::ProtocolError, "duplicate READY frame from worker"));
                    }
                    WorkerToHost::ToolCall { host_call_id, request: call_req } => {
                        if active_call_ids.contains(&host_call_id) {
                            return Err(WorkerError::new(
                                WorkerErrorCode::ProtocolError,
                                format!("duplicate in-flight TOOL_CALL id {host_call_id} from worker"),
                            ));
                        }
                        if active_call_ids.len() >= max_in_flight {
                            rejected_calls += 1;
                            if rejected_calls > MAX_REJECTED_TOOL_CALLS {
                                return Err(WorkerError::new(WorkerErrorCode::ProtocolError, "worker exceeded rejected TOOL_CALL limit"));
                            }
                            let resp = HostCallResponse::err(
                                WorkerErrorCode::ToolCallLimitExceeded.as_str(),
                                format!("concurrent in-flight tool call limit reached ({max_in_flight})"),
                            );
                            let wire =
                                frame::encode_tool_result(host_call_id, &resp).map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?;
                            ctx.processes
                                .write_stdin_whole(handle, wire.to_vec())
                                .await
                                .map_err(|e| WorkerError::new(WorkerErrorCode::WorkerExited, format!("failed writing TOOL_RESULT: {e}")))?;
                            continue;
                        }
                        let token = match recorder.begin_call(&call_req.tool, &call_req.args) {
                            Ok(tok) => tok,
                            Err(limit_err) => {
                                rejected_calls += 1;
                                if rejected_calls > MAX_REJECTED_TOOL_CALLS {
                                    return Err(WorkerError::new(WorkerErrorCode::ProtocolError, "worker exceeded rejected TOOL_CALL limit"));
                                }
                                let resp = HostCallResponse::err(limit_err.code.as_str(), limit_err.message);
                                let wire = frame::encode_tool_result(host_call_id, &resp)
                                    .map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?;
                                ctx.processes
                                    .write_stdin_whole(handle, wire.to_vec())
                                    .await
                                    .map_err(|e| WorkerError::new(WorkerErrorCode::WorkerExited, format!("failed writing TOOL_RESULT: {e}")))?;
                                continue;
                            }
                        };
                        ctx.progress.progress(ToolProgress::Stage(format!("codemode → {}", call_req.tool)));
                        active_call_ids.insert(host_call_id);

                        let exec = Arc::clone(&executor);
                        let rec = Arc::clone(&recorder);
                        let tx = done_tx.clone();
                        let nested_ctx = clone_tool_context(ctx, token.call_id(), &call_req.tool, session_cancel.child_token());
                        let tool_name = call_req.tool;
                        let tool_args = call_req.args;

                        easyhub_rt::spawn("codemode.nested_call", TaskClass::Work, async move {
                            let outcome = exec.execute(&nested_ctx, &tool_name, tool_args).await;
                            let response = match outcome {
                                Ok(output) => {
                                    let usage = NestedUsage::from_tool_meta(output.meta.as_ref());
                                    rec.finish_call(token, false, None, usage);
                                    HostCallResponse::ok(tool_output_to_js_value(&output))
                                }
                                Err(err) => {
                                    rec.finish_call(token, true, Some(&err.message_for_model), None);
                                    HostCallResponse::err("tool_error", err.message_for_model)
                                }
                            };
                            let _ = tx.send(CompletedToolCall { host_call_id, response });
                        });
                    }
                    WorkerToHost::Result { call_id: got_id, envelope } => {
                        if got_id != call_id {
                            return Err(WorkerError::new(
                                WorkerErrorCode::ProtocolError,
                                format!("RESULT call id {got_id} does not match active call id {call_id}"),
                            ));
                        }
                        return match (envelope.ok, envelope.err) {
                            (Some(outcome), None) => {
                                outcome.validate(&limits)?;
                                Ok(outcome)
                            }
                            (_, Some(err)) => Err(err),
                            (None, None) => Err(WorkerError::new(WorkerErrorCode::ProtocolError, "empty RESULT envelope from worker")),
                        };
                    }
                }
            }

            tokio::select! {
                biased;
                _ = ctx.cancel.cancelled() => {
                    let _ = easyhub_rt::time::timeout(
                        SHUTDOWN_BYE_TIMEOUT,
                        ctx.processes.write_stdin_whole(handle, frame::encode_cancel(call_id).to_vec()),
                    )
                    .await;
                    return Err(WorkerError::new(WorkerErrorCode::Cancelled, "codemode call cancelled"));
                }
                completed = done_rx.recv(), if !active_call_ids.is_empty() => {
                    if let Some(done) = completed {
                        active_call_ids.remove(&done.host_call_id);
                        let wire = match frame::encode_tool_result(done.host_call_id, &done.response) {
                            Ok(bytes) => bytes,
                            Err(FrameError::Oversized(actual)) => {
                                let fallback = HostCallResponse::err(
                                    "tool_output_too_large",
                                    format!("nested tool output ({actual} bytes) exceeds IPC frame limit ({} bytes)", frame::MAX_FRAME_BYTES),
                                );
                                frame::encode_tool_result(done.host_call_id, &fallback)
                                    .map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?
                            }
                            Err(e) => return Err(WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string())),
                        };
                        ctx.processes
                            .write_stdin_whole(handle, wire.to_vec())
                            .await
                            .map_err(|e| WorkerError::new(WorkerErrorCode::WorkerExited, format!("failed writing TOOL_RESULT: {e}")))?;
                    }
                }
                ev = events.next() => match ev {
                    Some(ProcessEvent::Output { stream: OutputStream::Stdout, bytes, .. }) => {
                        decoder.push(&bytes).map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?;
                    }
                    Some(ProcessEvent::Output { stream: OutputStream::Stderr | OutputStream::Pty, bytes, .. }) => {
                        append_stderr(&mut stderr_tail, &bytes);
                    }
                    Some(ProcessEvent::Exited { exit, .. }) => {
                        let detail = String::from_utf8_lossy(&stderr_tail);
                        return Err(WorkerError::new(
                            WorkerErrorCode::WorkerExited,
                            format!("codemode worker exited unexpectedly ({:?}){}", exit.status, format_stderr_suffix(&detail)),
                        ));
                    }
                    None => {
                        return Err(WorkerError::new(WorkerErrorCode::WorkerExited, "codemode worker stdout closed unexpectedly"));
                    }
                }
            }
        }
    };

    match easyhub_rt::time::timeout(total_timeout, session_fut).await {
        Ok(res) => res,
        Err(_) => {
            let _ = easyhub_rt::time::timeout(SHUTDOWN_BYE_TIMEOUT, ctx.processes.write_stdin_whole(handle, frame::encode_cancel(call_id).to_vec())).await;
            Err(WorkerError::new(WorkerErrorCode::TimedOut, format!("codemode worker exceeded wall-clock timeout ({} ms)", request.limits.timeout_ms)))
        }
    }
}

fn clone_tool_context(ctx: &ToolContext, nested_call_id: &str, tool_name: &str, cancel: CancellationToken) -> ToolContext {
    ToolContext {
        call_id: ToolCallId::from(nested_call_id),
        thread_id: ctx.thread_id.clone(),
        turn_id: ctx.turn_id.clone(),
        tool: tool_name.to_owned(),
        cwd: ctx.cwd.clone(),
        surface: ctx.surface,
        cancel,
        deadline: ctx.deadline,
        progress: Arc::clone(&ctx.progress),
        io: ctx.io,
        approvals: Arc::clone(&ctx.approvals),
        files: Arc::clone(&ctx.files),
        processes: Arc::clone(&ctx.processes),
        options: ctx.options.clone(),
        review: ctx.review.clone(),
    }
}

/// Converts a nested [`ToolOutput`] into a clean JS-friendly JSON value returned to `await tools.<id>()`.
pub fn tool_output_to_js_value(output: &ToolOutput) -> Value {
    if output.parts.len() == 1 {
        match &output.parts[0] {
            ToolPart::Json(v) => return v.clone(),
            ToolPart::Text(s) => {
                if let Ok(parsed) = serde_json::from_str::<Value>(s)
                    && (parsed.is_object() || parsed.is_array())
                {
                    return parsed;
                }
                return Value::String(s.clone());
            }
            _ => {}
        }
    }
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for part in &output.parts {
        match part {
            ToolPart::Text(t) => texts.push(t.clone()),
            ToolPart::Json(v) => texts.push(v.to_string()),
            ToolPart::Image { mime, data, .. } => {
                if let easyhub_core_api::domain::tool::ImageData::Bytes(bytes) = data {
                    use base64::Engine as _;
                    images.push(json!({
                        "mimeType": mime,
                        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                    }));
                }
            }
            ToolPart::Document { mime, .. } => texts.push(format!("[document: {mime}]")),
            ToolPart::File { mime, filename, .. } => {
                texts.push(format!("[file: {} ({mime})]", filename.as_deref().unwrap_or("unnamed")));
            }
        }
    }
    if images.is_empty() { Value::String(texts.join("\n")) } else { json!({ "text": texts.join("\n"), "images": images }) }
}

fn append_stderr(buf: &mut Vec<u8>, chunk: &[u8]) {
    if buf.len() >= MAX_STDERR_BYTES {
        return;
    }
    let remaining = MAX_STDERR_BYTES - buf.len();
    buf.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
}

fn format_stderr_suffix(detail: &str) -> String {
    let trimmed = detail.trim();
    if trimmed.is_empty() { String::new() } else { format!(": {trimmed}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_ctx(cwd: &std::path::Path, pm: Arc<dyn easyhub_core_api::domain::process::ProcessManager>) -> ToolContext {
        let tokens = easyhub_rt::testing::tokens();
        ToolContext {
            call_id: easyhub_protocol::ToolCallId::from("call-parent-e2e"),
            thread_id: easyhub_protocol::ThreadId::from("thread-e2e"),
            turn_id: easyhub_protocol::TurnId::from("turn-e2e"),
            tool: "codemode".into(),
            cwd: easyhub_core_api::domain::common::AbsPath::new(cwd.to_path_buf()).expect("abs cwd"),
            surface: easyhub_core_api::domain::tool::SurfaceKind::Lead,
            cancel: tokio_util::sync::CancellationToken::new(),
            deadline: None,
            progress: Arc::new(easyhub_core_api::domain::mock::MockProgress::default()),
            io: easyhub_core_api::domain::tool::ToolIo {
                interactive: tokens.interactive_io,
                durability: tokens.durability_io,
                maintenance: tokens.maintenance_io,
            },
            approvals: Arc::new(easyhub_core_api::domain::mock::MockApprovalGate::default()),
            files: Arc::new(easyhub_core_api::domain::mock::MockFileService::default()),
            processes: pm,
            options: easyhub_core_api::domain::tool::CallOptions::default(),
            review: None,
        }
    }

    #[test]
    fn builds_fail_closed_zero_access_spawn_requests_for_every_os() {
        let temp = tempfile::tempdir().expect("temp");
        let tokens = easyhub_rt::testing::tokens();
        let pm = Arc::new(easyhub_spawn::LocalProcessManager::new(tokens.spawn_io, easyhub_spawn::ProcessConfig::default()));
        let ctx = make_test_ctx(&easyhub_testkit::canonical(temp.path()), pm);

        let unix_runner = SandboxedProcessRunner::new(WorkerBinary { program: PathBuf::from("/usr/local/bin/easyhubd"), args: vec!["codemode-worker".into()] });
        let mac_req = unix_runner.build_spawn_request(&ctx, ProcessHandle::from("h1"), Duration::from_secs(10), HostPlatform::MacOs).expect("mac");
        assert!(mac_req.no_child_processes);
        assert!(!mac_req.env.inherit);
        match mac_req.command {
            ProcessCommandSpec::Argv { program, args } => {
                assert_eq!(program, easyhub_sandboxing::seatbelt::SEATBELT_EXECUTABLE);
                assert!(args[1].contains("(deny network*)"));
                assert!(!args[1].contains("(allow process-fork)"));
            }
            ProcessCommandSpec::Shell { .. } => panic!("expected Argv"),
        }

        let linux_req = unix_runner.build_spawn_request(&ctx, ProcessHandle::from("h2"), Duration::from_secs(10), HostPlatform::Linux).expect("linux");
        assert!(linux_req.no_child_processes);
        assert!(matches!(
            linux_req.sandbox,
            Some(ProcessSandbox::LinuxLandlockSeccomp(ref lp))
                if !lp.allow_network
                    && lp.no_child_processes
                    && lp.min_landlock_abi == 4
                    && lp.rules.iter().any(|r| r.path == std::path::Path::new("/usr/lib") && r.access == LinuxLandlockAccess::ReadOnlyNoExec)
                    && lp.rules.iter().any(|r| r.path == std::path::Path::new("/lib64/ld-linux-x86-64.so.2") && r.access == LinuxLandlockAccess::ReadOnly)
        ));

        let win_runner = SandboxedProcessRunner::new(WorkerBinary {
            program: PathBuf::from(r"C:\Program Files\EasyHub\easyhubd.exe"),
            args: vec!["codemode-worker".into()],
        });
        let win_req = win_runner.build_spawn_request(&ctx, ProcessHandle::from("h3"), Duration::from_secs(10), HostPlatform::Windows).expect("win");
        assert!(matches!(
            win_req.sandbox,
            Some(ProcessSandbox::WindowsAppContainerJob(ref wp)) if !wp.allow_network_capability && wp.writable_roots.is_empty() && wp.job_limits.active_process_limit == 1
        ));

        let other_err = unix_runner.build_spawn_request(&ctx, ProcessHandle::from("h4"), Duration::from_secs(10), HostPlatform::Other).unwrap_err();
        assert_eq!(other_err.code, WorkerErrorCode::SandboxUnavailable);
    }
}

//! Capability-restricted QuickJS-NG VM (`rquickjs`, MIT) for `easyhub-codemode`.
//!
//! Security & fail-closed invariants:
//! - Only standard ECMAScript built-ins plus `tools.<id>(args)`, `ALL_TOOLS`, `text()`, `image()`,
//!   `exit()`, and synchronous JSON `store()`/`load()` are exposed; no filesystem, network, timer,
//!   `process`, or module loader APIs exist.
//! - Enforces `set_memory_limit`, `set_max_stack_size`, wall-clock deadline via QuickJS interrupt
//!   handler AND per-job single-step `execute_pending_job()` polling (defending `while (true) await null`).
//! - Immediately terminates with `WorkerErrorCode::Stalled` whenever no microtasks and no in-flight
//!   host calls remain while the top-level script promise is still pending.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rquickjs::CaughtError;
use rquickjs::Context;
use rquickjs::Ctx;
use rquickjs::Function;
use rquickjs::Object;
use rquickjs::Runtime;
use rquickjs::Type;
use rquickjs::Value as JsValue;
use rquickjs::context::intrinsic;
use rquickjs::function::Opt;
use rquickjs::object::Property;
use serde_json::Map as JsonMap;
use serde_json::Number as JsonNumber;
use serde_json::Value as JsonValue;

use crate::protocol::ALLOWED_IMAGE_MIMES;
use crate::protocol::ExecutionLimits;
use crate::protocol::HostCallRequest;
use crate::protocol::HostCallResponse;
use crate::protocol::MAX_IMAGE_BYTES;
use crate::protocol::MAX_IMAGES;
use crate::protocol::MAX_JSON_DEPTH;
use crate::protocol::MAX_OUTPUT_BLOCKS;
use crate::protocol::MAX_STORE_ENTRIES;
use crate::protocol::MAX_STORE_KEY_BYTES;
use crate::protocol::MAX_STORE_TOTAL_BYTES;
use crate::protocol::MAX_STORE_VALUE_BYTES;
use crate::protocol::MAX_TOTAL_IMAGE_BYTES;
use crate::protocol::OutputBlock;
use crate::protocol::RunRequest;
use crate::protocol::ScriptOutcome;
use crate::protocol::WorkerError;
use crate::protocol::WorkerErrorCode;

// WHY: Caps total traversed JS nodes during a single `js_to_json` call to block DAG exponential blowup on the Rust heap.
const MAX_JSON_NODES: usize = 16_384;
// WHY: Caps initial `Vec::with_capacity` during array conversion so sparse JS arrays (`a.length = 1e9`) cannot trigger Rust OOM abort.
const MAX_ARRAY_PREALLOC: usize = 1024;

type SandboxedIntrinsics = (
    intrinsic::Date,
    intrinsic::Eval,
    intrinsic::RegExp,
    intrinsic::RegExpCompiler,
    intrinsic::Json,
    intrinsic::Proxy,
    intrinsic::MapSet,
    intrinsic::TypedArrays,
    intrinsic::Promise,
    intrinsic::WeakRef,
);

/// Pristine JS built-ins captured before any untrusted script runs so prototype/global tampering cannot hijack host callbacks.
struct PristineBuiltins<'js> {
    promise_then: Function<'js>,
    error_factory: Function<'js>,
}

impl<'js> PristineBuiltins<'js> {
    fn capture(ctx: &Ctx<'js>) -> Result<Self, WorkerError> {
        let promise_then: Function<'js> = ctx
            .eval("Promise.prototype.then")
            .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to capture Promise.prototype.then: {e}")))?;
        let error_factory: Function<'js> = ctx
            .eval(
                "(function(E, def, create){ return function(code, msg){ const e = new E(msg); const d = create(null); d.value = code; d.writable = true; d.enumerable = false; d.configurable = true; def(e, 'code', d); return e; }; })(Error, Object.defineProperty, Object.create)",
            )
            .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to capture Error factory: {e}")))?;
        Ok(Self { promise_then, error_factory })
    }
}

/// Signals delivered from the host to the worker VM while awaiting nested tool results.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HostSignal {
    ToolResult { id: u32, response: HostCallResponse },
    Cancel,
    Disconnected,
}

/// Synchronous transport bridge between the QuickJS VM loop and the worker's stdio pipe (or a test double).
pub trait HostBridge {
    fn send_tool_call(&mut self, id: u32, request: HostCallRequest) -> Result<(), WorkerError>;
    fn recv_signal(&mut self, deadline: Instant) -> Result<HostSignal, WorkerError>;
    fn is_cancelled(&self) -> bool;

    /// Optional lock-free cancellation predicate polled directly inside QuickJS's interrupt handler
    /// so `CANCEL` interrupts even tight synchronous loops (`while (true) {}`) immediately.
    fn cancel_checker(&self) -> Option<Box<dyn Fn() -> bool + Send>> {
        None
    }
}

enum TopLevelState {
    Pending,
    Fulfilled(Result<Option<JsonValue>, WorkerError>),
    Rejected(String),
}

struct PendingCall {
    resolve: rquickjs::Persistent<Function<'static>>,
    reject: rquickjs::Persistent<Function<'static>>,
}

/// Breaks the `Rc<RefCell<VmState>>` <-> QuickJS `Persistent<Function>` cycle before `Context`
/// and `Runtime` drop on any early exit (`exit()`, timeout, cancel, error, or stalled run).
struct ClearPendingOnDrop(Rc<RefCell<VmState>>);

impl Drop for ClearPendingOnDrop {
    fn drop(&mut self) {
        self.0.borrow_mut().pending_calls.clear();
    }
}

struct VmState {
    limits: ExecutionLimits,
    blocks: Vec<OutputBlock>,
    output_text_bytes: usize,
    image_count: usize,
    image_bytes: usize,
    store: BTreeMap<String, JsonValue>,
    store_bytes: usize,
    next_call_id: u32,
    total_tool_calls: u32,
    in_flight_calls: usize,
    outbound_calls: Vec<(u32, HostCallRequest)>,
    pending_calls: HashMap<u32, PendingCall>,
    top_level: TopLevelState,
    exit_requested: bool,
    exit_value: Option<JsonValue>,
    last_limit_error: Option<WorkerError>,
    interrupt_flag: Arc<AtomicBool>,
}

impl VmState {
    fn new(limits: ExecutionLimits, initial_store: BTreeMap<String, JsonValue>, interrupt_flag: Arc<AtomicBool>) -> Self {
        let store_bytes = initial_store.iter().map(|(k, v)| k.len() + serde_json::to_vec(v).map_or(0, |b| b.len())).sum();
        Self {
            limits,
            blocks: Vec::new(),
            output_text_bytes: 0,
            image_count: 0,
            image_bytes: 0,
            store: initial_store,
            store_bytes,
            next_call_id: 0,
            total_tool_calls: 0,
            in_flight_calls: 0,
            outbound_calls: Vec::new(),
            pending_calls: HashMap::new(),
            top_level: TopLevelState::Pending,
            exit_requested: false,
            exit_value: None,
            last_limit_error: None,
            interrupt_flag,
        }
    }

    fn record_limit_error(&mut self, code: WorkerErrorCode, msg: impl Into<String>) -> String {
        let message = msg.into();
        self.last_limit_error = Some(WorkerError::new(code, message.clone()));
        message
    }
}

/// Runs a single `RunRequest` inside a fresh QuickJS-NG runtime with strict resource caps,
/// single-step promise-job interrupt polling, and stalled-promise detection.
pub fn execute_script(request: &RunRequest, bridge: &mut dyn HostBridge) -> Result<ScriptOutcome, WorkerError> {
    request.validate()?;
    if bridge.is_cancelled() {
        return Err(WorkerError::new(WorkerErrorCode::Cancelled, "execution cancelled before start"));
    }

    let deadline = Instant::now() + Duration::from_millis(request.limits.timeout_ms);
    let runtime = Runtime::new().map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to create QuickJS runtime: {e}")))?;
    runtime.set_memory_limit(request.limits.memory_limit_bytes);
    runtime.set_max_stack_size(request.limits.max_stack_size_bytes);

    let interrupt_flag = Arc::new(AtomicBool::new(false));
    let timed_out_flag = Arc::new(AtomicBool::new(false));
    let cancelled_flag = Arc::new(AtomicBool::new(false));
    let external_cancel = bridge.cancel_checker();

    {
        let interrupt = Arc::clone(&interrupt_flag);
        let timed_out = Arc::clone(&timed_out_flag);
        let cancelled = Arc::clone(&cancelled_flag);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if interrupt.load(Ordering::Relaxed) {
                return true;
            }
            if external_cancel.as_ref().is_some_and(|check| check()) {
                cancelled.store(true, Ordering::Relaxed);
                return true;
            }
            if Instant::now() >= deadline {
                timed_out.store(true, Ordering::Relaxed);
                return true;
            }
            false
        })));
    }

    let context = Context::custom::<SandboxedIntrinsics>(&runtime)
        .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to init context: {e}")))
        .map_err(|err| classify_setup_error(err, &request.limits, &timed_out_flag, &cancelled_flag))?;

    let state = Rc::new(RefCell::new(VmState::new(request.limits, request.initial_store.clone(), Arc::clone(&interrupt_flag))));
    let _clear_pending_guard = ClearPendingOnDrop(Rc::clone(&state));

    // Capture pristine built-ins, verify script cannot break out of its async function body
    // (QuickJS-NG's own `AsyncFunction` constructor concatenates into an eval wrapper), install
    // restricted APIs, and attach settlement callbacks via pristine `Promise.prototype.then`.
    let error_factory_persistent: Result<rquickjs::Persistent<Function<'static>>, WorkerError> = context.with(|ctx| {
        let builtins = PristineBuiltins::capture(&ctx)?;
        let saved_error_factory = rquickjs::Persistent::save(&ctx, builtins.error_factory.clone());
        install_globals(&ctx, request, Rc::clone(&state))?;

        verify_async_body_boundary(&ctx, &request.script)?;
        let wrapped = format!("(async function __codemode_entry__() {{\n\"use strict\";\n{}\n}})", request.script);
        let compiled_fn: Function<'_> = match ctx.eval(wrapped) {
            Ok(f) => f,
            Err(err) => {
                return Err(classify_eval_error(&ctx, err, &state.borrow(), &timed_out_flag, &cancelled_flag));
            }
        };
        let value: JsValue<'_> = match compiled_fn.call(()) {
            Ok(v) => v,
            Err(err) => {
                return Err(classify_eval_error(&ctx, err, &state.borrow(), &timed_out_flag, &cancelled_flag));
            }
        };

        // Attach settlement callbacks using pristine `Promise.prototype.then` (immune to user tampering).
        let promise_obj = value.into_object().ok_or_else(|| WorkerError::new(WorkerErrorCode::ScriptError, "script wrapper did not return a Promise"))?;
        attach_top_level_handlers(&ctx, &builtins.promise_then, promise_obj, Rc::clone(&state), &timed_out_flag, &cancelled_flag)?;
        Ok(saved_error_factory)
    });

    let error_factory_persistent = match error_factory_persistent {
        Ok(f) => f,
        Err(err) => {
            if state.borrow().exit_requested {
                return build_outcome(&state, 0);
            }
            return Err(classify_setup_error(err, &request.limits, &timed_out_flag, &cancelled_flag));
        }
    };

    // Drive QuickJS promise jobs one single job at a time so `while (true) await null`
    // is polled against wall-clock deadline, cancel flag, and promise-job budget on every step.
    let mut promise_jobs: u64 = 0;
    loop {
        flush_outbound(&state, bridge)?;

        if state.borrow().exit_requested {
            return build_outcome(&state, promise_jobs);
        }
        if bridge.is_cancelled() {
            cancelled_flag.store(true, Ordering::Relaxed);
            interrupt_flag.store(true, Ordering::Relaxed);
            return Err(WorkerError::new(WorkerErrorCode::Cancelled, "execution cancelled"));
        }
        if timed_out_flag.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return Err(WorkerError::new(WorkerErrorCode::TimedOut, format!("script execution exceeded timeout of {} ms", request.limits.timeout_ms)));
        }

        if runtime.is_job_pending() {
            if promise_jobs >= request.limits.max_promise_jobs {
                return Err(WorkerError::new(
                    WorkerErrorCode::TimedOut,
                    format!("script exceeded promise-job step limit ({})", request.limits.max_promise_jobs),
                ));
            }
            promise_jobs += 1;
            let step = context.with(|ctx| step_one_pending_job(&ctx));
            match step {
                Ok(_) => continue,
                Err(msg) => {
                    if state.borrow().exit_requested {
                        return build_outcome(&state, promise_jobs);
                    }
                    if timed_out_flag.load(Ordering::Relaxed) || Instant::now() >= deadline {
                        return Err(WorkerError::new(
                            WorkerErrorCode::TimedOut,
                            format!("script execution exceeded timeout of {} ms", request.limits.timeout_ms),
                        ));
                    }
                    if cancelled_flag.load(Ordering::Relaxed) || bridge.is_cancelled() {
                        return Err(WorkerError::new(WorkerErrorCode::Cancelled, "execution cancelled"));
                    }
                    if let Some(classified) = classify_runtime_error_str(&msg, &state.borrow()) {
                        return Err(classified);
                    }
                    return Err(WorkerError::new(WorkerErrorCode::ScriptError, msg));
                }
            }
        }

        // Microtask queue is drained; flush any newly queued host calls before inspecting completion.
        flush_outbound(&state, bridge)?;

        if state.borrow().exit_requested {
            return build_outcome(&state, promise_jobs);
        }

        // Inspect top-level Promise settlement.
        let settled = {
            let mut st = state.borrow_mut();
            match std::mem::replace(&mut st.top_level, TopLevelState::Pending) {
                TopLevelState::Pending => None,
                other => Some(other),
            }
        };
        if let Some(outcome_state) = settled {
            return match outcome_state {
                TopLevelState::Fulfilled(Ok(return_value)) => {
                    state.borrow_mut().exit_value = return_value;
                    build_outcome(&state, promise_jobs)
                }
                TopLevelState::Fulfilled(Err(err)) => Err(err),
                TopLevelState::Rejected(msg) => {
                    let st = state.borrow();
                    if st.exit_requested {
                        drop(st);
                        return build_outcome(&state, promise_jobs);
                    }
                    if let Some(classified) = classify_runtime_error_str(&msg, &st) {
                        return Err(classified);
                    }
                    Err(WorkerError::new(WorkerErrorCode::ScriptError, msg))
                }
                TopLevelState::Pending => unreachable!(),
            };
        }

        // Top-level Promise is still pending and no microtasks remain.
        // If there are NO in-flight host calls, the script is permanently deadlocked -> fail closed immediately.
        if state.borrow().pending_calls.is_empty() {
            return Err(WorkerError::new(WorkerErrorCode::Stalled, "script stalled: unresolved promise with no pending host tool calls"));
        }

        // Wait for the next host tool response (or cancellation / deadline).
        match bridge.recv_signal(deadline)? {
            HostSignal::ToolResult { id, response } => {
                let pending = state.borrow_mut().pending_calls.remove(&id);
                let Some(pending) = pending else {
                    return Err(WorkerError::new(WorkerErrorCode::ProtocolError, format!("received tool result for unknown call id {id}")));
                };
                {
                    let mut st = state.borrow_mut();
                    st.in_flight_calls = st.in_flight_calls.saturating_sub(1);
                }
                context.with(|ctx| -> Result<(), WorkerError> {
                    match (response.ok, response.err) {
                        (_, Some(call_err)) => {
                            let reject = pending
                                .reject
                                .restore(&ctx)
                                .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to restore reject fn: {e}")))?;
                            let factory = error_factory_persistent
                                .clone()
                                .restore(&ctx)
                                .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to restore Error factory: {e}")))?;
                            let err_obj: JsValue<'_> = factory
                                .call((call_err.code.as_str(), call_err.message.as_str()))
                                .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to construct JS Error: {e}")))?;
                            let _: JsValue =
                                reject.call((err_obj,)).map_err(|e| classify_eval_error(&ctx, e, &state.borrow(), &timed_out_flag, &cancelled_flag))?;
                        }
                        (ok_val, None) => {
                            let resolve = pending
                                .resolve
                                .restore(&ctx)
                                .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to restore resolve fn: {e}")))?;
                            let js_val =
                                json_to_js(&ctx, &ok_val.unwrap_or(JsonValue::Null), 0).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, e))?;
                            let _: JsValue =
                                resolve.call((js_val,)).map_err(|e| classify_eval_error(&ctx, e, &state.borrow(), &timed_out_flag, &cancelled_flag))?;
                        }
                    }
                    Ok(())
                })?;
            }
            HostSignal::Cancel => {
                cancelled_flag.store(true, Ordering::Relaxed);
                interrupt_flag.store(true, Ordering::Relaxed);
                return Err(WorkerError::new(WorkerErrorCode::Cancelled, "execution cancelled"));
            }
            HostSignal::Disconnected => {
                return Err(WorkerError::new(WorkerErrorCode::WorkerExited, "host disconnected while awaiting tool result"));
            }
        }
    }
}

fn attach_top_level_handlers<'js>(
    ctx: &Ctx<'js>,
    promise_then: &Function<'js>,
    promise_obj: Object<'js>,
    state: Rc<RefCell<VmState>>,
    timed_out_flag: &AtomicBool,
    cancelled_flag: &AtomicBool,
) -> Result<(), WorkerError> {
    let state_ok = Rc::clone(&state);
    let on_resolve = Function::new(ctx.clone(), move |_ctx: Ctx<'js>, val: Opt<JsValue<'js>>| -> rquickjs::Result<()> {
        let output_limit = state_ok.borrow().limits.max_output_bytes;
        let parsed = match val.0 {
            None => Ok(None),
            Some(v) if v.is_undefined() => Ok(None),
            Some(v) => {
                let mut budget = JsonConvertBudget::new(output_limit);
                js_to_json(v, 0, &mut budget).map(Some).map_err(|err| err.into_worker_error(WorkerErrorCode::OutputLimitExceeded))
            }
        };
        state_ok.borrow_mut().top_level = TopLevelState::Fulfilled(parsed);
        Ok(())
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind resolve callback: {e}")))?;

    let state_err = Rc::clone(&state);
    let on_reject = Function::new(ctx.clone(), move |ctx: Ctx<'js>, err: Opt<JsValue<'js>>| -> rquickjs::Result<()> {
        let msg = match err.0 {
            Some(v) => format_js_error(&ctx, v),
            None => "unhandled promise rejection".to_owned(),
        };
        state_err.borrow_mut().top_level = TopLevelState::Rejected(msg);
        Ok(())
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind reject callback: {e}")))?;

    let _: JsValue<'js> = promise_then
        .call((rquickjs::function::This(promise_obj), on_resolve, on_reject))
        .map_err(|e| classify_eval_error(ctx, e, &state.borrow(), timed_out_flag, cancelled_flag))?;
    Ok(())
}

fn step_one_pending_job(ctx: &Ctx<'_>) -> Result<bool, String> {
    // SAFETY: `ctx` is live and holds the runtime lock inside `Context::with`; `JS_GetRuntime`
    // and `JS_ExecutePendingJob` step exactly one pending microtask on this single-threaded runtime.
    let res = unsafe {
        let rt = rquickjs::qjs::JS_GetRuntime(ctx.as_raw().as_ptr());
        let mut job_ctx: *mut rquickjs::qjs::JSContext = std::ptr::null_mut();
        rquickjs::qjs::JS_ExecutePendingJob(rt, &mut job_ctx)
    };
    if res < 0 {
        let caught = ctx.catch();
        return Err(format_js_error(ctx, caught));
    }
    Ok(res > 0)
}

/// Verifies (without executing any user code) that `script` is a self-contained `AsyncFunctionBody`
/// and cannot close the enclosing wrapper brace.
///
/// Any premature `}` closing the function body places the next token inside an ObjectLiteral in
/// form 1 (legal FOLLOW set `{ ',', '}' }`) and at Script top-level in form 2 (neither `','` nor
/// `'}'` is a valid StatementListItem start), so no ECMAScript token sequence can escape both.
fn verify_async_body_boundary(ctx: &Ctx<'_>, script: &str) -> Result<(), WorkerError> {
    let form_method = format!("({{ async m() {{\n\"use strict\";\n{script}\n}} }})");
    let form_decl = format!("async function __codemode_check__() {{\n\"use strict\";\n{script}\n}}");
    compile_only_check(ctx, &form_method)?;
    compile_only_check(ctx, &form_decl)?;
    Ok(())
}

fn compile_only_check(ctx: &Ctx<'_>, source: &str) -> Result<(), WorkerError> {
    let c_source = std::ffi::CString::new(source).map_err(|_| WorkerError::new(WorkerErrorCode::InvalidInput, "script must not contain NUL bytes"))?;
    let flags = (rquickjs::qjs::JS_EVAL_TYPE_GLOBAL | rquickjs::qjs::JS_EVAL_FLAG_STRICT | rquickjs::qjs::JS_EVAL_FLAG_COMPILE_ONLY) as i32;
    // SAFETY: `ctx` is live inside `Context::with`, `c_source` is NUL-terminated with exact byte
    // length `source.len()`, and the compiled bytecode object is immediately freed without running.
    let raw = unsafe { rquickjs::qjs::JS_Eval(ctx.as_raw().as_ptr(), c_source.as_ptr(), source.len() as rquickjs::qjs::size_t, c"<codemode>".as_ptr(), flags) };
    // SAFETY: `raw` is a fresh JSValue returned by `JS_Eval` on `ctx`; check exception and free.
    let is_exc = unsafe { rquickjs::qjs::JS_IsException(raw) };
    if is_exc {
        let caught = ctx.catch();
        return Err(WorkerError::new(WorkerErrorCode::ScriptError, format_js_error(ctx, caught)));
    }
    // SAFETY: `raw` is a valid non-exception JSValue owned exclusively here.
    unsafe {
        rquickjs::qjs::JS_FreeValue(ctx.as_raw().as_ptr(), raw);
    }
    Ok(())
}

fn flush_outbound(state: &Rc<RefCell<VmState>>, bridge: &mut dyn HostBridge) -> Result<(), WorkerError> {
    let pending: Vec<(u32, HostCallRequest)> = std::mem::take(&mut state.borrow_mut().outbound_calls);
    for (id, req) in pending {
        bridge.send_tool_call(id, req)?;
    }
    Ok(())
}

fn build_outcome(state: &Rc<RefCell<VmState>>, promise_jobs: u64) -> Result<ScriptOutcome, WorkerError> {
    let st = state.borrow();
    if let Some(ref val) = st.exit_value {
        let encoded_len = serde_json::to_vec(val).map_or(usize::MAX, |b| b.len());
        if st.output_text_bytes.saturating_add(encoded_len) > st.limits.max_output_bytes {
            return Err(WorkerError::new(
                WorkerErrorCode::OutputLimitExceeded,
                format!("return value pushes total output past limit ({} bytes)", st.limits.max_output_bytes),
            ));
        }
    }
    Ok(ScriptOutcome {
        blocks: st.blocks.clone(),
        return_value: st.exit_value.clone(),
        exited: st.exit_requested,
        store: st.store.clone(),
        tool_calls: st.total_tool_calls,
        promise_jobs,
    })
}

fn install_globals<'js>(ctx: &Ctx<'js>, request: &RunRequest, state: Rc<RefCell<VmState>>) -> Result<(), WorkerError> {
    let globals = ctx.globals();

    // 1. `tools.<id>(args)` frozen namespace.
    let tools_obj = Object::new(ctx.clone()).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to create tools object: {e}")))?;
    for desc in &request.tools {
        let canonical_name = desc.name.clone();
        let state_call = Rc::clone(&state);
        let func = Function::new(ctx.clone(), move |ctx: Ctx<'js>, raw_args: Opt<JsValue<'js>>| -> rquickjs::Result<JsValue<'js>> {
            let arg_limit = {
                let st = state_call.borrow();
                if st.exit_requested {
                    return Err(throw_uncatchable_exit(&ctx));
                }
                st.limits.max_call_arg_bytes
            };
            let json_args = match raw_args.0 {
                None => JsonValue::Object(JsonMap::new()),
                Some(v) if v.is_undefined() => JsonValue::Object(JsonMap::new()),
                Some(v) => {
                    let mut budget = JsonConvertBudget::new(arg_limit);
                    match js_to_json(v, 0, &mut budget) {
                        Ok(JsonValue::Object(map)) => JsonValue::Object(map),
                        Ok(_) => {
                            let msg = state_call
                                .borrow_mut()
                                .record_limit_error(WorkerErrorCode::InvalidInput, format!("tools.{canonical_name} arguments must be a JSON object"));
                            return Err(throw_js_error(&ctx, &msg));
                        }
                        Err(err) => {
                            let code = match err {
                                JsonConvertError::Limit(_) => WorkerErrorCode::ArgLimitExceeded,
                                JsonConvertError::Invalid(_) => WorkerErrorCode::InvalidInput,
                            };
                            let msg =
                                state_call.borrow_mut().record_limit_error(code, format!("invalid arguments for tools.{canonical_name}: {}", err.message()));
                            return Err(throw_js_error(&ctx, &msg));
                        }
                    }
                }
            };

            let encoded_len = serde_json::to_vec(&json_args).map_or(usize::MAX, |b| b.len());
            {
                let mut st = state_call.borrow_mut();
                if st.exit_requested {
                    return Err(throw_uncatchable_exit(&ctx));
                }
                let arg_limit = st.limits.max_call_arg_bytes;
                if encoded_len > arg_limit {
                    let msg = st.record_limit_error(
                        WorkerErrorCode::ArgLimitExceeded,
                        format!("arguments for tools.{canonical_name} ({encoded_len} bytes) exceed limit ({arg_limit} bytes)"),
                    );
                    return Err(throw_js_error(&ctx, &msg));
                }
                let call_limit = st.limits.max_tool_calls;
                if st.total_tool_calls >= call_limit {
                    let msg = st.record_limit_error(WorkerErrorCode::ToolCallLimitExceeded, format!("tool call limit reached ({call_limit} calls)"));
                    return Err(throw_js_error(&ctx, &msg));
                }
                let in_flight_limit = st.limits.max_in_flight_calls;
                if st.in_flight_calls >= in_flight_limit {
                    let msg = st.record_limit_error(
                        WorkerErrorCode::ToolCallLimitExceeded,
                        format!("concurrent in-flight tool call limit reached ({in_flight_limit})"),
                    );
                    return Err(throw_js_error(&ctx, &msg));
                }
            }

            let (promise, resolve, reject) = ctx.promise()?;

            let mut st = state_call.borrow_mut();
            st.next_call_id = st.next_call_id.saturating_add(1);
            let call_id = st.next_call_id;
            st.total_tool_calls += 1;
            st.in_flight_calls += 1;
            st.pending_calls
                .insert(call_id, PendingCall { resolve: rquickjs::Persistent::save(&ctx, resolve), reject: rquickjs::Persistent::save(&ctx, reject) });
            st.outbound_calls.push((call_id, HostCallRequest { tool: canonical_name.clone(), args: json_args }));
            Ok(promise.into_value())
        })
        .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind tool {}: {e}", desc.id)))?;

        tools_obj
            .set(desc.id.as_str(), func.clone())
            .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to attach tools.{}: {e}", desc.id)))?;
        if desc.name != desc.id && !tools_obj.contains_key(desc.name.as_str()).unwrap_or(true) {
            let _ = tools_obj.set(desc.name.as_str(), func);
        }
    }
    deep_freeze(ctx, tools_obj.as_value().clone())?;
    globals.set("tools", tools_obj).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set global tools: {e}")))?;

    // 2. `ALL_TOOLS` deeply frozen array.
    let all_tools_json = JsonValue::Array(
        request
            .tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "id": t.id,
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                })
            })
            .collect(),
    );
    let all_tools_js = json_to_js(ctx, &all_tools_json, 0).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, e))?;
    deep_freeze(ctx, all_tools_js.clone())?;
    globals.set("ALL_TOOLS", all_tools_js).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set global ALL_TOOLS: {e}")))?;

    // 3. `text(value)` bounded text emitter.
    let state_text = Rc::clone(&state);
    let text_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, val: JsValue<'js>| -> rquickjs::Result<()> {
        let output_limit = {
            let st = state_text.borrow();
            if st.exit_requested {
                return Err(throw_uncatchable_exit(&ctx));
            }
            st.limits.max_output_bytes
        };
        let rendered = if let Some(s) = val.as_string() {
            s.to_string()?
        } else {
            let mut budget = JsonConvertBudget::new(output_limit);
            let json = match js_to_json(val, 0, &mut budget) {
                Ok(j) => j,
                Err(err) => {
                    let code = match err {
                        JsonConvertError::Limit(_) => WorkerErrorCode::OutputLimitExceeded,
                        JsonConvertError::Invalid(_) => WorkerErrorCode::InvalidInput,
                    };
                    let msg = state_text.borrow_mut().record_limit_error(code, format!("text() expects string or JSON value: {}", err.message()));
                    return Err(throw_js_error(&ctx, &msg));
                }
            };
            serde_json::to_string(&json).unwrap_or_default()
        };
        let mut st = state_text.borrow_mut();
        if st.exit_requested {
            return Err(throw_uncatchable_exit(&ctx));
        }
        if st.blocks.len() >= MAX_OUTPUT_BLOCKS {
            let msg = st.record_limit_error(WorkerErrorCode::OutputLimitExceeded, format!("output block count exceeds limit ({MAX_OUTPUT_BLOCKS})"));
            return Err(throw_js_error(&ctx, &msg));
        }
        let next_bytes = st.output_text_bytes.saturating_add(rendered.len());
        let output_limit = st.limits.max_output_bytes;
        if next_bytes > output_limit {
            let msg =
                st.record_limit_error(WorkerErrorCode::OutputLimitExceeded, format!("output text bytes ({next_bytes}) exceed limit ({output_limit} bytes)"));
            return Err(throw_js_error(&ctx, &msg));
        }
        st.output_text_bytes = next_bytes;
        st.blocks.push(OutputBlock::Text { text: rendered });
        Ok(())
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind text(): {e}")))?;
    globals.set("text", text_fn).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set text(): {e}")))?;

    // 4. `image(input)` base64 / local-block-only emitter (rejects URLs and filesystem paths).
    let state_image = Rc::clone(&state);
    let image_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, input: JsValue<'js>| -> rquickjs::Result<()> {
        if state_image.borrow().exit_requested {
            return Err(throw_uncatchable_exit(&ctx));
        }
        let (mime_type, data_base64, decoded_len) = match parse_local_image_input(&ctx, input) {
            Ok(parsed) => parsed,
            Err(reason) => {
                let msg = state_image.borrow_mut().record_limit_error(WorkerErrorCode::InvalidInput, reason);
                return Err(throw_js_error(&ctx, &msg));
            }
        };
        let mut st = state_image.borrow_mut();
        if st.exit_requested {
            return Err(throw_uncatchable_exit(&ctx));
        }
        if st.blocks.len() >= MAX_OUTPUT_BLOCKS {
            let msg = st.record_limit_error(WorkerErrorCode::OutputLimitExceeded, format!("output block count exceeds limit ({MAX_OUTPUT_BLOCKS})"));
            return Err(throw_js_error(&ctx, &msg));
        }
        if st.image_count >= MAX_IMAGES {
            let msg = st.record_limit_error(WorkerErrorCode::OutputLimitExceeded, format!("image block count exceeds limit ({MAX_IMAGES})"));
            return Err(throw_js_error(&ctx, &msg));
        }
        let next_image_bytes = st.image_bytes.saturating_add(decoded_len);
        if next_image_bytes > MAX_TOTAL_IMAGE_BYTES {
            let msg = st.record_limit_error(
                WorkerErrorCode::OutputLimitExceeded,
                format!("total decoded image bytes ({next_image_bytes}) exceed limit ({MAX_TOTAL_IMAGE_BYTES})"),
            );
            return Err(throw_js_error(&ctx, &msg));
        }
        st.image_count += 1;
        st.image_bytes = next_image_bytes;
        st.blocks.push(OutputBlock::Image { mime_type, data_base64 });
        Ok(())
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind image(): {e}")))?;
    globals.set("image", image_fn).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set image(): {e}")))?;

    // 5. `exit(value?)` immediate uncatchable termination via QuickJS uncatchable exception + interrupt.
    let state_exit = Rc::clone(&state);
    let exit_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, val: Opt<JsValue<'js>>| -> rquickjs::Result<()> {
        let output_limit = {
            let st = state_exit.borrow();
            if st.exit_requested {
                return Err(throw_uncatchable_exit(&ctx));
            }
            st.limits.max_output_bytes
        };
        let parsed = match val.0 {
            None => None,
            Some(v) if v.is_undefined() => None,
            Some(v) => {
                let mut budget = JsonConvertBudget::new(output_limit);
                match js_to_json(v, 0, &mut budget) {
                    Ok(j) => Some(j),
                    Err(err) => {
                        let code = match err {
                            JsonConvertError::Limit(_) => WorkerErrorCode::OutputLimitExceeded,
                            JsonConvertError::Invalid(_) => WorkerErrorCode::InvalidInput,
                        };
                        let msg = state_exit.borrow_mut().record_limit_error(code, format!("exit() value is not JSON-serializable: {}", err.message()));
                        return Err(throw_js_error(&ctx, &msg));
                    }
                }
            }
        };
        let mut st = state_exit.borrow_mut();
        if !st.exit_requested {
            st.exit_value = parsed;
            st.exit_requested = true;
            st.interrupt_flag.store(true, Ordering::Relaxed);
        }
        Err(throw_uncatchable_exit(&ctx))
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind exit(): {e}")))?;
    globals.set("exit", exit_fn).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set exit(): {e}")))?;

    // 6. Synchronous JSON `store(key, value)` and `load(key)`.
    let state_store = Rc::clone(&state);
    let store_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: String, val: Opt<JsValue<'js>>| -> rquickjs::Result<()> {
        if state_store.borrow().exit_requested {
            return Err(throw_uncatchable_exit(&ctx));
        }
        if key.is_empty() || key.len() > MAX_STORE_KEY_BYTES {
            let msg = state_store.borrow_mut().record_limit_error(
                WorkerErrorCode::StoreLimitExceeded,
                format!("store key length {} is out of bounds (1..={MAX_STORE_KEY_BYTES})", key.len()),
            );
            return Err(throw_js_error(&ctx, &msg));
        }
        // Convert JS value to JSON *before* borrowing `state_store` so JS property getters
        // invoking `store()`/`load()`/`text()` cannot trigger a `RefCell` re-entrancy panic.
        let converted = match val.0 {
            None => None,
            Some(v) if v.is_undefined() => None,
            Some(v) => {
                let mut budget = JsonConvertBudget::new(MAX_STORE_VALUE_BYTES);
                match js_to_json(v, 0, &mut budget) {
                    Ok(j) => Some(j),
                    Err(err) => {
                        let code = match err {
                            JsonConvertError::Limit(_) => WorkerErrorCode::StoreLimitExceeded,
                            JsonConvertError::Invalid(_) => WorkerErrorCode::InvalidInput,
                        };
                        let msg = state_store.borrow_mut().record_limit_error(code, format!("store() value is not valid JSON: {}", err.message()));
                        return Err(throw_js_error(&ctx, &msg));
                    }
                }
            }
        };
        let mut st = state_store.borrow_mut();
        if st.exit_requested {
            return Err(throw_uncatchable_exit(&ctx));
        }
        match converted {
            None => {
                if let Some(prev) = st.store.remove(&key) {
                    let prev_bytes = key.len() + serde_json::to_vec(&prev).map_or(0, |b| b.len());
                    st.store_bytes = st.store_bytes.saturating_sub(prev_bytes);
                }
                Ok(())
            }
            Some(json) => {
                let encoded_len = serde_json::to_vec(&json).map_or(usize::MAX, |b| b.len());
                if encoded_len > MAX_STORE_VALUE_BYTES {
                    let msg = st.record_limit_error(
                        WorkerErrorCode::StoreLimitExceeded,
                        format!("store value ({encoded_len} bytes) exceeds limit ({MAX_STORE_VALUE_BYTES} bytes)"),
                    );
                    return Err(throw_js_error(&ctx, &msg));
                }
                let replacing = st.store.get(&key).map(|prev| key.len() + serde_json::to_vec(prev).map_or(0, |b| b.len()));
                if replacing.is_none() && st.store.len() >= MAX_STORE_ENTRIES {
                    let msg = st.record_limit_error(WorkerErrorCode::StoreLimitExceeded, format!("store entry limit reached ({MAX_STORE_ENTRIES})"));
                    return Err(throw_js_error(&ctx, &msg));
                }
                let base_bytes = st.store_bytes.saturating_sub(replacing.unwrap_or(0));
                let next_bytes = base_bytes.saturating_add(key.len()).saturating_add(encoded_len);
                if next_bytes > MAX_STORE_TOTAL_BYTES {
                    let msg = st.record_limit_error(
                        WorkerErrorCode::StoreLimitExceeded,
                        format!("store total bytes ({next_bytes}) exceed limit ({MAX_STORE_TOTAL_BYTES} bytes)"),
                    );
                    return Err(throw_js_error(&ctx, &msg));
                }
                st.store.insert(key, json);
                st.store_bytes = next_bytes;
                Ok(())
            }
        }
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind store(): {e}")))?;
    globals.set("store", store_fn).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set store(): {e}")))?;

    let state_load = Rc::clone(&state);
    let load_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: String| -> rquickjs::Result<JsValue<'js>> {
        if key.is_empty() || key.len() > MAX_STORE_KEY_BYTES {
            let msg = state_load
                .borrow_mut()
                .record_limit_error(WorkerErrorCode::StoreLimitExceeded, format!("load key length {} is out of bounds (1..={MAX_STORE_KEY_BYTES})", key.len()));
            return Err(throw_js_error(&ctx, &msg));
        }
        let value = state_load.borrow().store.get(&key).cloned();
        match value {
            Some(v) => json_to_js(&ctx, &v, 0).map_err(|reason| throw_js_error(&ctx, &reason)),
            None => Ok(JsValue::new_undefined(ctx)),
        }
    })
    .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to bind load(): {e}")))?;
    globals.set("load", load_fn).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to set load(): {e}")))?;

    Ok(())
}

fn parse_local_image_input<'js>(ctx: &Ctx<'js>, input: JsValue<'js>) -> Result<(String, String, usize), String> {
    let (raw_mime, raw_data) = if let Some(s) = input.as_string() {
        let text = s.to_string().map_err(|e| format!("invalid image string: {e}"))?;
        parse_data_uri(&text)?
    } else if let Some(obj) = input.into_object() {
        for forbidden in ["url", "uri", "path", "file", "filePath", "src"] {
            if obj.contains_key(forbidden).unwrap_or(false) {
                return Err(format!("image() only accepts base64/local image blocks; `{forbidden}` is forbidden"));
            }
        }
        let mime: String = obj
            .get::<_, Option<String>>("mimeType")
            .ok()
            .flatten()
            .or_else(|| obj.get::<_, Option<String>>("mime").ok().flatten())
            .ok_or_else(|| "image() requires `mimeType` (e.g. \"image/png\")".to_owned())?;
        let data: String = obj.get("data").map_err(|_| "image() requires base64 string `data`".to_owned())?;
        if looks_like_remote_or_path(&data) {
            return Err("image() only accepts base64 data, not URLs or file paths".to_owned());
        }
        if data.starts_with("data:") {
            let (uri_mime, uri_b64) = parse_data_uri(&data)?;
            if !uri_mime.eq_ignore_ascii_case(mime.trim()) {
                return Err(format!("image() mimeType \"{mime}\" does not match data URI mime \"{uri_mime}\""));
            }
            (uri_mime, uri_b64)
        } else {
            (mime.trim().to_ascii_lowercase(), data)
        }
    } else {
        let _ = ctx;
        return Err("image() expects `{ mimeType, data }` or a `data:image/...;base64,...` string".to_owned());
    };

    if !ALLOWED_IMAGE_MIMES.contains(&raw_mime.as_str()) {
        return Err(format!("unsupported image mimeType \"{raw_mime}\"; allowed: {}", ALLOWED_IMAGE_MIMES.join(", ")));
    }
    let compact: String = raw_data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return Err("image() base64 data must not be empty".to_owned());
    }
    // Fail closed before decoding oversized base64 payloads.
    let max_b64_len = (MAX_IMAGE_BYTES / 3 + 2) * 4;
    if compact.len() > max_b64_len {
        return Err(format!("image() base64 payload ({} bytes) exceeds limit", compact.len()));
    }
    let decoded = BASE64_STANDARD.decode(&compact).map_err(|e| format!("image() invalid base64 data: {e}"))?;
    if decoded.is_empty() || decoded.len() > MAX_IMAGE_BYTES {
        return Err(format!("image() decoded byte length ({}) is out of bounds (1..={MAX_IMAGE_BYTES})", decoded.len()));
    }
    let canonical = BASE64_STANDARD.encode(&decoded);
    Ok((raw_mime, canonical, decoded.len()))
}

fn parse_data_uri(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if looks_like_remote_or_path(trimmed) {
        return Err("image() only accepts base64/local image blocks, not URLs or file paths".to_owned());
    }
    let rest = trimmed.strip_prefix("data:").ok_or_else(|| "image() string input must be a `data:image/<type>;base64,<data>` URI".to_owned())?;
    let (meta, data) = rest.split_once(',').ok_or_else(|| "image() data URI missing comma separator".to_owned())?;
    let mime = meta.strip_suffix(";base64").ok_or_else(|| "image() data URI must use `;base64` encoding".to_owned())?;
    Ok((mime.trim().to_ascii_lowercase(), data.to_owned()))
}

fn looks_like_remote_or_path(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("ftp://")
        || lower.starts_with('/')
        || lower.starts_with("./")
        || lower.starts_with("../")
        || lower.starts_with("~/")
}

fn deep_freeze<'js>(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<(), WorkerError> {
    let freezer: Function<'js> = ctx
        .eval(
            "(function freeze(v){\n\
               if (v && (typeof v === 'object' || typeof v === 'function')) {\n\
                 Object.freeze(v);\n\
                 for (const k of Object.keys(v)) { freeze(v[k]); }\n\
               }\n\
               return v;\n\
             })",
        )
        .map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to build deep_freeze: {e}")))?;
    let _: JsValue = freezer.call((value,)).map_err(|e| WorkerError::new(WorkerErrorCode::ScriptError, format!("failed to freeze sandbox global: {e}")))?;
    Ok(())
}

fn throw_js_error<'js>(ctx: &Ctx<'js>, message: &str) -> rquickjs::Error {
    rquickjs::Exception::throw_message(ctx, message)
}

fn throw_uncatchable_exit<'js>(ctx: &Ctx<'js>) -> rquickjs::Error {
    let err_obj = rquickjs::Exception::from_message(ctx.clone(), "__codemode_exit__")
        .map(rquickjs::Exception::into_value)
        .unwrap_or_else(|_| JsValue::new_null(ctx.clone()));
    // SAFETY: `ctx` is live inside `Context::with` and `err_obj` belongs to `ctx`; marking the
    // exception uncatchable ensures `try { exit(); } catch (e) {}` cannot swallow termination.
    unsafe {
        rquickjs::qjs::JS_SetUncatchableError(ctx.as_raw().as_ptr(), err_obj.as_raw());
    }
    ctx.throw(err_obj)
}

fn format_js_error<'js>(ctx: &Ctx<'js>, val: JsValue<'js>) -> String {
    if let Some(obj) = val.as_object() {
        let name = obj.get::<_, Option<String>>("name").ok().flatten().unwrap_or_default();
        let message = obj.get::<_, Option<String>>("message").ok().flatten().unwrap_or_default();
        if !name.is_empty() && !message.is_empty() {
            return format!("{name}: {message}");
        }
        if !message.is_empty() {
            return message;
        }
    }
    if let Some(s) = val.as_string()
        && let Ok(text) = s.to_string()
    {
        return text;
    }
    ctx.json_stringify(val).ok().flatten().and_then(|s| s.to_string().ok()).unwrap_or_else(|| "script error".to_owned())
}

fn classify_interrupt_flags(limits: &ExecutionLimits, timed_out: &AtomicBool, cancelled: &AtomicBool) -> Option<WorkerError> {
    if timed_out.load(Ordering::Relaxed) {
        return Some(WorkerError::new(WorkerErrorCode::TimedOut, format!("script execution exceeded timeout of {} ms", limits.timeout_ms)));
    }
    if cancelled.load(Ordering::Relaxed) {
        return Some(WorkerError::new(WorkerErrorCode::Cancelled, "execution cancelled"));
    }
    None
}

fn classify_setup_error(err: WorkerError, limits: &ExecutionLimits, timed_out: &AtomicBool, cancelled: &AtomicBool) -> WorkerError {
    classify_interrupt_flags(limits, timed_out, cancelled).unwrap_or(err)
}

fn classify_eval_error<'js>(ctx: &Ctx<'js>, err: rquickjs::Error, state: &VmState, timed_out: &AtomicBool, cancelled: &AtomicBool) -> WorkerError {
    if let Some(err) = classify_interrupt_flags(&state.limits, timed_out, cancelled) {
        return err;
    }
    let caught = CaughtError::from_error(ctx, err);
    let msg = match caught {
        CaughtError::Exception(ex) => {
            let text = ex.to_string();
            if text.is_empty() { "uncaught JS exception".to_owned() } else { text }
        }
        CaughtError::Value(val) => format_js_error(ctx, val),
        CaughtError::Error(e) => e.to_string(),
    };
    if let Some(classified) = classify_runtime_error_str(&msg, state) {
        return classified;
    }
    WorkerError::new(WorkerErrorCode::ScriptError, msg)
}

fn classify_runtime_error_str(msg: &str, state: &VmState) -> Option<WorkerError> {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("out of memory") || lower.contains("memory allocation failed") {
        return Some(WorkerError::new(WorkerErrorCode::MemoryLimitExceeded, format!("script exceeded memory limit: {msg}")));
    }
    if lower.contains("stack overflow") || lower.contains("maximum call stack size exceeded") {
        return Some(WorkerError::new(WorkerErrorCode::StackOverflow, format!("script exceeded stack limit: {msg}")));
    }
    if lower.contains("interrupted") {
        return Some(WorkerError::new(WorkerErrorCode::TimedOut, format!("script interrupted: {msg}")));
    }
    if let Some(limit_err) = &state.last_limit_error
        && msg.contains(&limit_err.message)
    {
        return Some(limit_err.clone());
    }
    None
}

enum JsonConvertError {
    Invalid(String),
    Limit(String),
}

impl JsonConvertError {
    fn message(&self) -> &str {
        match self {
            Self::Invalid(msg) | Self::Limit(msg) => msg,
        }
    }

    fn into_worker_error(self, limit_code: WorkerErrorCode) -> WorkerError {
        match self {
            Self::Invalid(msg) => WorkerError::new(WorkerErrorCode::ScriptError, msg),
            Self::Limit(msg) => WorkerError::new(limit_code, msg),
        }
    }
}

struct JsonConvertBudget {
    remaining_bytes: usize,
    remaining_nodes: usize,
}

impl JsonConvertBudget {
    fn new(max_bytes: usize) -> Self {
        Self { remaining_bytes: max_bytes, remaining_nodes: MAX_JSON_NODES }
    }

    fn charge_node(&mut self, approx_bytes: usize) -> Result<(), JsonConvertError> {
        if self.remaining_nodes == 0 {
            return Err(JsonConvertError::Limit(format!("JSON value node count exceeds limit ({MAX_JSON_NODES})")));
        }
        self.remaining_nodes -= 1;
        if approx_bytes > self.remaining_bytes {
            return Err(JsonConvertError::Limit("JSON value byte size exceeds limit".to_owned()));
        }
        self.remaining_bytes -= approx_bytes;
        Ok(())
    }
}

/// Depth-, node-, and byte-bounded QuickJS -> `serde_json::Value` converter
/// (rejects circular refs, sparse array OOM, DAG exponential blowup, functions, symbols, BigInt).
fn js_to_json(value: JsValue<'_>, depth: usize, budget: &mut JsonConvertBudget) -> Result<JsonValue, JsonConvertError> {
    if depth > MAX_JSON_DEPTH {
        return Err(JsonConvertError::Invalid(format!("JSON nesting depth exceeds limit ({MAX_JSON_DEPTH}) or contains circular reference")));
    }
    match value.type_of() {
        Type::Undefined | Type::Null => {
            budget.charge_node(4)?;
            Ok(JsonValue::Null)
        }
        Type::Bool => {
            budget.charge_node(5)?;
            Ok(JsonValue::Bool(value.as_bool().unwrap_or(false)))
        }
        Type::Int => {
            budget.charge_node(8)?;
            Ok(JsonValue::Number(JsonNumber::from(value.as_int().unwrap_or(0))))
        }
        Type::Float => {
            budget.charge_node(16)?;
            let f = value.as_float().unwrap_or(0.0);
            if !f.is_finite() {
                return Err(JsonConvertError::Invalid("non-finite number (NaN/Infinity) is not valid JSON".to_owned()));
            }
            JsonNumber::from_f64(f).map(JsonValue::Number).ok_or_else(|| JsonConvertError::Invalid("float cannot be represented as JSON number".to_owned()))
        }
        Type::String => {
            let s = value
                .as_string()
                .ok_or_else(|| JsonConvertError::Invalid("expected string".to_owned()))?
                .to_string()
                .map_err(|e| JsonConvertError::Invalid(format!("invalid UTF-8 string: {e}")))?;
            budget.charge_node(s.len().saturating_add(2))?;
            Ok(JsonValue::String(s))
        }
        Type::Array => {
            budget.charge_node(2)?;
            let arr = value.into_array().ok_or_else(|| JsonConvertError::Invalid("expected array".to_owned()))?;
            let len = arr.len();
            if len > budget.remaining_nodes {
                return Err(JsonConvertError::Limit(format!("array length ({len}) exceeds JSON node limit ({MAX_JSON_NODES})")));
            }
            let mut out = Vec::with_capacity(len.min(MAX_ARRAY_PREALLOC));
            for item in arr.iter::<JsValue>() {
                let item = item.map_err(|e| JsonConvertError::Invalid(format!("failed reading array element: {e}")))?;
                out.push(js_to_json(item, depth + 1, budget)?);
            }
            Ok(JsonValue::Array(out))
        }
        Type::Object => {
            budget.charge_node(2)?;
            let obj = value.into_object().ok_or_else(|| JsonConvertError::Invalid("expected object".to_owned()))?;
            let mut map = JsonMap::new();
            for prop in obj.props::<String, JsValue>() {
                let (k, v) = prop.map_err(|e| JsonConvertError::Invalid(format!("failed reading object property: {e}")))?;
                if v.is_undefined() {
                    continue;
                }
                if k.len().saturating_add(3) > budget.remaining_bytes {
                    return Err(JsonConvertError::Limit("JSON object key bytes exceed limit".to_owned()));
                }
                budget.remaining_bytes -= k.len().saturating_add(3);
                map.insert(k, js_to_json(v, depth + 1, budget)?);
            }
            Ok(JsonValue::Object(map))
        }
        Type::Function
        | Type::Constructor
        | Type::Symbol
        | Type::BigInt
        | Type::Promise
        | Type::Exception
        | Type::Module
        | Type::Proxy
        | Type::Uninitialized
        | Type::Unknown => Err(JsonConvertError::Invalid(format!("unsupported JS value type `{}` for JSON serialization", value.type_name()))),
    }
}

/// Depth-bounded `serde_json::Value` -> QuickJS converter (defines own data properties so
/// `"__proto__"` keys never mutate prototypes).
fn json_to_js<'js>(ctx: &Ctx<'js>, value: &JsonValue, depth: usize) -> Result<JsValue<'js>, String> {
    if depth > MAX_JSON_DEPTH {
        return Err(format!("JSON nesting depth exceeds limit ({MAX_JSON_DEPTH})"));
    }
    match value {
        JsonValue::Null => Ok(JsValue::new_null(ctx.clone())),
        JsonValue::Bool(b) => Ok(JsValue::new_bool(ctx.clone(), *b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64()
                && let Ok(i32_val) = i32::try_from(i)
            {
                return Ok(JsValue::new_int(ctx.clone(), i32_val));
            }
            let f = n.as_f64().ok_or_else(|| "JSON number out of f64 range".to_owned())?;
            Ok(JsValue::new_float(ctx.clone(), f))
        }
        JsonValue::String(s) => {
            let js_str = rquickjs::String::from_str(ctx.clone(), s).map_err(|e| format!("failed to allocate JS string: {e}"))?;
            Ok(js_str.into_value())
        }
        JsonValue::Array(items) => {
            let arr = rquickjs::Array::new(ctx.clone()).map_err(|e| format!("failed to allocate JS array: {e}"))?;
            for (idx, item) in items.iter().enumerate() {
                let js_item = json_to_js(ctx, item, depth + 1)?;
                arr.set(idx, js_item).map_err(|e| format!("failed to set array index {idx}: {e}"))?;
            }
            Ok(arr.into_value())
        }
        JsonValue::Object(map) => {
            let obj = Object::new(ctx.clone()).map_err(|e| format!("failed to allocate JS object: {e}"))?;
            for (k, v) in map {
                let js_v = json_to_js(ctx, v, depth + 1)?;
                obj.prop(k.as_str(), Property::from(js_v).configurable().enumerable().writable())
                    .map_err(|e| format!("failed to define object key {k}: {e}"))?;
            }
            Ok(obj.into_value())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use serde_json::json;

    use super::*;
    use crate::protocol::ToolDescriptor;

    type CallHandler = Box<dyn FnMut(u32, &HostCallRequest) -> HostCallResponse>;

    struct ScriptedBridge {
        replies: VecDeque<(u32, HostCallResponse)>,
        seen: Vec<(u32, HostCallRequest)>,
        handler: CallHandler,
        cancelled: bool,
    }

    impl ScriptedBridge {
        fn new(handler: impl FnMut(u32, &HostCallRequest) -> HostCallResponse + 'static) -> Self {
            Self { replies: VecDeque::new(), seen: Vec::new(), handler: Box::new(handler), cancelled: false }
        }
    }

    impl HostBridge for ScriptedBridge {
        fn send_tool_call(&mut self, id: u32, request: HostCallRequest) -> Result<(), WorkerError> {
            let resp = (self.handler)(id, &request);
            self.seen.push((id, request));
            self.replies.push_back((id, resp));
            Ok(())
        }

        fn recv_signal(&mut self, _deadline: Instant) -> Result<HostSignal, WorkerError> {
            if self.cancelled {
                return Ok(HostSignal::Cancel);
            }
            match self.replies.pop_front() {
                Some((id, response)) => Ok(HostSignal::ToolResult { id, response }),
                None => Ok(HostSignal::Disconnected),
            }
        }

        fn is_cancelled(&self) -> bool {
            self.cancelled
        }
    }

    /// Lets the pre-start cancellation check pass once, then reports cancelled on every later poll
    /// (including QuickJS's interrupt checks during runtime setup).
    struct SetupCancelBridge {
        checks: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl SetupCancelBridge {
        fn new() -> Self {
            Self { checks: Arc::new(std::sync::atomic::AtomicUsize::new(0)) }
        }
    }

    impl HostBridge for SetupCancelBridge {
        fn send_tool_call(&mut self, _id: u32, _request: HostCallRequest) -> Result<(), WorkerError> {
            Ok(())
        }

        fn recv_signal(&mut self, _deadline: Instant) -> Result<HostSignal, WorkerError> {
            Ok(HostSignal::Cancel)
        }

        fn is_cancelled(&self) -> bool {
            self.checks.fetch_add(1, Ordering::SeqCst) > 0
        }

        fn cancel_checker(&self) -> Option<Box<dyn Fn() -> bool + Send>> {
            let checks = Arc::clone(&self.checks);
            Some(Box::new(move || checks.fetch_add(1, Ordering::SeqCst) > 0))
        }
    }

    fn sample_tools() -> Vec<ToolDescriptor> {
        vec![
            ToolDescriptor {
                id: "read".into(),
                name: "read".into(),
                description: "Read file".into(),
                input_schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
            },
            ToolDescriptor {
                id: "echo".into(),
                name: "echo".into(),
                description: "Echo input".into(),
                input_schema: json!({"type":"object","properties":{"msg":{"type":"string"}}}),
            },
        ]
    }

    fn base_req(script: &str) -> RunRequest {
        RunRequest { script: script.to_owned(), tools: sample_tools(), initial_store: BTreeMap::new(), limits: ExecutionLimits::default() }
    }

    #[test]
    fn executes_parallel_tools_store_load_text_image_and_exit() {
        let png_b64 = BASE64_STANDARD.encode([0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let script = format!(
            r#"
            store("count", 1);
            const [a, b] = await Promise.all([
                tools.read({{ path: "a.txt" }}),
                tools.echo({{ msg: "hi" }})
            ]);
            store("count", load("count") + 1);
            text(`read=${{a.body}} echo=${{b.msg}} tools=${{ALL_TOOLS.length}}`);
            image({{ mimeType: "image/png", data: "{png_b64}" }});
            exit({{ done: true, count: load("count") }});
            text("unreachable after exit");
            "#
        );
        let mut bridge = ScriptedBridge::new(|_id, req| match req.tool.as_str() {
            "read" => HostCallResponse::ok(json!({ "body": "hello" })),
            "echo" => HostCallResponse::ok(req.args.clone()),
            other => HostCallResponse::err("unknown", other),
        });
        let out = execute_script(&base_req(&script), &mut bridge).expect("script succeeds");
        assert!(out.exited);
        assert_eq!(out.tool_calls, 2);
        assert_eq!(out.store.get("count"), Some(&json!(2)));
        assert_eq!(out.return_value, Some(json!({ "done": true, "count": 2 })));
        assert_eq!(out.blocks.len(), 2);
        assert_eq!(out.blocks[0], OutputBlock::Text { text: "read=hello echo=hi tools=2".into() });
        assert!(matches!(&out.blocks[1], OutputBlock::Image { mime_type, .. } if mime_type == "image/png"));
    }

    #[test]
    fn exit_cannot_be_swallowed_by_try_catch() {
        let script = r#"
            try {
                text("before");
                exit("stopped");
            } catch (e) {
                text("caught!");
                while (true) {}
            }
        "#;
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let out = execute_script(&base_req(script), &mut bridge).expect("exit wins");
        assert!(out.exited);
        assert_eq!(out.return_value, Some(json!("stopped")));
        assert_eq!(out.blocks, vec![OutputBlock::Text { text: "before".into() }]);
    }

    #[test]
    fn malicious_infinite_sync_loop_times_out_fail_closed() {
        let mut req = base_req("while (true) {}");
        req.limits.timeout_ms = 80;
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let err = execute_script(&req, &mut bridge).unwrap_err();
        assert_eq!(err.code, WorkerErrorCode::TimedOut, "got {err:?}");
    }

    #[test]
    fn malicious_while_true_await_null_is_stopped_by_per_job_polling() {
        let mut req = base_req("while (true) { await null; }");
        req.limits.timeout_ms = 120;
        req.limits.max_promise_jobs = 5_000;
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let err = execute_script(&req, &mut bridge).unwrap_err();
        assert_eq!(err.code, WorkerErrorCode::TimedOut, "got {err:?}");
    }

    #[test]
    fn cancel_during_runtime_setup_is_reported_as_cancelled() {
        let mut bridge = SetupCancelBridge::new();
        let err = execute_script(&base_req("return 1;"), &mut bridge).unwrap_err();
        assert_eq!(err.code, WorkerErrorCode::Cancelled, "got {err:?}");
    }

    #[test]
    fn malicious_unresolved_promise_deadlock_terminates_immediately_as_stalled() {
        let req = base_req("await new Promise(() => {});");
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let started = Instant::now();
        let err = execute_script(&req, &mut bridge).unwrap_err();
        assert_eq!(err.code, WorkerErrorCode::Stalled, "got {err:?}");
        assert!(started.elapsed() < Duration::from_secs(2), "stalled detection must be immediate, took {:?}", started.elapsed());
    }

    #[test]
    fn malicious_memory_exhaustion_is_stopped_by_memory_limit() {
        let mut req = base_req(
            r#"
            const chunks = [];
            while (true) {
                chunks.push("x".repeat(256 * 1024));
            }
            "#,
        );
        req.limits.memory_limit_bytes = 8 * 1024 * 1024;
        req.limits.timeout_ms = 5_000;
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let err = execute_script(&req, &mut bridge).unwrap_err();
        assert_eq!(err.code, WorkerErrorCode::MemoryLimitExceeded, "got {err:?}");
    }

    #[test]
    fn malicious_recursion_is_stopped_by_stack_limit() {
        let mut req = base_req("function boom(n) { return boom(n + 1) + 1; } boom(0);");
        req.limits.max_stack_size_bytes = 128 * 1024;
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let err = execute_script(&req, &mut bridge).unwrap_err();
        assert_eq!(err.code, WorkerErrorCode::StackOverflow, "got {err:?}");
    }

    #[test]
    fn forbids_ambient_fs_network_timer_process_and_module_apis() {
        let script = r#"
            const forbidden = [
                "process", "require", "fs", "fetch", "XMLHttpRequest", "WebSocket",
                "setTimeout", "setInterval", "setImmediate", "clearTimeout", "clearInterval",
                "os", "std", "Deno", "Bun", "Buffer"
            ];
            const found = forbidden.filter((name) => typeof globalThis[name] !== "undefined");
            return { found, toolsFrozen: Object.isFrozen(tools), listFrozen: Object.isFrozen(ALL_TOOLS) };
        "#;
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));
        let out = execute_script(&base_req(script), &mut bridge).expect("ambient check");
        assert_eq!(out.return_value, Some(json!({ "found": [], "toolsFrozen": true, "listFrozen": true })));

        // Dynamic import() must fail closed (no module loader registered).
        let import_err = execute_script(&base_req("await import('fs');"), &mut bridge).unwrap_err();
        assert_eq!(import_err.code, WorkerErrorCode::ScriptError);
    }

    #[test]
    fn rejects_image_urls_and_file_paths_and_oversized_args_and_output() {
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));

        // Remote URL rejected.
        let url_err = execute_script(&base_req(r#"image("https://example.com/a.png");"#), &mut bridge).unwrap_err();
        assert_eq!(url_err.code, WorkerErrorCode::InvalidInput, "got {url_err:?}");

        // File path rejected.
        let file_err = execute_script(&base_req(r#"image({ mimeType: "image/png", data: "/etc/passwd" });"#), &mut bridge).unwrap_err();
        assert_eq!(file_err.code, WorkerErrorCode::InvalidInput, "got {file_err:?}");

        // Oversized tool call argument rejected.
        let mut arg_req = base_req(r#"await tools.echo({ msg: "a".repeat(5000) });"#);
        arg_req.limits.max_call_arg_bytes = 1024;
        let arg_err = execute_script(&arg_req, &mut bridge).unwrap_err();
        assert_eq!(arg_err.code, WorkerErrorCode::ArgLimitExceeded, "got {arg_err:?}");

        // Oversized text() output rejected.
        let mut out_req = base_req(r#"text("z".repeat(4096));"#);
        out_req.limits.max_output_bytes = 1024;
        let out_err = execute_script(&out_req, &mut bridge).unwrap_err();
        assert_eq!(out_err.code, WorkerErrorCode::OutputLimitExceeded, "got {out_err:?}");

        // Circular reference rejected cleanly (no stack overflow).
        let circ_err = execute_script(&base_req("const a = {}; a.self = a; store('x', a);"), &mut bridge).unwrap_err();
        assert_eq!(circ_err.code, WorkerErrorCode::InvalidInput, "got {circ_err:?}");
    }

    #[test]
    fn defends_against_sparse_array_oom_and_dag_exponential_blowup() {
        let mut bridge = ScriptedBridge::new(|_, _| HostCallResponse::ok(json!(null)));

        // Sparse array with huge length must NOT trigger Rust Vec::with_capacity OOM abort.
        let sparse_return = execute_script(&base_req("const a = []; a.length = 0x7fffffff; return a;"), &mut bridge).unwrap_err();
        assert_eq!(sparse_return.code, WorkerErrorCode::OutputLimitExceeded, "got {sparse_return:?}");

        let sparse_store = execute_script(&base_req("const a = []; a.length = 0x7fffffff; store('k', a);"), &mut bridge).unwrap_err();
        assert_eq!(sparse_store.code, WorkerErrorCode::StoreLimitExceeded, "got {sparse_store:?}");

        let sparse_arg = execute_script(&base_req("const a = []; a.length = 0x7fffffff; await tools.echo({ a });"), &mut bridge).unwrap_err();
        assert_eq!(sparse_arg.code, WorkerErrorCode::ArgLimitExceeded, "got {sparse_arg:?}");

        // 25-level DAG (depth < MAX_JSON_DEPTH=32) expands to 2^25 nodes; budget must cut it off fast.
        let dag_script = r#"
            let x = "a".repeat(512);
            for (let i = 0; i < 25; i++) { x = [x, x]; }
            return x;
        "#;
        let dag_err = execute_script(&base_req(dag_script), &mut bridge).unwrap_err();
        assert_eq!(dag_err.code, WorkerErrorCode::OutputLimitExceeded, "got {dag_err:?}");
    }

    #[test]
    fn defends_against_reentrant_getter_in_store_and_prototype_hijacking() {
        let mut bridge = ScriptedBridge::new(|_, req| {
            if req.tool == "read" { HostCallResponse::err("denied", "policy denied") } else { HostCallResponse::ok(json!({ "ok": true })) }
        });

        // Re-entrant getter calling store()/load()/text() inside store() must not panic with BorrowMutError.
        let reentrant = r#"
            store("outer", {
                get x() {
                    store("inner", 7);
                    text("getter:" + load("inner"));
                    return 42;
                }
            });
            return { outer: load("outer"), inner: load("inner") };
        "#;
        let out = execute_script(&base_req(reentrant), &mut bridge).expect("reentrant getter must not panic");
        assert_eq!(out.return_value, Some(json!({ "outer": { "x": 42 }, "inner": 7 })));
        assert_eq!(out.blocks, vec![OutputBlock::Text { text: "getter:7".into() }]);

        // Tampering with Promise.prototype.then must not hijack or stall top-level settlement.
        let then_hijack = execute_script(&base_req("Promise.prototype.then = () => {}; return 42;"), &mut bridge).expect("pristine Promise.then");
        assert_eq!(then_hijack.return_value, Some(json!(42)));

        // Wrapper breakout attempt `})(); ...` must fail as a syntax error inside AsyncFunction.
        let breakout = execute_script(&base_req("})(); (async () => { return 99;"), &mut bridge).unwrap_err();
        assert_eq!(breakout.code, WorkerErrorCode::ScriptError, "got {breakout:?}");

        // Tampering with globalThis.Error, Object.prototype.code setter, or Object.prototype.get
        // must not hijack or break host tool error delivery.
        let err_tamper = r#"
            let setterHit = false;
            Object.defineProperty(Object.prototype, "code", {
                configurable: true,
                set() { setterHit = true; throw new TypeError("prototype setter hijacked"); },
                get() { return "poisoned"; },
            });
            Object.defineProperty(Object.prototype, "get", {
                configurable: true,
                value() { return "poisoned-descriptor"; },
            });
            globalThis.Error = function() { throw new TypeError("hijacked"); };
            try {
                await tools.read({ path: "secret" });
                return "unexpected";
            } catch (e) {
                return {
                    code: e.code,
                    msg: e.message,
                    setterHit,
                    hasOwnCode: Object.prototype.hasOwnProperty.call(e, "code"),
                };
            }
        "#;
        let tamper_out = execute_script(&base_req(err_tamper), &mut bridge).expect("pristine Error factory");
        assert_eq!(tamper_out.return_value, Some(json!({ "code": "denied", "msg": "policy denied", "setterHit": false, "hasOwnCode": true })));

        // try { exit("first"); } finally { ... } must not overwrite exit value or leak output.
        let finally_script = r#"
            try {
                text("before");
                exit("first");
            } finally {
                text("leaked");
                exit("second");
            }
        "#;
        let finally_out = execute_script(&base_req(finally_script), &mut bridge).expect("exit wins over finally");
        assert!(finally_out.exited);
        assert_eq!(finally_out.return_value, Some(json!("first")));
        assert_eq!(finally_out.blocks, vec![OutputBlock::Text { text: "before".into() }]);

        // `__proto__` in initial_store must define an own property, not mutate Object.prototype or object prototype.
        let mut proto_req = base_req(
            r#"
            const obj = load("evil");
            return {
                hasOwn: Object.prototype.hasOwnProperty.call(obj, "__proto__"),
                protoIsObjectProto: Object.getPrototypeOf(obj) === Object.prototype,
                polluted: ({}).polluted === undefined,
            };
            "#,
        );
        proto_req.initial_store.insert("evil".into(), json!({ "__proto__": { "polluted": 1 } }));
        let proto_out = execute_script(&proto_req, &mut bridge).expect("proto own property");
        assert_eq!(proto_out.return_value, Some(json!({ "hasOwn": true, "protoIsObjectProto": true, "polluted": true })));
    }
}

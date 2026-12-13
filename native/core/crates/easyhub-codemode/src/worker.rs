//! Worker process serve loop (`easyhubd codemode-worker`): serves `RUN` frames over
//! `easyhub-exthost`-compatible framed stdio using a dedicated reader thread so `CANCEL`
//! frames can interrupt even synchronous infinite JS loops immediately.

use std::io::Read;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Instant;

use crate::frame;
use crate::frame::HostToWorker;
use crate::protocol::HostCallRequest;
use crate::protocol::ResultEnvelope;
use crate::protocol::WorkerError;
use crate::protocol::WorkerErrorCode;
use crate::vm::HostBridge;
use crate::vm::HostSignal;
use crate::vm::execute_script;

const PROTOCOL_ERROR_EXIT: u8 = 2;

enum ReaderItem {
    Frame(HostToWorker),
    Eof,
    Error(String),
}

struct CancelState {
    last_cancelled_call_id: AtomicU32,
    disconnected: AtomicBool,
}

impl CancelState {
    fn new() -> Self {
        Self { last_cancelled_call_id: AtomicU32::new(0), disconnected: AtomicBool::new(false) }
    }

    fn is_cancelled(&self, call_id: u32) -> bool {
        self.disconnected.load(Ordering::Acquire) || (call_id != 0 && self.last_cancelled_call_id.load(Ordering::Acquire) == call_id)
    }

    fn mark_cancelled(&self, call_id: u32) {
        if call_id != 0 {
            self.last_cancelled_call_id.store(call_id, Ordering::Release);
        }
    }

    fn mark_disconnected(&self) {
        self.disconnected.store(true, Ordering::Release);
    }
}

struct StdioBridge<'a, W: Write> {
    writer: &'a mut W,
    rx: &'a mpsc::Receiver<ReaderItem>,
    cancel_state: Arc<CancelState>,
    call_id: u32,
}

impl<W: Write> HostBridge for StdioBridge<'_, W> {
    fn send_tool_call(&mut self, id: u32, request: HostCallRequest) -> Result<(), WorkerError> {
        let encoded = frame::encode_tool_call(id, &request).map_err(|e| WorkerError::new(WorkerErrorCode::ProtocolError, e.to_string()))?;
        frame::write_frame(self.writer, &encoded).map_err(|e| WorkerError::new(WorkerErrorCode::WorkerExited, format!("failed writing tool call frame: {e}")))
    }

    fn recv_signal(&mut self, deadline: Instant) -> Result<HostSignal, WorkerError> {
        loop {
            if self.cancel_state.is_cancelled(self.call_id) {
                return Ok(HostSignal::Cancel);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(WorkerError::new(WorkerErrorCode::TimedOut, "timed out waiting for host tool response"));
            }
            let remaining = deadline.saturating_duration_since(now);
            match self.rx.recv_timeout(remaining) {
                Ok(ReaderItem::Frame(HostToWorker::ToolResult { host_call_id, response })) => {
                    return Ok(HostSignal::ToolResult { id: host_call_id, response });
                }
                Ok(ReaderItem::Frame(HostToWorker::Cancel { call_id })) if call_id == self.call_id => {
                    self.cancel_state.mark_cancelled(call_id);
                    return Ok(HostSignal::Cancel);
                }
                Ok(ReaderItem::Frame(HostToWorker::Cancel { .. })) => continue,
                Ok(ReaderItem::Frame(HostToWorker::Bye)) | Ok(ReaderItem::Eof) => {
                    return Ok(HostSignal::Disconnected);
                }
                Ok(ReaderItem::Frame(HostToWorker::Run { .. })) => {
                    return Err(WorkerError::new(WorkerErrorCode::ProtocolError, "received RUN while another execution is active"));
                }
                Ok(ReaderItem::Error(err)) => {
                    return Err(WorkerError::new(WorkerErrorCode::ProtocolError, err));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(WorkerError::new(WorkerErrorCode::TimedOut, "timed out waiting for host tool response"));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Ok(HostSignal::Disconnected);
                }
            }
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel_state.is_cancelled(self.call_id)
    }

    fn cancel_checker(&self) -> Option<Box<dyn Fn() -> bool + Send>> {
        let state = Arc::clone(&self.cancel_state);
        let call_id = self.call_id;
        Some(Box::new(move || state.is_cancelled(call_id)))
    }
}

/// Serves framed `codemode` requests over `input` and `output`.
pub fn serve<R, W>(mut input: R, mut output: W) -> ExitCode
where
    R: Read + Send + 'static,
    W: Write,
{
    if frame::write_frame(&mut output, &frame::encode_ready()).is_err() {
        return ExitCode::FAILURE;
    }

    let cancel_state = Arc::new(CancelState::new());
    let reader_cancel = Arc::clone(&cancel_state);
    let (tx, rx) = mpsc::channel::<ReaderItem>();

    let reader_handle = std::thread::Builder::new().name("codemode-stdin".to_owned()).spawn(move || {
        loop {
            match frame::read_host_frame(&mut input) {
                Ok(Some(HostToWorker::Cancel { call_id })) => {
                    reader_cancel.mark_cancelled(call_id);
                    if tx.send(ReaderItem::Frame(HostToWorker::Cancel { call_id })).is_err() {
                        break;
                    }
                }
                Ok(Some(HostToWorker::Bye)) => {
                    reader_cancel.mark_disconnected();
                    let _ = tx.send(ReaderItem::Frame(HostToWorker::Bye));
                    break;
                }
                Ok(Some(other)) => {
                    if tx.send(ReaderItem::Frame(other)).is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    reader_cancel.mark_disconnected();
                    let _ = tx.send(ReaderItem::Eof);
                    break;
                }
                Err(err) => {
                    reader_cancel.mark_disconnected();
                    let _ = tx.send(ReaderItem::Error(err.to_string()));
                    break;
                }
            }
        }
    });

    let Ok(reader_handle) = reader_handle else {
        return ExitCode::FAILURE;
    };

    let code = loop {
        match rx.recv() {
            Ok(ReaderItem::Frame(HostToWorker::Run { call_id, request })) => {
                let mut bridge = StdioBridge { writer: &mut output, rx: &rx, cancel_state: Arc::clone(&cancel_state), call_id };
                let envelope = match execute_script(&request, &mut bridge) {
                    Ok(outcome) => ResultEnvelope { ok: Some(outcome), err: None },
                    Err(err) => ResultEnvelope { ok: None, err: Some(err) },
                };
                match frame::encode_result(call_id, &envelope) {
                    Ok(encoded) => {
                        if frame::write_frame(&mut output, &encoded).is_err() {
                            break 1;
                        }
                    }
                    Err(err) => {
                        let fallback = ResultEnvelope { ok: None, err: Some(WorkerError::new(WorkerErrorCode::ProtocolError, err.to_string())) };
                        if let Ok(encoded) = frame::encode_result(call_id, &fallback) {
                            let _ = frame::write_frame(&mut output, &encoded);
                        }
                        break PROTOCOL_ERROR_EXIT;
                    }
                }
            }
            Ok(ReaderItem::Frame(HostToWorker::Cancel { .. })) | Ok(ReaderItem::Frame(HostToWorker::ToolResult { .. })) => {
                // Late cancel or stray result outside an active run is ignored safely.
            }
            Ok(ReaderItem::Frame(HostToWorker::Bye)) | Ok(ReaderItem::Eof) | Err(_) => break 0,
            Ok(ReaderItem::Error(err)) => {
                eprintln!("codemode-worker protocol error: {err}");
                break PROTOCOL_ERROR_EXIT;
            }
        }
    };

    drop(rx);
    let _ = reader_handle.join();
    ExitCode::from(code)
}

/// Process entrypoint for `easyhubd codemode-worker`: claims stdout for framing and serves stdin/stdout.
pub fn serve_stdio() -> ExitCode {
    let stdout = claim_private_stdout();
    let stdin = std::io::stdin();
    serve(stdin, stdout)
}

#[cfg(unix)]
fn claim_private_stdout() -> Box<dyn Write> {
    use std::os::fd::FromRawFd;
    // SAFETY: dup(1) duplicates STDOUT_FILENO to a private fd so accidental stdout writes elsewhere
    // cannot corrupt the binary frame stream; fd 1 is redirected to /dev/null if openable.
    unsafe {
        let dup_fd = libc::dup(libc::STDOUT_FILENO);
        if dup_fd >= 0 {
            let null_path = c"/dev/null";
            let devnull = libc::open(null_path.as_ptr(), libc::O_WRONLY);
            if devnull >= 0 {
                let _ = libc::dup2(devnull, libc::STDOUT_FILENO);
                libc::close(devnull);
            }
            return Box::new(FdWriter(std::os::fd::OwnedFd::from_raw_fd(dup_fd)));
        }
    }
    Box::new(std::io::stdout())
}

#[cfg(unix)]
struct FdWriter(std::os::fd::OwnedFd);

#[cfg(unix)]
impl Write for FdWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        // SAFETY: `self.0` is a valid open file descriptor owned by `FdWriter`.
        let written = unsafe { libc::write(self.0.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
        if written < 0 { Err(std::io::Error::last_os_error()) } else { Ok(written as usize) }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(not(unix))]
fn claim_private_stdout() -> Box<dyn Write> {
    Box::new(std::io::stdout())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::frame::WorkerFrameDecoder;
    use crate::frame::WorkerToHost;
    use crate::protocol::ExecutionLimits;
    use crate::protocol::HostCallResponse;
    use crate::protocol::RunRequest;
    use crate::protocol::ToolDescriptor;

    #[test]
    fn serves_run_and_nested_tool_call_over_in_memory_pipes() {
        let (worker_rx, mut host_tx) = std::io::pipe().expect("in pipe");
        let (mut worker_out_rx, worker_tx) = std::io::pipe().expect("out pipe");
        let worker = std::thread::spawn(move || serve(worker_rx, worker_tx));

        let mut decoder = WorkerFrameDecoder::new();
        let mut buf = [0u8; 4096];

        let mut next_frame = || loop {
            if let Some(frame) = decoder.next_frame().expect("decode") {
                return frame;
            }
            let n = worker_out_rx.read(&mut buf).expect("read");
            assert!(n > 0, "unexpected EOF");
            decoder.push(&buf[..n]).expect("push");
        };

        assert_eq!(next_frame(), WorkerToHost::Ready);

        let run = RunRequest {
            script: r#"const r = await tools.ping({ n: 5 }); text("got:" + r.n); return r.n * 2;"#.into(),
            tools: vec![ToolDescriptor { id: "ping".into(), name: "ping".into(), description: "Ping".into(), input_schema: json!({"type":"object"}) }],
            initial_store: BTreeMap::new(),
            limits: ExecutionLimits::default(),
        };
        frame::write_frame(&mut host_tx, &frame::encode_run(1, &run).unwrap()).unwrap();

        match next_frame() {
            WorkerToHost::ToolCall { host_call_id, request } => {
                assert_eq!(request.tool, "ping");
                assert_eq!(request.args, json!({ "n": 5 }));
                frame::write_frame(&mut host_tx, &frame::encode_tool_result(host_call_id, &HostCallResponse::ok(json!({ "n": 5 }))).unwrap()).unwrap();
            }
            other => panic!("expected ToolCall, got {other:?}"),
        }

        match next_frame() {
            WorkerToHost::Result { call_id: 1, envelope } => {
                let ok = envelope.ok.expect("ok outcome");
                assert_eq!(ok.return_value, Some(json!(10)));
                assert_eq!(ok.tool_calls, 1);
            }
            other => panic!("expected Result, got {other:?}"),
        }

        frame::write_frame(&mut host_tx, &frame::encode_bye()).unwrap();
        drop(host_tx);
        assert_eq!(worker.join().unwrap(), ExitCode::SUCCESS);
    }

    #[test]
    fn cancel_frame_interrupts_synchronous_infinite_loop_immediately() {
        let (worker_rx, mut host_tx) = std::io::pipe().expect("in pipe");
        let (mut worker_out_rx, worker_tx) = std::io::pipe().expect("out pipe");
        let worker = std::thread::spawn(move || serve(worker_rx, worker_tx));

        let mut decoder = WorkerFrameDecoder::new();
        let mut buf = [0u8; 4096];
        let mut next_frame = || loop {
            if let Some(frame) = decoder.next_frame().expect("decode") {
                return frame;
            }
            let n = worker_out_rx.read(&mut buf).expect("read");
            assert!(n > 0, "unexpected EOF");
            decoder.push(&buf[..n]).expect("push");
        };

        assert_eq!(next_frame(), WorkerToHost::Ready);

        let run = RunRequest {
            script: "while (true) {}".into(),
            tools: Vec::new(),
            initial_store: BTreeMap::new(),
            limits: ExecutionLimits { timeout_ms: 30_000, ..ExecutionLimits::default() },
        };
        let started = Instant::now();
        frame::write_frame(&mut host_tx, &frame::encode_run(7, &run).unwrap()).unwrap();
        // Send CANCEL on the same pipe while the JS VM is spinning in `while (true) {}`.
        frame::write_frame(&mut host_tx, &frame::encode_cancel(7)).unwrap();

        match next_frame() {
            WorkerToHost::Result { call_id: 7, envelope } => {
                let err = envelope.err.expect("cancelled error");
                assert_eq!(err.code, WorkerErrorCode::Cancelled, "got {err:?}");
                assert!(started.elapsed() < std::time::Duration::from_secs(3), "cancel must interrupt sync loop fast, took {:?}", started.elapsed());
            }
            other => panic!("expected Cancelled Result, got {other:?}"),
        }

        frame::write_frame(&mut host_tx, &frame::encode_bye()).unwrap();
        drop(host_tx);
        assert_eq!(worker.join().unwrap(), ExitCode::SUCCESS);
    }
}

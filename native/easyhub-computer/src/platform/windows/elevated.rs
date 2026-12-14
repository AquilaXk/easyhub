//! The environment does not cross UAC, so everything the worker needs travels
//! on its command line: the token, the request's SHA-256, the input marker,
//! the ledger path and this process's identity.

mod fence;
mod protocol;
#[cfg(test)]
mod tests;
mod worker;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessId, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR};

pub(crate) use self::fence::WorkerFence;
use self::fence::{Unconfirmed, watch_unconfirmed};
pub use self::protocol::process_start_ticks;
use self::protocol::{
    CANCEL_FILE, GRANT_FILE, Identity, Launch, REQUEST_FILE, RESPONSE_FILE, WORKER_LEDGER_FILE, authenticated_body, dotnet_ticks, missing_response, new_token,
    own_identity, pipe_message, read_response, sha256_hex,
};
pub use self::worker::worker;
use super::native::Process;
use super::process::creation_time;
use crate::elevated_launch::Cancellation;
use crate::protocol::{Obj, Req};

/// How long the launcher waits before it asks the worker to cancel.
const LAUNCHER_DEADLINE: Duration = Duration::from_secs(120);
/// How long a cancelled worker has to stop before its cleanup is unconfirmed.
const CANCEL_GRACE: Duration = Duration::from_secs(6);
pub(super) const POLL: Duration = Duration::from_millis(50);

/// The worker's answer to a foreground request; always Some on Windows.
pub fn run(scope: &crate::port::Scope, req: &Req) -> Option<Result<Obj, String>> {
    Some(launch(scope, req))
}

fn launch(scope: &crate::port::Scope, req: &Req) -> Result<Obj, String> {
    let id = req.int("id").unwrap_or(0);
    let token = new_token()?;
    let dir = std::env::temp_dir().join(format!("easyhub-elevated-{token}"));
    let fence = Arc::new(WorkerFence::new(dir.clone(), token.clone())?);
    // Fenced before anything is staged: a closed scope starts no worker. The fence stays registered for good, so a later
    // revocation reads the worker again.
    if !scope.fence(fence.clone()) {
        return Err(crate::port::REVOKED.into());
    }
    let (outcome, unconfirmed) = launch_fenced(req, id, token, dir, &fence);
    // The worker ended (or never started), or its stop went unconfirmed: its cleanup state changed.
    scope.notify();
    // A supervisor still live after an unconfirmed stop is observed until its end: its later child reports and its exit are
    // published through the scope like every other executor's change.
    if let Some(tail) = unconfirmed {
        let (fence, scope) = (fence.clone(), scope.clone());
        std::thread::spawn(move || watch_unconfirmed(&fence, &tail, || scope.notify()));
    }
    outcome
}

fn launch_fenced(req: &Req, id: i64, token: String, dir: PathBuf, fence: &WorkerFence) -> (Result<Obj, String>, Option<Unconfirmed>) {
    let request = format!("{}\n", req.0).into_bytes();
    let request_sha256 = match sha256_hex(&request) {
        Ok(digest) => digest,
        Err(error) => return (Err(error), None),
    };
    let launch = Launch {
        dir: dir.clone(),
        token,
        request_sha256,
        marker: crate::config::host_input_marker(),
        // The worker records its own holds in a ledger of its own: its
        // supervisor replays only that one, never this host's live ledger.
        ledger: crate::config::inactive_ledger().map(|_| dir.join(WORKER_LEDGER_FILE)),
        parent: own_identity(),
    };
    if let Err(error) = std::fs::create_dir(&dir).and_then(|()| std::fs::write(dir.join(REQUEST_FILE), &request)) {
        return (Err(format!("privileged_worker_unavailable: request could not be staged: {error}")), None);
    }
    let (outcome, end) = run_worker(&launch, id, fence);
    if let WorkerEnd::Exited { answered } = end {
        fence.ended(answered);
    }
    if let WorkerEnd::StopUnconfirmed { worker } = end {
        let Launch { dir, token, ledger, .. } = launch;
        return (outcome, Some(Unconfirmed { dir, token, ledger, worker, id, reported: fence.child_report() }));
    }
    let adopted = launch.ledger.as_deref().is_none_or(super::ledger::adopt);
    if adopted {
        let _ = std::fs::remove_dir_all(&dir);
    }
    (outcome, None)
}

/// How a worker run ended, as observed (never read from an error's words).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WorkerEnd {
    /// No worker process was started.
    NotStarted,
    /// It did not acknowledge its cancellation: still live, observed through the fence until it ends (`watch_unconfirmed`).
    StopUnconfirmed { worker: Identity },
    /// Its exit was observed; `answered`: its authenticated response carried no worker failure.
    Exited { answered: bool },
}

/// Starts the worker, grants it (unless the fence closed meanwhile: then it stays pending until it reads the revoke file), and
/// waits for its exit holding nothing.
fn run_worker(launch: &Launch, id: i64, fence: &WorkerFence) -> (Result<Obj, String>, WorkerEnd) {
    let (process, worker) = match start(launch) {
        Ok(started) => started,
        Err(error) => return (Err(error), WorkerEnd::NotStarted),
    };
    let (process, _) = fence.adopt_and_grant(process);
    // An unconfirmed stop leaves the supervisor live: the fence keeps its handle and stays registered with the scope, which
    // observes its end there.
    let exit = match wait(process, &launch.dir.join(CANCEL_FILE), &launch.token) {
        Ok(exit) => exit,
        Err(error) => return (Err(error), WorkerEnd::StopUnconfirmed { worker }),
    };
    let text = std::fs::read_to_string(launch.dir.join(RESPONSE_FILE)).ok();
    let answered = text.as_deref().is_some_and(|text| authenticated_body(text, &launch.token, worker, id).is_ok_and(|body| body.get("worker_error").is_none()));
    let outcome = match text {
        Some(text) => read_response(&text, &launch.token, worker, id),
        None => Err(missing_response(exit)),
    };
    (outcome, WorkerEnd::Exited { answered })
}

/// Desktop-owned one-shot launch. The desktop owns the supplied ledger: this
/// path never adopts or deletes it. The receipt is sent only after waiting on
/// the exact process handle returned by ShellExecuteExW.
pub fn launch_pipe(message: Value, cancelled: Arc<Cancellation>) -> i32 {
    let mut stopped = true; // No child exists until start succeeds.
    let mut staged: Option<PathBuf> = None;
    let outcome = (|| -> Result<Value, String> {
        let (request, id, marker, ledger) = pipe_message(&message)?;
        let token = new_token()?;
        let dir = std::env::temp_dir().join(format!("easyhub-elevated-{token}"));
        let bytes = format!("{request}\n").into_bytes();
        let launch = Launch {
            dir: dir.clone(),
            token,
            request_sha256: sha256_hex(&bytes)?,
            marker: Some(marker),
            ledger: Some(PathBuf::from(ledger)),
            parent: own_identity(),
        };
        std::fs::create_dir(&dir).map_err(|error| format!("privileged_worker_unavailable: {error}"))?;
        staged = Some(dir.clone());
        std::fs::write(dir.join(REQUEST_FILE), bytes).map_err(|error| format!("privileged_worker_unavailable: {error}"))?;
        // The worker's admission word, created fresh before the launch; the cancellation closes it directly.
        let word: Arc<dyn crate::port::AdmissionWord> = Arc::new(crate::port::windows::shared::create(&launch.token)?);
        cancelled.fence(word)?;
        cancelled.arm(dir.join(CANCEL_FILE))?;
        if cancelled.requested() {
            return Err("privileged_worker_cancelled".into());
        }
        stopped = false;
        let (process, worker) = match start(&launch) {
            Ok(child) => child,
            Err(error) => {
                stopped = error.starts_with("privileged_worker_cancelled: UAC consent was declined");
                return Err(error);
            }
        };
        // A worker that finished launching after the cancellation is never granted: the word was closed first, and a late
        // grant never reopens it. The grant file only wakes the relay.
        if cancelled.grant() {
            let _ = std::fs::write(dir.join(GRANT_FILE), &launch.token);
        }
        if let Some(ticks) = dotnet_ticks(worker.created) {
            crate::elevated_launch::emit(json!({"kind":"identity", "pid":worker.pid, "startTicks":ticks.to_string()}));
        }
        let exit = wait_controlled(&process, &dir.join(CANCEL_FILE), &launch.token, &cancelled)?;
        // Supervisor exit alone is not a receipt that its input child stopped
        // and cleanup ran (it could have crashed). Require its authenticated
        // body before releasing the desktop's held job or ledger.
        let text = std::fs::read_to_string(dir.join(RESPONSE_FILE)).map_err(|_| missing_response(exit))?;
        let body = authenticated_body(&text, &launch.token, worker, id)?;
        stopped = true;
        if let Some(error) = body.get("worker_error").and_then(Value::as_str) {
            if error.contains("cleanup_unconfirmed") {
                stopped = false;
            }
            return Err(format!("privileged_worker_failed: {error}"));
        }
        Ok(body)
    })();
    cancelled.disarm();
    if stopped {
        if let Some(dir) = staged {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    let (receipt, code) = match outcome {
        Ok(response) => (json!({"kind":"result", "stopped":stopped, "response":response}), 0),
        Err(error) => (json!({"kind":"result", "stopped":stopped, "error":error}), 1),
    };
    crate::elevated_launch::emit(receipt);
    code
}

/// ShellExecuteExW with the `runas` verb on this executable; the process
/// handle and the identity of the worker it started.
fn start(launch: &Launch) -> Result<(Process, Identity), String> {
    let program = std::env::current_exe().map_err(|error| format!("privileged_worker_unavailable: {error}"))?;
    let file = HSTRING::from(program.as_os_str());
    let parameters = HSTRING::from(launch.command_line());
    let verb = HSTRING::from("runas");
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the request points at strings that outlive the call.
    if let Err(error) = unsafe { ShellExecuteExW(&mut request) } {
        return Err(if error.code() == ERROR_CANCELLED.to_hresult() {
            missing_response(1223)
        } else {
            format!("privileged_worker_launcher_failed: {}", error.message().trim())
        });
    }
    if request.hProcess.is_invalid() {
        return Err("privileged_worker_unavailable: elevated worker returned no handle".into());
    }
    let process = Process(request.hProcess);
    // SAFETY: a valid process handle; the creation time reads 0 when the
    // handle does not allow it.
    let identity = unsafe { Identity { pid: GetProcessId(process.0), created: creation_time(process.0) } };
    Ok((process, identity))
}

/// Waits for the worker to exit; at the deadline asks it to cancel through
/// the cancel file, and gives it a grace period before the stop is reported
/// unconfirmed. The exit code.
fn wait(process: &Process, cancel_file: &Path, token: &str) -> Result<u32, String> {
    wait_controlled(process, cancel_file, token, &Cancellation::default())
}

fn wait_controlled(process: &Process, cancel_file: &Path, token: &str, cancelled: &Cancellation) -> Result<u32, String> {
    let started = Instant::now();
    let mut cancelled_at: Option<Instant> = None;
    loop {
        // SAFETY: the handle is open with SYNCHRONIZE.
        if unsafe { WaitForSingleObject(process.0, POLL.as_millis() as u32) } == WAIT_OBJECT_0 {
            return Ok(exit_code(process.0));
        }
        match cancelled_at {
            None if started.elapsed() >= LAUNCHER_DEADLINE || cancelled.requested() => {
                let _ = std::fs::write(cancel_file, token);
                cancelled_at = Some(Instant::now());
            }
            Some(at) if at.elapsed() >= CANCEL_GRACE => {
                return Err("privileged_worker_cleanup_unconfirmed: elevated input did not acknowledge cancellation".into());
            }
            _ => {}
        }
    }
}

fn exit_code(process: HANDLE) -> u32 {
    let mut code = 1u32;
    // SAFETY: a valid out pointer; the worker has exited.
    let _ = unsafe { GetExitCodeProcess(process, &mut code) };
    code
}

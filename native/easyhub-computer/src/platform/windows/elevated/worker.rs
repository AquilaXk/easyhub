//! Elevated worker supervisor: request verification, job-contained input child, and control relay.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::core::PCWSTR;

use super::POLL;
use super::protocol::{
    CANCEL_FILE, CLOSED_FILE, GRANT_FILE, Identity, Launch, REQUEST_FILE, RESPONSE_FILE, REVOKE_FILE, admission_request, own_identity, response_text,
    same_identity, sha256_hex,
};
use crate::platform::windows::native::Process;
use crate::platform::windows::process::creation_time;
use crate::platform::{ELEVATED_GRANT_LINE as GRANT_LINE, ELEVATED_REVOKE_LINE as REVOKE_LINE, ELEVATED_REVOKED_LINE as REVOKED_LINE};
use crate::protocol::Req;

/// The worker's own deadline, inside the launcher's.
const WORKER_DEADLINE: Duration = Duration::from_secs(110);

pub(super) fn stop_reason(now: Instant, deadline: Instant, cancel_requested: bool, parent_alive: bool) -> Option<&'static str> {
    (now >= deadline || cancel_requested || !parent_alive).then_some("privileged_worker_cancelled")
}

fn parent_alive(parent: Identity) -> bool {
    Process::open(parent.pid, (PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).0).is_some_and(|process| {
        // SAFETY: `process.0` was opened with `PROCESS_SYNCHRONIZE` and is live for this closure.
        let running = unsafe { WaitForSingleObject(process.0, 0) } == WAIT_TIMEOUT;
        live_parent(parent, Identity { pid: parent.pid, created: creation_time(process.0) }, running)
    })
}

pub(super) fn live_parent(expected: Identity, actual: Identity, running: bool) -> bool {
    running && expected.created > 0 && actual.created > 0 && same_identity(expected, actual)
}

pub fn worker(args: &[String], validate: fn(&Req) -> Result<(), String>) -> i32 {
    let launch = match Launch::parse(args) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("easyhub-computer elevated worker: {error}");
            return 1;
        }
    };
    let me = own_identity();
    let refuse = |error: String| -> i32 {
        let body = json!({ "worker_error": error });
        let _ = std::fs::write(launch.dir.join(RESPONSE_FILE), response_text(&launch.token, me, &body));
        1
    };
    // SAFETY: runs at elevated worker startup on the single main thread before any worker threads are spawned.
    unsafe {
        if let Some(marker) = launch.marker {
            std::env::set_var("EASYHUB_COMPUTER_INPUT_MARKER", marker.to_string());
        }
        if let Some(ledger) = &launch.ledger {
            std::env::set_var("EASYHUB_COMPUTER_INACTIVE_LEDGER", ledger);
        }
    }
    let started = Instant::now();
    let mut deadline = started + WORKER_DEADLINE;
    if !parent_alive(launch.parent) || launch.dir.join(CANCEL_FILE).exists() {
        return refuse("privileged_worker_cancelled".into());
    }
    let bytes = match std::fs::read(launch.dir.join(REQUEST_FILE)) {
        Ok(bytes) => bytes,
        Err(error) => return refuse(format!("privileged worker request is unreadable: {error}")),
    };
    if sha256_hex(&bytes).ok().as_deref() != Some(launch.request_sha256.as_str()) {
        return refuse("privileged worker request authentication failed".into());
    }
    let line = String::from_utf8_lossy(&bytes).trim().to_string();
    let req = match serde_json::from_str::<Value>(&line) {
        Ok(value @ Value::Object(_)) => Req(value),
        _ => return refuse("privileged worker request is not an object".into()),
    };
    if let Some(expires) = req.int("authorization_expires_at") {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as i64).unwrap_or(i64::MAX);
        if now >= expires {
            return refuse("computer_policy_expired: authorization expired before elevated input".into());
        }
        deadline = deadline.min(started + Duration::from_millis((expires - now) as u64));
    }
    if let Err(error) = validate(&req) {
        return refuse(error);
    }
    let body = supervise_input(&line, &launch, deadline);
    let _ = std::fs::write(launch.dir.join(RESPONSE_FILE), response_text(&launch.token, me, &body));
    0
}

/// The elevated supervisor never dispatches input itself. On cancellation it
/// stops and waits for the input process BEFORE releasing its owned input.
fn supervise_input(line: &str, launch: &Launch, deadline: Instant) -> Value {
    use std::io::{Read, Write};
    // Non-inheritable handle; losing this supervisor kills its input child.
    let job = match input_job() {
        Ok(job) => job,
        Err(error) => return json!({"worker_error":error}),
    };
    let mut child = match spawn_contained(&job) {
        Ok(child) => child,
        Err(error) => return json!({"worker_error":error}),
    };
    let mut input = child.stdin.take().expect("piped input");
    let request = admission_request(line, &launch.token);
    // The request, then the control lines; the end of this pipe is the child's revocation too.
    let (control, controls) = std::sync::mpsc::channel::<&'static str>();
    let writer = std::thread::spawn(move || {
        input.write_all(&request)?;
        input.flush()?;
        for line in controls {
            // A child that exited reads no more: its pipe's end is all that is left to say.
            if input.write_all(format!("{line}\n").as_bytes()).and_then(|()| input.flush()).is_err() {
                break;
            }
        }
        Ok::<_, std::io::Error>(())
    });
    let output = child.stdout.take().expect("piped output");
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.take((crate::elevated_launch::MAX_REQUEST + 1) as u64).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    // The child's reports of its closure and cleanup, the latest kept for the launcher (never discarded).
    let reported = Arc::new(std::sync::Mutex::new(None::<String>));
    let errors = child.stderr.take().expect("piped acknowledgements");
    let report = reported.clone();
    let acknowledgements = std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(errors).lines() {
            if let Some(json) = line.ok().and_then(|line| line.strip_prefix(REVOKED_LINE).map(str::to_owned)) {
                *report.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(json);
            }
        }
    });
    let mut relay = Relay { dir: &launch.dir, token: &launch.token, granted: false, revoked: false, reported: None };
    let clock = Instant::now();
    // Each poll relays the launcher's grant and revocation first; the waits between hold nothing.
    let reason = match supervise_wait(
        &mut child,
        || {
            relay.relay(&control, reported.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone());
            stop_reason(Instant::now(), deadline, launch.dir.join(CANCEL_FILE).exists(), parent_alive(launch.parent)).map(str::to_owned)
        },
        || clock.elapsed(),
        || std::thread::sleep(POLL),
    ) {
        Ok(reason) => reason,
        Err(error) => return json!({"worker_error":error}),
    };
    // Exited: nothing of the child can submit; its last report (read to the end of its pipe) is relayed.
    let _ = acknowledgements.join();
    relay.relay(&control, reported.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone());
    drop(control);
    settle_input(reason, writer, reader)
}

/// The input child, assigned to `job` before anything is written to it: it
/// blocks reading its pipe before constructing any input host, so the
/// assignment is the containment barrier, including when the supervisor dies
/// between spawn and assign.
fn spawn_contained(job: &Process) -> Result<std::process::Child, String> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut child = std::env::current_exe()
        .and_then(|program| {
            Command::new(program)
                .arg("--elevated-input")
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
        })
        .map_err(|error| format!("privileged worker could not start: {error}"))?;
    // SAFETY: `job.0` is an open job object handle and `child.as_raw_handle()` is the live child process handle.
    if let Err(error) = unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) } {
        let _ = child.kill();
        return Err(if wait_input_stop(&mut child) {
            format!("privileged_worker_unavailable: input containment failed: {error}")
        } else {
            "privileged_worker_cleanup_unconfirmed: input containment failed".into()
        });
    }
    Ok(child)
}

/// The child has exited. Cleanup still runs after a failed write, missing
/// response or cancellation, and failure cannot become success.
fn settle_input(
    reason: Option<String>,
    writer: std::thread::JoinHandle<std::io::Result<()>>,
    reader: std::thread::JoinHandle<std::io::Result<Vec<u8>>>,
) -> Value {
    let released = crate::platform::release_owned_input();
    let recovered = crate::platform::recover_inactive_ledger();
    if let Err(error) = released.and(recovered) {
        return json!({"worker_error":format!("privileged_worker_cleanup_unconfirmed: {error}")});
    }
    if let Some(reason) = reason {
        return json!({"worker_error":reason});
    }
    if !matches!(writer.join(), Ok(Ok(()))) {
        return json!({"worker_error":"privileged worker request could not be written"});
    }
    match reader.join() {
        Ok(Ok(bytes)) if bytes.len() <= crate::elevated_launch::MAX_REQUEST => {
            serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| json!({"worker_error":"privileged worker host returned no structured response"}))
        }
        _ => json!({"worker_error":"privileged worker host returned no structured response"}),
    }
}

/// The supervisor's relay to its input child: it only wakes it (the grant once, the revocation once, the cancel file counting
/// as one) and hands the child's latest report to the launcher. Safety is the shared admission word's, not this relay's.
pub(super) struct Relay<'a> {
    pub(super) dir: &'a Path,
    pub(super) token: &'a str,
    pub(super) granted: bool,
    pub(super) revoked: bool,
    pub(super) reported: Option<String>,
}

impl Relay<'_> {
    fn signed(&self, name: &str) -> bool {
        std::fs::read_to_string(self.dir.join(name)).is_ok_and(|text| text == self.token)
    }

    /// One poll: `report` is the child's latest report, if any.
    pub(super) fn relay(&mut self, control: &std::sync::mpsc::Sender<&'static str>, report: Option<String>) {
        if !self.revoked && (self.signed(REVOKE_FILE) || self.dir.join(CANCEL_FILE).exists()) {
            self.revoked = true;
            let _ = control.send(REVOKE_LINE);
        } else if !self.revoked && !self.granted && self.signed(GRANT_FILE) {
            self.granted = true;
            let _ = control.send(GRANT_LINE);
        }
        if let Some(report) = report.filter(|report| self.reported.as_ref() != Some(report)) {
            let _ = std::fs::write(self.dir.join(CLOSED_FILE), format!("{}\n{report}", self.token));
            self.reported = Some(report);
        }
    }
}

pub(super) trait InputControl {
    fn exited(&mut self) -> Result<bool, String>;
    fn stop(&mut self);
}
impl InputControl for std::process::Child {
    fn exited(&mut self) -> Result<bool, String> {
        self.try_wait().map(|status| status.is_some()).map_err(|error| error.to_string())
    }
    fn stop(&mut self) {
        let _ = self.kill();
    }
}

/// Testable process supervision: a stop request is never a stop receipt.
pub(super) fn supervise_wait(
    child: &mut impl InputControl,
    mut cancelled: impl FnMut() -> Option<String>,
    mut elapsed: impl FnMut() -> Duration,
    mut pause: impl FnMut(),
) -> Result<Option<String>, String> {
    let mut reason = None;
    let mut stopping = None;
    loop {
        match child.exited() {
            Ok(true) => return Ok(reason),
            Err(error) => {
                reason = Some(format!("privileged_worker_cleanup_unconfirmed: {error}"));
                child.stop();
                stopping.get_or_insert_with(&mut elapsed);
            }
            Ok(false) => {}
        }
        if stopping.is_none() {
            if let Some(why) = cancelled() {
                reason = Some(why);
                child.stop();
                stopping = Some(elapsed());
            }
        }
        if stopping.is_some_and(|at| elapsed().saturating_sub(at) >= Duration::from_secs(5)) {
            return Err("privileged_worker_cleanup_unconfirmed".into());
        }
        pause();
    }
}

fn input_job() -> Result<Process, String> {
    // Process is the local CloseHandle RAII wrapper; it also owns job handles.
    // SAFETY: Passing `None` security attributes and null name creates an anonymous job object owned by `Process`.
    let job = Process(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|error| format!("privileged_worker_unavailable: {error}"))?);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `job.0` is a valid job handle and `&limits` points to an initialized `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` matching `size_of_val(&limits)`.
    unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &limits as *const _ as *const _, std::mem::size_of_val(&limits) as u32) }
        .map_err(|error| format!("privileged_worker_unavailable: {error}"))?;
    Ok(job)
}

fn wait_input_stop(child: &mut std::process::Child) -> bool {
    let started = Instant::now();
    loop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return true;
        }
        if started.elapsed() >= Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

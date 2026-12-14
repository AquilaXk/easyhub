//! The foreground-lock leases of the process that hosts the Computer Use
//! bridge, owned by one native thread of this module.
//!
//! Windows gives LockSetForegroundWindow to a process that may set the
//! foreground. A pooled Computer Use worker rarely may, the process the user
//! works in does, and the lock then belongs to that process, so this thread
//! both takes and ends it. The thread does nothing else (no accessibility
//! call, no wait on any acknowledgement), so a lease ends at its deadline on
//! this thread's own clock however long the JavaScript event loop is blocked.
//! The protection stays best effort: Windows also lifts the lock on the user's
//! Alt key or click.
//!
//! All times are milliseconds on QueryPerformanceCounter, the clock the worker
//! reads too (MixForegroundLock.cs), so its deadlines compare across processes.
//!
//! One lease at a time. A lease ends at the earliest of its deadline
//! (`MAX_HOLD_MS` at most, however long was asked), the release by the request
//! that took it, the end of the worker that asked, and the end of the thread.
//! An unlock that is not proven (false: Windows may have lifted the lock) is
//! retried on a short schedule and reported as unknown, never as released; one
//! whose call could not be made is reported as failed and retried every
//! second, and no new lease starts until an unlock call answers.

mod facts;
mod native;
mod owner;
#[cfg(test)]
mod tests;

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use napi::bindgen_prelude::{Error, Function, Result};
use napi::threadsafe_function::ThreadsafeFunctionCallMode;
use napi_derive::napi;

pub use self::facts::{Fact, Facts};
pub use self::native::{Call, Native, Win32};
use self::native::{LSFW_UNLOCK, lock_set_foreground};
use self::owner::Owner;
pub use self::owner::{Answer, End, Released, Request};

// ---------------------------------------------------------------------------
// The thread.

enum Command {
    Acquire(Request, Sender<Answer>),
    Release(End),
    Gone(u32),
    Dispose(Sender<&'static str>),
}

/// The lease owner's thread. Dropping the handle without `dispose` ends the
/// thread too, after one round of unlock calls.
pub struct LeaseThread {
    commands: Sender<Command>,
}

fn run<N: Native>(mut owner: Owner<N>, commands: mpsc::Receiver<Command>) {
    loop {
        let received = match owner.next_timer() {
            Some(at) => commands.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(Command::Acquire(request, reply)) => {
                let _ = reply.send(owner.acquire(&request));
            }
            Ok(Command::Release(end)) => owner.release(&end),
            Ok(Command::Gone(instance)) => owner.gone(instance),
            Ok(Command::Dispose(reply)) => {
                let _ = reply.send(owner.dispose());
                return;
            }
            Err(RecvTimeoutError::Timeout) => owner.timers_due(),
            Err(RecvTimeoutError::Disconnected) => {
                owner.dispose();
                return;
            }
        }
    }
}

const THREAD_ENDED: &str = "the lease thread ended";

impl LeaseThread {
    /// Starts the lease owner; `emit` is called on its thread with each lease
    /// end that was not answered to a request.
    pub fn start<N: Native>(native: N, emit: impl Fn(Released) + Send + 'static) -> std::io::Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let owner = Owner::new(native, Box::new(emit));
        std::thread::Builder::new().name("easyhub-fglease".to_owned()).spawn(move || run(owner, receiver))?;
        Ok(Self { commands })
    }

    /// Takes a lease for the request, or says why not.
    pub fn request(&self, request: Request) -> std::result::Result<Answer, String> {
        let (reply, answer) = mpsc::channel();
        self.commands.send(Command::Acquire(request, reply)).map_err(|_| THREAD_ENDED.to_owned())?;
        answer.recv().map_err(|_| THREAD_ENDED.to_owned())
    }

    pub fn end(&self, end: End) -> std::result::Result<(), String> {
        self.commands.send(Command::Release(end)).map_err(|_| THREAD_ENDED.to_owned())
    }

    /// The worker `instance` is gone: a lease it holds ends now.
    pub fn gone(&self, instance: u32) -> std::result::Result<(), String> {
        self.commands.send(Command::Gone(instance)).map_err(|_| THREAD_ENDED.to_owned())
    }

    /// Ends any lease with one bounded round of unlock calls and stops the
    /// thread: released, unknown or failed, or none when nothing was held.
    pub fn dispose(self) -> &'static str {
        let (reply, outcome) = mpsc::channel();
        match self.commands.send(Command::Dispose(reply)) {
            Ok(()) => outcome.recv().unwrap_or("failed"),
            // The thread already ended and unlocked on its way out.
            Err(_) => "none",
        }
    }
}

// ---------------------------------------------------------------------------
// The Node-API surface.

static THREAD: Mutex<Option<LeaseThread>> = Mutex::new(None);

fn thread() -> std::sync::MutexGuard<'static, Option<LeaseThread>> {
    THREAD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failure(reason: String) -> Error {
    Error::from_reason(reason)
}

#[napi(object)]
pub struct LeaseRequest {
    pub instance: u32,
    pub pid: u32,
    pub action: u32,
    pub seq: u32,
    pub hold_ms: u32,
    pub answer_by: f64,
}

#[napi(object)]
pub struct LeaseAnswer {
    pub holding: bool,
    pub lease: u32,
    /// unavailable, busy, expired, refused, locked or quarantined.
    pub answer: String,
    pub deadline_at: f64,
    /// The thread's facts for the lease, as JSON.
    pub facts: String,
}

#[napi(object)]
pub struct LeaseEnd {
    pub instance: u32,
    pub action: u32,
    pub seq: u32,
    pub lease: u32,
}

#[napi(object)]
pub struct LeaseUnlock {
    /// released or unknown.
    pub outcome: String,
    pub error: Option<u32>,
}

/// Starts the lease thread. `on_event` is called on the JavaScript thread with
/// the JSON of each lease end the thread reports (outcome released, unknown or
/// failed, or none; `reply` true when a worker asked for it). It never keeps
/// the event loop alive. Fails when a lease thread is already running.
#[napi]
pub fn lease_start(on_event: Function<'_, String, ()>) -> Result<()> {
    let mut running = thread();
    if running.is_some() {
        return Err(failure("the lease thread is already running".to_owned()));
    }
    let on_event = on_event.build_threadsafe_function::<String>().callee_handled::<false>().weak::<true>().build()?;
    let native = Win32::new().map_err(failure)?;
    let lease = LeaseThread::start(native, move |released| {
        // A loop that is gone cannot receive it; nothing this thread holds changes.
        on_event.call(released.to_json(), ThreadsafeFunctionCallMode::NonBlocking);
    })
    .map_err(|error| failure(format!("the lease thread could not start: {error}")))?;
    *running = Some(lease);
    Ok(())
}

/// Asks the lease thread for a lease and waits for its answer: the thread
/// takes the lock and holds it to its own deadline, whatever this thread does.
#[napi]
pub fn lease_request(request: LeaseRequest) -> Result<LeaseAnswer> {
    let running = thread();
    let lease = running.as_ref().ok_or_else(|| failure(THREAD_ENDED.to_owned()))?;
    let answer = lease
        .request(Request {
            instance: request.instance,
            pid: request.pid,
            action: request.action,
            seq: request.seq,
            hold_ms: request.hold_ms,
            answer_by: request.answer_by,
        })
        .map_err(failure)?;
    Ok(LeaseAnswer {
        holding: answer.holding,
        lease: answer.lease,
        answer: answer.answer.to_owned(),
        deadline_at: answer.deadline_at,
        facts: answer.facts.to_json(),
    })
}

/// A worker's release of the lease its request took; the thread reports the
/// end through `on_event` (with `reply` true).
#[napi]
pub fn lease_end(end: LeaseEnd) -> Result<()> {
    let running = thread();
    let lease = running.as_ref().ok_or_else(|| failure(THREAD_ENDED.to_owned()))?;
    lease.end(End { instance: end.instance, action: end.action, seq: end.seq, lease: end.lease }).map_err(failure)
}

/// The worker `instance` exited or was retired: a lease it holds ends now.
#[napi]
pub fn lease_gone(instance: u32) -> Result<()> {
    let running = thread();
    let lease = running.as_ref().ok_or_else(|| failure(THREAD_ENDED.to_owned()))?;
    lease.gone(instance).map_err(failure)
}

/// Ends any lease and stops the thread: released, unknown or failed, or none
/// when nothing was held or no thread was running. A later `lease_start`
/// starts a new one.
#[napi]
pub fn lease_dispose() -> String {
    match thread().take() {
        Some(lease) => lease.dispose().to_owned(),
        None => "none".to_owned(),
    }
}

/// One LockSetForegroundWindow(LSFW_UNLOCK) from the calling thread, for a
/// lease thread that ended and may have left the lock held: the lock belongs
/// to the process, so any of its threads may end it. False is unknown, as on
/// the lease thread.
#[napi]
pub fn lease_unlock() -> LeaseUnlock {
    let call = lock_set_foreground(LSFW_UNLOCK);
    if call.ok { LeaseUnlock { outcome: "released".to_owned(), error: None } } else { LeaseUnlock { outcome: "unknown".to_owned(), error: Some(call.error) } }
}

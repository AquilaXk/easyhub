//! The blocking OS call of an abandoned producer thread, cancelled until the thread ends ([`Producers::release`]).
//!
//! A producer checks its stop between entries, before each read and at each item it queues; what it cannot check is a
//! blocking OS call in progress: a directory read, an open or a read on a dead network share, a pipe (for a text search
//! these are all on the stream's thread, [`IoLink`]). Node's client ends such a search by ending its whole search server
//! CANCEL_GRACE_MS after its cancel (native-search-client.mjs:501), which ends the stuck threads with their process. A
//! thread cannot be ended from outside its process, so its call is cancelled where the OS can cancel one thread's call:
//! on Windows `CancelSynchronousIo` on the thread's handle (the call fails with ERROR_OPERATION_ABORTED); on Unix, with
//! no signal, a read of a FIFO, a socket or a terminal, which waits with `poll` beside the thread's [`Interrupt`] (a pipe
//! this writes to: [`unix_io`]). The producer then finds its stop set and ends, which frees its slot.
//!
//! A cancel that reaches a Windows thread before it enters its call is lost (`CancelSynchronousIo` cancels only an
//! operation in progress), so it is repeated: at once, then after 1 ms and at doubling intervals up to 1 s, until the
//! thread ends or the cancel grace has passed (on Unix the interrupt stays fired, so a repeat changes nothing). A thread
//! still running then is given up ([`Producers::give_up`]): its slot is free, nothing cancels it any more, and it ends by
//! itself if its call ever returns. That is what remains uncancellable: on Windows an operation whose driver does not
//! support cancellation (`CancelSynchronousIo` then returns ERROR_NOT_FOUND, or the operation completes normally), on
//! Unix a directory read and any read of a regular file or block device (a file on an NFS share mounted `hard` whose
//! server is gone, a hung disk: Linux `TASK_UNINTERRUPTIBLE`). Node's client ends its server's process (SIGTERM) and
//! starts a new one; the stuck thread lingers with its process until that call returns, as a given-up thread lingers here
//! ([`ProducerCounts::stalled`]), at most [`SchedulerConfig::stuck_per_volume`] per volume.

use std::sync::Arc;
use std::sync::Condvar;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use super::Producers;
use super::RELEASED;
use super::Ticket;

const FIRST_RETRY: Duration = Duration::from_millis(1);
const LAST_RETRY: Duration = Duration::from_secs(1);

/// A stream thread's interrupt: on Unix the pipe its pollable reads wait on beside their descriptor, entered as the
/// thread's own ([`enter`], [`current`]); on Windows nothing (the thread's handle is cancelled).
#[cfg(unix)]
pub(super) use super::unix_io::Cancel as Interrupt;

#[cfg(not(unix))]
pub(super) struct Interrupt;

#[cfg(not(unix))]
impl Interrupt {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self)
    }
}

#[cfg(unix)]
thread_local! {
    static CURRENT: std::cell::RefCell<Option<Arc<Interrupt>>> = const { std::cell::RefCell::new(None) };
}

/// Makes `interrupt` the current thread's, for the files it opens to search ([`super::open_to_search`]).
pub(super) fn enter(interrupt: Option<Arc<Interrupt>>) {
    #[cfg(unix)]
    CURRENT.with(|current| *current.borrow_mut() = interrupt);
    #[cfg(not(unix))]
    drop(interrupt);
}

/// The current thread's interrupt.
#[cfg(unix)]
pub(super) fn current() -> Option<Arc<Interrupt>> {
    CURRENT.with(|current| current.borrow().clone())
}

#[cfg(windows)]
fn cancel(thread: &JoinHandle<()>, _: Option<&Interrupt>) {
    use std::os::windows::io::AsRawHandle as _;
    // SAFETY: the handle stays open while `thread` is held. A thread with no synchronous I/O in progress makes the
    // call fail with ERROR_NOT_FOUND, which changes nothing.
    unsafe { windows_sys::Win32::System::IO::CancelSynchronousIo(thread.as_raw_handle()) };
}

/// Fires the thread's interrupt: a read waiting with `poll` ends.
#[cfg(unix)]
fn cancel(_: &JoinHandle<()>, interrupt: Option<&Interrupt>) {
    if let Some(interrupt) = interrupt {
        interrupt.fire();
    }
}

#[cfg(not(any(windows, unix)))]
fn cancel(_: &JoinHandle<()>, _: Option<&Interrupt>) {}

struct Abandoned {
    /// Held, not detached, while it is cancelled: its handle stays valid for `CancelSynchronousIo` until then.
    thread: JoinHandle<()>,
    interrupt: Option<Arc<Interrupt>>,
    ticket: Arc<Ticket>,
    producers: Arc<Producers>,
    /// When the cancel grace has passed.
    give_up_at: Instant,
}
impl Abandoned {
    fn running(&self) -> bool {
        self.ticket.state.load(Ordering::SeqCst) == RELEASED
    }
}
/// What the canceller cancels: abandoned producers, and the reader threads of searches that have their answer
/// ([`readers_until_ended`]).
#[derive(Default)]
struct Calls {
    abandoned: Vec<Abandoned>,
    answered: Vec<Arc<Ticket>>,
}
impl Calls {
    fn len(&self) -> usize {
        self.abandoned.len() + self.answered.len()
    }
}
struct Canceller {
    calls: Mutex<Calls>,
    added: Condvar,
}
static CANCELLER: LazyLock<Arc<Canceller>> = LazyLock::new(|| {
    let canceller = Arc::new(Canceller { calls: Mutex::new(Calls::default()), added: Condvar::new() });
    let running = canceller.clone();
    // Without this thread nothing is cancelled or given up but by `close`: the others end when their calls return.
    let _ = std::thread::Builder::new().name("easyhub-fs-cancel".into()).spawn(move || running.run());
    canceller
});
/// Cancels `thread`'s blocking call now and again until its producer ends, or gives it up once `producers`' cancel
/// grace has passed.
pub(super) fn until_ended(thread: JoinHandle<()>, interrupt: Option<Arc<Interrupt>>, ticket: Arc<Ticket>, producers: Arc<Producers>) {
    cancel(&thread, interrupt.as_deref());
    cancel_readers(&ticket);
    let give_up_at = Instant::now() + producers.config.grace;
    let canceller = &*CANCELLER;
    canceller.calls.lock().unwrap_or_else(PoisonError::into_inner).abandoned.push(Abandoned { thread, interrupt, ticket, producers, give_up_at });
    canceller.added.notify_one();
}
/// Cancels the blocking calls of `ticket`'s reader threads now and again until they end: its search has its answer
/// ([`super::deliver`]), so what they read is no longer wanted, and the slot they hold is freed as soon as they
/// return. One its stream lets go of meanwhile is cancelled and given up with its producer ([`until_ended`]).
pub(super) fn readers_until_ended(ticket: Arc<Ticket>) {
    if ticket.readers.lock().unwrap_or_else(PoisonError::into_inner).is_empty() {
        return;
    }
    cancel_readers(&ticket);
    let canceller = &*CANCELLER;
    canceller.calls.lock().unwrap_or_else(PoisonError::into_inner).answered.push(ticket);
    canceller.added.notify_one();
}
impl Canceller {
    fn run(&self) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let mut retry = FIRST_RETRY;
        loop {
            let now = Instant::now();
            for a in calls.abandoned.iter().filter(|a| a.running() && a.give_up_at <= now) {
                a.producers.give_up(&a.ticket);
            }
            // An ended or given-up thread is let go of: a given-up one is detached and runs on alone.
            calls.abandoned.retain(Abandoned::running);
            // A given-up reader, as a given-up producer, is cancelled no more.
            calls.answered.retain(|ticket| ticket.readers.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|reader| reader.mark.is_none()));
            let next = calls.abandoned.iter().map(|a| a.give_up_at).min();
            if next.is_none() && calls.answered.is_empty() {
                calls = self.added.wait(calls).unwrap_or_else(PoisonError::into_inner);
                retry = FIRST_RETRY;
                continue;
            }
            let before = calls.len();
            let wait = next.map_or(retry, |next| retry.min(next.saturating_duration_since(now)));
            calls = self.added.wait_timeout(calls, wait).unwrap_or_else(PoisonError::into_inner).0;
            retry = if calls.len() > before { FIRST_RETRY } else { (retry * 2).min(LAST_RETRY) };
            for a in calls.abandoned.iter().filter(|a| a.running()) {
                cancel(&a.thread, a.interrupt.as_deref());
                cancel_readers(&a.ticket);
            }
            for ticket in &calls.answered {
                cancel_readers(ticket);
            }
        }
    }
}
/// Cancels the blocking calls of the threads `ticket`'s search reads files on besides its own ([`super::Parallel`]),
/// as its own thread's.
fn cancel_readers(ticket: &Ticket) {
    for reader in ticket.readers.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        if let Some(thread) = &reader.thread {
            cancel(thread, reader.interrupt.as_deref());
        }
    }
}

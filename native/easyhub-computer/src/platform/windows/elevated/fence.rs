//! Scope fence for an elevated worker and background watcher for unconfirmed stops.

use std::path::PathBuf;

use serde_json::Value;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects, WaitForSingleObject};
use windows::core::HSTRING;

use super::protocol::{CLOSED_FILE, GRANT_FILE, Identity, RESPONSE_FILE, REVOKE_FILE, authenticated_body};
use crate::platform::windows::native::Process;

/// The launching executor's fence of one worker, registered with its scope before anything is staged. The fence owns the
/// worker's admission word (`port::windows::shared`, created fresh before the launch): the worker's input child maps it and
/// admits each call by one compare-exchange that succeeds only while it is open; the grant opens it (never once closed: a
/// worker that finishes launching after Off is never granted); the revocation closes it with one `fetch_or` that reads the
/// child's admitted unfinished calls. Safety is decided by that word alone: the grant, revoke and closed files only wake the
/// supervisor's relay. The fence also owns the supervisor's process handle for its whole life; the end of the worker's
/// cleanup is observed there and in the report the child left, never inferred.
pub(crate) struct WorkerFence {
    dir: PathBuf,
    token: String,
    word: crate::port::windows::shared::SharedWord,
    /// The supervisor's process, owned for the fence's whole life.
    process: std::sync::OnceLock<WorkerProcess>,
    /// The worker's cleanup once it ended, kept in memory before its directory (and the report in it) is removed.
    ended_cleanup: std::sync::OnceLock<crate::port::Cleanup>,
}

/// A started supervisor's process handle.
struct WorkerProcess(Process);

// SAFETY: a process handle is waited on and queried from any thread; it is closed once, on drop.
unsafe impl Send for WorkerProcess {}
// SAFETY: as above; the handle is only read.
unsafe impl Sync for WorkerProcess {}

impl WorkerFence {
    /// Creates the worker's admission word fresh; an error starts no worker.
    pub(super) fn new(dir: PathBuf, token: String) -> Result<WorkerFence, String> {
        let word = crate::port::windows::shared::create(&token)?;
        Ok(WorkerFence { dir, token, word, process: std::sync::OnceLock::new(), ended_cleanup: std::sync::OnceLock::new() })
    }

    /// Takes the started supervisor's process for good, then opens the worker's admission unless it was closed (a late grant
    /// never reopens it). The handle the launcher waits on is the fence's.
    pub(super) fn adopt_and_grant(&self, process: Process) -> (&Process, bool) {
        let process = &self.process.get_or_init(|| WorkerProcess(process)).0;
        let granted = crate::port::grant_word(crate::port::AdmissionWord::word(&self.word));
        if granted {
            // Only wakes the relay; the word decides.
            let _ = std::fs::write(self.dir.join(GRANT_FILE), &self.token);
        }
        (process, granted)
    }

    /// The supervisor's process ended, observed on its handle.
    fn exited(&self) -> bool {
        // SAFETY: the handle is open with SYNCHRONIZE for the fence's whole life.
        self.process.get().is_some_and(|process| unsafe { WaitForSingleObject((process.0).0, 0) } == WAIT_OBJECT_0)
    }

    /// The worker's exit was observed (a stop it did not confirm keeps its directory, read live): its cleanup is settled now,
    /// before the directory with the child's report is removed. Complete only on positive evidence: the worker answered with no
    /// worker failure (`answered`) and the child's last report (written at its end, `host::elevated::input`) says its cleanup
    /// completed. A worker failure, a crash, a missing response or an exit without that report: unconfirmed.
    pub(super) fn ended(&self, answered: bool) {
        use crate::port::Cleanup;
        let completed = self.child_report().as_ref().and_then(|report| report.get("cleanup")).and_then(Value::as_str) == Some("complete");
        let _ = self.ended_cleanup.set(if answered && completed { Cleanup::Complete } else { Cleanup::Unconfirmed });
    }

    /// The child's last report, relayed by the supervisor (the token, then the report's JSON).
    pub(super) fn child_report(&self) -> Option<Value> {
        let text = std::fs::read_to_string(self.dir.join(CLOSED_FILE)).ok()?;
        let (token, report) = text.split_once('\n')?;
        (token == self.token).then(|| serde_json::from_str(report).ok()).flatten()
    }
}

impl crate::port::Endpoint for WorkerFence {
    fn close(&self) -> usize {
        let unfinished = crate::port::close_word(crate::port::AdmissionWord::word(&self.word));
        // Wakes the relay, which tells the child to release what it holds; the word is already closed.
        let _ = std::fs::write(self.dir.join(REVOKE_FILE), &self.token);
        unfinished
    }

    /// Complete once the worker was never started, or its last report says so; unconfirmed when it ended without saying so
    /// (its receipts stay its own: the unelevated parent cannot release into an elevated target); pending while it runs.
    fn cleanup(&self) -> crate::port::Cleanup {
        use crate::port::Cleanup;
        let granted = crate::port::AdmissionWord::word(&self.word).load(std::sync::atomic::Ordering::SeqCst) & crate::port::word::OPEN != 0;
        if !granted || self.process.get().is_none() {
            return Cleanup::Complete;
        }
        if let Some(cleanup) = self.ended_cleanup.get() {
            return *cleanup;
        }
        match self.child_report().as_ref().and_then(|report| report.get("cleanup")).and_then(Value::as_str) {
            Some("complete") => Cleanup::Complete,
            Some("unconfirmed") => Cleanup::Unconfirmed,
            _ if self.exited() => Cleanup::Unconfirmed,
            _ => Cleanup::Pending,
        }
    }
}

/// What the observation of a live supervisor needs of its launch, once `launch` returned.
pub(super) struct Unconfirmed {
    pub(super) dir: PathBuf,
    pub(super) token: String,
    pub(super) ledger: Option<PathBuf>,
    pub(super) worker: Identity,
    pub(super) id: i64,
    /// The child's report as `launch` last read it: a later one is a change to publish.
    pub(super) reported: Option<Value>,
}

/// Observes a supervisor whose stop went unconfirmed: each change in its directory that changes the child's report is published
/// (`changed`); its exit settles the fence's cleanup (positive evidence only: an authenticated answer and a complete child
/// report), hands its ledger to this host's own, removes its directory and is published. It waits on the process handle and the
/// directory's change notification; nothing is inferred from elapsed time.
pub(super) fn watch_unconfirmed(fence: &WorkerFence, tail: &Unconfirmed, changed: impl Fn()) {
    let Some(process) = fence.process.get().map(|process| (process.0).0) else { return };
    // SAFETY: a change notification on the launch directory, closed below.
    let notification =
        unsafe { FindFirstChangeNotificationW(&HSTRING::from(tail.dir.as_os_str()), false, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE) }.ok();
    // A report that landed between `launch`'s last read and this registration is published now; later ones on the notification.
    let mut reported = tail.reported.clone();
    let now = fence.child_report();
    if now != reported {
        reported = now;
        changed();
    }
    loop {
        let handles: Vec<HANDLE> = std::iter::once(process).chain(notification).collect();
        // SAFETY: both handles stay open for the wait (the process handle for the fence's whole life).
        let woke = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if woke == WAIT_OBJECT_0 {
            break;
        }
        if woke.0 != WAIT_OBJECT_0.0 + 1 {
            // The wait itself failed: only the process's end is left to observe.
            // SAFETY: the process handle is open.
            unsafe { WaitForSingleObject(process, INFINITE) };
            break;
        }
        let now = fence.child_report();
        if now != reported {
            reported = now;
            changed();
        }
        if let Some(notification) = notification {
            // SAFETY: the notification handle is open.
            let _ = unsafe { FindNextChangeNotification(notification) };
        }
    }
    if let Some(notification) = notification {
        // SAFETY: opened above, closed once.
        let _ = unsafe { FindCloseChangeNotification(notification) };
    }
    let answered = std::fs::read_to_string(tail.dir.join(RESPONSE_FILE))
        .ok()
        .is_some_and(|text| authenticated_body(&text, &tail.token, tail.worker, tail.id).is_ok_and(|body| body.get("worker_error").is_none()));
    fence.ended(answered);
    if tail.ledger.as_deref().is_none_or(crate::platform::windows::ledger::adopt) {
        let _ = std::fs::remove_dir_all(&tail.dir);
    }
    changed();
}

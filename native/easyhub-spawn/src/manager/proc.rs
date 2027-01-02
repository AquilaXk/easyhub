//! Per-process record (`Proc`), lifecycle state, hang-up handle, and run-limit deadline worker.

use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::OnceLock;
use std::sync::Weak;
use std::sync::atomic::AtomicU64;
use std::thread;
use std::time::Instant;

use easyhub_core_api::domain::process::KillReason;
use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::ProcessExit;
use easyhub_core_api::domain::process::ProcessInfo;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::PtySize;
use easyhub_protocol::ProcessHandle;
use tokio::sync::watch;

#[cfg(feature = "core-test")]
use super::ExitWait;
use super::input::InputQueue;
use crate::contain::Containment;
use crate::feed::Feed;
use crate::pty::Pty;
use crate::pty::Root;

pub(super) struct Life {
    /// The root process has not exited. Descendants may outlive it, so this does not gate a kill.
    pub(super) running: bool,
    pub(super) killed: Option<KillReason>,
    /// The group was sent SIGKILL: the root's exit sends it once more (`Proc::wait_root`).
    #[cfg(unix)]
    pub(super) group_killed: bool,
    #[cfg(unix)]
    pub(super) group_pinned: bool,
    #[cfg(windows)]
    pub(super) win_root: Option<Arc<crate::winspawn::WinProcess>>,
    /// The exit's kill reason is decided and fixed. A kill is accepted only before this, under
    /// the same lock, so an accepted kill is always in the published exit.
    pub(super) finalized: bool,
}

/// A process whose terminal was closed ([`super::LocalProcessManager::hang_up`]), held by itself, not by its handle (Node's dispose kills the
/// captured entry's own pty, terminal-manager.ts:543): a tab created again under the same id is a different process this never reaches.
pub struct HungUp(pub(super) Arc<Proc>);

impl HungUp {
    /// Ends this process's tree; `AlreadyExited` once its exit is final.
    pub fn kill(&self) -> Result<(), ProcessError> {
        self.0.kill(KillReason::Requested)
    }
}

pub(crate) struct Proc {
    pub(super) handle: ProcessHandle,
    pub(super) pid: u32,
    /// Changes once at most: a process spawned ahead of its use is claimed by its user ([`easyhub_core_api::domain::process::ProcessManager::claim`]).
    pub(super) owner: Mutex<ProcessOwner>,
    /// True when sandbox or `no_child_processes` prevents preserving survivors on natural exit.
    pub(super) confined: bool,
    pub(super) pty_size: Mutex<Option<PtySize>>,
    pub(super) feed: Arc<Feed>,
    pub(super) containment: Arc<Containment>,
    pub(super) pty: Option<Pty>,
    pub(super) input: Option<Arc<InputQueue>>,
    pub(super) life: Mutex<Life>,
    pub(super) exit: OnceLock<ProcessExit>,
    pub(super) done: watch::Sender<Option<bool>>,
    pub(super) automatic_stop: Arc<Mutex<bool>>,
    pub(super) exit_order: AtomicU64,
    /// When [`super::LocalProcessManager::hang_up`] closed the terminal, on the runtime clock of the caller.
    pub(super) hung_up: Mutex<Option<tokio::time::Instant>>,
    #[cfg(feature = "core-test")]
    pub(super) exit_wait: tokio::sync::watch::Sender<ExitWait>,
}

impl Proc {
    /// Whether the root process has ended (its descendants may not have).
    pub(super) fn root_ended(&self) -> bool {
        !self.life().running
    }

    pub(super) fn life(&self) -> MutexGuard<'_, Life> {
        self.life.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn owner(&self) -> MutexGuard<'_, ProcessOwner> {
        self.owner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True when this process is an unconfined user-requested tool command whose background servers
    /// should outlive EasyHub once the root command finishes naturally.
    pub(super) fn preserves_finished_survivors(&self) -> bool {
        !self.confined && matches!(*self.owner(), ProcessOwner::Tool { .. })
    }

    pub(super) fn kill(&self, reason: KillReason) -> Result<(), ProcessError> {
        self.kill_inner(reason, false)
    }

    pub(super) fn kill_automatically(&self, reason: KillReason) -> Result<(), ProcessError> {
        self.kill_inner(reason, true)
    }

    fn kill_inner(&self, reason: KillReason, automatic: bool) -> Result<(), ProcessError> {
        // Serialize the signal, not just a check, with closing admission.
        // A deadline or failed write can fire while a launch delays the drain.
        let gate = automatic.then(|| self.automatic_stop.lock().unwrap_or_else(|e| e.into_inner()));
        if gate.as_deref() == Some(&true) {
            return Err(ProcessError::Revoked);
        }
        let mut life = self.life();
        if life.finalized {
            return Err(ProcessError::AlreadyExited);
        }
        life.killed.get_or_insert(reason);
        #[cfg(unix)]
        {
            life.group_killed = true;
        }
        let handled_detached = self.pty.as_ref().is_some_and(|pty| if reason == KillReason::OwnerClosed { pty.detach_detached() } else { pty.kill_detached() });
        if !handled_detached {
            self.containment.kill();
        }
        drop(life);
        drop(gate);
        #[cfg(feature = "core-test")]
        crate::testing::kill_window();
        // A stalled consumer must not keep a killed process's reader from reaching the end; the
        // one that holds the reader reads to the exit, and takes the rest of its output first.
        self.feed.release_reader();
        Ok(())
    }

    /// The gentle first stop of an escalating one (`ProcessManager::terminate`): SIGTERM to the group on
    /// Unix, the forced kill where there is no gentle stop. The first reason wins, as for `kill`.
    pub(super) fn terminate(&self, reason: KillReason) -> Result<(), ProcessError> {
        let mut life = self.life();
        if life.finalized {
            return Err(ProcessError::AlreadyExited);
        }
        life.killed.get_or_insert(reason);
        let handled_detached = self.pty.as_ref().is_some_and(|pty| if reason == KillReason::OwnerClosed { pty.detach_detached() } else { pty.kill_detached() });
        if !handled_detached {
            self.containment.terminate();
        }
        Ok(())
    }

    pub(super) fn lower_priority(&self) -> Result<(), ProcessError> {
        let life = self.life();
        if !life.running || life.finalized {
            return Err(ProcessError::AlreadyExited);
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            let Some(root) = life.win_root.clone() else {
                return Err(ProcessError::AlreadyExited);
            };
            drop(life);
            crate::priority::demote_windows_handle(root.as_raw_handle());
        }
        #[cfg(unix)]
        {
            if life.group_pinned && self.pid > 0 {
                crate::priority::demote_unix_pid(self.pid);
            }
            drop(life);
        }
        Ok(())
    }

    pub(super) fn request_shutdown(&self) {
        if self.pty.as_ref().is_some_and(Pty::detach_detached) {
            self.feed.release_reader();
            return;
        }
        let life = self.life();
        if life.running {
            #[cfg(windows)]
            {
                if life.win_root.as_ref().is_some_and(|root| matches!(root.try_wait(), Ok(None))) {
                    self.containment.kill();
                }
            }
            #[cfg(unix)]
            if life.group_pinned {
                self.containment.shutdown_signal();
            }
        }
        drop(life);
        self.feed.release_reader();
    }

    #[cfg(unix)]
    pub(super) fn root_confirmed_running(&self) -> bool {
        let life = self.life();
        life.group_pinned && Root::is_running_unreaped(self.pid)
    }

    pub(super) fn wait_root(&self, mut root: Root) -> std::io::Result<easyhub_core_api::domain::process::ExitStatus> {
        #[cfg(unix)]
        {
            // Keep the Unix group ID pinned until the lifecycle lock excludes a
            // shutdown signal. Do not hold that lock while waiting for exit.
            if root.wait_without_reaping() {
                #[cfg(all(feature = "core-test", any(target_os = "linux", target_os = "macos")))]
                crate::testing::root_exit_window();
                self.containment.root_exited();
                let mut life = self.life();
                // A group signal reaches the members of that instant. A child the root was forking then joins the
                // group afterwards with nothing pending (macOS; Linux fails a fork that a signal overtakes). The root
                // has exited, so that child is a member by now, and the unreaped root still pins the group id.
                if life.group_killed {
                    self.containment.kill();
                }
                let status = root.wait();
                self.containment.root_reaped();
                life.running = false;
                life.group_pinned = false;
                return status;
            }
            self.life().group_pinned = false;
        }
        let status = root.wait();
        #[cfg(all(windows, feature = "core-test"))]
        crate::testing::root_exit_window();
        self.containment.root_reaped();
        let mut life = self.life();
        life.running = false;
        #[cfg(windows)]
        {
            life.win_root = None;
        }
        status
    }

    pub(super) fn abort_start(&self, root: Root) -> bool {
        if self.kill_automatically(KillReason::Requested) == Err(ProcessError::Revoked) {
            self.request_shutdown();
        }
        // There is no exit to publish. Close the ordinary kill path, then
        // revoke shutdown's pinned authority in the same reap path as a waiter.
        self.life().finalized = true;
        let reaped = self.wait_root(root).is_ok();
        if let Some(input) = &self.input {
            input.shutdown();
        }
        reaped
    }

    pub(super) fn info(&self) -> ProcessInfo {
        ProcessInfo {
            handle: self.handle.clone(),
            pid: self.pid,
            owner: self.owner().clone(),
            pty: *self.pty_size.lock().unwrap_or_else(|e| e.into_inner()),
            exit: self.exit.get().copied(),
        }
    }
}

/// Run limits (`SpawnRequest::time_limit`): one thread for every process that has one, started
/// on first use, asleep until the earliest deadline.
pub(super) struct Deadlines {
    state: Mutex<DeadlineState>,
    wake: Condvar,
}

struct DeadlineState {
    entries: Vec<(Instant, Weak<Proc>)>,
    closed: bool,
}

impl Deadlines {
    pub(super) fn start() -> Arc<Self> {
        let deadlines = Arc::new(Self { state: Mutex::new(DeadlineState { entries: Vec::new(), closed: false }), wake: Condvar::new() });
        let worker = Arc::clone(&deadlines);
        // Without its thread the run limits cannot fire; spawn failure is not recoverable here.
        let _ = thread::Builder::new().name("process-deadlines".to_owned()).spawn(move || worker.run());
        deadlines
    }

    fn lock(&self) -> MutexGuard<'_, DeadlineState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn add(&self, at: Instant, proc: &Arc<Proc>) {
        self.lock().entries.push((at, Arc::downgrade(proc)));
        self.wake.notify_one();
    }

    pub(super) fn close(&self) {
        self.lock().closed = true;
        self.wake.notify_one();
    }

    fn run(&self) {
        let mut state = self.lock();
        loop {
            if state.closed {
                return;
            }
            let now = Instant::now();
            let mut due = Vec::new();
            state.entries.retain(|(at, proc)| {
                let live = proc.upgrade().is_some_and(|p| p.exit.get().is_none());
                if live && *at <= now {
                    due.push(proc.clone());
                }
                live && *at > now
            });
            for proc in due {
                if let Some(proc) = proc.upgrade() {
                    let _ = proc.kill_automatically(KillReason::TimeLimit);
                }
            }
            let next = state.entries.iter().map(|(at, _)| *at).min();
            state = match next {
                Some(at) => self.wake.wait_timeout(state, at.saturating_duration_since(Instant::now())).unwrap_or_else(|e| e.into_inner()).0,
                None => self.wake.wait(state).unwrap_or_else(|e| e.into_inner()),
            };
        }
    }
}

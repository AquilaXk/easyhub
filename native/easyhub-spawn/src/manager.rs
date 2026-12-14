//! The one process manager (DS §6). Every child gets its own job object or process group, one
//! reader thread per output pipe (one for a PTY), one waiter thread, and, when it takes input,
//! one writer thread. All per-process state is private to the process: the shared table is
//! locked only to admit, look up and list, so one process's output, input or exit never waits on
//! another's.

mod input;
mod io_threads;
mod launch;
mod proc;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::OnceLock;
use std::sync::Weak;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use async_trait::async_trait;
use easyhub_core_api::domain::common::EventSource;
use easyhub_core_api::domain::process::KillReason;
use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessExit;
use easyhub_core_api::domain::process::ProcessInfo;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::ProcessQueue;
use easyhub_core_api::domain::process::PtySize;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_core_api::domain::process::SpawnedProcess;
use easyhub_protocol::ProcessHandle;
use easyhub_rt::LaneToken;
use easyhub_rt::SpawnIo;
use tokio::sync::Notify;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use self::input::InputQueue;
use self::input::pieces;
pub use self::io_threads::OUTPUT_READ_BYTES;
use self::launch::Abandon;
use self::launch::LaunchCancel;
use self::launch::LaunchTarget;
use self::launch::io_error;
use self::launch::kill_proc_on_cancel;
use self::launch::launch_process;
use self::proc::Deadlines;
pub use self::proc::HungUp;
pub(crate) use self::proc::Proc;
use crate::contain::Containment;
use crate::contain::ShutdownOutcome;
use crate::feed::Feed;
use crate::pty::Pty;

/// `limits.maxProcesses`, the replay ring and the other bounds of one manager.
#[derive(Clone, Debug)]
pub struct ProcessConfig {
    /// Live processes the manager admits (`0` = uncapped; concurrency is bounded by shell admission).
    pub max_processes: u32,
    /// Replay ring of a process feed, and the most a subscriber may trail its reader.
    pub ring_bytes: usize,
    /// Exited processes kept for replay and `list`.
    pub retained_exits: usize,
    /// Input accepted but not yet written to a process.
    pub input_queue_bytes: usize,
    /// The shell a `CommandSpec::Shell` without a shell name runs under.
    pub default_shell: String,
    /// How long the exit waits for the output pipes after the root has ended. A descendant that
    /// inherited a pipe can hold it open long after the root is gone; once this has passed the
    /// exit is published with the output that arrived, and later output is dropped. Time a reader
    /// waits for the subscriber that holds it (its output is that subscriber's) is not counted.
    pub output_drain: Duration,
}

impl Default for ProcessConfig {
    fn default() -> Self {
        Self {
            max_processes: 0,
            ring_bytes: 4 * 1024 * 1024,
            retained_exits: 256,
            input_queue_bytes: 1024 * 1024,
            output_drain: Duration::from_millis(2_000),
            default_shell: if cfg!(windows) { "powershell.exe".to_owned() } else { "/bin/sh".to_owned() },
        }
    }
}

/// Rewrites a PTY's output on its reader thread before it reaches the feed (the terminal tab
/// layer strips shell-integration markers and decodes text here).
pub trait OutputFilter: Send {
    fn filter(&mut self, bytes: &[u8]) -> Vec<u8>;
    /// Output still held back when the stream ends.
    fn finish(&mut self) -> Vec<u8>;
    /// The chunk the last `filter` or `finish` returned is entering the feed (its flow gate let it in): called under the feed's lock,
    /// never for a chunk the feed drops. True when something now waits for the pump to take exactly this chunk (a terminal tab's
    /// activity change): the feed keeps the chunk an event of its own (see [`crate::feed::Feed::admit`]).
    fn admitted(&mut self) -> bool {
        false
    }
}

/// Runs on the process's waiter thread once the root has ended and its output pipes are finished
/// or [`ProcessConfig::output_drain`] has passed (a [`NodePtyExit`] process: when node-pty raised its exit), before the exit event is
/// published. The bytes it returns are the feed's last output (the terminal
/// tab's "[process exited …]" line).
pub type ExitHook = Box<dyn FnOnce(&ProcessExit) -> Vec<u8> + Send>;

/// How a PTY process connects to an external detached terminal worker (`crate::pty_worker`).
#[derive(Clone, Debug)]
pub enum DetachedWorkerMode {
    /// Reattach to an existing live worker for this handle, or spawn a new detached worker.
    Ensure(crate::pty_worker::DetachedWorkerConfig),
    /// Reattach only to an already-running detached worker (fails if not running).
    AttachOnly(crate::pty_worker::DetachedWorkerConfig),
    /// Reattach only to an already-running detached worker, resuming output from absolute byte offset `from_offset`.
    AttachFrom { config: crate::pty_worker::DetachedWorkerConfig, from_offset: u64 },
}

/// What a spawn needs beyond the domain request.
#[derive(Default)]
pub struct SpawnOptions {
    /// Replaces [`ProcessConfig::ring_bytes`] for this process.
    pub ring_bytes: Option<usize>,
    /// The output stays in the ring after the process has ended and its readers have left: a terminal tab's, which a client
    /// attaching later replays. Any other process's output is its reader's once the reader took it to the exit.
    pub replays_after_exit: bool,
    pub filter: Option<Box<dyn OutputFilter>>,
    pub on_exit: Option<ExitHook>,
    /// A terminal tab's exit, raised when node-pty raised it (see [`NodePtyExit`]) instead of after [`ProcessConfig::output_drain`].
    /// Only a Windows pseudo-console process uses it.
    pub node_pty_exit: Option<NodePtyExit>,
    /// When set on a PTY spawn, routes the PTY through an external detached worker that survives daemon shutdown/upgrade.
    pub detached_worker: Option<DetachedWorkerMode>,
    /// The process is the framed scripted shell (`crate::scripted::in_place_of`): its output reaches the feed one whole scripted frame per output (`frame_loop`).
    #[cfg(feature = "scripted-shell")]
    pub scripted_frames: bool,
}

/// When node-pty (the copy Node's desktop loaded) raised a Windows terminal's `exit`, which Node's terminal manager answered with the
/// held text, `activity.exit()` and the exit line (terminal-manager.ts:378-384). node-pty raises `exit` only when its output socket
/// closes (windowsTerminal.js `_socket.on('close')`), and that socket closes:
/// - [`NODE_PTY_FLUSH`] after the shell's own end, the wait starting again with each chunk that arrives after the end
///   (windowsPtyAgent.js `_$onProcessExit`, `_flushDataAndCleanUp`, `FLUSH_DATA_INTERVAL`), with no upper bound; the pseudo console
///   stays open meanwhile (node-pty closes it only in `kill`, conpty.cc `PtyKill`), so a process the shell left behind can still write;
/// - [`NODE_PTY_EOF`] after the console's output ends, which on a kill (`ClosePseudoConsole`) comes once its last client has gone: the
///   output's end reaches node-pty through its conout worker's pipe, which libuv shuts down after its 50 ms end-of-file wait
///   (`eof_timeout`, src/win/pipe.c);
/// - after a kill, [`NODE_PTY_FLUSH`] after the kill at most (windowsConoutConnection.js `dispose`, `_drainDataAndClose`).
///
/// Node's measured times: 1001-1008 ms after the shell's end with output 0, 999
/// and 1000 ms before it; 999.7-1001 ms after the last output that came after the end; 48.9-50.6 ms after a killed shell's end. The
/// wait runs on `runtime`'s clock (a test's paused clock moves only when the test advances it).
pub struct NodePtyExit {
    pub runtime: tokio::runtime::Handle,
}

/// node-pty's `FLUSH_DATA_INTERVAL` (windowsPtyAgent.js, windowsConoutConnection.js).
pub const NODE_PTY_FLUSH: Duration = Duration::from_millis(1000);
/// libuv's `eof_timeout` on a Windows pipe (src/win/pipe.c), between the console's output end and node-pty's socket end.
pub const NODE_PTY_EOF: Duration = Duration::from_millis(50);

/// What a [`NodePtyExit`] wait has seen. Tests only.
#[cfg(feature = "core-test")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExitWait {
    /// The wait has begun (the root has ended).
    pub waiting: bool,
    /// Output bytes in the feed when the quiet wait last started again.
    pub quiet_from: u64,
    /// The output has ended.
    pub output_ended: bool,
}

enum Slot {
    Reserved,
    Live(Arc<Proc>),
}

struct OwnedProc {
    // Only the current committed generation may be reached by public handle.
    handle: Option<ProcessHandle>,
    proc: Weak<Proc>,
    containment: Arc<Containment>,
    done: watch::Receiver<Option<bool>>,
}

#[derive(Default)]
struct Table {
    slots: HashMap<ProcessHandle, Slot>,
    stopping: bool,
    pending: usize,
    // Once a root ran without closed containment, it may have left an
    // unseen descendant. Keep that uncertainty without retaining idle roots.
    incomplete_coverage: bool,
    // Ownership outlives replay, including when the handle is reused.
    owned: Vec<OwnedProc>,
}

struct Inner {
    config: ProcessConfig,
    spawn_io: SpawnIo,
    table: Mutex<Table>,
    admissions_settled: Notify,
    automatic_stop: Arc<Mutex<bool>>,
    shutdown: tokio::sync::Mutex<()>,
    live: AtomicU32,
    exit_counter: AtomicU64,
    deadlines: OnceLock<Arc<Deadlines>>,
    #[cfg(test)]
    force_surviving_descendant: std::sync::atomic::AtomicBool,
}

impl Inner {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lookup(&self, handle: &ProcessHandle) -> Result<Arc<Proc>, ProcessError> {
        match self.table().slots.get(handle) {
            Some(Slot::Live(proc)) => Ok(Arc::clone(proc)),
            _ => Err(ProcessError::UnknownHandle),
        }
    }

    fn survivor_containment(&self, handle: &ProcessHandle) -> Option<(Arc<Containment>, bool)> {
        let table = self.table();
        match table.slots.get(handle) {
            Some(Slot::Live(proc)) => {
                let proc = Arc::clone(proc);
                drop(table);
                Some((Arc::clone(&proc.containment), proc.root_ended()))
            }
            Some(Slot::Reserved) => None,
            None => table.owned.iter().find(|owned| owned.handle.as_ref() == Some(handle)).map(|owned| (Arc::clone(&owned.containment), true)),
        }
    }

    /// Reserves the handle and one of the live-process slots.
    fn admit(self: &Arc<Self>, handle: &ProcessHandle) -> Result<Admission, ProcessError> {
        let mut table = self.table();
        if table.stopping {
            return Err(ProcessError::Revoked);
        }
        match table.slots.get(handle) {
            Some(Slot::Reserved) => return Err(ProcessError::HandleInUse),
            Some(Slot::Live(proc)) if proc.exit.get().is_none() => {
                return Err(ProcessError::HandleInUse);
            }
            _ => {}
        }
        let limit = self.config.max_processes;
        if limit > 0 {
            self.live.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < limit).then_some(n + 1)).map_err(|_| ProcessError::LimitReached { limit })?;
        } else {
            self.live.fetch_add(1, Ordering::AcqRel);
        }
        self.prune_exited(&mut table.slots);
        table.owned.retain(|owned| *owned.done.borrow() != Some(true) || !owned.containment.shutdown_idle());
        for owned in &mut table.owned {
            if owned.handle.as_ref() == Some(handle) {
                owned.handle = None;
                // End the previous Windows job on handle reuse while keeping the handle to confirm its exit.
                #[cfg(windows)]
                owned.containment.kill();
            }
        }
        table.slots.insert(handle.clone(), Slot::Reserved);
        table.pending += 1;
        Ok(Admission { inner: Arc::clone(self), handle: handle.clone(), committed: false })
    }

    fn containment_idle(&self, proc: &Proc) -> bool {
        let idle = proc.containment.shutdown_idle();
        #[cfg(test)]
        let idle = idle && !self.force_surviving_descendant.load(Ordering::Acquire);
        idle
    }

    fn finished(&self, proc: &Arc<Proc>, reaped: bool) {
        let idle = reaped && self.containment_idle(proc);
        let mut table = self.table();
        proc.done.send_replace(Some(reaped));
        if idle {
            table.owned.retain(|owned| !Arc::ptr_eq(&owned.containment, &proc.containment));
        }
        self.prune_exited(&mut table.slots);
    }

    /// Bounds full replay records without making containment depend on process
    /// listings (which may see zombies or fail to identify live group members).
    fn prune_exited(&self, table: &mut HashMap<ProcessHandle, Slot>) {
        let mut exited: Vec<(u64, ProcessHandle)> = table
            .iter()
            .filter_map(|(handle, slot)| match slot {
                Slot::Live(proc) if proc.exit.get().is_some() => Some((proc.exit_order.load(Ordering::Acquire), handle.clone())),
                _ => None,
            })
            .collect();
        if exited.len() <= self.config.retained_exits {
            return;
        }
        exited.sort();
        let extra = exited.len() - self.config.retained_exits;
        for (_, handle) in exited.into_iter().take(extra) {
            table.remove(&handle);
        }
    }

    fn deadlines(&self) -> &Arc<Deadlines> {
        self.deadlines.get_or_init(Deadlines::start)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let table = self.table.get_mut().unwrap_or_else(|e| e.into_inner());
        if !table.stopping {
            for slot in table.slots.values() {
                if let Slot::Live(proc) = slot {
                    let _ = proc.kill(KillReason::OwnerClosed);
                }
            }
        }
        if let Some(deadlines) = self.deadlines.get() {
            deadlines.close();
        }
    }
}

/// A reserved handle and live-process slot, released unless the spawn commits.
struct Admission {
    inner: Arc<Inner>,
    handle: ProcessHandle,
    committed: bool,
}

impl Admission {
    fn commit(&mut self, proc: &Arc<Proc>) {
        self.committed = true;
        let mut table = self.inner.table();
        if let Some(owned) = table.owned.iter_mut().find(|owned| Arc::ptr_eq(&owned.containment, &proc.containment)) {
            owned.handle = Some(self.handle.clone());
        }
        table.slots.insert(self.handle.clone(), Slot::Live(Arc::clone(proc)));
        // A short-lived child can finish before its admission commits.
        if proc.exit.get().is_some() {
            self.inner.prune_exited(&mut table.slots);
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut table = self.inner.table();
        if !self.committed {
            if matches!(table.slots.get(&self.handle), Some(Slot::Reserved)) {
                table.slots.remove(&self.handle);
            }
            self.inner.live.fetch_sub(1, Ordering::AcqRel);
        }
        table.pending -= 1;
        if table.stopping && table.pending == 0 {
            self.inner.admissions_settled.notify_waiters();
        }
    }
}

#[derive(Clone)]
pub struct LocalProcessManager {
    inner: Arc<Inner>,
}

impl LocalProcessManager {
    /// Containment remains addressable after the output replay is discarded.
    pub(crate) fn survivor_containment(&self, handle: &ProcessHandle) -> Option<(Arc<Containment>, bool)> {
        self.inner.survivor_containment(handle)
    }

    /// Queries the foreground process group ID of a live PTY process (`tcgetpgrp` on Unix; `None` on Windows).
    pub fn pty_foreground_pgid(&self, handle: &ProcessHandle) -> Result<Option<u32>, ProcessError> {
        let proc = self.inner.lookup(handle)?;
        let pty = proc.pty.as_ref().ok_or(ProcessError::NotPty)?;
        if !proc.life().running {
            return Err(ProcessError::AlreadyExited);
        }
        pty.foreground_pgid().map_err(|e| io_error(&e))
    }

    /// Returns the attach replay cursor and live received byte offset for a detached PTY handle, if any.
    pub fn detached_replay_cursor(&self, handle: &ProcessHandle) -> Option<(crate::pty_worker::ReplayCursor, u64)> {
        let proc = self.inner.lookup(handle).ok()?;
        let pty = proc.pty.as_ref()?;
        pty.detached_cursor()
    }

    /// `spawn_io` is the io-spawn lane token the composition root hands to this module.
    pub fn new(spawn_io: SpawnIo, config: ProcessConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                config,
                spawn_io,
                table: Mutex::new(Table::default()),
                admissions_settled: Notify::new(),
                automatic_stop: Arc::new(Mutex::new(false)),
                shutdown: tokio::sync::Mutex::new(()),
                live: AtomicU32::new(0),
                exit_counter: AtomicU64::new(0),
                deadlines: OnceLock::new(),
                #[cfg(test)]
                force_surviving_descendant: std::sync::atomic::AtomicBool::new(false),
            }),
        }
    }

    /// Closes admission for all clones, stops the children of this manager and
    /// awaits their waiters. A confirmed survivor takes precedence over a
    /// gap in the available evidence. Each waiter gets 5 s, while a subscriber
    /// that holds a reader may itself wait longer to take its output (a shell
    /// job's log admission waits up to 30 s, `LOG_STALL`): a reaped process
    /// whose holder is stalled then ends the shutdown `Unverified`.
    pub async fn shutdown(&self) -> ShutdownOutcome {
        let inner = &self.inner;
        let _shutdown = inner.shutdown.lock().await;
        let already_owned = {
            let mut gate = inner.automatic_stop.lock().unwrap_or_else(|e| e.into_inner());
            let mut table = inner.table();
            *gate = true;
            table.stopping = true;
            table.owned.iter().filter_map(|owned| owned.proc.upgrade()).collect::<Vec<_>>()
        };
        for proc in already_owned {
            proc.request_shutdown();
        }
        let (owned, incomplete_coverage): (Vec<_>, _) = loop {
            let settled = inner.admissions_settled.notified();
            {
                let table = inner.table();
                if table.pending == 0 {
                    let owned = table.owned.iter().map(|owned| (owned.proc.upgrade(), Arc::clone(&owned.containment), owned.done.clone())).collect();
                    break (owned, table.incomplete_coverage);
                }
            }
            settled.await;
        };

        for (proc, _, _) in &owned {
            if let Some(proc) = proc {
                proc.request_shutdown();
            }
        }
        let mut waits = tokio::task::JoinSet::new();
        for (_proc, containment, mut done) in owned {
            waits.spawn(async move {
                containment.shutdown_descendants().await;
                let reaped = match tokio::time::timeout(Duration::from_secs(5), done.wait_for(Option::is_some)).await {
                    Ok(Ok(reaped)) => *reaped == Some(true),
                    _ => false,
                };
                let outcome = containment.shutdown_outcome();
                #[cfg(unix)]
                let outcome =
                    if !reaped && _proc.as_ref().is_some_and(|proc| proc.root_confirmed_running()) { ShutdownOutcome::ConfirmedFailure } else { outcome };
                let outcome = if reaped { outcome } else { outcome.max(ShutdownOutcome::Unverified) };
                (outcome, containment, reaped)
            });
        }
        let mut outcome = if incomplete_coverage { ShutdownOutcome::Unverified } else { ShutdownOutcome::Clean };
        while let Some(result) = waits.join_next().await {
            match result {
                Ok((observed, containment, reaped)) => {
                    outcome = outcome.max(observed);
                    if reaped && containment.shutdown_idle() {
                        inner.table().owned.retain(|owned| !Arc::ptr_eq(&owned.containment, &containment));
                    }
                }
                Err(_) => outcome = outcome.max(ShutdownOutcome::Unverified),
            }
        }
        outcome
    }

    /// [`ProcessManager::spawn`] with the options only in-process callers (the terminal tabs) use.
    pub async fn spawn_with(&self, request: SpawnRequest, options: SpawnOptions) -> Result<SpawnedProcess, ProcessError> {
        Ok(self.launch(request, options, false).await?.0)
    }

    /// [`Self::spawn_with`], with the process's own output feed: what reads it reads this process, whatever process the handle names
    /// later.
    pub(crate) async fn spawn_with_output(&self, request: SpawnRequest, options: SpawnOptions) -> Result<(SpawnedProcess, Arc<Feed>), ProcessError> {
        let (spawned, output, _) = self.launch(request, options, false).await?;
        Ok((spawned, output))
    }

    /// [`ProcessManager::spawn_subscribed`] with [`Self::spawn_with`]'s options.
    pub async fn spawn_subscribed_with(
        &self,
        request: SpawnRequest,
        options: SpawnOptions,
    ) -> Result<(SpawnedProcess, Box<dyn EventSource<ProcessEvent>>), ProcessError> {
        match self.launch(request, options, true).await? {
            (spawned, _, Some(first)) => Ok((spawned, Box::new(first))),
            (_, _, None) => unreachable!("a subscribed launch returns its subscription"),
        }
    }

    async fn launch(
        &self,
        request: SpawnRequest,
        options: SpawnOptions,
        subscribe: bool,
    ) -> Result<(SpawnedProcess, Arc<Feed>, Option<crate::feed::Subscription>), ProcessError> {
        self.launch_with_cancel(request, options, subscribe, None).await
    }

    fn finalize_cancelled_launch(&self, proc: &Proc, reaped: bool, containment_idle: bool) -> ProcessError {
        if reaped && containment_idle {
            let mut table = self.inner.table();
            table.owned.retain(|owned| !Arc::ptr_eq(&owned.containment, &proc.containment));
            ProcessError::Revoked
        } else {
            ProcessError::CleanupIncomplete
        }
    }

    async fn launch_with_cancel(
        &self,
        request: SpawnRequest,
        options: SpawnOptions,
        subscribe: bool,
        cancel: Option<CancellationToken>,
    ) -> Result<(SpawnedProcess, Arc<Feed>, Option<crate::feed::Subscription>), ProcessError> {
        let is_cancelled = || cancel.as_ref().is_some_and(CancellationToken::is_cancelled);
        if is_cancelled() {
            return Err(ProcessError::Revoked);
        }
        let admission = self.inner.admit(&request.handle)?;
        // Dropping this future abandons the wait: a job still queued is dropped unrun, and a child
        // the job commits meanwhile is killed (see `Abandon`), so a cancelled spawn leaves no child
        // that nobody owns.
        let target = Arc::new(Mutex::new(LaunchTarget::Pending));
        let gone = cancel.as_ref().map_or_else(CancellationToken::new, CancellationToken::child_token);
        let mut abandon = Abandon { target: Arc::clone(&target), gone, answered: false };
        let (inner, gone, worker_target) = (Arc::clone(&self.inner), abandon.gone.clone(), Arc::clone(&target));
        let job = self
            .inner
            .spawn_io
            .submit(&abandon.gone, move |_lane| {
                #[cfg(feature = "core-test")]
                crate::testing::launch_window();
                let abandoned = || matches!(*worker_target.lock().unwrap_or_else(|e| e.into_inner()), LaunchTarget::Cancelled);
                if abandoned() {
                    return Err(ProcessError::Revoked);
                }
                let (spawned, proc, feed, first) =
                    launch_process(&inner, admission, request, options, subscribe, LaunchCancel { gone: &gone, abandoned: &abandoned })?;
                // Bind abandonment/cancellation to this launched `Proc` incarnation,
                // never looking up by handle (which a later launch may reuse).
                let cancelled = {
                    let mut guard = worker_target.lock().unwrap_or_else(|e| e.into_inner());
                    if matches!(*guard, LaunchTarget::Cancelled) || gone.is_cancelled() {
                        *guard = LaunchTarget::Cancelled;
                        true
                    } else {
                        *guard = LaunchTarget::Launched(Arc::clone(&proc));
                        false
                    }
                };
                if cancelled {
                    kill_proc_on_cancel(&proc);
                }
                #[cfg(feature = "core-test")]
                crate::testing::answer_window();
                Ok((spawned, proc, feed, first))
            })
            .map_err(|_| ProcessError::Overloaded { queue: ProcessQueue::Spawn })?;
        let answer = job.await;
        match answer {
            Err(easyhub_rt::JobDropped::Cancelled) => {
                abandon.answered = true;
                Err(ProcessError::Revoked)
            }
            Err(_) => {
                abandon.answered = true;
                if is_cancelled() { Err(ProcessError::Revoked) } else { Err(ProcessError::Io { os_code: None }) }
            }
            Ok(Err(error)) => {
                abandon.answered = true;
                if is_cancelled() { Err(ProcessError::Revoked) } else { Err(error) }
            }
            Ok(Ok((spawned, proc, feed, first))) => {
                if is_cancelled() {
                    kill_proc_on_cancel(&proc);
                    // Drop the holding subscription before awaiting exit so a full ring cannot stall `read_loop`.
                    drop(first);
                    let mut done = proc.done.subscribe();
                    let _ = done.wait_for(Option::is_some).await;
                    let reaped = *done.borrow() == Some(true);
                    proc.containment.shutdown_descendants().await;
                    let idle = self.inner.containment_idle(&proc);
                    let error = self.finalize_cancelled_launch(&proc, reaped, idle);
                    abandon.answered = true;
                    return Err(error);
                }
                abandon.answered = true;
                Ok((spawned, feed, first))
            }
        }
    }

    /// Pauses or resumes the reader of a PTY (terminal flow control): while paused, its output
    /// stays in the OS buffer and the child stalls against it.
    pub fn set_output_paused(&self, handle: &ProcessHandle, paused: bool) -> Result<(), ProcessError> {
        self.inner.lookup(handle)?.feed.set_paused(paused);
        Ok(())
    }

    /// Kills every live process whose owner `matches`; returns how many were killed. An owner
    /// that closes applies its own rule through this (tool processes die with their run, tabs
    /// persist).
    pub fn kill_where(&self, reason: KillReason, matches: impl Fn(&ProcessOwner) -> bool) -> usize {
        let procs: Vec<Arc<Proc>> = self
            .inner
            .table()
            .slots
            .values()
            .filter_map(|slot| match slot {
                Slot::Live(proc) if matches(&proc.owner()) => Some(Arc::clone(proc)),
                _ => None,
            })
            .collect();
        procs.iter().filter(|p| p.kill(reason).is_ok()).count()
    }

    /// The non-blocking write behind `write_stdin` and the `process/input` notification: queues
    /// `bytes` for the process's writer thread.
    /// `Overloaded` while another write is in progress ([`Self::write_input_wait`]): the caller then waits behind it.
    pub fn write_input(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        let input = proc.input.as_ref().ok_or(ProcessError::StdinClosed)?;
        let Ok(_writing) = input.writer.try_lock() else {
            return Err(ProcessError::Overloaded { queue: ProcessQueue::Input });
        };
        input.push(bytes)
    }

    /// Queues `bytes` for the process, waiting for room when its input queue is full: the
    /// `process/input` notification is never dropped, and the connection reader that sent it
    /// stays paused for as long as this waits. Fails only when the process cannot take input. Input larger than the queue goes in
    /// pieces of at most its capacity, in order (Node's `pty.write` takes any length), so no input is refused for its size. The pieces are
    /// cut between UTF-8 characters, and the process's write side is held from the first piece to the last (writers take it in arrival
    /// order), so no other input lands between them: Node wrote the whole string in one `pty.write` (terminal-manager.ts:419).
    /// The whole string or nothing: a caller dropped while it waits for the write side writes nothing; once it has the write side the
    /// write is the process's own (a task holding it to the last piece), so a caller dropped after that (its connection closed, the call
    /// cancelled) never cuts it in half. Closing the input (`close_stdin`, as a disposal does) ends a write waiting for room.
    pub async fn write_input_wait(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        self.write_input_wait_on_admission(handle, bytes, |_| {}).await
    }

    pub(crate) async fn write_input_wait_on_admission(&self, handle: &ProcessHandle, bytes: Vec<u8>, admitted: impl FnOnce(&[u8])) -> Result<(), ProcessError> {
        self.queue_input_whole(handle, bytes, admitted).await.map(|_| ())
    }

    /// [`Self::write_input_wait`], resolved once the writer thread has written every byte of it to the process: an error
    /// when it could not (the write failed, or the process is gone or its input closed first), so a caller never mistakes
    /// a part of `bytes` for all of it.
    pub async fn write_input_whole(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        self.write_input_whole_on_admission(handle, bytes, |_| {}).await
    }

    pub(crate) async fn write_input_whole_on_admission(
        &self,
        handle: &ProcessHandle,
        bytes: Vec<u8>,
        admitted: impl FnOnce(&[u8]),
    ) -> Result<(), ProcessError> {
        let (input, mark) = self.queue_input_whole(handle, bytes, admitted).await?;
        input.written_to(mark).await
    }

    /// Queues the whole of `bytes` (see [`Self::write_input_wait`]); the queue and the byte count queued up to its last
    /// piece.
    async fn queue_input_whole(&self, handle: &ProcessHandle, bytes: Vec<u8>, admitted: impl FnOnce(&[u8])) -> Result<(Arc<InputQueue>, u64), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        let input = Arc::clone(proc.input.as_ref().ok_or(ProcessError::StdinClosed)?);
        let writing = Arc::clone(&input.writer).lock_owned().await;
        {
            let state = input.lock();
            if state.closing || state.dead || state.refused || state.failed.is_some() {
                return Err(ProcessError::StdinClosed);
            }
        }
        // After admission, dropping the caller no longer drops the input.
        admitted(&bytes);
        let queue = Arc::clone(&input);
        let write = easyhub_rt::spawn("process-input", easyhub_rt::TaskClass::Work, async move {
            let _writing = writing;
            for piece in pieces(&bytes, queue.cap.max(1)) {
                loop {
                    let mut room = std::pin::pin!(queue.room.notified());
                    // Registered before the push is tried, so room made in between is not missed.
                    room.as_mut().enable();
                    match queue.push(piece.to_vec()) {
                        Err(ProcessError::Overloaded { queue: ProcessQueue::Input }) => room.await,
                        Err(other) => return Err(other),
                        Ok(()) => break,
                    }
                }
            }
            // Read while the write side is still held: no other write has queued after this one.
            Ok(queue.lock().queued)
        });
        let mark = write.await.unwrap_or(Err(ProcessError::StdinClosed))?;
        Ok((input, mark))
    }

    /// Resolves with the output bytes pushed once the process's reader is parked at its feed's gate: held back by a consumer that trails by
    /// the ring bound, or by a paused feed. The reader's own signal; there is no deadline here, the caller bounds the wait. Tests only.
    #[cfg(feature = "core-test")]
    pub async fn output_blocked(&self, handle: &ProcessHandle) -> Result<u64, ProcessError> {
        let feed = Arc::clone(&self.inner.lookup(handle)?.feed);
        Ok(feed.blocked_pushed().await)
    }

    /// [`ProcessManager::subscribe`] with the output offset where the subscription's first event starts: the bytes pushed before it,
    /// which it does not trail. Tests only.
    #[cfg(feature = "core-test")]
    pub fn subscribe_with_start(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<(Box<dyn EventSource<ProcessEvent>>, u64), ProcessError> {
        let subscription = self.inner.lookup(handle)?.feed.subscribe(from_seq)?;
        let start = subscription.start();
        Ok((Box::new(subscription), start))
    }

    /// Output bytes the process's reader has put into its feed so far.
    pub fn output_pushed(&self, handle: &ProcessHandle) -> Result<u64, ProcessError> {
        Ok(self.inner.lookup(handle)?.feed.pushed())
    }

    /// A subscription from the oldest event the ring still holds, with the output offset where its first event starts (more than zero
    /// when the ring has dropped the start of the output), taken in one step (see `Feed::subscribe_oldest`).
    pub(crate) fn subscribe_oldest(&self, handle: &ProcessHandle) -> Result<(crate::feed::Subscription, u64), ProcessError> {
        let subscription = self.inner.lookup(handle)?.feed.subscribe_oldest();
        let start = subscription.start();
        Ok((subscription, start))
    }

    /// What the [`NodePtyExit`] wait of `handle` has seen, as it changes. Tests only.
    #[cfg(feature = "core-test")]
    pub fn exit_wait(&self, handle: &ProcessHandle) -> Result<tokio::sync::watch::Receiver<ExitWait>, ProcessError> {
        Ok(self.inner.lookup(handle)?.exit_wait.subscribe())
    }

    /// The feed of `handle` (a terminal tab releases held-back marker text into it after [`crate::terminal::HELD_FLUSH`]).
    pub(crate) fn feed_of(&self, handle: &ProcessHandle) -> Result<Arc<crate::feed::Feed>, ProcessError> {
        Ok(Arc::clone(&self.inner.lookup(handle)?.feed))
    }

    /// Input accepted but not yet written to the process.
    pub fn input_backlog(&self, handle: &ProcessHandle) -> Result<usize, ProcessError> {
        let proc = self.inner.lookup(handle)?;
        Ok(proc.input.as_ref().map_or(0, |input| input.lock().bytes))
    }

    pub fn info(&self, handle: &ProcessHandle) -> Result<ProcessInfo, ProcessError> {
        Ok(self.inner.lookup(handle)?.info())
    }

    /// Processes admitted and not yet exited.
    pub fn live(&self) -> u32 {
        self.inner.live.load(Ordering::Acquire)
    }

    pub fn kill_with(&self, handle: &ProcessHandle, reason: KillReason) -> Result<(), ProcessError> {
        self.inner.lookup(handle)?.kill(reason)
    }

    /// Takes no more input for the process and ends a write waiting for room (it fails with `StdinClosed` and lets go of the write side);
    /// what is queued is still written and the input stays open. A disposed terminal takes no more writes (Node's `write` returns on a
    /// disposed entry, terminal-manager.ts:418).
    pub fn refuse_input(&self, handle: &ProcessHandle) {
        if let Some(input) = self.inner.lookup(handle).ok().and_then(|proc| proc.input.clone()) {
            input.refuse();
        }
    }

    /// Closes a PTY process's terminal, as node-pty's `kill` closes the pseudo console: on Windows the console's processes get its close
    /// and end with `STATUS_CONTROL_C_EXIT` themselves (a shell's own answer to a closed terminal). The close runs on a thread of its own
    /// (`ClosePseudoConsole` can wait for its output to be read). A process without a PTY is `NotPty`.
    /// Returns the hung-up process itself: its later kill ends that process's tree, never another process the handle names by then.
    pub fn hang_up(&self, handle: &ProcessHandle) -> Result<HungUp, ProcessError> {
        let proc = self.inner.lookup(handle)?;
        if !matches!(proc.pty, Some(Pty::Direct(_))) {
            return Err(ProcessError::NotPty);
        }
        // node-pty's kill bounds when it raises the exit (see `NodePtyExit`).
        *proc.hung_up.lock().unwrap_or_else(|e| e.into_inner()) = Some(tokio::time::Instant::now());
        let closing = Arc::clone(&proc);
        thread::Builder::new()
            .name("pty-hangup".to_owned())
            .spawn(move || {
                if let Some(pty) = &closing.pty {
                    pty.close();
                }
            })
            .map_err(|error| ProcessError::Io { os_code: error.raw_os_error() })?;
        Ok(HungUp(proc))
    }
}

#[async_trait]
impl ProcessManager for LocalProcessManager {
    async fn spawn(&self, request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
        self.spawn_with(request, SpawnOptions::default()).await
    }

    async fn spawn_subscribed(&self, request: SpawnRequest) -> Result<(SpawnedProcess, Box<dyn EventSource<ProcessEvent>>), ProcessError> {
        self.spawn_subscribed_with(request, SpawnOptions::default()).await
    }

    async fn spawn_subscribed_cancellable(
        &self,
        request: SpawnRequest,
        cancel: CancellationToken,
    ) -> Result<(SpawnedProcess, Box<dyn EventSource<ProcessEvent>>), ProcessError> {
        match self.launch_with_cancel(request, SpawnOptions::default(), true, Some(cancel)).await? {
            (spawned, _, Some(first)) => Ok((spawned, Box::new(first))),
            (_, _, None) => unreachable!("a subscribed launch returns its subscription"),
        }
    }

    fn subscribe(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        let proc = self.inner.lookup(handle)?;
        Ok(Box::new(proc.feed.subscribe(from_seq)?))
    }

    fn subscribe_holding(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        let proc = self.inner.lookup(handle)?;
        Ok(Box::new(proc.feed.subscribe_holding(from_seq)?))
    }

    async fn write_stdin(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        self.write_input(handle, bytes)
    }

    async fn write_stdin_whole(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        self.write_input_whole(handle, bytes).await
    }

    fn close_stdin(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        if proc.pty.is_some() {
            return Err(ProcessError::NotPty);
        }
        proc.input.as_ref().ok_or(ProcessError::StdinClosed)?.close()
    }

    fn resize_pty(&self, handle: &ProcessHandle, size: PtySize) -> Result<(), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        let pty = proc.pty.as_ref().ok_or(ProcessError::NotPty)?;
        if !proc.life().running {
            return Err(ProcessError::AlreadyExited);
        }
        pty.resize(size).map_err(|e| io_error(&e))?;
        *proc.pty_size.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
        Ok(())
    }

    fn kill(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.kill_with(handle, KillReason::Requested)
    }

    fn tree_alive(&self, handle: &ProcessHandle) -> bool {
        match self.inner.survivor_containment(handle) {
            Some((containment, _)) => !containment.release_if_empty(),
            None => false,
        }
    }

    async fn wait_tree_gone(&self, handle: &ProcessHandle, abort: &CancellationToken) -> bool {
        match self.inner.survivor_containment(handle) {
            Some((containment, _)) => {
                let gone = containment.wait_gone(abort).await == crate::contain::Waited::Gone;
                if gone {
                    containment.release_if_empty();
                }
                gone
            }
            None => true,
        }
    }

    async fn kill_tree(&self, handle: &ProcessHandle) -> bool {
        let _ = self.kill_with(handle, KillReason::Requested);
        match self.inner.survivor_containment(handle) {
            Some((containment, _)) => {
                if containment.release_if_empty() {
                    return true;
                }
                let gone = containment.cancel().await;
                if gone {
                    containment.release_if_empty();
                }
                gone
            }
            None => true,
        }
    }

    fn terminate(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        self.inner.lookup(handle)?.terminate(KillReason::Requested)
    }

    fn list(&self) -> Vec<ProcessInfo> {
        self.inner
            .table()
            .slots
            .values()
            .filter_map(|slot| match slot {
                Slot::Live(proc) => Some(proc.info()),
                Slot::Reserved => None,
            })
            .collect()
    }

    fn claim(&self, handle: &ProcessHandle, owner: ProcessOwner, time_limit: Option<Duration>) -> Result<(), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        // Under the lifecycle lock: a process whose exit is final is not handed over.
        let life = proc.life();
        if life.finalized || !life.running {
            return Err(ProcessError::AlreadyExited);
        }
        *proc.owner() = owner;
        drop(life);
        if let Some(limit) = time_limit {
            self.inner.deadlines().add(Instant::now() + limit, &proc);
        }
        Ok(())
    }

    fn arm_time_limit(&self, handle: &ProcessHandle, limit: Duration) -> Result<(), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        self.inner.deadlines().add(Instant::now() + limit, &proc);
        Ok(())
    }

    fn lower_priority(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        let proc = self.inner.lookup(handle)?;
        proc.lower_priority()?;
        #[cfg(target_os = "macos")]
        {
            // XNU `exec_activate_image` can reset `p_nice` to the pre-exec value when
            // `setpriority(PRIO_PROCESS, pid, ...)` races with a shell trampoline's `execve`
            // (for example `/bin/sh` exec'ing `/bin/bash` or the target command right after
            // `BACKGROUND_START_HOLD_MS`). Re-apply idempotently after the exec window closes;
            // `demote_unix_pid` never raises a process already at or below below-normal priority.
            if tokio::runtime::Handle::try_current().is_ok() {
                let weak = Arc::downgrade(&proc);
                drop(easyhub_rt::spawn("process-demote-macos", easyhub_rt::TaskClass::Work, async move {
                    // WHY: covers both fast `/bin/sh` -> `/bin/bash` -> leaf `execve` chains (~1-10 ms)
                    // and slower loaded macOS CI runners without keeping a strong reference to `Proc`.
                    const REAPPLY_DELAYS_MS: [u64; 3] = [15, 50, 150];
                    for delay_ms in REAPPLY_DELAYS_MS {
                        easyhub_rt::time::sleep(Duration::from_millis(delay_ms)).await;
                        let Some(proc) = weak.upgrade() else { break };
                        if proc.lower_priority().is_err() {
                            break;
                        }
                    }
                }));
            }
        }
        Ok(())
    }
}

//! The one OS watcher (DS §4.3): a single `notify` backend for the whole core,
//! every consumer attached by reference. Changes are pushed; nothing here polls. (The config file's reload adds a slow stat
//! poll of its own beside this watch, since FSEvents can drop events on macOS VMs: `ConfigWatcher`.)
//! Events of a watch are collected for a fixed trailing 250 ms window and pushed
//! as one `fs/changed` per kind. A recursive watch of a checkout, or of a folder
//! inside one, also follows its repository's git dirs (a linked worktree keeps
//! them outside the folder, a sub-folder has them above it), skipping the object
//! store; those events carry kind `git`.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::Weak;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use crossbeam_channel::Receiver;
use crossbeam_channel::Sender;
use crossbeam_channel::unbounded;
use easyhub_fsio::Unlaned;
use notify::EventKind;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use notify::event::ModifyKind;

use crate::error::Reason;
use crate::error::WsError;
use crate::error::WsResult;
use crate::pathguard::comparable;
use crate::pathguard::is_within;
use crate::watch::BATCH_WINDOW_MS;
use crate::watch::git_event_delivered;

// WHY: probes the OS watcher backend periodically when idle so silent FSEvents/inotify drops are detected without excess disk writes.
const DEFAULT_CANARY_PROBE_INTERVAL: Duration = Duration::from_secs(30);
// WHY: allows OS event coalescing latency before treating an unanswered canary write as a missed notification.
const DEFAULT_CANARY_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
// WHY: bounded degraded polling cadence when OS notifications drop so workspace changes stay visible without spinning CPU.
const DEFAULT_DEGRADED_POLL_INTERVAL: Duration = Duration::from_secs(2);
// WHY: avoids false degradation from a single transient OS scheduling hiccup while still tripping promptly on dead streams.
const DEFAULT_FAILURES_TO_DEGRADE: u32 = 2;
// WHY: requires consecutive observed OS events before exiting degraded polling so flapping backends do not oscillate.
const DEFAULT_SUCCESSES_TO_RECOVER: u32 = 2;
// WHY: hard cap on filesystem entries scanned per watch during degraded polling to prevent unbounded memory/CPU usage.
const MAX_POLL_ENTRIES_PER_WATCH: usize = 8_192;
// WHY: hard cap on directory traversal depth during degraded polling to fail closed on deeply nested or cyclic trees.
const MAX_POLL_DEPTH: usize = 32;
const CANARY_FILE_PREFIX: &str = ".easyhub-liveness-canary-";

/// Operational health of the workspace watcher backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WatcherHealth {
    /// OS notification stream is delivering events normally.
    Healthy = 0,
    /// A liveness canary probe is in flight awaiting its OS event.
    Probing = 1,
    /// OS notifications dropped; bounded stat polling is active while probes test for recovery.
    DegradedPolling = 2,
}

impl WatcherHealth {
    fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Healthy,
            1 => Self::Probing,
            _ => Self::DegradedPolling,
        }
    }
}

/// Tuning parameters for the watcher liveness canary and automatic degraded polling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LivenessConfig {
    pub probe_interval: Duration,
    pub probe_timeout: Duration,
    pub poll_interval: Duration,
    pub failures_to_degrade: u32,
    pub successes_to_recover: u32,
}

impl Default for LivenessConfig {
    fn default() -> Self {
        Self {
            probe_interval: DEFAULT_CANARY_PROBE_INTERVAL,
            probe_timeout: DEFAULT_CANARY_PROBE_TIMEOUT,
            poll_interval: DEFAULT_DEGRADED_POLL_INTERVAL,
            failures_to_degrade: DEFAULT_FAILURES_TO_DEGRADE,
            successes_to_recover: DEFAULT_SUCCESSES_TO_RECOVER,
        }
    }
}

impl LivenessConfig {
    fn sanitized(self) -> Self {
        Self {
            probe_interval: self.probe_interval.max(Duration::from_millis(10)),
            probe_timeout: self.probe_timeout.max(Duration::from_millis(10)),
            poll_interval: self.poll_interval.max(Duration::from_millis(10)),
            failures_to_degrade: self.failures_to_degrade.max(1),
            successes_to_recover: self.successes_to_recover.max(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeKind {
    Modified,
    Removed,
    Renamed,
    Git,
    Overflow,
}

impl ChangeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Modified => "modified",
            Self::Removed => "removed",
            Self::Renamed => "renamed",
            Self::Git => "git",
            Self::Overflow => "overflow",
        }
    }
}

/// Receives each pushed batch. Called on the watcher's worker thread, and by the end of a [`hold_root`] (its `Overflow`); it must
/// not block.
pub trait ChangeSink: Send + Sync + 'static {
    fn changed(&self, watch_id: &str, paths: Vec<String>, kind: ChangeKind);
}

enum Message {
    Event(notify::Result<notify::Event>, QueuedChange),
    CanaryObserved(Option<u64>),
    Wake,
    Stop,
}

/// Covers ingress through application, not just the public feed's batch window.
/// The notify callback cannot take the watcher state lock: registering a watch
/// under that lock can wait for the backend thread.
struct QueuedChange(Option<Arc<AtomicUsize>>);

impl QueuedChange {
    fn new(pending: &Arc<AtomicUsize>, event: &notify::Result<notify::Event>) -> Self {
        let changes_coverage = event.as_ref().map_or(true, |event| event.need_rescan() || !matches!(event.kind, EventKind::Access(_)));
        Self(changes_coverage.then(|| {
            pending.fetch_add(1, Ordering::SeqCst);
            pending.clone()
        }))
    }
}

impl Drop for QueuedChange {
    fn drop(&mut self) {
        if let Some(pending) = &self.0 {
            pending.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// The path a test awaits a backend event on, and when the first one came ([`await_backend_event`]).
#[cfg(feature = "count-jobs")]
static BACKEND_TOLD: Mutex<Option<(PathBuf, Option<Instant>)>> = Mutex::new(None);

/// When the worker thread took the awaited event from its queue, and when it handed a batch naming the path to the sink
/// ([`worker_took`], [`batch_pushed`]).
#[cfg(feature = "count-jobs")]
static WORKER_STEPS: Mutex<(Option<Instant>, Option<Instant>)> = Mutex::new((None, None));

/// From now on, the first backend callback of a watcher of this process that names `path` in a change (no access event, no error, no
/// pathless rescan) is timed ([`backend_told`]). A test places a late push with it: before that callback the wait is the OS's, after it
/// the service's, which [`worker_took`] and [`batch_pushed`] divide: the event's wait in the worker's queue, the batching window, and
/// what follows the push.
#[cfg(feature = "count-jobs")]
pub fn await_backend_event(path: &Path) {
    *BACKEND_TOLD.lock().unwrap_or_else(PoisonError::into_inner) = Some((path.to_path_buf(), None));
    *WORKER_STEPS.lock().unwrap_or_else(PoisonError::into_inner) = (None, None);
}

/// When the worker thread first took from its queue an event naming the path of [`await_backend_event`]: its batching window starts
/// no later. `None` while it has not.
#[cfg(feature = "count-jobs")]
pub fn worker_took() -> Option<Instant> {
    WORKER_STEPS.lock().unwrap_or_else(PoisonError::into_inner).0
}

/// When the worker thread first handed the sink a batch naming the path of [`await_backend_event`]; `None` while it has not.
#[cfg(feature = "count-jobs")]
pub fn batch_pushed() -> Option<Instant> {
    WORKER_STEPS.lock().unwrap_or_else(PoisonError::into_inner).1
}

/// Whether `named` is the path a test awaits ([`await_backend_event`]).
#[cfg(feature = "count-jobs")]
fn awaited(named: &Path) -> bool {
    BACKEND_TOLD.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(|(path, _)| comparable(named) == comparable(path))
}

/// When the event awaited by [`await_backend_event`] first came; `None` while none has.
#[cfg(feature = "count-jobs")]
pub fn backend_told() -> Option<Instant> {
    BACKEND_TOLD.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|(_, told)| *told)
}

fn is_canary_path(path: &Path, roots: &(PathBuf, PathBuf)) -> bool {
    is_within(&roots.0, path) || is_within(&roots.1, path)
}

fn is_canary_event(event: &notify::Result<notify::Event>, roots: Option<&(PathBuf, PathBuf)>) -> bool {
    let Some(roots) = roots else { return false };
    let Ok(event) = event else { return false };
    !event.paths.is_empty() && event.paths.iter().all(|path| is_canary_path(path, roots))
}

fn canary_probe_seq(event: &notify::Event) -> Option<u64> {
    event
        .paths
        .iter()
        .find_map(|path| path.file_name().and_then(|n| n.to_str()).and_then(|name| name.strip_prefix(CANARY_FILE_PREFIX)).and_then(|s| s.parse().ok()))
}

fn enqueue_event_with_canary(
    tx: &Sender<Message>,
    pending: &Arc<AtomicUsize>,
    canary_roots: Option<&(PathBuf, PathBuf)>,
    event: notify::Result<notify::Event>,
) {
    if is_canary_event(&event, canary_roots) {
        if let Ok(ev) = &event
            && !matches!(ev.kind, EventKind::Access(_) | EventKind::Remove(_))
        {
            let _ = tx.send(Message::CanaryObserved(canary_probe_seq(ev)));
        }
        return;
    }
    enqueue_event(tx, pending, event);
}

fn enqueue_event(tx: &Sender<Message>, pending: &Arc<AtomicUsize>, event: notify::Result<notify::Event>) {
    #[cfg(feature = "count-jobs")]
    if let Ok(event) = &event
        && !matches!(event.kind, EventKind::Access(_))
        && let Some((path, told)) = BACKEND_TOLD.lock().unwrap_or_else(PoisonError::into_inner).as_mut()
        && told.is_none()
        && event.paths.iter().any(|named| comparable(named) == comparable(path))
    {
        *told = Some(Instant::now());
    }
    let change = QueuedChange::new(pending, &event);
    let _ = tx.send(Message::Event(event, change));
}

#[derive(Clone)]
struct Sub {
    path: PathBuf,
    recursive: bool,
    git_dirs: Vec<PathBuf>,
    /// The trailing window this watch's events are collected for before they are pushed.
    window_ms: u64,
}

#[derive(Default)]
struct OsPath {
    /// The path the watch was registered under (the first one of its case-folded key), and the one the backend knows it by
    /// unless it has a `.` or `..` step ([`Self::given`]).
    path: PathBuf,
    /// `path` resolved, as the backend may name it in events ([`crate::pathguard::resolved`]). Of a path with a `.` or `..`
    /// step: the path it was opened under ([`Self::given`]).
    real: PathBuf,
    /// What the backend was asked to open for this watch and is asked to close for it, and whether recursively; `None` while it
    /// holds none. `path` itself, or of a `path` with a `.` or `..` step its resolution by the OS
    /// ([`crate::pathguard::without_dot_steps`]): the backend is never given such a step.
    given: Option<(PathBuf, bool)>,
    recursive_refs: usize,
    direct_refs: usize,
    coverage: Option<Arc<()>>,
    /// Tracks all changes including gitignored build churn, for `include_ignored: true` searches.
    all_coverage: Option<Arc<()>>,
}

/// What a test's backend was asked.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asked {
    Watch(PathBuf, bool),
    Unwatch(PathBuf),
}

enum Backend {
    Os(RecommendedWatcher),
    /// Opens nothing and records what it is asked: a test's controlled watcher sees only the events the test queues.
    #[cfg(test)]
    Recorded(Vec<Asked>),
}

impl Backend {
    fn watch(&mut self, path: &Path, recursive: bool) -> notify::Result<()> {
        match self {
            Self::Os(watcher) => watcher.watch(path, if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive }),
            #[cfg(test)]
            Self::Recorded(asked) => {
                asked.push(Asked::Watch(path.to_path_buf(), recursive));
                Ok(())
            }
        }
    }

    fn unwatch(&mut self, path: &Path) {
        match self {
            Self::Os(watcher) => {
                let _ = watcher.unwatch(path);
            }
            #[cfg(test)]
            Self::Recorded(asked) => asked.push(Asked::Unwatch(path.to_path_buf())),
        }
    }

    /// Returns once the backend has acted on every unwatch sent to it before: Windows' backend only queues an unwatch for its own
    /// thread, which closes the handle later, and answers a configure request after everything queued ahead of it. The other
    /// backends unwatch within the call. A request the backend did not answer is no proof: an error.
    fn settle(&mut self) -> WsResult<()> {
        #[cfg(windows)]
        match self {
            Self::Os(watcher) => {
                watcher
                    .configure(notify::Config::default())
                    .map_err(|error| WsError::new(Reason::Io, format!("The file watcher did not confirm that it closed its watches: {error}")))?;
            }
            #[cfg(test)]
            Self::Recorded(_) => {}
        }
        Ok(())
    }
}

impl OsPath {
    /// Gives up what the backend holds for this watch; what it is then asked to close: what it was asked to open for it, else
    /// (as ever, though it holds none) the registered path, unless that has a `.` or `..` step.
    fn give_up(&mut self) -> Option<PathBuf> {
        self.given.take().map(|(given, _)| given).or_else(|| (!crate::pathguard::has_dot_step(&self.path)).then(|| self.path.clone()))
    }
}

struct State {
    watcher: Option<Backend>,
    subs: HashMap<String, Sub>,
    os: HashMap<PathBuf, OsPath>,
    /// Cached per-watch-root gitignore + `.git/index` filters (`None` means no ignore rules present).
    ignore_filters: HashMap<PathBuf, Option<crate::gitignore_filter::IgnoreFilter>>,
    registry: crate::watch::WatchRegistry,
    /// Told when a hold's end opens a watch's handles again.
    sink: Arc<dyn ChangeSink>,
    /// Private canary directory watched directly on `watcher` (not tracked in `os` so `open_watches()` stays exact).
    canary_watch_path: Option<PathBuf>,
    /// Completed degraded-poll snapshot seeds, so a test can wait for the baseline to exist before editing.
    #[cfg(test)]
    degraded_seeds: AtomicUsize,
}

/// The roots no watcher of this process may hold a handle under, one entry per live [`RootHold`].
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Every watcher of this process, for a hold to reach the ones it did not create.
static WATCHERS: Mutex<Vec<Weak<Mutex<State>>>> = Mutex::new(Vec::new());

fn held(path: &Path) -> bool {
    HELD.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|root| is_within(root, path))
}

fn live_watchers() -> Vec<Arc<Mutex<State>>> {
    let mut all = WATCHERS.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|state| state.strong_count() > 0);
    all.iter().filter_map(Weak::upgrade).collect()
}

/// Keeps every watcher of this process from holding a handle at or under `root` until it is dropped: Windows refuses to rename or
/// delete a folder while a handle is open inside it. When this returns, the handles there are closed; watches registered there in
/// the meantime keep their registration without one. The drop opens them again, unless another hold still covers them, and tells
/// each watch it served `Overflow` (it may have missed changes, and the folder may have been replaced). An error when a watcher
/// could not confirm its handles closed; the hold is ended then.
pub fn hold_root(root: &Path) -> WsResult<RootHold> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner).push(root.to_path_buf());
    let hold = RootHold { root: root.to_path_buf() };
    // After the push: a watch opened from now on sees the hold, and one opened before is closed here.
    for state in live_watchers() {
        state.lock().unwrap_or_else(PoisonError::into_inner).close_under(Some(root))?;
    }
    Ok(hold)
}

/// A live [`hold_root`].
pub struct RootHold {
    root: PathBuf,
}

impl Drop for RootHold {
    fn drop(&mut self) {
        {
            let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = held.iter().position(|root| *root == self.root) {
                held.remove(at);
            }
        }
        for state in live_watchers() {
            let (sink, resumed) = {
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                (state.sink.clone(), state.reopen_under(&self.root))
            };
            for id in resumed {
                sink.changed(&id, Vec::new(), ChangeKind::Overflow);
            }
        }
    }
}

pub struct FolderWatcher {
    state: Arc<Mutex<State>>,
    stop: Sender<Message>,
    pending: Arc<AtomicUsize>,
    health: Arc<AtomicU8>,
    canary: Option<Arc<Mutex<CanaryDir>>>,
}

/// The git dir and common dir of the repository a folder belongs to, found as
/// git finds it: the nearest `.git` at or above the folder, so a folder below
/// its repository's root follows that root's metadata. `.git` itself, or the
/// targets a linked worktree's `.git` file names, plus discovered Git submodule git-dirs.
#[allow(clippy::disallowed_methods, reason = "a stat per ancestor and two tiny reads, called only inside the lane job that registers a watch")]
pub fn git_dirs_of(dir: &Path) -> Vec<PathBuf> {
    let Some(checkout) = dir.ancestors().find(|folder| folder.join(".git").exists()) else {
        return Vec::new();
    };
    let mut dirs = crate::gitignore_filter::resolve_dot_git(checkout);
    dirs.extend(crate::gitignore_filter::discover_submodule_git_dirs(checkout));
    dirs.retain(|d| d.is_dir());
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(comparable(d)));
    dirs
}

/// A watch the backend refused, as Node's `fs.watch` threw it: libuv's code and text for the OS error, `watch '<path>'`.
#[allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a stat and an open that name a refused watch's error, called only inside the lane job that registers the watch"
)]
fn watch_failure(error: &notify::Error, path: &Path) -> WsError {
    // libuv opens the path itself and fails with what the system said; the backend checks the path first and says it in words of its
    // own, so a path the system cannot even stat is named by that system error.
    if let Err(stat) = std::fs::metadata(path) {
        return crate::nodeerr::io_error(&stat, "watch", path);
    }
    // libuv opens a directory to watch for listing (`FILE_LIST_DIRECTORY`, `FILE_FLAG_BACKUP_SEMANTICS`); a folder the user may not list
    // fails there with the system's own error, which the backend reports as a missing path.
    #[cfg(windows)]
    if path.is_dir() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        if let Err(open) = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path) {
            return crate::nodeerr::io_error(&open, "watch", path);
        }
    }
    let failure = match &error.kind {
        notify::ErrorKind::Io(io) => crate::nodeerr::io_error(io, "watch", path),
        notify::ErrorKind::PathNotFound => crate::nodeerr::io_error(&std::io::ErrorKind::NotFound.into(), "watch", path),
        // The inotify watch limit: libuv's ENOSPC.
        notify::ErrorKind::MaxFilesWatch => WsError::coded("ENOSPC", String::new()),
        _ => WsError::new(Reason::Io, format!("Cannot watch {}: {error}", path.display())),
    };
    // Node names the watch limit in words of its own (`node:internal/fs/watchers` FSWatcher.prototype[kFSWatchStart], Node 22.20).
    if failure.reason == Reason::Coded("ENOSPC") {
        return WsError::coded("ENOSPC", format!("ENOSPC: System limit for number of file watchers reached, watch '{}'", path.display()));
    }
    failure
}

fn classify(kind: &EventKind) -> ChangeKind {
    match kind {
        EventKind::Remove(_) => ChangeKind::Removed,
        EventKind::Modify(ModifyKind::Name(_)) => ChangeKind::Renamed,
        _ => ChangeKind::Modified,
    }
}

/// What follows `root` in `path`; `None` when `path` is neither `root` nor under it.
fn below(root: &Path, path: &Path) -> Option<PathBuf> {
    is_within(root, path).then(|| path.components().skip(root.components().count()).collect())
}

fn joined(root: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() { root.to_path_buf() } else { root.join(rest) }
}

impl State {
    /// Whether a watch of this watcher holds the very path `given` open at the backend. A path with a `.` or `..` step is
    /// opened under its resolution, which may be a path another watch was registered under as it stands: the backend is asked
    /// to open such a path once, and to close it when the last of them gives it up.
    fn holds(&self, given: &Path) -> Option<bool> {
        self.os.values().find_map(|entry| entry.given.as_ref().filter(|(held, _)| held == given).map(|(_, recursive)| *recursive))
    }

    /// Asks the backend to close `given`, which the watch asking has given up.
    fn close(&mut self, given: &Path) {
        if self.holds(given).is_none()
            && let Some(w) = self.watcher.as_mut()
        {
            w.unwatch(given);
        }
    }

    /// Asks the backend to open `given`; the mode it is open in then. A path another watch holds open is not opened again,
    /// but to become recursive: the watches that held it may have missed changes meanwhile and get a new revision, and when
    /// it does not open they are left without it.
    fn open(&mut self, given: &Path, recursive: bool) -> notify::Result<bool> {
        let held = self.holds(given);
        let State { watcher, os, .. } = self;
        let Some(w) = watcher.as_mut() else { return Ok(recursive) };
        match held {
            None => w.watch(given, recursive).map(|()| recursive),
            Some(open) if open || !recursive => Ok(open),
            Some(_) => {
                w.unwatch(given);
                let opened = w.watch(given, true);
                for entry in os.values_mut().filter(|entry| entry.given.as_ref().is_some_and(|(held, _)| held == given)) {
                    entry.given = opened.is_ok().then(|| (given.to_path_buf(), true));
                    entry.coverage = entry.coverage.take().filter(|_| opened.is_ok()).map(|_| Arc::new(()));
                    entry.all_coverage = entry.all_coverage.take().filter(|_| opened.is_ok()).map(|_| Arc::new(()));
                }
                opened.map(|()| true)
            }
        }
    }

    fn apply(&mut self, path: &Path) -> WsResult<()> {
        let key = comparable(path);
        let Some(entry) = self.os.get_mut(&key) else { return Ok(()) };
        entry.coverage = None;
        entry.all_coverage = None;
        let recursive = entry.recursive_refs > 0;
        let path = entry.path.clone();
        if self.watcher.is_none() {
            entry.coverage = Some(Arc::new(()));
            entry.all_coverage = Some(Arc::new(()));
            return Ok(());
        }
        if let Some(was) = entry.give_up() {
            self.close(&was);
        }
        // Under a held root the registration stays without a handle; the hold's end opens it.
        if held(&path) {
            return Ok(());
        }
        let dotted = crate::pathguard::has_dot_step(&path);
        // Where a path with a step does not resolve, its watch fails as the backend's own open of it would.
        let given = crate::pathguard::without_dot_steps(&Unlaned, &path).map_err(|error| crate::nodeerr::io_error(&error, "watch", &path))?;
        let open = self.open(&given, recursive).map_err(|error| watch_failure(&error, &path))?;
        if let Some(entry) = self.os.get_mut(&key) {
            // Resolved at each open: a hold's end may reopen the watch on a folder that replaced the old one.
            entry.real = if dotted { given.clone() } else { crate::pathguard::resolved(&Unlaned, &path) };
            entry.given = Some((given, open));
            entry.coverage = Some(Arc::new(()));
            entry.all_coverage = Some(Arc::new(()));
        }
        Ok(())
    }

    /// Gives up every OS watch at or under `root` (every one for `None`), returning once the backend has closed their handles (and
    /// any it was told to close before).
    fn close_under(&mut self, root: Option<&Path>) -> WsResult<()> {
        if self.watcher.is_none() {
            return Ok(());
        }
        let under: Vec<PathBuf> =
            self.os.iter().filter(|(_, entry)| root.is_none_or(|root| is_within(root, &entry.path))).map(|(key, _)| key.clone()).collect();
        for key in under {
            let Some(entry) = self.os.get_mut(&key) else { continue };
            entry.coverage = None;
            entry.all_coverage = None;
            if let Some(was) = entry.give_up() {
                self.close(&was);
            }
        }
        self.watcher.as_mut().map_or(Ok(()), Backend::settle)
    }

    /// Opens again the OS watches under `root` that no other hold covers; the ids of the watches they serve.
    fn reopen_under(&mut self, root: &Path) -> Vec<String> {
        let paths: Vec<PathBuf> = self.os.values().map(|entry| entry.path.clone()).filter(|path| is_within(root, path) && !held(path)).collect();
        for path in &paths {
            // One the mutation left missing stays closed; its watches are told all the same.
            let _ = self.apply(path);
        }
        let reopened: Vec<PathBuf> = paths.iter().map(|path| comparable(path)).collect();
        self.subs
            .iter()
            .filter(|(_, sub)| std::iter::once(&sub.path).chain(&sub.git_dirs).any(|path| reopened.contains(&comparable(path))))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn add_os(&mut self, path: &Path, recursive: bool) -> WsResult<()> {
        let entry = self.os.entry(comparable(path)).or_insert_with(|| OsPath { path: path.to_path_buf(), real: path.to_path_buf(), ..OsPath::default() });
        let before = (entry.recursive_refs > 0, entry.direct_refs + entry.recursive_refs > 0);
        let uncovered = entry.coverage.is_none();
        if recursive {
            entry.recursive_refs += 1
        } else {
            entry.direct_refs += 1
        }
        let after = (entry.recursive_refs > 0, true);
        if (before != after || uncovered)
            && let Err(error) = self.apply(path)
        {
            self.remove_os(path, recursive);
            return Err(error);
        }
        Ok(())
    }

    /// A reported path in every form the watches are compared in: first as the backend named it, then with each registered root it
    /// is under replaced by that root's resolved form ([`OsPath::real`]). A backend names a file under one spelling of its folder
    /// only: inotify keeps one path per directory (the one registered last), macOS names the resolved one. The roots were resolved
    /// when their watches opened, so nothing is read from the disk here (a held root admits no handle).
    fn forms(&self, path: &Path) -> Vec<PathBuf> {
        let mut forms = vec![path.to_path_buf()];
        forms.extend(self.os.values().filter_map(|entry| Some(joined(&entry.real, &below(&entry.path, path)?))));
        forms
    }

    /// The path whose `forms` ([`Self::forms`]) these are, as the watch registered at `registered` names it: as the backend named it
    /// when that is the watch's own spelling, else the form under the watch's resolved root, moved to the registered one. `None`
    /// when no form is under the watch.
    fn spelled(&self, registered: &Path, forms: &[PathBuf]) -> Option<PathBuf> {
        if let Some(named) = forms.first().filter(|named| is_within(registered, named)) {
            return Some(named.clone());
        }
        let real = &self.os.get(&comparable(registered))?.real;
        forms.iter().find_map(|form| below(real, form)).map(|rest| joined(registered, &rest))
    }

    fn remove_os(&mut self, path: &Path, recursive: bool) {
        let key = comparable(path);
        let Some(entry) = self.os.get_mut(&key) else { return };
        let registered = entry.path.clone();
        let was_recursive = entry.recursive_refs > 0;
        if recursive {
            entry.recursive_refs = entry.recursive_refs.saturating_sub(1)
        } else {
            entry.direct_refs = entry.direct_refs.saturating_sub(1)
        }
        let empty = entry.recursive_refs + entry.direct_refs == 0;
        let still_recursive = entry.recursive_refs > 0;
        if empty {
            self.ignore_filters.remove(&key);
            if let Some(was) = self.os.remove(&key).and_then(|mut entry| entry.give_up()) {
                self.close(&was);
            }
        } else if was_recursive != still_recursive {
            let _ = self.apply(&registered);
        }
    }
}

impl FolderWatcher {
    pub fn new(sink: Arc<dyn ChangeSink>) -> WsResult<Self> {
        Self::build(sink, true, Some(LivenessConfig::default()))
    }

    /// Creates a watcher with custom liveness canary and degraded polling intervals.
    pub fn new_with_liveness(sink: Arc<dyn ChangeSink>, liveness: LivenessConfig) -> WsResult<Self> {
        Self::build(sink, true, Some(liveness))
    }

    /// A watcher whose backend opens nothing and records what it is asked ([`Backend::Recorded`]): it sees only the events a
    /// test queues (`queue_test_change`).
    #[cfg(test)]
    pub(crate) fn without_backend(sink: Arc<dyn ChangeSink>) -> Self {
        Self::build(sink, false, None).expect("a watcher without a backend starts")
    }

    /// A test watcher whose backend records watches and drops all OS events, with liveness probing active so degraded
    /// polling and canary cleanup can be tested end-to-end without waiting on OS event failure.
    #[cfg(test)]
    pub(crate) fn without_backend_with_liveness(sink: Arc<dyn ChangeSink>, liveness: LivenessConfig) -> Self {
        Self::build(sink, false, Some(liveness)).expect("a test watcher with liveness starts")
    }

    /// Current backend liveness health (`Healthy`, `Probing`, or `DegradedPolling`).
    pub fn health(&self) -> WatcherHealth {
        WatcherHealth::from_u8(self.health.load(Ordering::SeqCst))
    }

    /// Injects a synthetic canary observation on the worker channel (test-only recovery verification).
    #[cfg(test)]
    fn inject_canary_observed(&self, seq: Option<u64>) {
        let _ = self.stop.send(Message::CanaryObserved(seq));
    }

    /// How many degraded-poll snapshot seeds the worker has completed (test-only synchronization).
    #[cfg(test)]
    fn degraded_seed_count(&self) -> usize {
        self.lock().degraded_seeds.load(Ordering::SeqCst)
    }

    /// Returns the private canary directory path when canary probing is enabled (test-only leak verification).
    #[cfg(test)]
    fn canary_dir_path(&self) -> Option<PathBuf> {
        self.canary.as_ref().map(|c| c.lock().unwrap_or_else(PoisonError::into_inner).path.clone())
    }

    /// What the recording backend of [`Self::without_backend`] was asked so far.
    #[cfg(test)]
    fn asked(&self) -> Vec<Asked> {
        match &self.lock().watcher {
            Some(Backend::Recorded(asked)) => asked.clone(),
            _ => Vec::new(),
        }
    }

    fn build(sink: Arc<dyn ChangeSink>, backend: bool, liveness: Option<LivenessConfig>) -> WsResult<Self> {
        let (tx, rx) = unbounded::<Message>();
        let callback_tx = tx.clone();
        let pending = Arc::new(AtomicUsize::new(0));
        let callback_pending = pending.clone();
        let health = Arc::new(AtomicU8::new(WatcherHealth::Healthy as u8));
        let canary = liveness.and_then(|_| CanaryDir::create().ok()).map(|dir| Arc::new(Mutex::new(dir)));
        let canary_roots = canary.as_ref().map(|dir| {
            let guard = dir.lock().unwrap_or_else(PoisonError::into_inner);
            (guard.path.clone(), guard.resolved.clone())
        });
        let mut canary_watch_path = None;
        let watcher = if backend {
            let callback_roots = canary_roots.clone();
            let mut os_watcher = notify::recommended_watcher(move |event| {
                enqueue_event_with_canary(&callback_tx, &callback_pending, callback_roots.as_ref(), event);
            })
            .map_err(|e| WsError::new(Reason::Io, format!("Cannot start the file watcher: {e}")))?;
            if let Some((raw_canary, _)) = &canary_roots
                && os_watcher.watch(raw_canary, RecursiveMode::NonRecursive).is_ok()
            {
                canary_watch_path = Some(raw_canary.clone());
            }
            Backend::Os(os_watcher)
        } else {
            #[cfg(test)]
            {
                Backend::Recorded(Vec::new())
            }
            #[cfg(not(test))]
            unreachable!("only a test builds a watcher without the OS backend")
        };
        let effective_liveness = if backend && canary_watch_path.is_none() { None } else { liveness.map(LivenessConfig::sanitized) };
        let state = Arc::new(Mutex::new(State {
            watcher: Some(watcher),
            subs: HashMap::new(),
            os: HashMap::new(),
            ignore_filters: HashMap::new(),
            registry: crate::watch::WatchRegistry::default(),
            sink: sink.clone(),
            canary_watch_path,
            #[cfg(test)]
            degraded_seeds: AtomicUsize::new(0),
        }));
        WATCHERS.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::downgrade(&state));
        let worker_state = state.clone();
        let worker_health = health.clone();
        let worker_canary = canary.clone();
        std::thread::Builder::new()
            .name("easyhub-fs-watcher".into())
            .spawn(move || run(rx, worker_state, sink, effective_liveness, worker_canary, worker_health))
            .map_err(|e| WsError::new(Reason::Io, e.to_string()))?;
        Ok(Self { state, stop: tx, pending, health, canary })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("watcher state")
    }

    /// Attaches `id` to `path`. Consumers of one `(path, recursive)` share one OS watch. Its events are pushed after the standard
    /// [`BATCH_WINDOW_MS`] window.
    pub fn watch(&self, id: &str, path: &Path, recursive: bool) -> WsResult<()> {
        self.watch_windowed(id, path, recursive, BATCH_WINDOW_MS)
    }

    /// [`Self::watch`] with this watch's own batch window: its events are pushed `window_ms` after the first of a burst. The window is
    /// the watch's alone; every other watch keeps its own, and consumers of one OS watch share the events, not the timing.
    pub fn watch_windowed(&self, id: &str, path: &Path, recursive: bool, window_ms: u64) -> WsResult<()> {
        let mut state = self.lock();
        if state.subs.contains_key(id) {
            return Err(WsError::invalid("Watch id is already in use."));
        }
        let git_dirs = if recursive { git_dirs_of(path) } else { Vec::new() };
        state.registry.add(path, recursive);
        state.add_os(path, recursive).inspect_err(|_| {
            state.registry.remove(path, recursive);
        })?;
        for git in git_dirs.iter().filter(|g| !is_within(path, g)) {
            // A git dir that cannot be watched only loses its own events.
            let _ = state.add_os(git, true);
        }
        let was_empty = state.subs.is_empty();
        state.subs.insert(id.to_owned(), Sub { path: path.to_path_buf(), recursive, git_dirs, window_ms });
        drop(state);
        if was_empty {
            let _ = self.stop.send(Message::Wake);
        }
        Ok(())
    }

    pub fn unwatch(&self, id: &str) {
        let mut state = self.lock();
        let Some(sub) = state.subs.remove(id) else { return };
        state.registry.remove(&sub.path, sub.recursive);
        state.remove_os(&sub.path, sub.recursive);
        for git in sub.git_dirs.iter().filter(|g| !is_within(&sub.path, g)) {
            state.remove_os(git, true);
        }
    }

    /// Synchronously unwatches every subscription (file, HEAD/git, and search index) under `root`
    /// and settles the OS watcher backend so project directories are not held open/locked.
    pub fn release_under(&self, root: &Path) -> WsResult<Vec<String>> {
        let resolved_root = crate::pathguard::resolved(&Unlaned, root);
        let matches_root = |candidate: &Path| is_within(root, candidate) || is_within(&resolved_root, candidate);
        let mut state = self.lock();
        let doomed: Vec<String> =
            state.subs.iter().filter(|(_, sub)| matches_root(&sub.path) || sub.git_dirs.iter().any(|g| matches_root(g))).map(|(id, _)| id.clone()).collect();
        for id in &doomed {
            if let Some(sub) = state.subs.remove(id) {
                state.registry.remove(&sub.path, sub.recursive);
                state.remove_os(&sub.path, sub.recursive);
                for git in sub.git_dirs.iter().filter(|g| !is_within(&sub.path, g)) {
                    state.remove_os(git, true);
                }
            }
        }
        state.close_under(Some(root))?;
        if comparable(&resolved_root) != comparable(root) {
            state.close_under(Some(&resolved_root))?;
        }
        Ok(doomed)
    }

    /// The current root revision under uninterrupted recursive coverage, shared
    /// by all subscribers. `None` means the registration cannot validate a cache.
    #[cfg(test)]
    pub(crate) fn coverage(&self, id: &str) -> Option<Arc<()>> {
        self.coverage_for(id, false)
    }

    /// Coverage token for search index freshness: when `include_ignored` is `false`, untracked
    /// gitignored build/dependency churn does not drop the file index; when `true`, all changes
    /// invalidate it.
    pub(crate) fn coverage_for(&self, id: &str, include_ignored: bool) -> Option<Arc<()>> {
        if self.health() == WatcherHealth::DegradedPolling {
            return None;
        }
        let state = self.lock();
        if self.pending.load(Ordering::SeqCst) != 0 {
            return None;
        }
        let sub = state.subs.get(id).filter(|sub| sub.recursive)?;
        let entry = state.os.get(&comparable(&sub.path))?;
        if include_ignored { entry.all_coverage.clone() } else { entry.coverage.clone() }
    }

    /// A cache can borrow an existing recursive watch, but not a direct watch
    /// or a registration whose backend has lost coverage.
    pub fn recursive_revision(&self, path: &Path) -> Option<Arc<()>> {
        if self.health() == WatcherHealth::DegradedPolling {
            return None;
        }
        let state = self.lock();
        if self.pending.load(Ordering::SeqCst) != 0 {
            return None;
        }
        state
            .subs
            .values()
            .filter(|sub| sub.recursive && is_within(&sub.path, path))
            .filter_map(|sub| {
                let revision = state.os.get(&comparable(&sub.path))?.coverage.as_ref()?;
                let git_covered = sub
                    .git_dirs
                    .iter()
                    .filter(|dir| !is_within(&sub.path, dir))
                    .all(|dir| state.os.get(&comparable(dir)).is_some_and(|watch| watch.recursive_refs > 0 && watch.coverage.is_some()));
                git_covered.then_some((sub.path.components().count(), revision))
            })
            .min_by_key(|(depth, _)| *depth)
            .map(|(_, revision)| revision.clone())
    }

    /// Live OS watches (shared ones counted once).
    pub fn open_watches(&self) -> usize {
        self.lock().os.len()
    }

    /// The batch window watch `id` was registered with; `None` for an id not watched.
    #[cfg(feature = "count-jobs")]
    pub fn window_of(&self, id: &str) -> Option<u64> {
        self.lock().subs.get(id).map(|sub| sub.window_ms)
    }
}

impl Drop for FolderWatcher {
    fn drop(&mut self) {
        let _ = self.stop.send(Message::Stop);
        if let Some(canary) = &self.canary {
            canary.lock().unwrap_or_else(PoisonError::into_inner).clear_probe();
        }
        let mut state = self.lock();
        if let Some(canary_path) = state.canary_watch_path.take()
            && let Some(watcher) = state.watcher.as_mut()
        {
            watcher.unwatch(&canary_path);
        }
        // Closed before the backend goes: its own stop closes them later, on its thread (see `hold_root`).
        // Nothing is left to do for a backend that did not answer.
        let _ = state.close_under(None);
        state.watcher = None;
    }
}

type Pending = HashMap<(String, ChangeKind), BTreeSet<String>>;

struct RouteMatch {
    id: String,
    sub_path: PathBuf,
    recursive: bool,
    git_dirs: Vec<PathBuf>,
    path: PathBuf,
    in_git: Option<PathBuf>,
}

fn route(state: &mut State, event: &notify::Event, pending: &mut Pending) {
    let base_kind = classify(&event.kind);
    if matches!(event.kind, EventKind::Access(_)) {
        return;
    }
    let mut changed_roots = BTreeSet::new();
    let mut ignored_churn_roots = BTreeSet::new();
    for reported in &event.paths {
        // Matched by resolved root, whatever spelling the backend named the file in; each watch takes it in its own spelling: two
        // watches may name one folder through different links.
        let forms = state.forms(reported);
        if forms.iter().any(|p| crate::gitignore_filter::invalidates_ignore_cache(p)) {
            let affected_roots: Vec<PathBuf> = state
                .subs
                .values()
                .filter(|sub| state.spelled(&sub.path, &forms).is_some() || sub.git_dirs.iter().any(|g| state.spelled(g, &forms).is_some()))
                .map(|sub| comparable(&sub.path))
                .collect();
            for root_key in affected_roots {
                state.ignore_filters.remove(&root_key);
            }
        }
        // Snapshot matching subscriptions to allow mutating `state.ignore_filters` cleanly.
        let matches: Vec<RouteMatch> = state
            .subs
            .iter()
            .filter_map(|(id, sub)| {
                let in_folder = state.spelled(&sub.path, &forms);
                let in_git = in_folder
                    .as_ref()
                    .and_then(|path| sub.git_dirs.iter().find(|g| is_within(g, path)).map(|g| (g.clone(), path.clone())))
                    .or_else(|| sub.git_dirs.iter().find_map(|g| state.spelled(g, &forms).map(|path| (g.clone(), path))));
                let (path, in_git) = match (in_git, in_folder) {
                    (Some((git, path)), _) => (path, Some(git)),
                    (None, Some(path)) => (path, None),
                    (None, None) => return None,
                };
                Some(RouteMatch { id: id.clone(), sub_path: sub.path.clone(), recursive: sub.recursive, git_dirs: sub.git_dirs.clone(), path, in_git })
            })
            .collect();
        for RouteMatch { id, sub_path, recursive, git_dirs, path, in_git } in matches {
            let root_key = comparable(&sub_path);
            let kind = if let Some(git) = in_git {
                if recursive {
                    changed_roots.insert(root_key);
                }
                let relative = path.strip_prefix(&git).unwrap_or(Path::new(""));
                if !git_event_delivered(relative) {
                    continue;
                }
                ChangeKind::Git
            } else if recursive {
                let filter = state.ignore_filters.entry(root_key.clone()).or_insert_with(|| crate::gitignore_filter::IgnoreFilter::load(&sub_path, &git_dirs));
                if filter.as_ref().is_some_and(|f| f.should_suppress(&path)) {
                    // Untracked gitignored build/dependency churn: keep default search index intact
                    // and avoid emitting watcher events that would trigger git-status rescans.
                    ignored_churn_roots.insert(root_key);
                    continue;
                }
                changed_roots.insert(root_key);
                base_kind
            } else if path.parent().is_some_and(|p| comparable(p) == root_key) || comparable(&path) == root_key {
                base_kind
            } else {
                continue;
            };
            pending.entry((id, kind)).or_default().insert(path.to_string_lossy().into_owned());
        }
    }
    // Search freshness follows the OS root, not the subscriber that owned a
    // queued batch. The subscriber can disappear before that batch is pushed.
    for root in &changed_roots {
        if let Some(path) = state.os.get_mut(root) {
            if path.coverage.is_some() {
                path.coverage = Some(Arc::new(()));
            }
            if path.all_coverage.is_some() {
                path.all_coverage = Some(Arc::new(()));
            }
        }
    }
    for root in ignored_churn_roots {
        if !changed_roots.contains(&root)
            && let Some(path) = state.os.get_mut(&root)
            && path.all_coverage.is_some()
        {
            path.all_coverage = Some(Arc::new(()));
        }
    }
}

type Batch = Vec<((String, ChangeKind), BTreeSet<String>)>;

/// The fixed trailing window of each watch: the first event of a burst for a watch fixes that watch's deadline (its own
/// `window_ms`), later events join the same batch without moving it. Time is an argument, so the window is testable without a
/// clock.
#[derive(Default)]
struct Batcher {
    pending: Pending,
    flush_at: HashMap<String, Instant>,
}

impl Batcher {
    fn event(&mut self, state: &mut State, event: &notify::Event, now: Instant) {
        if event.need_rescan() {
            // A pathless event can conceal loss of the watch itself.
            self.lost(state, now);
            return;
        }
        if matches!(classify(&event.kind), ChangeKind::Removed | ChangeKind::Renamed) {
            let affected: Vec<PathBuf> = event.paths.iter().flat_map(|path| state.forms(path)).collect();
            for (root, path) in &mut state.os {
                if affected.iter().any(|affected| is_within(affected, root) || is_within(affected, &path.real)) {
                    path.coverage = None;
                    path.all_coverage = None;
                }
            }
        }
        route(state, event, &mut self.pending);
        self.arm(state, now);
    }

    /// Fixes the deadline of every watch that has events collected and none yet.
    fn arm(&mut self, state: &State, now: Instant) {
        for (id, _) in self.pending.keys() {
            if !self.flush_at.contains_key(id) {
                let window_ms = state.subs.get(id).map_or(BATCH_WINDOW_MS, |sub| sub.window_ms);
                self.flush_at.insert(id.clone(), now + Duration::from_millis(window_ms));
            }
        }
    }

    fn overflow(&mut self, state: &State, now: Instant) {
        for id in state.subs.keys() {
            self.pending.entry((id.clone(), ChangeKind::Overflow)).or_default();
        }
        self.arm(state, now);
    }

    /// A backend error cannot establish which registrations still cover their roots.
    fn lost(&mut self, state: &mut State, now: Instant) {
        for path in state.os.values_mut() {
            path.coverage = None;
            path.all_coverage = None;
        }
        self.overflow(state, now);
    }

    /// The earliest deadline of a watch with events collected.
    fn deadline(&self) -> Option<Instant> {
        self.flush_at.values().min().copied()
    }

    /// The batches of the watches whose deadline has come; the others keep collecting.
    fn flush(&mut self, now: Instant) -> Batch {
        let due: Vec<String> = self.flush_at.iter().filter(|(_, at)| **at <= now).map(|(id, _)| id.clone()).collect();
        for id in &due {
            self.flush_at.remove(id);
        }
        let keys: Vec<(String, ChangeKind)> = self.pending.keys().filter(|(id, _)| due.contains(id)).cloned().collect();
        let mut batch: Batch = keys.into_iter().filter_map(|key| self.pending.remove(&key).map(|paths| (key, paths))).collect();
        batch.sort_by(|a, b| a.0.cmp(&b.0));
        batch
    }

    fn enqueue_polled(&mut self, state: &State, watch_id: &str, kind: ChangeKind, paths: Vec<String>, now: Instant) {
        let entry = self.pending.entry((watch_id.to_owned(), kind)).or_default();
        for path in paths {
            entry.insert(path);
        }
        self.arm(state, now);
    }
}

/// Private scratch directory holding at most one ephemeral canary file for OS backend liveness probing.
/// Dropped cleanly when the watcher ends so user workspaces are never touched and temp files never leak.
struct CanaryDir {
    path: PathBuf,
    resolved: PathBuf,
    active_file: Option<PathBuf>,
}

impl CanaryDir {
    fn create() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("easyhub-watch-canary-{}", uuid::Uuid::new_v4().simple()));
        easyhub_fsio::create_dir_all(&Unlaned, &path)?;
        let resolved = crate::pathguard::resolved(&Unlaned, &path);
        Ok(Self { path, resolved, active_file: None })
    }

    fn write_probe(&mut self, seq: u64) -> std::io::Result<PathBuf> {
        self.clear_probe();
        let file = self.path.join(format!("{CANARY_FILE_PREFIX}{seq}"));
        easyhub_fsio::write(&Unlaned, &file, b"1")?;
        self.active_file = Some(file.clone());
        Ok(file)
    }

    fn clear_probe(&mut self) {
        if let Some(file) = self.active_file.take() {
            let _ = easyhub_fsio::remove_file(&Unlaned, &file);
        }
    }
}

impl Drop for CanaryDir {
    fn drop(&mut self) {
        self.clear_probe();
        let _ = easyhub_fsio::remove_dir_all(&Unlaned, &self.path);
    }
}

/// Signal proving the OS notification backend delivered an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AliveSignal {
    /// Canary directory event, optionally carrying the exact probe sequence parsed from the filename.
    Canary(Option<u64>),
    /// Ordinary non-canary workspace event delivered by the OS backend.
    WorkspaceEvent,
}

/// Explicit FSM for backend liveness probing and automatic degraded polling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LivenessPhase {
    Idle,
    Healthy { next_probe_at: Instant, consecutive_failures: u32 },
    Probing { probe_seq: u64, deadline: Instant, consecutive_failures: u32 },
    DegradedPolling { next_poll_at: Instant, next_probe_at: Instant, active_probe: Option<(u64, Instant)>, consecutive_recoveries: u32 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LivenessTick {
    write_probe: Option<u64>,
    clear_probe: bool,
    entered_degraded: bool,
    run_poll: bool,
    recovered: bool,
}

struct LivenessController {
    config: LivenessConfig,
    phase: LivenessPhase,
    next_probe_seq: u64,
}

impl LivenessController {
    fn new(config: LivenessConfig) -> Self {
        Self { config: config.sanitized(), phase: LivenessPhase::Idle, next_probe_seq: 0 }
    }

    fn alloc_seq(&mut self) -> u64 {
        self.next_probe_seq = self.next_probe_seq.wrapping_add(1).max(1);
        self.next_probe_seq
    }

    fn health(&self) -> WatcherHealth {
        match self.phase {
            LivenessPhase::Idle | LivenessPhase::Healthy { .. } => WatcherHealth::Healthy,
            LivenessPhase::Probing { .. } => WatcherHealth::Probing,
            LivenessPhase::DegradedPolling { .. } => WatcherHealth::DegradedPolling,
        }
    }

    fn sync_active(&mut self, has_watches: bool, now: Instant) -> LivenessTick {
        let mut tick = LivenessTick::default();
        if !has_watches {
            if !matches!(self.phase, LivenessPhase::Idle) {
                tick.clear_probe = true;
                self.phase = LivenessPhase::Idle;
            }
            return tick;
        }
        if matches!(self.phase, LivenessPhase::Idle) {
            self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: 0 };
        }
        tick
    }

    fn next_deadline(&self) -> Option<Instant> {
        match self.phase {
            LivenessPhase::Idle => None,
            LivenessPhase::Healthy { next_probe_at, .. } => Some(next_probe_at),
            LivenessPhase::Probing { deadline, .. } => Some(deadline),
            LivenessPhase::DegradedPolling { next_poll_at, next_probe_at, active_probe, .. } => {
                let probe_at = active_probe.map_or(next_probe_at, |(_, deadline)| deadline);
                Some(next_poll_at.min(probe_at))
            }
        }
    }

    fn on_backend_alive(&mut self, now: Instant, signal: AliveSignal) -> LivenessTick {
        let mut tick = LivenessTick::default();
        match (self.phase, signal) {
            (LivenessPhase::Idle, _) => {}
            // Late/duplicate canary events after a probe already finished must not shift timers.
            (LivenessPhase::Healthy { .. }, AliveSignal::Canary(_)) => {}
            (LivenessPhase::Healthy { .. }, AliveSignal::WorkspaceEvent) => {
                self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: 0 };
            }
            (LivenessPhase::Probing { probe_seq, .. }, AliveSignal::Canary(seen)) => {
                if seen.is_none_or(|seq| seq == probe_seq) {
                    tick.clear_probe = true;
                    self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: 0 };
                }
            }
            (LivenessPhase::Probing { .. }, AliveSignal::WorkspaceEvent) => {
                tick.clear_probe = true;
                self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: 0 };
            }
            // During degraded polling, canary events only advance recovery when they answer an in-flight probe (at most once per probe).
            (LivenessPhase::DegradedPolling { active_probe: None, .. }, AliveSignal::Canary(_)) => {}
            (LivenessPhase::DegradedPolling { next_poll_at, active_probe: Some((probe_seq, _)), consecutive_recoveries, .. }, AliveSignal::Canary(seen)) => {
                if seen.is_none_or(|seq| seq == probe_seq) {
                    tick.clear_probe = true;
                    let recoveries = consecutive_recoveries.saturating_add(1);
                    if recoveries >= self.config.successes_to_recover {
                        self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: 0 };
                        tick.recovered = true;
                    } else {
                        self.phase = LivenessPhase::DegradedPolling {
                            next_poll_at,
                            next_probe_at: now + self.config.probe_interval,
                            active_probe: None,
                            consecutive_recoveries: recoveries,
                        };
                    }
                }
            }
            (LivenessPhase::DegradedPolling { next_poll_at, active_probe, consecutive_recoveries, .. }, AliveSignal::WorkspaceEvent) => {
                if active_probe.is_some() {
                    tick.clear_probe = true;
                }
                let recoveries = consecutive_recoveries.saturating_add(1);
                if recoveries >= self.config.successes_to_recover {
                    self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: 0 };
                    tick.recovered = true;
                } else {
                    self.phase = LivenessPhase::DegradedPolling {
                        next_poll_at,
                        next_probe_at: now + self.config.probe_interval,
                        active_probe: None,
                        consecutive_recoveries: recoveries,
                    };
                }
            }
        }
        tick
    }

    fn tick(&mut self, now: Instant) -> LivenessTick {
        let mut out = LivenessTick::default();
        match self.phase {
            LivenessPhase::Idle => {}
            LivenessPhase::Healthy { next_probe_at, consecutive_failures } => {
                if now >= next_probe_at {
                    let seq = self.alloc_seq();
                    self.phase = LivenessPhase::Probing { probe_seq: seq, deadline: now + self.config.probe_timeout, consecutive_failures };
                    out.write_probe = Some(seq);
                }
            }
            LivenessPhase::Probing { deadline, consecutive_failures, .. } => {
                if now >= deadline {
                    out.clear_probe = true;
                    let failures = consecutive_failures.saturating_add(1);
                    if failures >= self.config.failures_to_degrade {
                        self.phase = LivenessPhase::DegradedPolling {
                            next_poll_at: now + self.config.poll_interval,
                            next_probe_at: now + self.config.probe_interval,
                            active_probe: None,
                            consecutive_recoveries: 0,
                        };
                        out.entered_degraded = true;
                    } else {
                        self.phase = LivenessPhase::Healthy { next_probe_at: now + self.config.probe_interval, consecutive_failures: failures };
                    }
                }
            }
            LivenessPhase::DegradedPolling { mut next_poll_at, mut next_probe_at, mut active_probe, mut consecutive_recoveries } => {
                if active_probe.is_some_and(|(_, deadline)| now >= deadline) {
                    out.clear_probe = true;
                    active_probe = None;
                    consecutive_recoveries = 0;
                    next_probe_at = now + self.config.probe_interval;
                }
                if active_probe.is_none() && now >= next_probe_at {
                    let seq = self.alloc_seq();
                    active_probe = Some((seq, now + self.config.probe_timeout));
                    out.write_probe = Some(seq);
                }
                if now >= next_poll_at {
                    next_poll_at = now + self.config.poll_interval;
                    out.run_poll = true;
                }
                self.phase = LivenessPhase::DegradedPolling { next_poll_at, next_probe_at, active_probe, consecutive_recoveries };
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EntryStamp {
    is_dir: bool,
    len: u64,
    modified: Option<SystemTime>,
}

struct ScanResult {
    entries: BTreeMap<PathBuf, EntryStamp>,
    truncated: bool,
}

fn scan_watch(sub: &Sub) -> ScanResult {
    let mut entries = BTreeMap::new();
    let mut truncated = false;
    scan_tree(&sub.path, sub.recursive, None, 0, &mut entries, &mut truncated);
    for git in sub.git_dirs.iter().filter(|g| !is_within(&sub.path, g)) {
        if truncated {
            break;
        }
        scan_tree(git, true, Some(git.as_path()), 0, &mut entries, &mut truncated);
    }
    ScanResult { entries, truncated }
}

fn scan_tree(dir: &Path, recursive: bool, git_root: Option<&Path>, depth: usize, out: &mut BTreeMap<PathBuf, EntryStamp>, truncated: &mut bool) {
    if depth > MAX_POLL_DEPTH {
        *truncated = true;
        return;
    }
    let Ok(read_dir) = easyhub_fsio::read_dir(&Unlaned, dir) else { return };
    for entry in read_dir {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if let Some(root) = git_root {
            let relative = path.strip_prefix(root).unwrap_or(Path::new(""));
            if !git_event_delivered(relative) {
                continue;
            }
        }
        let Ok(meta) = easyhub_fsio::symlink_metadata(&Unlaned, &path) else { continue };
        if out.len() >= MAX_POLL_ENTRIES_PER_WATCH {
            *truncated = true;
            return;
        }
        let is_dir = meta.is_dir();
        let stamp = EntryStamp { is_dir, len: meta.len(), modified: meta.modified().ok() };
        out.insert(path.clone(), stamp);
        if recursive && is_dir && !meta.file_type().is_symlink() {
            let nested_git = git_root.or_else(|| (path.file_name().is_some_and(|n| n == ".git")).then_some(path.as_path()));
            scan_tree(&path, true, nested_git, depth + 1, out, truncated);
            if *truncated {
                return;
            }
        }
    }
}

struct PolledWatch {
    id: String,
    modified: Vec<String>,
    removed: Vec<String>,
    git: Vec<String>,
    truncated: bool,
}

#[derive(Default)]
struct PollState {
    snapshots: HashMap<String, BTreeMap<PathBuf, EntryStamp>>,
}

impl PollState {
    fn clear(&mut self) {
        self.snapshots.clear();
    }

    /// Seeds poll snapshots outside `state.lock()`, skipping any root currently covered by a `RootHold`.
    fn seed_subs(&mut self, subs: &[(String, Sub)]) {
        self.snapshots.clear();
        for (id, sub) in subs {
            if held(&sub.path) {
                continue;
            }
            let scanned = scan_watch(sub);
            self.snapshots.insert(id.clone(), scanned.entries);
        }
    }

    /// Scans registered watches outside `state.lock()`, skipping any root covered by an active `RootHold`.
    fn poll_subs(&mut self, subs: &[(String, Sub)]) -> Vec<PolledWatch> {
        let active_ids: BTreeSet<&str> = subs.iter().map(|(id, _)| id.as_str()).collect();
        self.snapshots.retain(|id, _| active_ids.contains(id.as_str()));
        let mut results = Vec::new();
        for (id, sub) in subs {
            if held(&sub.path) {
                continue;
            }
            let scanned = scan_watch(sub);
            let Some(previous) = self.snapshots.insert(id.clone(), scanned.entries.clone()) else {
                continue;
            };
            let mut modified = Vec::new();
            let mut removed = Vec::new();
            let mut git = Vec::new();
            let is_git_path = |path: &Path| {
                sub.git_dirs.iter().any(|g| is_within(g, path))
                    || path.strip_prefix(&sub.path).ok().is_some_and(|rel| rel.components().next().is_some_and(|c| c.as_os_str() == ".git"))
            };
            for (path, stamp) in &scanned.entries {
                if previous.get(path) != Some(stamp) {
                    let rendered = path.to_string_lossy().into_owned();
                    if is_git_path(path) {
                        git.push(rendered);
                    } else {
                        modified.push(rendered);
                    }
                }
            }
            for path in previous.keys() {
                if !scanned.entries.contains_key(path) {
                    let rendered = path.to_string_lossy().into_owned();
                    if is_git_path(path) {
                        git.push(rendered);
                    } else {
                        removed.push(rendered);
                    }
                }
            }
            if !modified.is_empty() || !removed.is_empty() || !git.is_empty() || scanned.truncated {
                results.push(PolledWatch { id: id.clone(), modified, removed, git, truncated: scanned.truncated });
            }
        }
        results
    }
}

#[cfg(test)]
pub(crate) fn queue_test_change(watcher: &FolderWatcher, path: PathBuf) {
    let event = notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path);
    let mut batcher = Batcher::default();
    batcher.event(&mut watcher.lock(), &event, Instant::now());
    // Deliberately do not deliver the batch: search freshness must not depend on it.
}

fn apply_liveness_tick(
    tick: LivenessTick,
    canary: &Option<Arc<Mutex<CanaryDir>>>,
    state: &Arc<Mutex<State>>,
    poll_state: &mut PollState,
    batcher: &mut Batcher,
    now: Instant,
) {
    if tick.clear_probe
        && let Some(canary) = canary
    {
        canary.lock().unwrap_or_else(PoisonError::into_inner).clear_probe();
    }
    if tick.entered_degraded {
        let subs: Vec<(String, Sub)> = {
            let mut guard = state.lock().expect("watcher state");
            for os in guard.os.values_mut() {
                os.coverage = None;
            }
            guard.subs.iter().map(|(id, sub)| (id.clone(), sub.clone())).collect()
        };
        poll_state.seed_subs(&subs);
        #[cfg(test)]
        state.lock().expect("watcher state").degraded_seeds.fetch_add(1, Ordering::SeqCst);
    }
    if tick.recovered {
        poll_state.clear();
        let candidates: Vec<(PathBuf, PathBuf)> = {
            let guard = state.lock().expect("watcher state");
            guard.os.iter().filter(|(_, os)| os.given.is_some() && !held(&os.path)).map(|(key, os)| (key.clone(), os.path.clone())).collect()
        };
        let live_keys: BTreeSet<PathBuf> =
            candidates.into_iter().filter(|(_, path)| !held(path) && easyhub_fsio::metadata(&Unlaned, path).is_ok()).map(|(key, _)| key).collect();
        let mut guard = state.lock().expect("watcher state");
        for (key, os) in &mut guard.os {
            if live_keys.contains(key) && os.given.is_some() && !held(&os.path) {
                os.coverage = Some(Arc::new(()));
            }
        }
        batcher.overflow(&guard, now);
    }
    if tick.run_poll {
        let subs: Vec<(String, Sub)> = {
            let guard = state.lock().expect("watcher state");
            guard.subs.iter().map(|(id, sub)| (id.clone(), sub.clone())).collect()
        };
        let polled = poll_state.poll_subs(&subs);
        if !polled.is_empty() {
            let guard = state.lock().expect("watcher state");
            for item in polled {
                if !guard.subs.contains_key(&item.id) {
                    continue;
                }
                if !item.modified.is_empty() {
                    batcher.enqueue_polled(&guard, &item.id, ChangeKind::Modified, item.modified, now);
                }
                if !item.removed.is_empty() {
                    batcher.enqueue_polled(&guard, &item.id, ChangeKind::Removed, item.removed, now);
                }
                if !item.git.is_empty() {
                    batcher.enqueue_polled(&guard, &item.id, ChangeKind::Git, item.git, now);
                }
                if item.truncated {
                    batcher.enqueue_polled(&guard, &item.id, ChangeKind::Overflow, Vec::new(), now);
                }
            }
        }
    }
    if let Some(seq) = tick.write_probe
        && let Some(canary) = canary
    {
        let _ = canary.lock().unwrap_or_else(PoisonError::into_inner).write_probe(seq);
    }
}

fn earliest_deadline(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn run(
    rx: Receiver<Message>,
    state: Arc<Mutex<State>>,
    sink: Arc<dyn ChangeSink>,
    liveness_config: Option<LivenessConfig>,
    canary: Option<Arc<Mutex<CanaryDir>>>,
    health: Arc<AtomicU8>,
) {
    let mut batcher = Batcher::default();
    let mut liveness = liveness_config.map(LivenessController::new);
    let mut poll_state = PollState::default();
    loop {
        if let Some(ctrl) = liveness.as_mut() {
            let has_watches = !state.lock().expect("watcher state").subs.is_empty();
            let now = Instant::now();
            let sync_tick = ctrl.sync_active(has_watches, now);
            health.store(ctrl.health() as u8, Ordering::SeqCst);
            apply_liveness_tick(sync_tick, &canary, &state, &mut poll_state, &mut batcher, now);
            if !has_watches {
                poll_state.clear();
            }
        }
        let next_wakeup = earliest_deadline(batcher.deadline(), liveness.as_ref().and_then(LivenessController::next_deadline));
        let message = match next_wakeup {
            Some(deadline) => match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
        };
        let now = Instant::now();
        match message {
            Some(Message::Stop) => {
                if let Some(canary) = &canary {
                    canary.lock().unwrap_or_else(PoisonError::into_inner).clear_probe();
                }
                return;
            }
            Some(Message::Wake) => {}
            Some(Message::CanaryObserved(seq)) => {
                if let Some(ctrl) = liveness.as_mut() {
                    let tick = ctrl.on_backend_alive(now, AliveSignal::Canary(seq));
                    health.store(ctrl.health() as u8, Ordering::SeqCst);
                    apply_liveness_tick(tick, &canary, &state, &mut poll_state, &mut batcher, now);
                }
            }
            Some(Message::Event(event, queued)) => {
                #[cfg(feature = "count-jobs")]
                if let Ok(event) = &event
                    && !matches!(event.kind, EventKind::Access(_))
                    && event.paths.iter().any(|named| awaited(named))
                {
                    WORKER_STEPS.lock().unwrap_or_else(PoisonError::into_inner).0.get_or_insert(now);
                }
                let is_ok = event.is_ok();
                {
                    let mut state_guard = state.lock().expect("watcher state");
                    match event {
                        Ok(event) => batcher.event(&mut state_guard, &event, now),
                        Err(_) => batcher.lost(&mut state_guard, now),
                    }
                }
                drop(queued);
                if is_ok && let Some(ctrl) = liveness.as_mut() {
                    let tick = ctrl.on_backend_alive(now, AliveSignal::WorkspaceEvent);
                    health.store(ctrl.health() as u8, Ordering::SeqCst);
                    apply_liveness_tick(tick, &canary, &state, &mut poll_state, &mut batcher, now);
                }
            }
            None => {}
        }
        if let Some(ctrl) = liveness.as_mut() {
            let tick = ctrl.tick(now);
            health.store(ctrl.health() as u8, Ordering::SeqCst);
            apply_liveness_tick(tick, &canary, &state, &mut poll_state, &mut batcher, now);
        }
        if batcher.deadline().is_some_and(|deadline| deadline <= now) {
            for ((id, kind), paths) in batcher.flush(now) {
                #[cfg(feature = "count-jobs")]
                if paths.iter().any(|named| awaited(Path::new(named))) {
                    WORKER_STEPS.lock().unwrap_or_else(PoisonError::into_inner).1.get_or_insert_with(Instant::now);
                }
                sink.changed(&id, paths.into_iter().collect(), kind);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The watcher limit (inotify's `max_user_watches`) is answered as Node words it: libuv's ENOSPC with Node's own text in place of
    /// "no space left on device" (`node:internal/fs/watchers` FSWatcher.prototype[kFSWatchStart], Node 22.20).
    #[test]
    fn a_watch_over_the_watcher_limit_says_what_node_says() {
        let dir = tempfile::tempdir().unwrap();
        let error = watch_failure(&notify::Error::new(notify::ErrorKind::MaxFilesWatch), dir.path());
        assert_eq!(error.reason, Reason::Coded("ENOSPC"));
        assert_eq!(error.message, format!("ENOSPC: System limit for number of file watchers reached, watch '{}'", dir.path().display()));
    }
    use std::sync::mpsc;

    struct Collect(Mutex<mpsc::Sender<(String, Vec<String>, ChangeKind)>>);
    impl ChangeSink for Collect {
        fn changed(&self, id: &str, paths: Vec<String>, kind: ChangeKind) {
            let _ = self.0.lock().unwrap().send((id.to_owned(), paths, kind));
        }
    }

    fn watcher() -> (FolderWatcher, mpsc::Receiver<(String, Vec<String>, ChangeKind)>) {
        let (tx, rx) = mpsc::channel();
        (FolderWatcher::new(Arc::new(Collect(Mutex::new(tx)))).unwrap(), rx)
    }

    #[test]
    fn burst_is_batched_covers_all_paths_and_shares_one_os_watch() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let (watcher, rx) = watcher();
        watcher.watch("w1", &root, true).unwrap();
        watcher.watch("w2", &root, true).unwrap();
        assert_eq!(watcher.open_watches(), 1);
        // Synthetic backend events and synthetic instants: the window is a function of the first
        // event's time alone, so no clock or OS timing is involved.
        let start = Instant::now();
        let mut batcher = Batcher::default();
        {
            let mut state = watcher.lock();
            for i in 0..200u32 {
                let event = notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(root.join(format!("f{i}.txt")));
                batcher.event(&mut state, &event, start + Duration::from_millis(u64::from(i)));
            }
        }
        assert_eq!(batcher.deadline(), Some(start + Duration::from_millis(BATCH_WINDOW_MS)), "later events must not move the window");
        let batch = batcher.flush(start + Duration::from_millis(BATCH_WINDOW_MS));
        assert!(batcher.deadline().is_none());
        // One notification per watch, each covering every path.
        assert_eq!(batch.len(), 2);
        for ((id, kind), paths) in &batch {
            assert!(id == "w1" || id == "w2");
            assert_eq!(*kind, ChangeKind::Modified);
            assert_eq!(paths.iter().filter(|p| p.ends_with(".txt")).count(), 200);
        }
        drop(rx);
        watcher.unwatch("w1");
        watcher.unwatch("w2");
        assert_eq!(watcher.open_watches(), 0);
    }

    /// A watch with its own window is pushed when that window ends, ahead of a watch on the standard one, which keeps collecting.
    #[test]
    fn a_watch_with_its_own_window_is_pushed_on_it_and_others_keep_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let (watcher, _rx) = watcher();
        watcher.watch_windowed("fast", &root, false, 40).unwrap();
        watcher.watch("slow", &root, false).unwrap();
        let start = Instant::now();
        let mut batcher = Batcher::default();
        {
            let mut state = watcher.lock();
            let event = notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(root.join("a.txt"));
            batcher.event(&mut state, &event, start);
        }
        assert_eq!(batcher.deadline(), Some(start + Duration::from_millis(40)));
        let first = batcher.flush(start + Duration::from_millis(40));
        assert_eq!(first.iter().map(|((id, _), _)| id.as_str()).collect::<Vec<_>>(), ["fast"]);
        assert_eq!(batcher.deadline(), Some(start + Duration::from_millis(BATCH_WINDOW_MS)), "the other watch is not hurried");
        let second = batcher.flush(start + Duration::from_millis(BATCH_WINDOW_MS));
        assert_eq!(second.iter().map(|((id, _), _)| id.as_str()).collect::<Vec<_>>(), ["slow"]);
    }

    #[test]
    fn an_enqueued_change_blocks_coverage_before_the_worker_applies_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let (watcher, _rx) = watcher();
        watcher.watch("root", &root, true).unwrap();
        let before = watcher.recursive_revision(&root).unwrap();
        let (tx, worker_queue) = unbounded();
        let event = notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(root.join("changed.txt"));
        enqueue_event(&tx, &watcher.pending, Ok(event));
        assert!(watcher.recursive_revision(&root).is_none());
        let Message::Event(Ok(event), queued) = worker_queue.recv().unwrap() else { panic!("queued change") };
        Batcher::default().event(&mut watcher.lock(), &event, Instant::now());
        assert!(watcher.recursive_revision(&root).is_none());
        drop(queued);
        assert!(!Arc::ptr_eq(&before, &watcher.recursive_revision(&root).unwrap()));
    }

    /// A watcher whose backend records what it is asked.
    fn recording() -> FolderWatcher {
        FolderWatcher::without_backend(Arc::new(Collect(Mutex::new(mpsc::channel().0))))
    }

    /// What a change of `changed`, named as the backend names it, gives each watch at the end of its window.
    fn batch_of(watcher: &FolderWatcher, changed: &Path) -> Batch {
        let (mut batcher, now) = (Batcher::default(), Instant::now());
        let event = notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(changed.to_path_buf());
        batcher.event(&mut watcher.lock(), &event, now);
        batcher.flush(now + Duration::from_millis(BATCH_WINDOW_MS))
    }

    fn modified(id: &str, path: PathBuf) -> ((String, ChangeKind), BTreeSet<String>) {
        ((id.to_owned(), ChangeKind::Modified), BTreeSet::from([path.to_string_lossy().into_owned()]))
    }

    /// An install as a composed core watches it: `<base>/js/src` with `agents` in it, registered through `<base>/core/..`.
    /// Answers `(the tempdir, base, src, the spelling through core)`.
    fn install() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let src = base.join("js").join("src");
        std::fs::create_dir_all(src.join("agents")).unwrap();
        std::fs::create_dir_all(base.join("core")).unwrap();
        let through = base.join("core").join("..").join("js").join("src");
        (dir, base, src, through)
    }

    /// What the backend is asked to open and to close never holds a `.` or a `..`, whatever a watch was registered through, and
    /// also once its folder is gone: macOS' backend walks a path it cannot reach and never comes back from one
    /// ([`crate::pathguard::dotless`]). A composed core watches `<install>/core/../js/src`; the close of that watch never ended
    /// once the folder had been removed, and a test's runtime with it (release gate run 45099074939).
    #[test]
    fn the_backend_is_asked_no_path_with_a_dot_step_to_open_or_to_close() {
        let (_dir, base, src, through) = install();
        let watcher = recording();
        watcher.watch("parent", &through, false).unwrap();
        watcher.watch("root", &through.join(".").join("agents"), true).unwrap();
        assert_eq!(batch_of(&watcher, &src.join("a.txt")), [modified("parent", through.join("a.txt"))], "in the spelling it was registered in");
        std::fs::remove_dir_all(&base).unwrap();
        watcher.watch("late", &through, true).expect_err("the folder is gone");
        watcher.unwatch("root");
        watcher.unwatch("parent");
        let asked = watcher.asked();
        for path in asked.iter().map(|asked| match asked {
            Asked::Watch(path, _) | Asked::Unwatch(path) => path,
        }) {
            let stepped = path.components().any(|step| matches!(step, std::path::Component::CurDir | std::path::Component::ParentDir));
            assert!(!stepped && !path.to_string_lossy().contains("/./"), "the backend was asked {}", path.display());
        }
        let agents = src.join("agents");
        assert_eq!(asked, [Asked::Watch(src.clone(), false), Asked::Watch(agents.clone(), true), Asked::Unwatch(src), Asked::Unwatch(agents)]);
    }

    /// The same order on the OS's own backend: the watches close after their folder is gone.
    #[test]
    fn a_watch_registered_through_a_parent_step_closes_after_its_folder_is_gone() {
        let (_dir, base, _src, through) = install();
        let (watcher, _rx) = watcher();
        watcher.watch("parent", &through, false).unwrap();
        watcher.watch("root", &through.join("agents"), true).unwrap();
        // Windows keeps a folder a handle is open in; what it refuses to remove stays.
        let _ = std::fs::remove_dir_all(&base);
        watcher.unwatch("root");
        drop(watcher);
    }

    /// A watch through `<base>/core/..` that is opened again after `core` is gone (as a hold's end or a change of mode opens
    /// it) has what the OS answers: Unix no longer resolves the path, so the watch is closed, fails and claims no coverage;
    /// Windows applies `..` to the text and opens the folder. With `core` back it opens everywhere and covers again, its
    /// events in the spelling it was registered in.
    #[test]
    fn a_watch_through_a_parent_step_fails_while_that_folder_is_gone_and_covers_again_once_it_is_back() {
        let (_dir, base, src, through) = install();
        let watcher = recording();
        watcher.watch("w", &through, true).unwrap();
        let (open, close) = (Asked::Watch(src.clone(), true), Asked::Unwatch(src.clone()));
        std::fs::remove_dir(base.join("core")).unwrap();
        let opened = watcher.lock().apply(&through).is_ok();
        assert_eq!(opened, cfg!(windows), "`..` after a folder that is gone is the OS's answer");
        assert_eq!(watcher.recursive_revision(&through).is_some(), opened);
        let mut asked = vec![open.clone(), close.clone()];
        asked.extend(opened.then(|| open.clone()));
        assert_eq!(watcher.asked(), asked);

        std::fs::create_dir(base.join("core")).unwrap();
        watcher.lock().apply(&through).unwrap();
        asked.extend(opened.then(|| close.clone()));
        asked.push(open);
        assert_eq!(watcher.asked(), asked);
        assert!(watcher.recursive_revision(&through).is_some());
        assert_eq!(batch_of(&watcher, &src.join("b.txt")), [modified("w", through.join("b.txt"))]);
    }

    /// A path with a `..` step is opened under its resolution, which here is the very path another watch is registered under.
    /// The backend is asked to open that path once and to close it once, when the last of the two goes, whichever is registered
    /// first and whichever goes first (Windows' backend replaces a watch opened twice without closing its handle); each gets
    /// every event in its own spelling for as long as it is registered, and the one that stays misses nothing.
    #[test]
    fn a_path_opened_for_two_watches_is_opened_once_and_closed_when_the_last_of_them_goes() {
        let (_dir, _base, src, through) = install();
        let spelling = |id: &str| if id == "plain" { src.clone() } else { through.clone() };
        let (open, close) = (Asked::Watch(src.clone(), true), Asked::Unwatch(src.clone()));
        for (order, leaves_first) in
            [(["plain", "through"], "plain"), (["plain", "through"], "through"), (["through", "plain"], "plain"), (["through", "plain"], "through")]
        {
            let case = format!("registered {order:?}, {leaves_first} goes first");
            let stays = if leaves_first == "plain" { "through" } else { "plain" };
            let watcher = recording();
            for id in order {
                watcher.watch(id, &spelling(id), true).unwrap();
            }
            // A watch registered without a step is closed before it is opened, as ever, when nothing holds its path yet.
            let mut asked = if order[0] == "plain" { vec![close.clone(), open.clone()] } else { vec![open.clone()] };
            assert_eq!(watcher.asked(), asked, "{case}");
            assert_eq!(watcher.open_watches(), 2, "{case}");
            assert_eq!(batch_of(&watcher, &src.join("a.txt")), [modified("plain", src.join("a.txt")), modified("through", through.join("a.txt"))], "{case}");
            let before = watcher.recursive_revision(&spelling(stays)).expect("covered");
            watcher.unwatch(leaves_first);
            assert_eq!(watcher.asked(), asked, "{case}: the path stays open for the other watch");
            assert!(Arc::ptr_eq(&before, &watcher.recursive_revision(&spelling(stays)).expect("covered")), "{case}: nothing was missed");
            assert_eq!(batch_of(&watcher, &src.join("b.txt")), [modified(stays, spelling(stays).join("b.txt"))], "{case}");
            watcher.unwatch(stays);
            asked.push(close.clone());
            assert_eq!(watcher.asked(), asked, "{case}");
            assert_eq!(watcher.open_watches(), 0, "{case}");
        }
    }

    /// A hold closes the handles under its root before it returns (Windows renames the folder at once), keeps a watch registered
    /// meanwhile without one, never touches the watch of a folder outside it, and at its end opens them again on the new folder
    /// with an `Overflow` to each watch it served. The watch outside is read on a watcher whose backend records what it is asked
    /// and reports nothing of its own, beside one under the root: an OS backend reports events of a folder it watches (macOS its
    /// creation, made just before the watch opened), and each event is a revision of the watch.
    #[test]
    fn a_held_root_has_no_handle_until_the_hold_ends_and_other_watches_keep_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let base = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let (root, other) = (base.join("plugin"), base.join("other"));
        std::fs::create_dir_all(root.join("skills")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let (watcher, rx) = watcher();
        watcher.watch("skills", &root.join("skills"), true).unwrap();
        let recorded = recording();
        recorded.watch("skills", &root.join("skills"), true).unwrap();
        recorded.watch("other", &other, true).unwrap();
        let (untouched, before) = (recorded.recursive_revision(&other).unwrap(), recorded.asked().len());
        let hold = hold_root(&root).unwrap();
        assert!(watcher.recursive_revision(&root.join("skills")).is_none());
        watcher.watch("late", &root, false).unwrap();
        std::fs::rename(&root, base.join("plugin.backup")).expect("no handle is open under the held root");
        std::fs::create_dir_all(root.join("skills")).unwrap();
        drop(hold);
        let asked = recorded.asked();
        let during = &asked[before..];
        assert!(
            during.contains(&Asked::Unwatch(root.join("skills"))) && during.contains(&Asked::Watch(root.join("skills"), true)),
            "the hold did not close and reopen the watch under its root: {asked:?}"
        );
        assert!(
            !during.iter().any(|asked| matches!(asked, Asked::Watch(path, _) | Asked::Unwatch(path) if *path == other)),
            "the hold asked about the unrelated watch: {asked:?}"
        );
        assert!(Arc::ptr_eq(&untouched, &recorded.recursive_revision(&other).unwrap()), "the unrelated watch was reopened");
        let mut resumed: Vec<String> = rx.try_iter().filter(|(_, _, kind)| *kind == ChangeKind::Overflow).map(|(id, ..)| id).collect();
        resumed.sort();
        assert_eq!(resumed, ["late", "skills"]);
        std::fs::write(root.join("skills").join("new.txt"), "x").unwrap();
        loop {
            let (id, paths, _) = rx.recv_timeout(Duration::from_secs(5)).expect("the reopened watch reports the new folder");
            if id == "skills" && paths.iter().any(|p| p.ends_with("new.txt")) {
                break;
            }
        }
    }

    /// Two recursive watches on one folder through two spellings (a link and its target; macOS' `/var/…` and `/private/var/…`): an
    /// event reaches both, each in its own spelling, and both revisions change, whichever spelling the backend names the file in
    /// (macOS the resolved one, inotify the one registered last) and whichever watch was registered first.
    #[test]
    fn one_event_reaches_the_watches_of_both_spellings_of_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap().join("project");
        std::fs::create_dir_all(&real).unwrap();
        let link = real.with_file_name("link-to-project");
        let shown = |path: &Path| BTreeSet::from([path.join("a.txt").to_string_lossy().into_owned()]);
        for order in [["real", "link"], ["link", "real"]] {
            for named in [&real, &link] {
                let case = format!("registered {order:?}, named under {}", named.display());
                let watcher = FolderWatcher::without_backend(Arc::new(Collect(Mutex::new(mpsc::channel().0))));
                for id in order {
                    watcher.watch(id, if id == "real" { &real } else { &link }, true).unwrap();
                }
                // What opening the link's watch on a backend finds; this watcher has none, and the link is not on the disk.
                watcher.lock().os.get_mut(&comparable(&link)).unwrap().real = real.clone();
                let (real_before, link_before) = (watcher.recursive_revision(&real).unwrap(), watcher.recursive_revision(&link).unwrap());
                let start = Instant::now();
                let mut batcher = Batcher::default();
                let event = notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(named.join("a.txt"));
                batcher.event(&mut watcher.lock(), &event, start);
                let batch = batcher.flush(start + Duration::from_millis(BATCH_WINDOW_MS));
                assert_eq!(batch, [(("link".into(), ChangeKind::Modified), shown(&link)), (("real".into(), ChangeKind::Modified), shown(&real))], "{case}");
                assert!(!Arc::ptr_eq(&real_before, &watcher.recursive_revision(&real).unwrap()), "{case}");
                assert!(!Arc::ptr_eq(&link_before, &watcher.recursive_revision(&link).unwrap()), "{case}");
            }
        }
    }

    #[test]
    fn a_pathless_rescan_revokes_coverage_and_reaches_every_watch() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        // Synthetic `Rescan` into a local `Batcher`: use the recording backend so macOS FSEvents
        // cannot enqueue a creation event for `tempdir()` before `coverage("one")` is read.
        let watcher = recording();
        watcher.watch("one", &root, true).unwrap();
        watcher.watch("two", &root, true).unwrap();
        let before = watcher.coverage("one").expect("initial coverage");
        let rescan = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        let start = Instant::now();
        let mut batcher = Batcher::default();
        batcher.event(&mut watcher.lock(), &rescan, start);
        assert!(watcher.coverage("one").is_none());
        assert!(watcher.coverage("two").is_none());
        let batch = batcher.flush(start + Duration::from_millis(BATCH_WINDOW_MS));
        assert_eq!(batch, [(("one".into(), ChangeKind::Overflow), BTreeSet::new()), (("two".into(), ChangeKind::Overflow), BTreeSet::new()),]);
        watcher.watch("reopened", &root, true).unwrap();
        let after = watcher.coverage("one").expect("rearmed coverage");
        assert!(!Arc::ptr_eq(&before, &after));
    }

    #[test]
    fn git_dir_events_are_tagged_and_objects_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        let (watcher, rx) = watcher();
        watcher.watch("w", &root, true).unwrap();
        std::fs::write(root.join(".git/objects/blob"), "x").unwrap();
        std::fs::write(root.join(".git/index"), "x").unwrap();
        // Until the `.git/index` write is announced; the objects write came first and is filtered
        // by the watcher itself, so it would never arrive later.
        let mut git_paths: Vec<String> = Vec::new();
        while !git_paths.iter().any(|p| p.ends_with("index")) {
            let (_, paths, kind) = rx.recv().expect("the watcher is alive");
            if kind == ChangeKind::Git {
                git_paths.extend(paths);
            }
        }
        while let Ok((_, paths, kind)) = rx.try_recv() {
            if kind == ChangeKind::Git {
                git_paths.extend(paths);
            }
        }
        assert!(git_paths.iter().any(|p| p.ends_with("index")));
        assert!(!git_paths.iter().any(|p| p.contains("objects")));
    }

    /// The git events of a watch until both `wanted` file names were announced; panics if the watcher goes quiet first.
    fn git_events_until(rx: &mpsc::Receiver<(String, Vec<String>, ChangeKind)>, wanted: &[&str]) -> Vec<String> {
        let mut git_paths: Vec<String> = Vec::new();
        while !wanted.iter().all(|name| git_paths.iter().any(|p| p.ends_with(name))) {
            let (_, paths, kind) = rx.recv_timeout(Duration::from_secs(5)).expect("a git event");
            if kind == ChangeKind::Git {
                git_paths.extend(paths);
            }
        }
        git_paths
    }

    /// A project opened below its repository's root (`/repo/app`) follows the repository's own metadata: a commit (the branch ref
    /// moves) and a branch change (HEAD is rewritten) made outside the folder reach the watch as git events.
    #[test]
    fn a_folder_below_its_repository_root_sees_a_commit_and_a_branch_change_outside_it() {
        let dir = tempfile::tempdir().unwrap();
        let repo = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(repo.join("app/src")).unwrap();
        let app = repo.join("app");
        assert_eq!(git_dirs_of(&app), vec![repo.join(".git")]);
        assert_eq!(git_dirs_of(&app.join("src")), vec![repo.join(".git")], "any depth below the root");
        let (watcher, rx) = watcher();
        watcher.watch("app", &app, true).unwrap();
        assert_eq!(watcher.open_watches(), 2, "the folder and its repository's git dir");
        std::fs::write(repo.join(".git/refs/heads/main"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
        let git_paths = git_events_until(&rx, &["main", "HEAD"]);
        assert!(git_paths.iter().all(|p| is_within(&repo.join(".git"), Path::new(p))));
        watcher.unwatch("app");
        assert_eq!(watcher.open_watches(), 0);
    }

    /// A linked worktree's sub-folder follows the worktree's own git dir and the common dir its branches live in.
    #[test]
    fn a_folder_below_a_linked_worktree_follows_its_git_dir_and_common_dir() {
        let dir = tempfile::tempdir().unwrap();
        let base = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let common = base.join("main/.git");
        let git_dir = common.join("worktrees/wt");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(base.join("wt/app")).unwrap();
        std::fs::write(base.join("wt/.git"), format!("gitdir: {}\n", git_dir.display())).unwrap();
        assert_eq!(git_dirs_of(&base.join("wt/app")), git_dirs_of(&base.join("wt")));
        assert_eq!(git_dirs_of(&base.join("wt/app")), vec![common, git_dir]);
    }

    /// A folder at its repository's root keeps its own `.git` (inside the watch: no second OS watch), as before.
    #[test]
    fn a_root_level_folder_keeps_its_own_git_dir() {
        let dir = tempfile::tempdir().unwrap();
        let repo = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
        assert_eq!(git_dirs_of(&repo), vec![repo.join(".git")]);
        let (watcher, rx) = watcher();
        watcher.watch("root", &repo, true).unwrap();
        assert_eq!(watcher.open_watches(), 1);
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
        git_events_until(&rx, &["HEAD"]);
        watcher.unwatch("root");
    }

    #[test]
    fn external_write_is_pushed_by_the_os_event() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        std::fs::write(root.join("a.txt"), "1").unwrap();
        let (watcher, rx) = watcher();
        watcher.watch("w", &root, false).unwrap();
        std::fs::write(root.join("a.txt"), "2").unwrap();
        let (_, paths, _) = rx.recv().unwrap();
        assert!(paths.iter().any(|p| p.ends_with("a.txt")));
    }

    #[test]
    fn liveness_fsm_degrades_after_missed_canaries_and_recovers_after_consecutive_acks() {
        let cfg = LivenessConfig {
            probe_interval: Duration::from_secs(10),
            probe_timeout: Duration::from_secs(2),
            poll_interval: Duration::from_secs(1),
            failures_to_degrade: 2,
            successes_to_recover: 2,
        };
        let mut ctrl = LivenessController::new(cfg);
        let t0 = Instant::now();
        assert_eq!(ctrl.health(), WatcherHealth::Healthy);
        assert!(ctrl.next_deadline().is_none(), "idle watcher schedules no probes");

        ctrl.sync_active(true, t0);
        assert_eq!(ctrl.next_deadline(), Some(t0 + Duration::from_secs(10)));

        // First canary probe fires at t+10s, times out at t+12s (failure 1 of 2 -> still Healthy).
        let t1 = t0 + Duration::from_secs(10);
        let tick = ctrl.tick(t1);
        assert!(tick.write_probe.is_some() && !tick.entered_degraded);
        assert_eq!(ctrl.health(), WatcherHealth::Probing);

        let t2 = t1 + Duration::from_secs(2);
        let tick = ctrl.tick(t2);
        assert!(tick.clear_probe && !tick.entered_degraded);
        assert_eq!(ctrl.health(), WatcherHealth::Healthy);

        // Second canary probe fires at t+22s, times out at t+24s (failure 2 of 2 -> DegradedPolling).
        let t3 = t2 + Duration::from_secs(10);
        assert!(ctrl.tick(t3).write_probe.is_some());
        assert_eq!(ctrl.health(), WatcherHealth::Probing);

        let t4 = t3 + Duration::from_secs(2);
        let tick = ctrl.tick(t4);
        assert!(tick.clear_probe && tick.entered_degraded);
        assert_eq!(ctrl.health(), WatcherHealth::DegradedPolling);

        // Degraded polling ticks every 1s.
        let t5 = t4 + Duration::from_secs(1);
        assert!(ctrl.tick(t5).run_poll);
        assert_eq!(ctrl.health(), WatcherHealth::DegradedPolling);

        // Stale canary event while NO probe is in flight must be ignored.
        let stale = ctrl.on_backend_alive(t5, AliveSignal::Canary(Some(1)));
        assert!(!stale.clear_probe && !stale.recovered);
        assert_eq!(ctrl.health(), WatcherHealth::DegradedPolling);

        // First recovery probe fires at t4 + 10s.
        let t6 = t4 + Duration::from_secs(10);
        let p1 = ctrl.tick(t6).write_probe.expect("first recovery probe");
        // Wrong sequence is ignored.
        assert!(!ctrl.on_backend_alive(t6, AliveSignal::Canary(Some(p1 + 99))).clear_probe);
        // Matching sequence advances recovery to 1/2.
        let r1 = ctrl.on_backend_alive(t6, AliveSignal::Canary(Some(p1)));
        assert!(r1.clear_probe && !r1.recovered);
        assert_eq!(ctrl.health(), WatcherHealth::DegradedPolling);
        // Duplicate OS event for the SAME probe (e.g. Create + Modify) must NOT bypass successes_to_recover=2.
        let dup = ctrl.on_backend_alive(t6 + Duration::from_millis(5), AliveSignal::Canary(Some(p1)));
        assert!(!dup.clear_probe && !dup.recovered);
        assert_eq!(ctrl.health(), WatcherHealth::DegradedPolling);

        // Second distinct recovery probe fires after probe_interval; matching ack recovers to Healthy.
        let t7 = t6 + Duration::from_secs(10);
        let p2 = ctrl.tick(t7).write_probe.expect("second recovery probe");
        assert_ne!(p1, p2);
        let r2 = ctrl.on_backend_alive(t7, AliveSignal::Canary(Some(p2)));
        assert!(r2.clear_probe && r2.recovered);
        assert_eq!(ctrl.health(), WatcherHealth::Healthy);

        // Unwatching everything returns cleanly to Idle with no scheduled deadlines.
        let idle = ctrl.sync_active(false, t7);
        assert!(idle.clear_probe);
        assert!(ctrl.next_deadline().is_none());
    }

    #[test]
    fn dropped_os_events_trigger_degraded_polling_detect_edits_and_recover_without_canary_leaks() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let file = root.join("work.txt");
        std::fs::write(&file, "v1").unwrap();

        let (tx, rx) = mpsc::channel();
        let cfg = LivenessConfig {
            probe_interval: Duration::from_millis(25),
            probe_timeout: Duration::from_millis(25),
            poll_interval: Duration::from_millis(30),
            failures_to_degrade: 2,
            successes_to_recover: 2,
        };
        let watcher = FolderWatcher::without_backend_with_liveness(Arc::new(Collect(Mutex::new(tx))), cfg);
        let canary_dir = watcher.canary_dir_path().expect("canary dir created");
        assert!(canary_dir.is_dir());

        watcher.watch_windowed("w", &root, true, 20).unwrap();

        // Wait for automatic transition to DegradedPolling and its poll snapshot (no OS events arrive on Recorded backend).
        // Health flips before the worker scans and seeds the baseline, so editing before the seed would be absorbed as initial state.
        let deadline = Instant::now() + Duration::from_secs(3);
        while watcher.health() != WatcherHealth::DegradedPolling || watcher.degraded_seed_count() == 0 {
            assert!(Instant::now() < deadline, "watcher failed to degrade and seed polling; health={:?}", watcher.health());
            easyhub_fsio::sleep(&Unlaned, Duration::from_millis(15));
        }
        assert!(watcher.coverage("w").is_none(), "coverage must be revoked while degraded");
        assert!(watcher.recursive_revision(&root).is_none(), "recursive_revision must be None while degraded");

        // Mutate file on disk; degraded polling must detect and deliver Modified.
        std::fs::write(&file, "version-two-longer").unwrap();
        let mut saw_modified = false;
        let mod_deadline = Instant::now() + Duration::from_secs(3);
        while !saw_modified {
            let remaining = mod_deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "degraded polling did not detect file modification");
            let (id, paths, kind) = rx.recv_timeout(remaining).expect("polled event");
            if id == "w" && kind == ChangeKind::Modified && paths.iter().any(|p| p.ends_with("work.txt")) {
                saw_modified = true;
            }
        }

        // Remove file on disk; degraded polling must detect Removed.
        std::fs::remove_file(&file).unwrap();
        let mut saw_removed = false;
        let rem_deadline = Instant::now() + Duration::from_secs(3);
        while !saw_removed {
            let remaining = rem_deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "degraded polling did not detect file removal");
            let (id, paths, kind) = rx.recv_timeout(remaining).expect("polled removal");
            if id == "w" && kind == ChangeKind::Removed && paths.iter().any(|p| p.ends_with("work.txt")) {
                saw_removed = true;
            }
        }

        // Recover back to Healthy across 2 distinct recovery probes (duplicate observations on one probe must not recover).
        let rec_deadline = Instant::now() + Duration::from_secs(3);
        while watcher.health() != WatcherHealth::Healthy {
            assert!(Instant::now() < rec_deadline, "watcher did not recover to Healthy");
            watcher.inject_canary_observed(None);
            easyhub_fsio::sleep(&Unlaned, Duration::from_millis(20));
        }
        // Recovery emits Overflow and restores coverage.
        let mut saw_overflow = false;
        let ov_deadline = Instant::now() + Duration::from_secs(2);
        while !saw_overflow {
            let remaining = ov_deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "recovery did not emit Overflow");
            let (id, _, kind) = rx.recv_timeout(remaining).expect("overflow event");
            if id == "w" && kind == ChangeKind::Overflow {
                saw_overflow = true;
            }
        }
        assert!(watcher.coverage("w").is_some(), "coverage restored on recovery");

        // Drop watcher and confirm zero leaked canary files or directory.
        drop(watcher);
        let cleanup_deadline = Instant::now() + Duration::from_secs(2);
        while canary_dir.exists() && Instant::now() < cleanup_deadline {
            easyhub_fsio::sleep(&Unlaned, Duration::from_millis(10));
        }
        assert!(!canary_dir.exists(), "canary directory leaked after watcher drop: {}", canary_dir.display());
    }

    #[test]
    fn live_os_canary_stays_healthy_never_leaks_to_subscribers_and_cleans_up_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        let cfg = LivenessConfig {
            probe_interval: Duration::from_millis(40),
            probe_timeout: Duration::from_secs(2),
            poll_interval: Duration::from_millis(100),
            failures_to_degrade: 2,
            successes_to_recover: 1,
        };
        let watcher = FolderWatcher::new_with_liveness(Arc::new(Collect(Mutex::new(tx))), cfg).unwrap();
        let canary_dir = watcher.canary_dir_path().expect("canary dir");
        watcher.watch("w", &root, true).unwrap();
        assert_eq!(watcher.open_watches(), 1, "canary watch must not inflate open_watches");

        // Allow at least one canary probe cycle to complete against the real OS watcher.
        easyhub_fsio::sleep(&Unlaned, Duration::from_millis(150));
        assert_ne!(watcher.health(), WatcherHealth::DegradedPolling);
        for (_, paths, _) in rx.try_iter() {
            assert!(paths.iter().all(|p| !p.contains(CANARY_FILE_PREFIX)), "canary event leaked into subscriber sink: {paths:?}");
        }

        drop(watcher);
        let cleanup_deadline = Instant::now() + Duration::from_secs(2);
        while canary_dir.exists() && Instant::now() < cleanup_deadline {
            easyhub_fsio::sleep(&Unlaned, Duration::from_millis(10));
        }
        assert!(!canary_dir.exists(), "canary dir must be cleaned up on drop");
    }

    #[test]
    fn degraded_poll_enforces_max_depth_bound_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let mut cursor = dir.path().to_path_buf();
        for i in 0..=(MAX_POLL_DEPTH + 2) {
            cursor = cursor.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&cursor).unwrap();
        std::fs::write(cursor.join("leaf.txt"), "deep").unwrap();
        let sub = Sub { path: dir.path().to_path_buf(), recursive: true, git_dirs: Vec::new(), window_ms: BATCH_WINDOW_MS };
        let scanned = scan_watch(&sub);
        assert!(scanned.truncated, "trees deeper than MAX_POLL_DEPTH must fail closed as truncated");
    }

    #[test]
    fn canary_remove_events_are_ignored_and_degraded_polling_skips_held_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let canary_root = root.join("canary");
        std::fs::create_dir_all(&canary_root).unwrap();
        let roots = (canary_root.clone(), canary_root.clone());
        let (tx, rx) = unbounded();
        let pending = Arc::new(AtomicUsize::new(0));

        // Remove event from clear_probe() must not produce CanaryObserved.
        let rem = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::File)).add_path(canary_root.join(format!("{CANARY_FILE_PREFIX}7")));
        enqueue_event_with_canary(&tx, &pending, Some(&roots), Ok(rem));
        assert!(rx.try_recv().is_err(), "Remove on canary file must not count as liveness");

        // Create/Modify event on canary file carries parsed sequence 7.
        let create = notify::Event::new(EventKind::Create(notify::event::CreateKind::File)).add_path(canary_root.join(format!("{CANARY_FILE_PREFIX}7")));
        enqueue_event_with_canary(&tx, &pending, Some(&roots), Ok(create));
        assert!(matches!(rx.try_recv(), Ok(Message::CanaryObserved(Some(7)))));

        // Degraded polling skips watches covered by hold_root.
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("a.txt"), "v1").unwrap();
        let subs = vec![("w".to_owned(), Sub { path: work.clone(), recursive: true, git_dirs: Vec::new(), window_ms: BATCH_WINDOW_MS })];
        let mut poll = PollState::default();
        poll.seed_subs(&subs);
        let hold = hold_root(&work).unwrap();
        std::fs::write(work.join("a.txt"), "v2-changed-while-held").unwrap();
        assert!(poll.poll_subs(&subs).is_empty(), "held root must not be scanned by degraded polling");
        drop(hold);
        let after = poll.poll_subs(&subs);
        assert_eq!(after.len(), 1);
        assert!(after[0].modified.iter().any(|p| p.ends_with("a.txt")));
    }

    #[test]
    fn release_under_synchronously_releases_project_and_git_watches() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        let project = root.join("proj");
        let git_common = root.join("external-git");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&git_common).unwrap();
        std::fs::write(project.join(".git"), format!("gitdir: {}\n", git_common.display())).unwrap();

        let (tx, _rx) = std::sync::mpsc::channel();
        let watcher = FolderWatcher::without_backend(Arc::new(Collect(Mutex::new(tx))));
        watcher.watch("fs:proj", &project, true).unwrap();
        watcher.watch("idx:s1:0", &project, true).unwrap();
        assert_eq!(watcher.open_watches(), 2, "project root + external git dir watched");

        let removed = watcher.release_under(&project).unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(watcher.open_watches(), 0, "all OS watches under released project closed synchronously");
    }

    #[test]
    fn gitignored_churn_suppressed_while_tracked_ignored_attributes_and_submodules_deliver() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::pathguard::canonical(&Unlaned, dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::create_dir_all(root.join(".git/modules/sub")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::create_dir_all(root.join("libs/sub")).unwrap();
        std::fs::write(root.join(".gitignore"), "node_modules/\ndist/\n").unwrap();
        std::fs::write(root.join(".gitmodules"), "[submodule \"sub\"]\n\tpath = libs/sub\n\turl = ../sub.git\n").unwrap();
        std::fs::write(root.join("libs/sub/.git"), "gitdir: ../../.git/modules/sub\n").unwrap();

        // Build minimal Git index v2 tracking `dist/tracked.js`.
        let mut idx = Vec::new();
        idx.extend_from_slice(b"DIRC");
        idx.extend_from_slice(&2u32.to_be_bytes());
        idx.extend_from_slice(&1u32.to_be_bytes());
        let start = idx.len();
        idx.extend_from_slice(&[0u8; 60]);
        let path = b"dist/tracked.js";
        idx.extend_from_slice(&(path.len() as u16).to_be_bytes());
        idx.extend_from_slice(path);
        let padded = ((idx.len() - start) + 8) & !7;
        idx.resize(start + padded, 0);
        std::fs::write(root.join(".git/index"), &idx).unwrap();
        std::fs::write(root.join("node_modules/pkg/a.js"), "1").unwrap();
        std::fs::write(root.join("dist/tracked.js"), "1").unwrap();
        std::fs::write(root.join(".git/info/attributes"), "*.bin binary\n").unwrap();

        let (tx, _rx) = std::sync::mpsc::channel();
        let watcher = FolderWatcher::without_backend(Arc::new(Collect(Mutex::new(tx))));
        watcher.watch("w", &root, true).unwrap();

        // Submodule git dir discovered alongside main .git dir.
        let dirs = git_dirs_of(&root);
        assert!(dirs.iter().any(|d| d.ends_with(".git/modules/sub")), "submodule gitdir discovered: {dirs:?}");

        let cov_before = watcher.coverage_for("w", false).unwrap();
        let all_before = watcher.coverage_for("w", true).unwrap();

        // 1. Untracked gitignored build churn must NOT emit events and must NOT drop default coverage.
        let mut pending = Pending::new();
        let churn = notify::Event::new(EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Content))).add_path(root.join("node_modules/pkg/a.js"));
        {
            let mut state = watcher.lock();
            route(&mut state, &churn, &mut pending);
        }
        assert!(pending.is_empty(), "gitignored build churn must not emit watcher events");
        assert!(Arc::ptr_eq(&cov_before, &watcher.coverage_for("w", false).unwrap()), "default search index coverage preserved across gitignored churn");
        assert!(!Arc::ptr_eq(&all_before, &watcher.coverage_for("w", true).unwrap()), "include_ignored coverage still advances");

        // 2. Tracked-but-ignored file MUST deliver event and advance coverage.
        let tracked = notify::Event::new(EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Content))).add_path(root.join("dist/tracked.js"));
        {
            let mut state = watcher.lock();
            route(&mut state, &tracked, &mut pending);
        }
        assert!(pending.contains_key(&("w".to_owned(), ChangeKind::Modified)), "tracked-but-ignored file must deliver");
        assert!(!Arc::ptr_eq(&cov_before, &watcher.coverage_for("w", false).unwrap()));

        // 3. `.git/info/attributes` and submodule git-dir HEAD events MUST deliver as ChangeKind::Git.
        pending.clear();
        let attrs = notify::Event::new(EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Content)))
            .add_path(root.join(".git/info/attributes"))
            .add_path(root.join(".git/modules/sub/HEAD"));
        {
            let mut state = watcher.lock();
            route(&mut state, &attrs, &mut pending);
        }
        let git_paths = pending.get(&("w".to_owned(), ChangeKind::Git)).expect("git events delivered");
        assert!(git_paths.iter().any(|p| p.ends_with("info/attributes")));
        assert!(git_paths.iter().any(|p| p.ends_with("modules/sub/HEAD")));
    }
}

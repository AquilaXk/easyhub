use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

static ARMED: Mutex<Option<PathBuf>> = Mutex::new(None);
static FAILING: Mutex<Option<PathBuf>> = Mutex::new(None);
type Held = (PathBuf, String, std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
pub(crate) use super::repair_hold::hold;

pub(crate) fn arm(data: &Path) {
    *ARMED.lock().expect("seam") = Some(data.to_path_buf());
}

/// Whether the seam [`arm`] set for `data` has not been reached yet.
pub(crate) fn armed(data: &Path) -> bool {
    ARMED.lock().expect("seam").as_deref() == Some(data)
}

/// The next reconcile in `data` fails its first index write.
pub(crate) fn fail(data: &Path) {
    *FAILING.lock().expect("seam") = Some(data.to_path_buf());
}

pub(super) fn fails_here(data: &Path) -> bool {
    let mut failing = FAILING.lock().expect("seam");
    let hit = failing.as_deref() == Some(data);
    if hit {
        *failing = None;
    }
    hit
}

type Rebuild = (PathBuf, std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
static REBUILD: Mutex<Option<Rebuild>> = Mutex::new(None);

/// The next rebuild of a session's rows in `data` stops between its purge and its replay until the returned sender
/// sends (or is dropped); the receiver is told when it got there.
pub(crate) fn hold_rebuild(data: &Path) -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
    let (release, held) = std::sync::mpsc::channel();
    let (arrive, arrived) = std::sync::mpsc::channel();
    *REBUILD.lock().expect("seam") = Some((data.to_path_buf(), arrive, held));
    (release, arrived)
}

pub(super) fn wait_in_rebuild(data: &Path) {
    let mut slot = REBUILD.lock().expect("seam");
    if slot.as_ref().is_some_and(|(at, ..)| at == data) {
        let (_, arrive, held) = slot.take().expect("held");
        drop(slot);
        let _ = arrive.send(());
        let _ = held.recv();
    }
}

pub(super) fn ends_here(data: &Path) -> bool {
    let mut armed = ARMED.lock().expect("seam");
    let hit = armed.as_deref() == Some(data);
    if hit {
        *armed = None;
    }
    hit
}

static FAILING_OF: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

/// The next repair of `session` in `data` fails its first index write.
pub(crate) fn fail_session(data: &Path, session: &str) {
    FAILING_OF.lock().expect("seam").push((data.to_path_buf(), session.to_owned()));
}

pub(super) fn fails_session(data: &Path, session: &str) -> bool {
    let mut failing = FAILING_OF.lock().expect("seam");
    let at = failing.iter().position(|(at, of)| at == data && of == session);
    at.map(|at| failing.remove(at)).is_some()
}

static SLICES: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// The writer stops inside the next transaction of `session`'s repair work in `data` (a purge slice, or a part of
/// its frames) until the returned sender sends (or is dropped); the receiver is told when it got there.
pub(crate) fn hold_slice(data: &Path, session: &str) -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
    let (release, held) = std::sync::mpsc::channel();
    let (arrive, arrived) = std::sync::mpsc::channel();
    SLICES.lock().expect("seam").push((data.to_path_buf(), session.to_owned(), arrive, held));
    (release, arrived)
}

pub(super) fn wait_in_slice(data: &Path, session: &str) {
    let mut slots = SLICES.lock().expect("seam");
    if let Some(at) = slots.iter().position(|(at, of, ..)| at == data && of == session) {
        let (_, _, arrive, held) = slots.remove(at);
        drop(slots);
        let _ = arrive.send(());
        let _ = held.recv();
    }
}

static SETTLES: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// The repair of `session` in `data` stops once its last transaction committed and before its outcome is settled
/// (no waiter woken, no progress told) until the returned sender sends (or is dropped); the receiver is told when
/// it got there.
pub(crate) fn hold_settle(data: &Path, session: &str) -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
    let (release, held) = std::sync::mpsc::channel();
    let (arrive, arrived) = std::sync::mpsc::channel();
    SETTLES.lock().expect("seam").push((data.to_path_buf(), session.to_owned(), arrive, held));
    (release, arrived)
}

pub(super) fn wait_before_settle(data: &Path, session: &str) {
    let mut slots = SETTLES.lock().expect("seam");
    if let Some(at) = slots.iter().position(|(at, of, ..)| at == data && of == session) {
        let (_, _, arrive, held) = slots.remove(at);
        drop(slots);
        let _ = arrive.send(());
        let _ = held.recv();
    }
}

/// One transaction the writer committed: what it was of (`serving`, or a repair's `purge`, `whole`, `part`,
/// `finish`), the session of a repair's, and the rows it took of its budget.
pub(crate) type Commit = (&'static str, String, usize);
static COMMITS: Mutex<Vec<(PathBuf, Commit)>> = Mutex::new(Vec::new());

pub(super) fn committed(data: &Path, kind: &'static str, session: &str, rows: usize) {
    COMMITS.lock().expect("seam").push((data.to_path_buf(), (kind, session.to_owned(), rows)));
}

/// Where an append transaction fails, as the database failing there.
#[derive(PartialEq)]
pub(crate) enum AppendFault {
    Begin,
    /// The frames of this session's projection.
    Frames(String),
    /// The catalog row the transaction writes at this place among its rows (0: the first).
    RowAt(usize),
    Commit,
}
static APPEND_FAULTS: Mutex<Vec<(PathBuf, AppendFault)>> = Mutex::new(Vec::new());
pub(super) const INJECTED: &str = "the test's injected append failure";

/// The next append transaction of `data` that gets to `fault` fails there.
pub(crate) fn fail_append(data: &Path, fault: AppendFault) {
    APPEND_FAULTS.lock().expect("seam").push((data.to_path_buf(), fault));
}

pub(super) fn append_fault(data: &Option<PathBuf>, fault: AppendFault) -> rusqlite::Result<()> {
    let Some(data) = data else { return Ok(()) };
    let mut faults = APPEND_FAULTS.lock().expect("seam");
    match faults.iter().position(|(at, armed)| at == data && *armed == fault) {
        Some(at) => {
            faults.remove(at);
            Err(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL), Some(INJECTED.to_owned())))
        }
        None => Ok(()),
    }
}

/// The transactions the writer of `data` committed, in order (and `locked`: an append transaction that did not begin
/// for a foreign connection's lock).
pub(crate) fn commits(data: &Path) -> Vec<Commit> {
    COMMITS.lock().expect("seam").iter().filter(|(at, _)| at == data).map(|(_, commit)| commit.clone()).collect()
}

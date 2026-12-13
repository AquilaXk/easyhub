use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::Weak;
use std::sync::atomic::Ordering;

use super::Control;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Point {
    /// [`super::Producers::give_up`], right after it took the ticket's scheduler, its locks held.
    GiveUpOwnerTaken,
    /// A reader's end that found no scheduler, before it takes the readers' notes ([`super::ReaderEnd`]).
    ReaderEndUnowned,
    /// A reader thread before it takes its next file ([`super::Reader::run`]).
    ReaderTake,
    /// [`super::serve`] took [`super::Ask::Parallel`] and has not answered it.
    ServeParallel,
    /// [`super::serve`] is about to walk into the window ([`super::walk_into`]).
    Walk,
    /// [`super::Parallel::start`] ended the window of an ask not answered `Parallel(true)`.
    StartAskFailed,
    /// [`super::Parallel::start`] has its ask's `Parallel(true)` and has not published the window.
    StartHanded,
    /// [`super::deliver`] has the next file (the hook's path) and has not read the deadline for its turn.
    DeliverEntry,
    /// [`super::deliver`] gave the next file (the hook's path) its turn.
    Granted,
    /// [`super::deliver`] found the next file (the hook's path) with no reader, before it looks for places.
    Regrow,
}

type Hook = Arc<dyn Fn(&Path) + Send + Sync>;

static HOOKS: Mutex<Vec<(PathBuf, Point, Hook)>> = Mutex::new(Vec::new());
static CONTROLS: Mutex<Vec<(PathBuf, Weak<Control>)>> = Mutex::new(Vec::new());

/// Runs the hook set for `point` over `root`, if one is, with `at` (a file, or the root).
pub(super) fn at(root: &Path, point: Point, at: &Path) {
    let hook = HOOKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(scope, set, _)| *set == point && root.starts_with(scope))
        .map(|(_, _, hook)| hook.clone());
    if let Some(hook) = hook {
        hook(at);
    }
}

/// Runs `hook` at `point` for the searches under `scope`.
pub(super) fn set(scope: &Path, point: Point, hook: impl Fn(&Path) + Send + Sync + 'static) {
    HOOKS.lock().unwrap_or_else(PoisonError::into_inner).push((scope.to_path_buf(), point, Arc::new(hook)));
}

/// Removes the hooks under `scope`.
pub(super) fn clear(scope: &Path) {
    HOOKS.lock().unwrap_or_else(PoisonError::into_inner).retain(|(set, _, _)| !set.starts_with(scope));
}

/// A stream of a search of `root` ([`super::streamed`]), whose deadline [`expire`] can pass.
pub(super) fn control(root: &Path, ctl: &Arc<Control>) {
    let mut controls = CONTROLS.lock().unwrap_or_else(PoisonError::into_inner);
    controls.retain(|(_, ctl)| ctl.strong_count() > 0);
    controls.push((root.to_path_buf(), Arc::downgrade(ctl)));
}

/// Passes the deadline of every search under `scope` now.
pub(super) fn expire(scope: &Path) {
    for (_, ctl) in CONTROLS.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|(root, _)| root.starts_with(scope)) {
        if let Some(ctl) = ctl.upgrade() {
            ctl.forced.store(true, Ordering::SeqCst);
        }
    }
}

/// Passes the deadline the stream of every search under `scope` waits out itself, now: the answer of a producer
/// that does not answer.
pub(super) fn expire_stream(scope: &Path) {
    for (_, ctl) in CONTROLS.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|(root, _)| root.starts_with(scope)) {
        if let Some(ctl) = ctl.upgrade() {
            ctl.stream_forced.0.store(true, Ordering::SeqCst);
            ctl.stream_forced.1.notify_waiters();
        }
    }
}

/// Number of producers under `scope` currently parked on a full queue.
pub(super) fn parked(scope: &Path) -> usize {
    CONTROLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(root, _)| root.starts_with(scope))
        .filter_map(|(_, ctl)| ctl.upgrade())
        .map(|ctl| ctl.parked.load(Ordering::SeqCst))
        .sum()
}

//! What a test can observe of the text searches: per search root, the matches produced and the searches whose
//! producer is still alive.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::PoisonError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchProbe {
    pub found: u64,
    pub live: u64,
}

static ROOTS: Mutex<Option<HashMap<PathBuf, SearchProbe>>> = Mutex::new(None);

fn with<R>(root: &Path, f: impl FnOnce(&mut SearchProbe) -> R) -> R {
    let mut roots = ROOTS.lock().unwrap_or_else(PoisonError::into_inner);
    f(roots.get_or_insert_with(HashMap::new).entry(root.to_path_buf()).or_default())
}

pub fn search(root: &Path) -> SearchProbe {
    with(root, |p| *p)
}

/// The searches whose producer is alive, over every root under `scope`.
pub fn live_under(scope: &Path) -> u64 {
    let roots = ROOTS.lock().unwrap_or_else(PoisonError::into_inner);
    roots.as_ref().map_or(0, |roots| roots.iter().filter(|(root, _)| root.starts_with(scope)).map(|(_, p)| p.live).sum())
}

pub(super) fn found(root: &Path) {
    with(root, |p| p.found += 1);
}

pub(super) struct Live(PathBuf);

impl Live {
    pub(super) fn new(root: &Path) -> Self {
        with(root, |p| p.live += 1);
        Self(root.to_path_buf())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        with(&self.0, |p| p.live -= 1);
        ENDED.notify_waiters();
    }
}

/// Notified each time a search's scan ends and each time a producer's threads have all ended (a test hook: the
/// scheduler is told nothing of a given-up producer's end).
static ENDED: std::sync::LazyLock<tokio::sync::Notify> = std::sync::LazyLock::new(tokio::sync::Notify::new);

/// Notified each time a search's scan ends and each time a producer's threads have all ended.
pub fn changed() -> &'static tokio::sync::Notify {
    &ENDED
}

pub(super) fn ended() {
    ENDED.notify_waiters();
}

/// The streams with a producer made so far (refused ones included), and the order they answered in, each by its
/// number (its place among those made): at its refusal, or when its producer's threads ended, under the scheduler's
/// lock, which is when Node's server writes a search's answer (before the next one it dispatches can end).
static STREAMS: Mutex<(u64, Vec<u64>)> = Mutex::new((0, Vec::new()));

/// Notified each time a stream is made.
static MADE: std::sync::LazyLock<tokio::sync::Notify> = std::sync::LazyLock::new(tokio::sync::Notify::new);

/// The streams made so far: the next one made is this number.
pub fn streams_made() -> u64 {
    STREAMS.lock().unwrap_or_else(PoisonError::into_inner).0
}

/// The streams, by number, in the order they answered.
pub fn answer_order() -> Vec<u64> {
    STREAMS.lock().unwrap_or_else(PoisonError::into_inner).1.clone()
}

/// Notified each time a stream is made.
pub fn made() -> &'static tokio::sync::Notify {
    &MADE
}

pub(super) fn stream_made() -> u64 {
    let number = {
        let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
        streams.0 += 1;
        streams.0 - 1
    };
    MADE.notify_waiters();
    number
}

pub(super) fn answered(number: u64) {
    STREAMS.lock().unwrap_or_else(PoisonError::into_inner).1.push(number);
}

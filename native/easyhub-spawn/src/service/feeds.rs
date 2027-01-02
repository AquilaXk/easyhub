//! Scoped feeds of the process layer: one frame publisher per feed, and the `process:<handle>`
//! feeds that carry a process's (or a terminal tab's) output.

mod publisher;
mod pump;
#[cfg(all(test, feature = "core-test"))]
mod tests;

use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use easyhub_core_api::error::CoreError;
use easyhub_core_api::feed::AttachDecision;
use easyhub_core_api::feed::AttachRequest;
use easyhub_core_api::feed::FeedPosition;
use easyhub_core_api::feed::FeedSource;
use easyhub_core_api::feed::ResumeFrom;
use easyhub_core_api::feed::ScopedFeeds;
use easyhub_core_api::feed::Window;
use easyhub_core_api::ids::SubscriptionId;
use easyhub_protocol::FeedId;
use easyhub_protocol::ProcessHandle;
use serde_json::json;

pub(crate) use self::publisher::FramePublisher;
use self::publisher::TerminalScreen;
use crate::feed::Feed;
use crate::manager::LocalProcessManager;
use crate::terminal::PumpTell;
use crate::terminal::TerminalId;

/// Exited processes whose feed stays attachable (replay of a finished run).
const RETAINED_FEEDS: usize = 256;

/// The terminal lane: every terminal tab's output as Node's relay lane sent it to a phone, each frame naming its tab (`processHandle`).
/// Node's relay pushed `termData` of every running terminal to every phone reading the terminal lane, the tabs the desktop or another
/// phone opened included, from their first output (remote-relay-push-lanes.ts:85-100): a phone that reads the lane subscribes this one
/// feed, which a tab's first output finds subscribed whoever opened the tab.
pub const TERMINAL_LANE_FEED: &str = "process:relay";

/// How long the pump waits for a change to reach the clients before the output that follows it (see `PumpTell`).
const ORDER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Where the relay feed's pump tells a terminal how far it has taken the output (see [`PumpTell`]); asked once, by the pump that starts.
pub(crate) type RelayOrderOf = Box<dyn FnOnce() -> Option<PumpTell> + Send>;

/// The terminal a tab's feed carries, fixed when its spawn opens the feed ([`ProcessFeeds::terminal_opened`]).
struct TerminalOutput {
    id: TerminalId,
    /// That terminal's own process output: the pump and a cut read it, never whatever process the handle names by then.
    output: Arc<Feed>,
    order: Mutex<Option<RelayOrderOf>>,
}

struct Entry {
    handle: ProcessHandle,
    publisher: FramePublisher,
    /// A terminal tab: its output also goes on the terminal lane ([`TERMINAL_LANE_FEED`]) as Node's relay lane sent it to a phone (see
    /// [`super::relay_buffer`]).
    relay: bool,
    /// A terminal feed: holds the shared zero-copy replay screen built on demand only when a
    /// snapshot is encoded; `None` for a process feed (whose replay is the feed's ring).
    screen: Option<Arc<Mutex<TerminalScreen>>>,
    /// The terminal a tab's feed carries; none for a process's feed. Every frame the feed and the terminal lane carry of it names it, as
    /// the answers and the tab list do.
    terminal: Option<TerminalOutput>,
    started: AtomicBool,
    finished: AtomicBool,
    /// Queued for eviction already (see `ProcessFeeds::retire`).
    retired: AtomicBool,
    /// The holds out, each as the output offset the pump may still publish up to (see [`FeedHold`]).
    hold: tokio::sync::watch::Sender<Vec<u64>>,
    /// How often the pump has stopped for a hold. Tests only.
    #[cfg(test)]
    stopped: tokio::sync::watch::Sender<u64>,
    /// How often the pump has waited for a change to reach the clients before going on (see `PumpTell`). Tests only.
    #[cfg(test)]
    ordered: tokio::sync::watch::Sender<u64>,
    /// Runs once a claim's hold is taken (`ProcessFeeds::hold_new_output`). Tests only.
    #[cfg(test)]
    after_mark: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Told the bytes of output the pump has taken, after each output event went through the relay buffer (`u64::MAX` when it ends):
    /// a terminal tab's activity changes wait for it (`SpawnedTerminal::order`).
    taken: OnceLock<PumpTell>,
    /// The output offset the pump has published up to (`u64::MAX` once it ended): a terminal attach waits for it to reach the tab's
    /// replay position, so the replay and the frames that follow the subscription meet without a gap or an overlap.
    published: tokio::sync::watch::Sender<u64>,
}

/// A terminal's feed, for an attach that cuts the replay and the subscription at one output offset (see
/// [`ProcessFeeds::terminal_cut`]).
pub(crate) struct TerminalCut {
    feeds: Arc<ProcessFeeds>,
    entry: Arc<Entry>,
}

/// How long an attach waits for the pump to publish what its replay holds (the pump is held back by another call's hold, or is stuck).
const CUT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);

impl TerminalCut {
    pub(crate) fn position(&self) -> FeedPosition {
        self.entry.publisher.feed.position()
    }

    /// Holds the pump from publishing output past `offset` (taken by the caller under the lock that appends the output).
    pub(crate) fn hold_at(&self, offset: u64) -> FeedHold {
        self.entry.hold_from(offset)
    }

    /// Returns once the pump has published the output up to `offset` (or ended, or [`CUT_DEADLINE`] passed).
    pub(crate) async fn published(&self, offset: u64) {
        let mut seen = self.entry.published.subscribe();
        let _ = tokio::time::timeout(CUT_DEADLINE, seen.wait_for(|at| *at >= offset)).await;
    }

    /// The feed the cut is of, for the subscription that goes on from it: never the id's feed as it is by then, which may be another
    /// terminal's.
    pub(crate) fn source(&self) -> Arc<dyn FeedSource> {
        Arc::new(Gate { feeds: Arc::clone(&self.feeds), entry: Arc::clone(&self.entry) })
    }
}

/// A call's hold on its tab's feed: until it is dropped, the pump publishes no output past the hold's offset (on the feed or in a relay
/// flush) and no exit.
/// Node answered `termEnsure` and `termDispose` in-process before the output they cause (a new shell's first output, a killed shell's last
/// output and exit line: its PTY reports them later, on its own event), so the phone sees the answer first; the hold (offset 0: nothing
/// at all) makes the core's pump wait for the answer instead of racing it. A claim's hold (see [`ProcessFeeds::hold_new_output`]) lets
/// the output already in the feed through.
pub(crate) struct FeedHold(Arc<Entry>, u64);

impl Drop for FeedHold {
    fn drop(&mut self) {
        let offset = self.1;
        self.0.hold.send_modify(|holds| {
            if let Some(at) = holds.iter().position(|held| *held == offset) {
                holds.swap_remove(at);
            }
        });
    }
}

impl Entry {
    fn hold(self: &Arc<Self>) -> FeedHold {
        self.hold_from(0)
    }

    fn hold_from(self: &Arc<Self>, offset: u64) -> FeedHold {
        self.hold.send_modify(|holds| holds.push(offset));
        FeedHold(Arc::clone(self), offset)
    }

    fn close(&self) {
        self.publisher.close();
    }
}

type ExitNotify = Arc<dyn Fn(&str) + Send + Sync>;

/// The `process:<handle>` feeds. A feed is pumped from its process's event stream, starting at
/// the first attach, so the first subscriber is registered before any frame exists and the
/// process's whole retained output reaches it as live frames.
pub struct ProcessFeeds {
    manager: LocalProcessManager,
    scoped: Arc<dyn ScopedFeeds>,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    finished: Mutex<VecDeque<Arc<Entry>>>,
    on_exit: OnceLock<ExitNotify>,
    /// The terminal lane ([`TERMINAL_LANE_FEED`]), live for the life of the core.
    lane: FramePublisher,
}

/// What `feed()` hands the server: attaches like the feed and starts its pump once.
struct Gate {
    feeds: Arc<ProcessFeeds>,
    entry: Arc<Entry>,
}

impl FeedSource for Gate {
    fn feed_id(&self) -> FeedId {
        self.entry.publisher.id().clone()
    }

    fn position(&self) -> FeedPosition {
        self.entry.publisher.feed.position()
    }

    fn attach(&self, req: AttachRequest) -> Result<AttachDecision, CoreError> {
        let decision = self.entry.publisher.source().attach(req)?;
        self.feeds.start_once(&self.entry);
        Ok(decision)
    }

    fn carries(&self, sub: &SubscriptionId, window: &Window, resume: &ResumeFrom) -> Option<AttachDecision> {
        self.entry.publisher.source().carries(sub, window, resume)
    }

    fn detach(&self, sub: SubscriptionId) {
        self.entry.publisher.source().detach(sub);
    }
}

impl ProcessFeeds {
    pub fn new(manager: LocalProcessManager, scoped: Arc<dyn ScopedFeeds>) -> Arc<Self> {
        let lane = FramePublisher::create(scoped.as_ref(), FeedId::from(TERMINAL_LANE_FEED), json!({}));
        Arc::new(Self { manager, scoped, entries: Mutex::new(HashMap::new()), finished: Mutex::new(VecDeque::new()), on_exit: OnceLock::new(), lane })
    }

    /// Called with the handle of every process whose feed saw its exit.
    pub fn on_exit(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        let _ = self.on_exit.set(Arc::new(hook));
    }

    /// The feed of `handle`, created on first use. A terminal feed (`text`) also keeps the screen
    /// text for its snapshot. A finished run's feed is replaced when the same handle runs again.
    pub(crate) fn feed(self: &Arc<Self>, handle: &str, text: bool) -> Arc<dyn FeedSource> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = entries.get(handle) {
            let rerun = entry.finished.load(Ordering::Acquire) && self.manager.info(&entry.handle).is_ok_and(|info| info.exit.is_none());
            if !rerun {
                return Arc::new(Gate { feeds: Arc::clone(self), entry: Arc::clone(entry) });
            }
            entry.close();
        }
        let entry = self.new_entry(handle, text, None);
        entries.insert(handle.to_owned(), Arc::clone(&entry));
        Arc::new(Gate { feeds: Arc::clone(self), entry })
    }

    fn new_entry(&self, handle: &str, text: bool, terminal: Option<TerminalOutput>) -> Arc<Entry> {
        let feed_id = FeedId::from(format!("process:{handle}"));
        let (screen, publisher) = if text {
            let screen = TerminalScreen::new();
            let publisher = FramePublisher::create_screen(self.scoped.as_ref(), feed_id, Arc::clone(&screen));
            (Some(screen), publisher)
        } else {
            (None, FramePublisher::create(self.scoped.as_ref(), feed_id, json!({})))
        };
        Arc::new(Entry {
            handle: ProcessHandle::from(handle),
            publisher,
            relay: text,
            screen,
            terminal,
            started: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            hold: tokio::sync::watch::Sender::new(Vec::new()),
            #[cfg(test)]
            stopped: tokio::sync::watch::Sender::new(0),
            #[cfg(test)]
            ordered: tokio::sync::watch::Sender::new(0),
            #[cfg(test)]
            after_mark: Mutex::new(None),
            taken: OnceLock::new(),
            published: tokio::sync::watch::Sender::new(0),
        })
    }

    /// The terminal lane's source, for a reader that makes the pump fill the relay buffer. Tests only.
    #[cfg(test)]
    pub(crate) fn lane_source(&self) -> Arc<dyn FeedSource> {
        self.lane.source()
    }

    /// How many frames the terminal lane has published. Tests only.
    #[cfg(test)]
    pub(crate) fn lane_seq(&self) -> u64 {
        self.lane.feed.position().seq
    }

    /// A new terminal of the tab `handle`, opened by its spawn once and before the tab is listed, so the spawns of an id open their
    /// terminals in their own order. Its feed carries that terminal's own process output (`output`) and is the handle's feed from now
    /// on; the earlier terminal's (ended, or still publishing its end) is retired, as a disposed tab's is.
    pub(crate) fn terminal_opened(&self, handle: &str, terminal: TerminalId, output: Arc<Feed>, order: RelayOrderOf) {
        let entry = self.new_entry(handle, true, Some(TerminalOutput { id: terminal, output, order: Mutex::new(Some(order)) }));
        let replaced = self.entries.lock().unwrap_or_else(|e| e.into_inner()).insert(handle.to_owned(), entry);
        if let Some(replaced) = replaced {
            self.retire(vec![replaced]);
        }
    }

    /// The feed of `terminal` while it is the handle's: `None` once a later terminal of the id was opened, or the tab was disposed.
    fn terminal_feed(&self, handle: &str, terminal: &TerminalId) -> Option<Arc<Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).get(handle).filter(|entry| entry.terminal.as_ref().is_some_and(|of| &of.id == terminal)).cloned()
    }

    /// Starts the pump of `entry` unless it runs; a terminal's relay order is asked once, for the pump that starts.
    fn start_once(self: &Arc<Self>, entry: &Arc<Entry>) {
        if !entry.started.swap(true, Ordering::AcqRel) {
            let order = entry.terminal.as_ref().and_then(|of| of.order.lock().unwrap_or_else(|e| e.into_inner()).take());
            if let Some(tell) = order.and_then(|order| order()) {
                let _ = entry.taken.set(tell);
            }
            Arc::clone(self).start_pump(Arc::clone(entry));
        }
    }

    /// The feed of `terminal`, pumping, with a hold taken before its pump can publish anything; `None` when it is no longer the
    /// handle's.
    pub(crate) fn open_terminal(self: &Arc<Self>, handle: &str, terminal: &TerminalId) -> Option<FeedHold> {
        let entry = self.terminal_feed(handle, terminal)?;
        let held = entry.hold();
        self.start_once(&entry);
        Some(held)
    }

    /// The feed of `terminal`, live and pumping (as [`Self::open_terminal`], without a hold), for an attach that cuts its replay and its
    /// subscription at one output offset.
    pub(crate) fn terminal_cut(self: &Arc<Self>, handle: &str, terminal: &TerminalId) -> Option<TerminalCut> {
        let entry = self.terminal_feed(handle, terminal)?;
        self.start_once(&entry);
        Some(TerminalCut { feeds: Arc::clone(self), entry })
    }

    /// Holds the feed of `terminal` (see [`FeedHold`]); `None` when it is no longer the handle's.
    pub(crate) fn hold(&self, handle: &str, terminal: &TerminalId) -> Option<FeedHold> {
        Some(self.terminal_feed(handle, terminal)?.hold())
    }

    /// Holds back what the terminal of `handle` writes from now on, and every relay flush and the exit, but not the output already in its
    /// feed (see [`FeedHold`]); `None` when it has no terminal's feed. A process that is gone writes nothing more.
    /// The cut and the hold are one step under the lock of the terminal's output: output the shell writes after the cut is never taken
    /// unheld.
    pub(crate) fn hold_new_output(&self, handle: &str) -> Option<FeedHold> {
        let entry = self.entries.lock().unwrap_or_else(|e| e.into_inner()).get(handle).cloned()?;
        let held = entry.terminal.as_ref()?.output.mark_then(|offset| entry.hold_from(offset));
        #[cfg(test)]
        if let Some(seam) = entry.after_mark.lock().unwrap().take() {
            seam();
        }
        Some(held)
    }

    /// Retires the feed of `terminal`, a disposed tab's: a new tab of the same id gets a feed of its own, and this one stays attached until
    /// it is evicted like any finished feed, so a subscriber still gets what the shell wrote while it was killed (Node's pty keeps
    /// delivering after dispose: golden.json, trace.order, the output of term_ph2b after its termDispose) and its `process/exited`, which
    /// ends the subscriber's reading (the phone's adapter leaves the feed on it). It is never closed here, finished or not: a close ends
    /// the lanes at once and drops frames a subscriber has not read yet.
    pub(crate) fn close(&self, handle: &str, terminal: &TerminalId) {
        let removed = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let own = entries.get(handle).is_some_and(|entry| entry.terminal.as_ref().is_some_and(|of| &of.id == terminal));
            if own { entries.remove(handle) } else { None }
        };
        if let Some(entry) = removed {
            self.retire(vec![entry]);
        }
    }

    /// Queues finished or retired feeds for eviction; the oldest beyond [`RETAINED_FEEDS`] are closed.
    fn retire(&self, entries: Vec<Arc<Entry>>) {
        let evicted = {
            let mut finished = self.finished.lock().unwrap_or_else(|e| e.into_inner());
            let mut current = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            // An entry is queued once: a finished feed that is then closed (or closed while its pump ends) takes one slot.
            finished.extend(entries.into_iter().filter(|entry| !entry.retired.swap(true, Ordering::AcqRel)));
            let mut evicted = Vec::new();
            while finished.len() > RETAINED_FEEDS {
                let Some(old) = finished.pop_front() else { break };
                if current.get(old.handle.as_str()).is_some_and(|live| Arc::ptr_eq(live, &old)) {
                    current.remove(old.handle.as_str());
                }
                evicted.push(old);
            }
            evicted
        };
        for old in evicted {
            old.close();
        }
    }
}

#[cfg(test)]
impl ProcessFeeds {
    /// Opens `terminal` on the process running under `handle` (spawned outside the tab layer), as a tab's spawn does, and holds its feed
    /// as an ensure does.
    pub(crate) fn open_spawned(self: &Arc<Self>, handle: &str, terminal: &TerminalId, order: impl FnOnce() -> Option<PumpTell> + Send + 'static) -> FeedHold {
        let output = self.manager.feed_of(&ProcessHandle::from(handle)).expect("a process runs under the handle");
        self.terminal_opened(handle, terminal.clone(), output, Box::new(order));
        self.open_terminal(handle, terminal).expect("the terminal just opened is the handle's")
    }

    /// The holds out on the current feed of `handle`, as they change.
    pub(crate) fn holds_of(&self, handle: &str) -> tokio::sync::watch::Receiver<Vec<u64>> {
        self.entries.lock().unwrap().get(handle).expect("the feed exists").hold.subscribe()
    }

    /// How often the pump of the current feed of `handle` has waited for a change to reach the clients, as it changes.
    #[cfg(all(test, feature = "core-test", windows))]
    pub(crate) fn orderings_of(&self, handle: &str) -> tokio::sync::watch::Receiver<u64> {
        self.entries.lock().unwrap().get(handle).expect("the feed exists").ordered.subscribe()
    }

    /// Where the current feed of `handle` stands.
    #[cfg(all(test, feature = "core-test", windows))]
    pub(crate) fn position_of(&self, handle: &str) -> FeedPosition {
        self.entries.lock().unwrap().get(handle).expect("the feed exists").publisher.feed.position()
    }

    /// Whether `handle` has a feed now.
    #[cfg(all(test, feature = "core-test", windows))]
    pub(crate) fn has_feed(&self, handle: &str) -> bool {
        self.entries.lock().unwrap().contains_key(handle)
    }

    /// The output offset the pump of the current feed of `handle` has published up to, as it changes.
    pub(crate) fn published_of(&self, handle: &str) -> tokio::sync::watch::Receiver<u64> {
        self.entries.lock().unwrap().get(handle).expect("the feed exists").published.subscribe()
    }

    /// How often the pump of the current feed of `handle` has stopped for a hold, as it changes.
    pub(crate) fn stops_of(&self, handle: &str) -> tokio::sync::watch::Receiver<u64> {
        self.entries.lock().unwrap().get(handle).expect("the feed exists").stopped.subscribe()
    }

    /// The next claim's hold on `handle` runs `seam` once it is taken.
    pub(crate) fn after_mark(&self, handle: &str, seam: impl FnOnce() + Send + 'static) {
        *self.entries.lock().unwrap().get(handle).expect("the feed exists").after_mark.lock().unwrap() = Some(Box::new(seam));
    }
}

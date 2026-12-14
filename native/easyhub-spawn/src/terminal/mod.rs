//! Terminal tabs (DS §6.3): the tab layer over PTY handles of the one process manager. A tab is a
//! PTY process owned by `ProcessOwner::TerminalTab` plus what the Node `terminal-manager.ts` kept
//! beside it: the replay window, shell-integration markers and the activity they drive, the
//! size owner, and output flow control. The size owner is Node's claim model: a view that claims
//! the size (a phone) holds it for [`SIZE_OWNER_LEASE`] unless it renews, the newest claim owns,
//! a claim of zero size releases it, and a resize without a claim is ignored while any claim
//! stands. The timers here run on the core ticker: the size lease, a view's focus lease (30 s, renewed
//! by the renderer's 10 s heartbeat, or ended by an unfocus or the connection closing), and the 50 ms
//! after which marker text held back with no further chunk is released (the next chunk or the end of
//! the stream releases it too).

mod bridge;
mod claims;
#[cfg(feature = "lease-clock")]
mod clock_control;
mod input_mode;
mod integration;
mod markers;
mod profiles;
mod replay;
mod spawn;
mod tab;
mod teardown;
mod types;

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

#[cfg(test)]
use easyhub_core_api::domain::common::AbsPath;
#[cfg(all(test, feature = "core-test"))]
use easyhub_core_api::domain::process::CommandSpec;
#[cfg(all(test, feature = "core-test"))]
use easyhub_core_api::domain::process::EnvSpec;
use easyhub_core_api::domain::process::ExitStatus;
#[cfg(all(test, feature = "core-test"))]
use easyhub_core_api::domain::process::OutputMode;
use easyhub_core_api::domain::process::OutputStream;
use easyhub_core_api::domain::process::ProcessError;
#[cfg(all(test, feature = "core-test"))]
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessExit;
use easyhub_core_api::domain::process::ProcessManager;
#[cfg(all(test, feature = "core-test"))]
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::PtySize;
#[cfg(all(test, feature = "core-test"))]
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_protocol::ProcessHandle;
use tokio::sync::OnceCell;
use tokio::sync::watch;

pub use bridge::TerminalBridgeHost;
pub use bridge::terminal_command_input;
pub use claims::{HELD_FLUSH, SIZE_OWNER_LEASE};
pub use input_mode::MAX_FEED_BYTES;
pub use input_mode::MAX_KITTY_STACK_DEPTH;
pub use input_mode::MAX_PENDING_BYTES;
pub use input_mode::MAX_RESPONSES_PER_FEED;
pub use input_mode::TerminalInputModeFeedResult;
pub use input_mode::TerminalInputModeState;
pub use input_mode::TerminalInputModeTracker;
pub use integration::Integration;
pub use integration::SpawnPlan;
pub use integration::SpawnProfile;
pub use integration::plan_shell_integration;
pub use markers::ActivityState;
pub use markers::ActivityTracker;
pub use markers::AttentionScanner;
pub use markers::FOCUS_LEASE;
pub use markers::MAX_ATTENTION_PENDING_BYTES;
pub use markers::Marker;
pub use markers::MarkerScanner;
pub use markers::Utf8Decoder;
pub use profiles::ShellProfile;
pub use profiles::ShellProfileInfo;
pub use replay::REPLAY_BUFFER_LIMIT;
pub use replay::Replay;
pub use replay::ReplayBuffer;
pub use replay::cursor_epoch;
pub use tab::PumpPoint;
pub use types::Attached;
pub use types::CHILD_ENV_SCRUB;
pub use types::EnsureRequest;
#[cfg(feature = "core-test")]
pub use types::GateWaitingHook;
#[cfg(feature = "lease-clock")]
pub use types::LeaseClockSetting;
pub use types::OnDisposeHook;
pub use types::OnSpawnHook;
pub use types::Published;
pub use types::PumpTell;
pub use types::SessionTab;
pub use types::SizeOwner;
pub use types::SizeOwnerChange;
pub use types::SpawnedTerminal;
pub use types::TabEntry;
pub use types::TerminalConfig;
pub use types::TerminalError;
pub use types::TerminalEvents;
pub use types::TerminalId;
pub use types::is_path_under_root;

#[cfg(all(test, feature = "core-test"))]
use self::spawn::Claim;
use self::types::DEFAULT_COLS;
use self::types::DEFAULT_ROWS;
use self::types::HANG_UP_GRACE;
use self::types::SESSION_TERMINAL_PREFIX;
use self::types::clamp_size;
use self::types::default_profile;
use self::types::normalize_root;
use self::types::requestable_id;
#[cfg(test)]
use self::types::resolve_cwd;
use self::types::run_name;
use self::types::shell_label;
use self::types::start_dir;
use crate::feed::Feed;
use crate::manager::LocalProcessManager;
#[cfg(all(test, feature = "core-test"))]
use crate::manager::SpawnOptions;
pub use crate::pty_worker::DetachedWorkerConfig;
pub use crate::pty_worker::DetachedWorkerInfo;
use claims::Claims;
#[cfg(feature = "lease-clock")]
use claims::ManualLeaseClock;
#[cfg(test)]
use tab::RelayOrder;
use tab::{Tab, TabFilter, TabState};

enum Slot {
    /// A spawn for this id is under way; waiters are woken when the sender is dropped.
    Spawning(watch::Receiver<()>),
    Live(Arc<Tab>),
}

/// Input a tab's queue was full for (see [`TerminalTabs::write`]). One per connection at most: the notification that made it pauses its
/// connection's reader until it is written, so what a connection can leave here is one message, bounded by the transport's frame limit.
/// Node had no bound (node-pty queues whatever `pty.write` is given, so a phone typing faster than the shell reads grew the desktop's
/// memory without end); here the queue's capacity and that one paused message are the most a connection holds.
pub struct PendingInput {
    manager: LocalProcessManager,
    tab: Arc<Tab>,
    bytes: Vec<u8>,
}

impl PendingInput {
    /// Waits for room in the tab's input queue and writes the input; a tab that has gone meanwhile takes nothing, as Node's killed pty did.
    pub async fn finish(self) {
        let _ = self
            .manager
            .write_input_wait_on_admission(&self.tab.handle, self.bytes, |bytes| {
                TerminalTabs::note_input(&self.tab, std::str::from_utf8(bytes).expect("terminal input is UTF-8"));
            })
            .await;
    }
}

pub struct TerminalTabs {
    manager: LocalProcessManager,
    config: TerminalConfig,
    tabs: Arc<Mutex<HashMap<String, Slot>>>,
    claims: Arc<Claims>,
    cursor_floors: Mutex<HashMap<String, u64>>,
    sequence: AtomicU64,
    /// Creation order of tabs (their `seq`).
    created: AtomicU64,
    /// This run's name, the `core` of its terminals ([`TerminalId`]).
    core: Arc<str>,
    /// Spawns so far: the `incarnation` of the latest terminal.
    spawned: AtomicU64,
    disposed: std::sync::atomic::AtomicBool,
    profiles: OnceCell<Vec<ShellProfile>>,
}

impl TerminalTabs {
    pub fn new(manager: LocalProcessManager, config: TerminalConfig) -> Self {
        let tabs = Arc::new(Mutex::new(HashMap::new()));
        let claims = Arc::new(Claims {
            map: Mutex::new(HashMap::new()),
            gates: std::array::from_fn(|_| Mutex::new(())),
            tabs: Arc::clone(&tabs),
            events: Arc::clone(&config.events),
            epoch: AtomicU64::new(0),
            #[cfg(feature = "lease-clock")]
            manual: config.lease_clock.as_ref().map(|setting| ManualLeaseClock { now: Mutex::new(std::time::Duration::ZERO), secret: setting.secret.clone() }),
            #[cfg(feature = "core-test")]
            gate_waiting: config.gate_waiting.clone(),
        });
        #[cfg(feature = "lease-clock")]
        if let Some(setting) = &config.lease_clock {
            Claims::serve_manual_clock(&claims, setting.dir.clone());
        }
        Self {
            manager,
            claims,
            config,
            tabs,
            cursor_floors: Mutex::new(HashMap::new()),
            sequence: AtomicU64::new(0),
            created: AtomicU64::new(0),
            core: run_name(),
            spawned: AtomicU64::new(0),
            disposed: std::sync::atomic::AtomicBool::new(false),
            profiles: OnceCell::new(),
        }
    }

    fn table(&self) -> MutexGuard<'_, HashMap<String, Slot>> {
        self.tabs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn live(&self, id: &str) -> Option<Arc<Tab>> {
        match self.table().get(id) {
            Some(Slot::Live(tab)) => Some(Arc::clone(tab)),
            _ => None,
        }
    }

    fn running(&self, id: &str) -> Option<Arc<Tab>> {
        self.live(id).filter(|tab| tab.running())
    }

    fn all_tabs(&self) -> Vec<Arc<Tab>> {
        self.table()
            .values()
            .filter_map(|slot| match slot {
                Slot::Live(tab) => Some(Arc::clone(tab)),
                Slot::Spawning(_) => None,
            })
            .collect()
    }

    fn is_disposed(&self) -> bool {
        self.disposed.load(Ordering::Acquire)
    }

    fn terminal_of(&self, tab: &Tab) -> TerminalId {
        TerminalId { core: Arc::clone(&self.core), incarnation: tab.incarnation }
    }

    fn attached(&self, tab: &Tab) -> Attached {
        let state = tab.lock();
        let (replay_lead, replay) = state.buffer.read_window();
        let input_mode_preamble = state.trimmed_input_mode_preamble();
        drop(state);
        Attached { id: tab.id.clone(), replay, replay_lead, input_mode_preamble, terminal: self.terminal_of(tab), size_owner: self.claims.owner_of(&tab.id) }
    }

    // ----- profiles -------------------------------------------------------------------------

    async fn detected(&self) -> &Vec<ShellProfile> {
        self.profiles.get_or_init(|| profiles::detect(&self.manager)).await
    }

    /// Every shell found on this machine, for the terminal strip's picker.
    pub async fn profiles(&self) -> Vec<ShellProfileInfo> {
        profiles::list(self.detected().await)
    }

    /// Resolves a client-chosen profile id (see [`profiles::resolve`]).
    pub async fn resolve_profile(&self, id: &str) -> Option<SpawnProfile> {
        profiles::resolve(self.detected().await, id)
    }

    // ----- reading --------------------------------------------------------------------------

    /// Read-only: the tabs of one session's terminal, ordered by tab number. Tab 1 is
    /// `session-terminal:<sessionId>`, tab n is `...:<n>`. Other sessions' terminals are never
    /// visible through this.
    pub fn session_tabs(&self, session_id: &str) -> Vec<SessionTab> {
        let base = format!("{SESSION_TERMINAL_PREFIX}{session_id}");
        let mut tabs: Vec<SessionTab> = self
            .all_tabs()
            .into_iter()
            .filter_map(|tab| {
                let number = if tab.id == base {
                    1
                } else {
                    let suffix = tab.id.strip_prefix(&format!("{base}:"))?;
                    let digits_ok = !suffix.is_empty() && !suffix.starts_with('0') && suffix.bytes().all(|b| b.is_ascii_digit());
                    if !digits_ok {
                        return None;
                    }
                    suffix.parse::<u32>().ok()?
                };
                Some(SessionTab { tab: number, id: tab.id.clone(), shell: tab.shell.clone(), running: tab.running(), cwd: tab.cwd.clone() })
            })
            .collect();
        tabs.sort_by_key(|tab| tab.tab);
        tabs
    }

    /// Read-only: output of one terminal after `since` (all retained output when omitted). It
    /// does not consume or alter the replay window.
    pub fn snapshot(&self, id: &str, since: Option<u64>) -> Option<Replay> {
        let tab = self.live(id)?;
        let state = tab.lock();
        Some(match since {
            None => Replay { text: state.buffer.read(), cursor: state.buffer.cursor(), reset: state.buffer.trimmed() },
            Some(cursor) => state.buffer.read_since(cursor),
        })
    }

    /// Subscribes to `(cursor, exited)` updates for a live terminal tab so callers can await
    /// new output or exit without polling.
    pub fn subscribe_output(&self, id: &str) -> Option<watch::Receiver<(u64, bool)>> {
        self.live(id).map(|tab| tab.output_tx.subscribe())
    }

    /// Every open tab with who owns its size, ordered by id: the `terminalTabs` section.
    pub fn list_tabs(&self) -> Vec<TabEntry> {
        let mut entries: Vec<TabEntry> = self
            .all_tabs()
            .into_iter()
            .map(|tab| {
                let running = !tab.lock().exited;
                TabEntry {
                    id: tab.id.clone(),
                    shell: tab.shell.clone(),
                    running,
                    cwd: tab.cwd.clone(),
                    terminal: self.terminal_of(&tab),
                    size_owner: self.claims.owner_of(&tab.id),
                }
            })
            .collect();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        entries
    }

    /// Every live tab whose activity is known, in creation order (Node's `activitySnapshot`).
    pub fn activity_snapshot(&self) -> Vec<(String, ActivityState)> {
        let mut states: Vec<(u64, String, ActivityState)> = self
            .all_tabs()
            .into_iter()
            .filter_map(|tab| {
                let state = tab.lock();
                (!state.exited).then(|| state.activity.state()).flatten().map(|s| (tab.seq, tab.id.clone(), s))
            })
            .collect();
        states.sort_by_key(|(seq, ..)| *seq);
        states.into_iter().map(|(_, id, state)| (id, state)).collect()
    }

    /// Where the tab `id` stands in creation order, if it is open.
    pub fn creation_order(&self, id: &str) -> Option<u64> {
        self.live(id).map(|tab| tab.seq)
    }

    /// Who owns this PTY's size right now, if anyone.
    pub fn size_owner(&self, id: &str) -> Option<SizeOwner> {
        self.claims.owner_of(id)
    }

    /// Holds the size-claim gate of `id` on a thread of its own until the returned sender goes; returns once it is held. Tests only.
    #[cfg(test)]
    pub(crate) fn hold_claim_gate(&self, id: &str) -> std::sync::mpsc::Sender<()> {
        let (claims, id) = (Arc::clone(&self.claims), id.to_owned());
        let (held, taken) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _gate = claims.gate(&id);
            held.send(()).unwrap();
            let _ = released.recv();
        });
        taken.recv_timeout(std::time::Duration::from_secs(60)).expect("the gate holder took the claim gate within 60 s");
        release
    }

    // ----- input, size, focus, flow control -------------------------------------------------

    /// Types `data` into the tab; a missing or exited tab ignores it. Input the tab's queue has no room for yet is not dropped (Node's
    /// `pty.write` queued whatever it was given): it comes back as a [`PendingInput`] whose `finish` waits for room and writes it.
    #[must_use = "input the queue could not take yet is written by `PendingInput::finish`"]
    pub fn write(&self, id: &str, data: &str) -> Option<PendingInput> {
        let tab = self.running(id)?;
        let bytes = data.as_bytes().to_vec();
        match self.manager.write_input(&tab.handle, bytes.clone()) {
            Ok(()) => {
                Self::note_input(&tab, data);
                None
            }
            Err(ProcessError::Overloaded { .. }) => Some(PendingInput { manager: self.manager.clone(), tab, bytes }),
            _ => None,
        }
    }

    /// Unlike pane keystrokes, a tool-submitted command needs an acknowledgement that the PTY took all its input.
    pub async fn write_command(&self, id: &str, data: &str, admitted: impl FnOnce()) -> Result<(), ProcessError> {
        let tab = self.running(id).ok_or(ProcessError::AlreadyExited)?;
        self.manager
            .write_input_whole_on_admission(&tab.handle, data.as_bytes().to_vec(), |_| {
                admitted();
                Self::note_input(&tab, data);
            })
            .await
    }

    fn note_input(tab: &Tab, data: &str) {
        let mut state = tab.lock();
        if state.scanner.is_some() || state.activity.needs_input() {
            let change = state.activity.input(data);
            tab.publish_after_output(&mut state, change);
        }
    }

    /// Reports or clears CLI/TUI agent attention (`needs_input`) on a running terminal tab.
    pub fn set_needs_input(&self, id: &str, needs_input: bool) {
        let Some(tab) = self.running(id) else {
            return;
        };
        let mut state = tab.lock();
        let change = state.activity.set_needs_input(needs_input);
        tab.publish(&mut state, change);
    }

    /// A view reports its size (`terminal-manager.ts` `resize`). `client` is the connection of a
    /// phone claiming the size, empty for any other view (the desktop's pane, a phone that does not
    /// claim). A claim sets the PTY size, renews its lease, and the newest claim owns; a claim of
    /// zero size releases that connection's claim; any other view's resize is ignored while a claim
    /// stands.
    pub fn resize(&self, id: &str, cols: u32, rows: u32, client: &str) {
        if !client.is_empty() && !(cols > 0 && rows > 0) {
            self.claims.release(id, client, None);
            return;
        }
        let cols = clamp_size(cols, DEFAULT_COLS, 500);
        let rows = clamp_size(rows, DEFAULT_ROWS, 200);
        if client.is_empty() {
            self.claims.resize_unclaimed(id, cols, rows);
        } else {
            self.claims.claim(id, client, cols, rows);
        }
    }

    /// A view focused (or left) a tab; focusing clears `finished`. Focus is activity only: the size
    /// owner is whoever claimed it with [`Self::resize`].
    pub fn focus(&self, id: &str, client: &str, focused: bool) {
        self.focus_with(id, client, focused, None);
    }

    fn focus_with(&self, id: &str, client: &str, focused: bool, ticker: Option<&easyhub_rt::Ticker>) {
        let Some(tab) = self.running(id) else {
            return;
        };
        let client = if client.is_empty() { "desktop" } else { client };
        let mut state = tab.lock();
        let change = state.activity.set_focus(client, focused);
        if focused {
            // A repeated focus is the renewal: the view's lease starts again.
            let (weak, who) = (Arc::downgrade(&tab), client.to_owned());
            state.activity.lease_focus(client, |epoch| {
                Some(ticker.unwrap_or_else(|| easyhub_rt::ticker()).register(std::time::Instant::now() + FOCUS_LEASE, move || {
                    if let Some(tab) = weak.upgrade() {
                        drop(easyhub_rt::spawn("terminal-focus-lease", easyhub_rt::TaskClass::Work, async move {
                            tab.lock().activity.lapse_focus(&who, epoch);
                        }));
                    }
                }))
            });
        }
        tab.publish(&mut state, change);
    }

    /// A connection closed: its focus ends on every tab and the pause it held is released (a connection that died paused would
    /// otherwise leave the shell stopped for good). Its size claims are not released: Node's lease lapses them (a phone that
    /// reconnects holds a new connection id).
    pub fn connection_closed(&self, client: &str) {
        for tab in self.all_tabs() {
            let mut state = tab.lock();
            let change = state.activity.set_focus(client, false);
            tab.publish(&mut state, change);
            let released = state.paused_by.remove(client) && state.paused_by.is_empty();
            drop(state);
            if released {
                tab.sync_pause();
            }
        }
    }

    /// `client` pauses the producer itself so a sustained flood backs up into the shell instead of growing without bound. The
    /// producer stays paused until every connection that paused it has resumed or closed.
    pub fn pause_output(&self, id: &str, client: &str) {
        let Some(tab) = self.running(id) else {
            return;
        };
        let mut state = tab.lock();
        let first = state.paused_by.is_empty();
        if !state.paused_by.insert(client.to_owned()) || !first {
            return;
        }
        drop(state);
        tab.sync_pause();
    }

    pub fn resume_output(&self, id: &str, client: &str) {
        let Some(tab) = self.running(id) else {
            return;
        };
        let mut state = tab.lock();
        if !state.paused_by.remove(client) || !state.paused_by.is_empty() {
            return;
        }
        drop(state);
        tab.sync_pause();
    }
}

#[cfg(all(test, feature = "core-test"))]
mod bounded_waits;
#[cfg(all(test, feature = "core-test"))]
mod lock_order;

#[cfg(test)]
mod relative_cwd;

#[cfg(all(test, feature = "core-test"))]
mod held_flush;

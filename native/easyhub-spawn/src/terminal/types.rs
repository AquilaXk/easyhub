//! Public configuration, DTOs, hooks, and path/size helpers for terminal tabs.

use std::path::PathBuf;
use std::sync::Arc;

use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::PtySize;

#[cfg(feature = "lease-clock")]
use super::clock_control;
use super::integration::SpawnProfile;
use super::markers::ActivityState;
use super::replay::REPLAY_BUFFER_LIMIT;
use super::tab::PumpPoint;

/// Variables of the daemon's own identity that a user-facing child must not inherit (the
/// environment scrub of `env-scrub.mjs`).
pub const CHILD_ENV_SCRUB: &[&str] = &[
    "EASYHUB_ROOT",
    "NODE_ENV",
    "EASYHUB_DAEMON_HOST",
    "EASYHUB_WORKER_MODE",
    "EASYHUB_DAEMON_SPAWNED_FOR",
    "EASYHUB_SUPERVISOR_PID",
    "EASYHUB_SERVER_PID",
    "ELECTRON_RUN_AS_NODE",
];

pub(super) const SESSION_TERMINAL_PREFIX: &str = "session-terminal:";
/// How long a disposed tab's shell has to end after its terminal closed before its tree is ended: node-pty's own bound on the same step
/// (`windowsPtyAgent.js` `_getConsoleProcessList`, lines 213-217 of @homebridge/node-pty-prebuilt-multiarch 0.13: the console's process
/// list is awaited 5000 ms, then the shell's pid is killed).
pub(super) const HANG_UP_GRACE: std::time::Duration = std::time::Duration::from_millis(5000);
pub(super) const DEFAULT_COLS: u32 = 80;
pub(super) const DEFAULT_ROWS: u32 = 24;

/// Who owns a PTY's size right now.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SizeOwner {
    pub cols: u16,
    pub rows: u16,
    pub owner: String,
}

/// Ownership of a PTY's size changed. `owner` is empty and the size zero when nobody owns it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SizeOwnerChange {
    pub id: String,
    pub cols: u16,
    pub rows: u16,
    pub owner: String,
}

/// Where tab changes go (sections `terminalActivity` and the size-owner notification). Called
/// under the tab's lock, so changes arrive in order: an implementation only enqueues.
pub trait TerminalEvents: Send + Sync {
    /// `None` = unknown (no integration, or the shell exited).
    fn activity(&self, id: &str, state: Option<ActivityState>);
    fn size_owner(&self, change: &SizeOwnerChange);
    /// The tab's size claims were dropped by its disposal. Node announces no owner change for that (`forgetSizeClaims`), so this
    /// is no `size_owner` event: it only lets a consumer that holds the owners forget them, in the order of the other changes.
    fn size_claims_forgotten(&self, id: &str);
    /// Resolves once every change enqueued before it has reached the clients; `None` when the changes go out as they are enqueued.
    fn published(&self) -> Option<Published> {
        None
    }
}

/// Resolves once the changes enqueued before it have reached the clients (see [`TerminalEvents::published`]).
pub type Published = tokio::sync::oneshot::Receiver<()>;

/// How the relay feed's pump tells a tab where it is; what it returns is a publication the pump waits for before it goes on.
pub type PumpTell = Arc<dyn Fn(PumpPoint) -> Option<Published> + Send + Sync>;

pub type OnSpawnHook = Arc<dyn Fn(SpawnedTerminal<'_>) + Send + Sync>;
pub type OnDisposeHook = Arc<dyn Fn(&str, &TerminalId) + Send + Sync>;
#[cfg(feature = "core-test")]
pub type GateWaitingHook = Arc<dyn Fn(&str) + Send + Sync>;

pub struct TerminalConfig {
    /// EasyHub's own directory for shell startup files; without it only file-less integrations
    /// (PowerShell, cmd) apply.
    pub shell_integration_dir: Option<PathBuf>,
    /// Environment variables a tab's shell must not inherit.
    pub env_remove: Vec<String>,
    pub replay_limit: usize,
    /// Wall clock in milliseconds; read once per spawn, for the cursor epoch.
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub events: Arc<dyn TerminalEvents>,
    /// Told of each terminal a spawn made, once and before its tab is listed (see [`SpawnedTerminal`]).
    pub on_spawn: Option<OnSpawnHook>,
    /// Told of each terminal a disposal ended (by whoever disposed it), once its tab is out of the list and its process is ended.
    pub on_dispose: Option<OnDisposeHook>,
    /// Optional detached worker backend: when set, interactive PTYs run inside session/job-isolated
    /// worker subprocesses that survive daemon exit/upgrade and can be reattached.
    pub detached_worker: Option<crate::pty_worker::DetachedWorkerConfig>,
    /// Tests only: tabs run over pipes, not a PTY (which adds sequences of its own), so the bytes a scripted child writes are
    /// exactly the bytes the replay window holds. See `crate::scripted`.
    #[cfg(feature = "core-test")]
    pub piped: bool,
    /// Tests only: told the id whose claim gate a caller found taken, just before it waits for it. A test holds an
    /// announcement under the gate and waits for this signal, so "the call waits for the gate" is an event, not a quiet period.
    #[cfg(feature = "core-test")]
    pub gate_waiting: Option<GateWaitingHook>,
    /// The manual lease clock (see [`LeaseClockSetting`]); [`TerminalConfig::new`] takes it from the environment.
    #[cfg(feature = "lease-clock")]
    pub lease_clock: Option<LeaseClockSetting>,
}

/// Where the manual lease clock publishes its port and the run's secret a client must send first. A core started for a replay gets it
/// from `EASYHUB_TERMINAL_LEASE_CLOCK` (the directory) and `EASYHUB_TERMINAL_LEASE_CLOCK_SECRET`; a test passes its own, so tests in one
/// process do not share it.
#[cfg(feature = "lease-clock")]
#[derive(Clone, Debug)]
pub struct LeaseClockSetting {
    pub dir: PathBuf,
    /// Without a secret no client moves the clock.
    pub secret: Option<String>,
}

#[cfg(feature = "lease-clock")]
impl LeaseClockSetting {
    pub fn from_env() -> Option<Self> {
        let dir = std::env::var_os("EASYHUB_TERMINAL_LEASE_CLOCK")?;
        let secret = std::env::var(clock_control::SECRET_VAR).ok().filter(|s| !s.is_empty());
        Some(Self { dir: PathBuf::from(dir), secret })
    }
}

impl TerminalConfig {
    pub fn new(events: Arc<dyn TerminalEvents>) -> Self {
        Self {
            shell_integration_dir: None,
            env_remove: CHILD_ENV_SCRUB.iter().map(|v| (*v).to_owned()).collect(),
            replay_limit: REPLAY_BUFFER_LIMIT,
            now_ms: Arc::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)),
            events,
            on_spawn: None,
            on_dispose: None,
            detached_worker: None,
            #[cfg(feature = "core-test")]
            piped: false,
            #[cfg(feature = "core-test")]
            gate_waiting: None,
            #[cfg(feature = "lease-clock")]
            lease_clock: LeaseClockSetting::from_env(),
        }
    }

    pub(super) fn pty_size(&self, cols: u16, rows: u16) -> Option<PtySize> {
        #[cfg(feature = "core-test")]
        if self.piped {
            return None;
        }
        Some(PtySize { cols, rows })
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TerminalError {
    /// The manager was disposed.
    Disposed,
    /// The working directory is not an absolute path.
    InvalidCwd,
    Process(ProcessError),
}

/// `terminal/ensure` arguments beyond the tab id.
#[derive(Clone, Default, Debug)]
pub struct EnsureRequest {
    pub cwd: Option<String>,
    /// The resolved profile (see [`super::TerminalTabs::resolve_profile`]); `None` = the platform default.
    pub profile: Option<SpawnProfile>,
    pub cols: Option<u32>,
    pub rows: Option<u32>,
}

/// Which terminal a tab id names: the run of the tab layer it came from (another core, a restarted one included, has another `core`)
/// and its place among that run's spawns (a respawn and a new tab after a dispose are later ones). Incarnations are an order within one
/// run only; two runs' terminals have none.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TerminalId {
    pub core: Arc<str>,
    pub incarnation: u64,
}

/// A terminal a spawn made ([`TerminalConfig::on_spawn`]): the spawns of one tab id are made one after another, each told before its tab
/// is listed, so what is told of an id is in the order of its terminals.
pub struct SpawnedTerminal<'a> {
    pub id: &'a str,
    pub terminal: TerminalId,
    /// The terminal's own process output, which no later process of the tab id writes into.
    pub(crate) output: Arc<crate::feed::Feed>,
    /// Starts ordering the tab's activity changes after its output on the relay feed and returns where that feed's pump tells it how
    /// far it is (see `RelayOrder`); for the pump that starts, once. A tab gone by then has nothing to order.
    pub order: Box<dyn FnOnce() -> Option<PumpTell> + Send>,
}

/// What a view gets on opening or reattaching to a tab.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Attached {
    pub id: String,
    pub replay: String,
    /// The lone low surrogate Node's replay starts with when its window cut a non-BMP character, which `replay` cannot hold: it
    /// precedes `replay` ([`super::ReplayBuffer::read_window`]).
    pub replay_lead: Option<u16>,
    /// Input-mode restore preamble synthesized when the replay buffer has wrapped and earlier mode sequences were trimmed.
    pub input_mode_preamble: Option<String>,
    pub terminal: TerminalId,
    /// The size a connected view owns, which the opening view must follow.
    pub size_owner: Option<SizeOwner>,
}

/// One tab of a session's terminal, as the agent `terminal` tool sees it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SessionTab {
    pub tab: u32,
    pub id: String,
    pub shell: String,
    pub running: bool,
    pub cwd: Option<String>,
}

/// One open tab as the `terminalTabs` section lists it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TabEntry {
    pub id: String,
    pub shell: String,
    pub running: bool,
    pub cwd: Option<String>,
    pub terminal: TerminalId,
    pub size_owner: Option<SizeOwner>,
}

fn valid_id_chars(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `term_[A-Za-z0-9_-]{1,120}` or `session-terminal:<id>[:<n>]`.
pub(super) fn requestable_id(id: &str) -> bool {
    if let Some(rest) = id.strip_prefix("term_") {
        return valid_id_chars(rest, 120);
    }
    let Some(rest) = id.strip_prefix(SESSION_TERMINAL_PREFIX) else {
        return false;
    };
    match rest.split_once(':') {
        None => valid_id_chars(rest, 120),
        Some((session, tab)) => {
            valid_id_chars(session, 120) && (1..=3).contains(&tab.len()) && tab.bytes().all(|b| b.is_ascii_digit()) && !tab.starts_with('0')
        }
    }
}

/// Shell label for a spawn path: `C:\...\pwsh.exe` -> `pwsh`.
pub(super) fn shell_label(shell: &str) -> String {
    let file = shell.rsplit(['\\', '/']).next().unwrap_or(shell);
    let stem = if file.len() > 4 && file[file.len() - 4..].eq_ignore_ascii_case(".exe") { &file[..file.len() - 4] } else { file };
    if stem.is_empty() { shell.to_owned() } else { stem.to_owned() }
}

/// Slash-normalized, trailing-slash-free path; case-folded on Windows and macOS.
pub(super) fn normalize_root(value: &str) -> String {
    let path = value.replace('\\', "/");
    let path = path.trim_end_matches('/');
    if cfg!(any(windows, target_os = "macos")) { path.to_lowercase() } else { path.to_owned() }
}

/// `path` is `root` or lies inside it (the rule `dispose_under` uses).
pub fn is_path_under_root(root: &str, path: &str) -> bool {
    let base = normalize_root(root);
    let target = if path.is_empty() { String::new() } else { normalize_root(path) };
    !base.is_empty() && !target.is_empty() && (target == base || target.starts_with(&format!("{base}/")))
}

/// A relative `cwd` is taken against the core's working directory, as node-pty's spawn took it against Node's.
pub(super) fn resolve_cwd(cwd: &str) -> Result<PathBuf, TerminalError> {
    let cwd = PathBuf::from(cwd);
    if cwd.is_absolute() {
        return Ok(cwd);
    }
    Ok(std::env::current_dir().map_err(|_| TerminalError::InvalidCwd)?.join(cwd))
}

pub(super) fn default_profile() -> SpawnProfile {
    SpawnProfile {
        path: if cfg!(windows) {
            "powershell.exe".to_owned()
        } else {
            std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "bash".to_owned())
        },
        ..SpawnProfile::default()
    }
}

pub(super) fn start_dir(request: &EnsureRequest) -> Result<PathBuf, TerminalError> {
    match request.cwd.as_deref().filter(|c| !c.is_empty()) {
        Some(cwd) => resolve_cwd(cwd),
        None => ["USERPROFILE", "HOME"]
            .iter()
            .find_map(|name| std::env::var_os(name).filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .ok_or(TerminalError::InvalidCwd),
    }
}

pub(super) fn clamp_size(value: u32, default: u32, max: u32) -> u16 {
    (if value == 0 { default } else { value }).clamp(2, max) as u16
}

/// A name no other run of the tab layer has: 128 bits from the hasher keys std draws from the OS's random source once per process (each
/// `RandomState` after the first takes the next key).
pub(super) fn run_name() -> Arc<str> {
    use std::hash::BuildHasher;
    let part = || std::collections::hash_map::RandomState::new().hash_one(std::process::id());
    format!("{:016x}{:016x}", part(), part()).into()
}

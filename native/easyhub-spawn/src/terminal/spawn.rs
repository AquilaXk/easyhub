//! Spawning, attaching, and detached-worker recovery for [`TerminalTabs`].

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::process::CommandSpec;
use easyhub_core_api::domain::process::EnvSpec;
use easyhub_core_api::domain::process::OutputMode;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::PtySize;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_protocol::ProcessHandle;
use easyhub_protocol::TerminalTabId;
use tokio::sync::watch;

use super::ActivityTracker;
use super::Attached;
use super::AttentionScanner;
use super::DEFAULT_COLS;
use super::DEFAULT_ROWS;
use super::DetachedWorkerConfig;
use super::DetachedWorkerInfo;
use super::EnsureRequest;
use super::Integration;
use super::MarkerScanner;
use super::ReplayBuffer;
use super::Slot;
use super::SpawnedTerminal;
use super::Tab;
use super::TabEntry;
use super::TabFilter;
use super::TabState;
use super::TerminalError;
use super::TerminalId;
use super::TerminalInputModeTracker;
use super::TerminalTabs;
use super::Utf8Decoder;
use super::clamp_size;
use super::cursor_epoch;
use super::default_profile;
use super::plan_shell_integration;
use super::requestable_id;
use super::shell_label;
use super::start_dir;
use crate::manager::DetachedWorkerMode;
use crate::manager::ExitHook;
use crate::manager::NodePtyExit;
use crate::manager::SpawnOptions;

/// Holds the id's spawn slot; whatever the outcome, dropping it wakes the waiters.
pub(super) struct SpawnGuard {
    tabs: Arc<Mutex<HashMap<String, Slot>>>,
    id: String,
    _done: watch::Sender<()>,
}

impl SpawnGuard {
    fn finish(self, tab: Option<Arc<Tab>>) {
        let mut tabs = self.tabs.lock().unwrap_or_else(|e| e.into_inner());
        match tab {
            Some(tab) => {
                tabs.insert(self.id.clone(), Slot::Live(tab));
            }
            None => {
                if matches!(tabs.get(&self.id), Some(Slot::Spawning(_))) {
                    tabs.remove(&self.id);
                }
            }
        }
    }
}

impl Drop for SpawnGuard {
    fn drop(&mut self) {
        let mut tabs = self.tabs.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(tabs.get(&self.id), Some(Slot::Spawning(_))) {
            tabs.remove(&self.id);
        }
    }
}

pub(super) enum Claim {
    Reattach(Arc<Tab>),
    Wait(watch::Receiver<()>),
    Spawn { guard: SpawnGuard, prior: Option<Arc<Tab>> },
}

impl TerminalTabs {
    pub(super) fn claim(&self, id: &str) -> Claim {
        let mut table = self.table();
        let prior = match table.get(id) {
            Some(Slot::Live(tab)) if tab.running() => return Claim::Reattach(Arc::clone(tab)),
            Some(Slot::Spawning(rx)) => return Claim::Wait(rx.clone()),
            Some(Slot::Live(tab)) => Some(Arc::clone(tab)),
            None => None,
        };
        let (tx, rx) = watch::channel(());
        table.insert(id.to_owned(), Slot::Spawning(rx));
        Claim::Spawn { guard: SpawnGuard { tabs: Arc::clone(&self.tabs), id: id.to_owned(), _done: tx }, prior }
    }

    /// Attaches to a PTY that is already running, never starting one: its id and replay, or
    /// `None` when it is not running (never started, exited, disposed). A spawn already under
    /// way for the id is waited for. Warm-ups use this; only a real open ensures.
    pub async fn attach(&self, id: &str) -> Option<Attached> {
        let tab = self.settled_running(id).await?;
        Some(self.attached(&tab))
    }

    /// [`Self::attach`] with the replay read under the lock that appends the tab's output, together with that output's offset at that
    /// moment. `feed` is asked first, holding no lock, for the feed of the terminal attached; `None` when that terminal is no longer the
    /// id's (a later one was spawned meanwhile), which is then attached instead. `hold` runs under that lock with the feed and the offset
    /// (a hold on the feed's pump takes effect before any later output is admitted). What the replay holds is then exactly the output up
    /// to the offset, which a subscription made once the pump has published up to it neither repeats nor misses.
    pub async fn attach_cut<F, H>(
        &self,
        id: &str,
        mut feed: impl FnMut(&TerminalId) -> Option<F>,
        hold: impl FnOnce(&F, u64) -> H,
    ) -> Option<(Attached, u64, F, H)> {
        let (tab, terminal, feed) = loop {
            let tab = self.settled_running(id).await?;
            let terminal = self.terminal_of(&tab);
            if let Some(feed) = feed(&terminal) {
                break (tab, terminal, feed);
            }
        };
        // Cut under the lock of the terminal's own output (lock order: that output's state, then `Tab::state`): no output is admitted
        // between the replay read and the hold, and the cut seals the output's last event, so output admitted later is never merged into
        // an event the pump has not taken yet (such an event would end past the hold and keep the pump short of the offset). The output's
        // offset is the pump's.
        let output = tab.output.get().expect("a listed tab's spawn set its output");
        let (replay_lead, replay, input_mode_preamble, emitted, held) = output.mark_then(|offset| {
            let state = tab.lock();
            let (lead, replay) = state.buffer.read_window();
            let preamble = state.trimmed_input_mode_preamble();
            drop(state);
            (lead, replay, preamble, offset, hold(&feed, offset))
        });
        let attached = Attached { id: tab.id.clone(), replay, replay_lead, input_mode_preamble, terminal, size_owner: self.claims.owner_of(&tab.id) };
        Some((attached, emitted, feed, held))
    }

    async fn settled_running(&self, id: &str) -> Option<Arc<Tab>> {
        if self.is_disposed() || id.is_empty() {
            return None;
        }
        loop {
            let waiting = match self.table().get(id) {
                Some(Slot::Spawning(rx)) => Some(rx.clone()),
                _ => None,
            };
            match waiting {
                Some(mut rx) => {
                    let _ = rx.changed().await;
                }
                None => break,
            }
        }
        self.running(id)
    }

    /// Creates (or reuses) a PTY; the result carries the id and replay for reattach. Concurrent
    /// ensures for one id share a single spawn.
    pub async fn ensure(&self, id: Option<&str>, request: EnsureRequest) -> Result<Attached, TerminalError> {
        if self.is_disposed() {
            return Err(TerminalError::Disposed);
        }
        let requested = id.filter(|id| requestable_id(id));
        let tab_id = match requested {
            Some(id) => id.to_owned(),
            None => format!("term_{}_{}", std::process::id(), self.sequence.fetch_add(1, Ordering::AcqRel) + 1),
        };
        loop {
            match self.claim(&tab_id) {
                Claim::Reattach(tab) => return Ok(self.attached(&tab)),
                Claim::Wait(mut rx) => {
                    let _ = rx.changed().await;
                }
                Claim::Spawn { guard, prior } => {
                    let spawned = self.spawn_tab(&tab_id, prior, &request).await;
                    return match spawned {
                        Ok(tab) => {
                            let attached = self.attached(&tab);
                            guard.finish(Some(tab));
                            Ok(attached)
                        }
                        Err(error) => {
                            guard.finish(None);
                            Err(error)
                        }
                    };
                }
            }
        }
    }

    /// Waits until the previous process of `handle` is gone (a disposed tab's kill is issued
    /// inline but its exit arrives as an event), so the id can be reused at once.
    pub(super) async fn wait_gone(&self, handle: &ProcessHandle) {
        if self.manager.info(handle).is_err() {
            return;
        }
        let Ok(mut events) = self.manager.subscribe(handle, None) else {
            return;
        };
        // Checked after subscribing: the exit is recorded before its event is published, so no
        // exit can fall between the check and the subscription.
        if self.manager.info(handle).is_ok_and(|info| info.exit.is_some()) {
            return;
        }
        while let Some(event) = events.next().await {
            if matches!(event, ProcessEvent::Exited { .. }) {
                break;
            }
        }
    }

    /// Where a respawned tab's cursors start. Cursors start at a creation-time epoch, so a cursor
    /// issued before a restart (whose floors are gone) still falls below the oldest retained
    /// position. The prior tab's lock and `cursor_floors` are taken one after the other, never
    /// nested.
    pub(super) fn start_cursor(&self, tab_id: &str, prior: Option<&Tab>) -> u64 {
        let from_prior = prior.map(|tab| tab.lock().buffer.cursor());
        let from_floors = self.cursor_floors.lock().unwrap_or_else(|e| e.into_inner()).get(tab_id).copied();
        let floor = from_floors.into_iter().chain(from_prior).max();
        floor.map_or(0, |floor| floor + 1).max(cursor_epoch((self.config.now_ms)()))
    }

    async fn spawn_tab(&self, tab_id: &str, prior: Option<Arc<Tab>>, request: &EnsureRequest) -> Result<Arc<Tab>, TerminalError> {
        let handle = ProcessHandle::from(tab_id);
        self.wait_gone(&handle).await;
        if self.is_disposed() {
            return Err(TerminalError::Disposed);
        }
        let shell = request.profile.clone().unwrap_or_else(default_profile);
        let plan = plan_shell_integration(&shell, self.config.shell_integration_dir.as_deref(), &|name| std::env::var(name).ok(), cfg!(windows));
        let cwd = AbsPath::new(start_dir(request)?).ok_or(TerminalError::InvalidCwd)?;
        let cols = clamp_size(request.cols.unwrap_or(0), DEFAULT_COLS, 500);
        let rows = clamp_size(request.rows.unwrap_or(0), DEFAULT_ROWS, 200);

        let start = self.start_cursor(tab_id, prior.as_deref());
        let seq = prior.as_ref().map_or_else(|| self.created.fetch_add(1, Ordering::AcqRel) + 1, |prior| prior.seq);
        let tab = Arc::new(Tab {
            id: tab_id.to_owned(),
            seq,
            incarnation: self.spawned.fetch_add(1, Ordering::AcqRel) + 1,
            handle: handle.clone(),
            output: std::sync::OnceLock::new(),
            shell: shell_label(&shell.path),
            cwd: request.cwd.clone().filter(|c| !c.is_empty()),
            state: Mutex::new(TabState {
                buffer: ReplayBuffer::new(self.config.replay_limit, start),
                input_mode: TerminalInputModeTracker::new(),
                attention: AttentionScanner::default(),
                scanner: plan.integration.map(|_| MarkerScanner::default()),
                decoder: Utf8Decoder::default(),
                activity: ActivityTracker::new(plan.integration == Some(Integration::Cmd)),
                exited: false,
                paused_by: BTreeSet::new(),
                size: (cols, rows),
                emitted: 0,
                order: None,
                held_gen: 0,
                held_timer: None,
                flushing: false,
            }),
            pty_gate: Mutex::new(()),
            flushed: Condvar::new(),
            output_tx: watch::channel((start, false)).0,
            events: Arc::clone(&self.config.events),
            manager: self.manager.clone(),
        });

        let mut set = plan.env.clone();
        set.retain(|(k, _)| k != "TERM");
        set.push(("TERM".to_owned(), "xterm-256color".to_owned()));
        let spawn = SpawnRequest {
            handle: handle.clone(),
            command: CommandSpec::Argv { program: plan.path.clone(), args: plan.args.clone() },
            cwd,
            env: EnvSpec { inherit: true, set, remove: self.config.env_remove.clone() },
            pty: self.config.pty_size(cols, rows),
            stdin_piped: true,
            output: OutputMode::Merged,
            owner: ProcessOwner::TerminalTab { tab_id: TerminalTabId::from(tab_id) },
            time_limit: None,
            no_child_processes: false,
            sandbox: None,
        };
        let on_exit: ExitHook = {
            let tab = Arc::clone(&tab);
            Box::new(move |exit| tab.exited(exit))
        };
        #[allow(unused_mut)]
        let mut spawn = spawn;
        let options = SpawnOptions {
            ring_bytes: Some(self.config.replay_limit),
            replays_after_exit: true,
            filter: Some(Box::new(TabFilter::new(Arc::clone(&tab)))),
            on_exit: Some(on_exit),
            // The tab's exit comes when Node's node-pty raised it, on this runtime's clock.
            node_pty_exit: Some(NodePtyExit { runtime: tokio::runtime::Handle::current() }),
            detached_worker: if spawn.sandbox.is_none() { self.config.detached_worker.clone().map(DetachedWorkerMode::Ensure) } else { None },
            #[cfg(feature = "scripted-shell")]
            scripted_frames: crate::scripted::in_place_of(&mut spawn),
        };
        let (_, output) = self.manager.spawn_with_output(spawn, options).await.map_err(TerminalError::Process)?;
        if tab.output.set(Arc::clone(&output)).is_err() {
            unreachable!("a new tab's output is set by its own spawn only");
        }
        if let Some(spawned) = &self.config.on_spawn {
            let weak = Arc::downgrade(&tab);
            spawned(SpawnedTerminal { id: tab_id, terminal: self.terminal_of(&tab), output, order: Box::new(move || Tab::relay_order(&weak)) });
        }
        Ok(tab)
    }

    /// Whether detached terminal workers are configured for interactive non-sandboxed tabs.
    pub fn has_detached_worker(&self) -> bool {
        self.config.detached_worker.is_some()
    }

    /// Queries the foreground process group ID for a live terminal tab (`tcgetpgrp` on Unix; `None` on Windows).
    pub fn foreground_pgid(&self, id: &str) -> Option<u32> {
        let tab = self.live(id)?;
        self.manager.pty_foreground_pgid(&tab.handle).ok().flatten()
    }

    /// Returns the attach replay cursor and monotonic received byte offset for a detached terminal tab.
    pub fn detached_replay_cursor(&self, id: &str) -> Option<(crate::pty_worker::ReplayCursor, u64)> {
        let tab = self.live(id)?;
        self.manager.detached_replay_cursor(&tab.handle)
    }

    /// Discovers surviving detached terminal workers in `config.detached_worker` and reattaches them as live tabs.
    /// Tabs already tracked in this `TerminalTabs` instance are left untouched.
    pub async fn recover_detached(&self) -> Vec<TabEntry> {
        let Some(worker_cfg) = self.config.detached_worker.clone() else {
            return Vec::new();
        };
        if self.is_disposed() {
            return Vec::new();
        }
        let workers = crate::pty_worker::list_live_workers(&worker_cfg);
        let mut recovered = Vec::new();
        for info in workers {
            if !requestable_id(&info.tab_id) {
                continue;
            }
            let guard = match self.claim(&info.tab_id) {
                Claim::Reattach(_) | Claim::Wait(_) => continue,
                Claim::Spawn { guard, .. } => guard,
            };
            let attached = self.reattach_detached_worker(&info, &worker_cfg).await;
            match attached {
                Ok(tab) => {
                    let entry = TabEntry {
                        id: tab.id.clone(),
                        shell: tab.shell.clone(),
                        running: !tab.lock().exited,
                        cwd: tab.cwd.clone(),
                        terminal: self.terminal_of(&tab),
                        size_owner: self.claims.owner_of(&tab.id),
                    };
                    guard.finish(Some(tab));
                    recovered.push(entry);
                }
                Err(_) => {
                    guard.finish(None);
                }
            }
        }
        recovered
    }

    async fn reattach_detached_worker(&self, info: &DetachedWorkerInfo, worker_cfg: &DetachedWorkerConfig) -> Result<Arc<Tab>, TerminalError> {
        let handle = ProcessHandle::from(info.tab_id.as_str());
        self.wait_gone(&handle).await;
        if self.is_disposed() {
            return Err(TerminalError::Disposed);
        }
        let cwd = AbsPath::new(PathBuf::from(&info.cwd)).ok_or(TerminalError::InvalidCwd)?;
        let cols = clamp_size(u32::from(info.cols), DEFAULT_COLS, 500);
        let rows = clamp_size(u32::from(info.rows), DEFAULT_ROWS, 200);
        let start = self.start_cursor(&info.tab_id, None);
        let seq = self.created.fetch_add(1, Ordering::AcqRel) + 1;
        let tab = Arc::new(Tab {
            id: info.tab_id.clone(),
            seq,
            incarnation: self.spawned.fetch_add(1, Ordering::AcqRel) + 1,
            handle: handle.clone(),
            output: std::sync::OnceLock::new(),
            shell: info.shell.clone(),
            cwd: (!info.cwd.is_empty()).then(|| info.cwd.clone()),
            state: Mutex::new(TabState {
                buffer: ReplayBuffer::new(self.config.replay_limit, start),
                input_mode: TerminalInputModeTracker::new(),
                attention: AttentionScanner::default(),
                scanner: Some(MarkerScanner::default()),
                decoder: Utf8Decoder::default(),
                activity: ActivityTracker::new(false),
                exited: false,
                paused_by: BTreeSet::new(),
                size: (cols, rows),
                emitted: 0,
                order: None,
                held_gen: 0,
                held_timer: None,
                flushing: false,
            }),
            pty_gate: Mutex::new(()),
            flushed: Condvar::new(),
            output_tx: watch::channel((start, false)).0,
            events: Arc::clone(&self.config.events),
            manager: self.manager.clone(),
        });
        let spawn = SpawnRequest {
            handle: handle.clone(),
            command: CommandSpec::Argv { program: info.shell.clone(), args: Vec::new() },
            cwd,
            env: EnvSpec { inherit: false, set: Vec::new(), remove: Vec::new() },
            pty: Some(PtySize { cols, rows }),
            stdin_piped: true,
            output: OutputMode::Merged,
            owner: ProcessOwner::TerminalTab { tab_id: TerminalTabId::from(info.tab_id.as_str()) },
            time_limit: None,
            no_child_processes: false,
            sandbox: None,
        };
        let on_exit: ExitHook = {
            let tab = Arc::clone(&tab);
            Box::new(move |exit| tab.exited(exit))
        };
        let options = SpawnOptions {
            ring_bytes: Some(self.config.replay_limit),
            replays_after_exit: true,
            filter: Some(Box::new(TabFilter::new(Arc::clone(&tab)))),
            on_exit: Some(on_exit),
            node_pty_exit: Some(NodePtyExit { runtime: tokio::runtime::Handle::current() }),
            detached_worker: Some(DetachedWorkerMode::AttachOnly(worker_cfg.clone())),
            #[cfg(feature = "scripted-shell")]
            scripted_frames: false,
        };
        let (_, output) = self.manager.spawn_with_output(spawn, options).await.map_err(TerminalError::Process)?;
        if tab.output.set(Arc::clone(&output)).is_err() {
            unreachable!("a recovered tab's output is set by its own attach only");
        }
        if let Some(spawned) = &self.config.on_spawn {
            let weak = Arc::downgrade(&tab);
            spawned(SpawnedTerminal { id: &info.tab_id, terminal: self.terminal_of(&tab), output, order: Box::new(move || Tab::relay_order(&weak)) });
        }
        Ok(tab)
    }
}

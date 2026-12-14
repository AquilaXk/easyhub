//! Tab disposal, hang-up teardown, and graceful detachment for [`TerminalTabs`].

use std::sync::atomic::Ordering;

use easyhub_core_api::domain::process::KillReason;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_protocol::ProcessHandle;

use super::HANG_UP_GRACE;
use super::Slot;
use super::Tab;
use super::TerminalId;
use super::TerminalTabs;
use super::is_path_under_root;
use super::normalize_root;

impl TerminalTabs {
    pub(super) fn dispose_tab(&self, tab: &Tab) {
        let (was_paused, cursor) = {
            let mut state = tab.lock();
            let was_paused = !std::mem::take(&mut state.paused_by).is_empty();
            state.exited = true;
            if let Some(timer) = state.held_timer.take() {
                timer.cancel();
            }
            let change = state.activity.exit();
            tab.publish(&mut state, change);
            tab.notify_output(&state);
            (was_paused, state.buffer.cursor())
        };
        self.claims.forget_held(&tab.id);
        if was_paused {
            // A paused reader must be released before the kill, or the exit cannot arrive.
            tab.sync_pause();
        }
        self.cursor_floors.lock().unwrap_or_else(|e| e.into_inner()).entry(tab.id.clone()).and_modify(|floor| *floor = (*floor).max(cursor)).or_insert(cursor);
        self.end_process(&tab.handle);
    }

    /// Ends a disposed tab's process as node-pty's `kill` did on Windows: its terminal is closed, so the shell ends with its own answer to
    /// that (`STATUS_CONTROL_C_EXIT`: the exit line Node's phone saw, golden.json, every `[process exited with code -1073741510]`); the
    /// tree is ended once the shell has exited (what it started may outlive the console), or after [`HANG_UP_GRACE`] if it has not.
    /// The tree ended is the disposed process's own, captured here: never a process created under the same id since.
    /// Elsewhere, and for a tab whose terminal cannot be closed, the tree is ended at once.
    fn end_process(&self, handle: &ProcessHandle) {
        // A write waiting for room in the tab's input ends now (Node's dispose leaves no write behind); already closed or gone is fine.
        self.manager.refuse_input(handle);
        // Already gone is fine.
        let events = if cfg!(windows) { self.manager.subscribe(handle, None).ok() } else { None };
        let hung = events.as_ref().and_then(|_| self.manager.hang_up(handle).ok());
        let (Some(mut events), Some(hung)) = (events, hung) else {
            let _ = self.manager.kill_with(handle, KillReason::Requested);
            return;
        };
        easyhub_rt::spawn("terminal-hang-up", easyhub_rt::TaskClass::Work, async move {
            let _ = tokio::time::timeout(HANG_UP_GRACE, async {
                while let Some(event) = events.next().await {
                    if matches!(event, ProcessEvent::Exited { .. }) {
                        return;
                    }
                }
            })
            .await;
            let _ = hung.kill();
        });
    }

    /// The whole disposal (the tab's removal, its activity end, the forgetting of its claims and the kill) holds the id's claim
    /// gate, so a claim of the same id runs wholly before it (its owner announced, then the end) or wholly after it (the claim
    /// stands on an id with no tab): Node's two serialisations (terminal-manager.ts:455, :536), nothing in between.
    pub fn dispose(&self, id: &str) {
        self.dispose_with(id, |_| {});
    }

    /// [`Self::dispose`], with `ending` run on the disposed terminal once its tab is out of the list and before its process is ended (a
    /// hold on its feed taken there keeps back the killed shell's last output).
    pub(crate) fn dispose_with(&self, id: &str, ending: impl FnOnce(&TerminalId)) {
        let _gate = self.claims.gate(id);
        let removed = {
            let mut table = self.table();
            match table.get(id) {
                Some(Slot::Live(_)) => table.remove(id),
                _ => None,
            }
        };
        let Some(Slot::Live(tab)) = removed else { return };
        let terminal = self.terminal_of(&tab);
        ending(&terminal);
        self.dispose_tab(&tab);
        if let Some(disposed) = &self.config.on_dispose {
            disposed(id, &terminal);
        }
    }

    /// Disposes every tab whose cwd is `root` or inside it (a removed managed worktree), so no
    /// PTY keeps the directory locked. Returns the ids.
    pub fn dispose_under(&self, root: &str) -> Vec<String> {
        if normalize_root(root).is_empty() {
            return Vec::new();
        }
        let ids: Vec<String> =
            self.all_tabs().into_iter().filter(|tab| tab.cwd.as_deref().is_some_and(|cwd| is_path_under_root(root, cwd))).map(|tab| tab.id.clone()).collect();
        for id in &ids {
            self.dispose(id);
        }
        ids
    }

    pub fn dispose_all(&self) {
        self.disposed.store(true, Ordering::Release);
        // Each tab goes as a single dispose does, its removal under its gate, so no claim or owner read sees it half gone.
        for tab in self.all_tabs() {
            self.dispose(&tab.id);
        }
        self.table().clear();
    }

    /// Detaches from every live tab without killing detached terminal workers (used on daemon shutdown/upgrade).
    /// Non-detached (direct) PTYs still end via `KillReason::OwnerClosed`.
    pub fn detach_all(&self) {
        self.disposed.store(true, Ordering::Release);
        for tab in self.all_tabs() {
            let _gate = self.claims.gate(&tab.id);
            let removed = {
                let mut table = self.table();
                match table.get(&tab.id) {
                    Some(Slot::Live(_)) => table.remove(&tab.id),
                    _ => None,
                }
            };
            let Some(Slot::Live(tab)) = removed else { continue };
            let terminal = self.terminal_of(&tab);
            let was_paused = {
                let mut state = tab.lock();
                let was_paused = !std::mem::take(&mut state.paused_by).is_empty();
                state.exited = true;
                if let Some(timer) = state.held_timer.take() {
                    timer.cancel();
                }
                let change = state.activity.exit();
                tab.publish(&mut state, change);
                tab.notify_output(&state);
                was_paused
            };
            self.claims.forget_held(&tab.id);
            if was_paused {
                tab.sync_pause();
            }
            self.manager.refuse_input(&tab.handle);
            let _ = self.manager.kill_with(&tab.handle, KillReason::OwnerClosed);
            if let Some(disposed) = &self.config.on_dispose {
                disposed(&tab.id, &terminal);
            }
        }
        self.table().clear();
    }
}

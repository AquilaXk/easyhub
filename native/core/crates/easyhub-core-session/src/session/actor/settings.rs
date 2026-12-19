//! Settings, route, context, toast and stats updates.

use super::*;

impl SessionActor {
    /// A settings change this runtime applied (`announceSettingsChange`): the surfaces re-read, and `setupChanged` counts it
    /// (notification-router.mjs: `{ action, seq, at }`); the route section follows the saved configuration.
    pub(super) fn on_settings_changed(&mut self, announced: u64) {
        // Node's router counts every delivery (setupChangeSeq += 1): announcements that reached this thread together count one each.
        // Node delivers them to a session's listener, which exists from its creation: a task's from `client.create`, the control's
        // from the first control call (`ensureControlSession`, session-host-transport.ts:235), seated route or not - as this thread.
        for _ in 0..announced {
            self.setup_changes += 1;
            let change = json!({ "action": "settings_changed", "seq": self.setup_changes, "at": self.deps.clock.now_ms() });
            self.accept_view(Change::Section(Section::SetupChanged(change)), Vec::new());
        }
        self.sync_route_config();
    }

    /// The installed session's state holds the configured route values from its start (`createInitialSessionState` takes `baseRouteState()`):
    /// they are seeded into the state, not published, so a feed that attaches reads them in its snapshot and no frame announces them.
    pub(super) fn seed_route_config(&mut self) {
        let change = Change::Section(Section::Route(self.deps.compaction.route_config(&self.projected.header)));
        self.projected.apply(&change, None);
        self.acked.apply(&change, None);
    }

    /// The installed session's state holds its stored list from its start (`todo: todoSnapshot(session)`,
    /// store-transcript-projection.mjs:312): seeded like the route values, no frame announces it.
    pub(super) fn seed_todo(&mut self) {
        let todo = easyhub_core_ports::ports::todo_list::snapshot_of(&self.projected.header);
        if todo.is_some() {
            let change = Change::Section(Section::Todo(todo));
            self.projected.apply(&change, None);
            self.acked.apply(&change, None);
        }
    }

    /// The route section's configured values (`autoClear`, `systemShell`, `webSearchRoute` of `baseRouteState`), published when the
    /// saved configuration states something other than the section holds. Read at each announced settings change: the stored settings
    /// the route values come from are the ones settingsChanged compares.
    pub(super) fn sync_route_config(&mut self) {
        let route = self.deps.compaction.route_config(&self.projected.header);
        let held = self.projected.sections.route.clone().unwrap_or_default();
        if route.auto_clear != held.auto_clear || route.system_shell != held.system_shell || route.web_search_route != held.web_search_route {
            self.accept_view(Change::Section(Section::Route(route)), Vec::new());
        }
    }

    /// A context section a producer published. While a turn runs, the display fields (`displayContextWindow`,
    /// `autoCompactTokenLimit`, `compactBoundaryTokens`) wait for the turn's end, as Node's `syncContextDisplayFields` runs when
    /// the turn settles (turn.mjs:530), a stopped one included.
    pub(super) fn on_context_section(&mut self, mut context: ThreadContext) {
        if self.run.is_some() {
            let held = self.held_display.get_or_insert_with(Default::default);
            held.display_context_window = context.display_context_window.take().or(held.display_context_window);
            held.auto_compact_token_limit = context.auto_compact_token_limit.take().or(held.auto_compact_token_limit);
            held.compact_boundary_tokens = context.compact_boundary_tokens.take().or(held.compact_boundary_tokens);
            if context == ThreadContext::default() {
                return;
            }
        }
        self.accept_view(Change::Section(Section::Context(context)), Vec::new());
    }

    /// The disk-side heartbeat of `markSessionStreamDelta` (`runtime-liveness.mjs`, `HEARTBEAT_THROTTLE_MS`): a
    /// semantic model event of a live run refreshes `lastHeartbeatAt` once the stored one is over a minute old.
    pub(super) fn stream_heartbeat(&mut self) {
        if self.run.is_none() {
            return;
        }
        let change = super::super::usage_books::stream_heartbeat(&self.projected.header, self.deps.clock.now_ms() as f64);
        self.accept_header(change);
    }

    /// The run produced output: its prompt is no longer the user's to take back (`commitPromptRestore`).
    pub(super) fn prompt_committed(&self) {
        if let Some(run) = &self.run {
            run.prompt.commit();
        }
    }

    /// The run showed text: its prompt is committed as by output until that text settles as display only
    /// ([`super::super::stop::PromptState::commit_shown`]).
    pub(super) fn prompt_shown(&self) {
        if let Some(run) = &self.run {
            run.prompt.commit_shown();
        }
    }

    /// `pushToast` (`notice-surface.mjs`): a transient notice of the session, shown in the runtime section's `toasts` for `TOAST_TTL` and then removed. Empty text is no toast.
    /// `effects` run when the toast's change is released; for an empty text, at once.
    pub(super) fn push_toast(&mut self, text: &str, tone: &str, owner: Option<&str>, effects: Vec<Effect>) {
        let text = easyhub_js::js_trim(text);
        if text.is_empty() {
            for effect in effects {
                self.effect_done(effect);
            }
            return;
        }
        let id = new_id();
        let mut toast = json!({ "id": id, "text": text, "tone": tone });
        if let Some(owner) = owner {
            toast["owner"] = json!(owner);
        }
        let mut toasts = self.projected.sections.runtime.as_ref().map(|runtime| runtime.toasts.clone()).unwrap_or_default();
        toasts.push(toast);
        self.accept_view_with(Change::Section(Section::Toasts(toasts)), Vec::new(), effects);
        // Weak while it waits on the clock: the actor holds the channel open, and a timer is no job in flight.
        let jobs = self.jobs_tx.downgrade();
        let expiring = id.clone();
        let timer = tokio::spawn(async move {
            easyhub_rt::time::sleep(TOAST_TTL).await;
            if let Some(jobs) = jobs.upgrade() {
                let _ = jobs.send(JobDone::ToastExpired(expiring));
            }
        });
        self.toast_timers.insert(id, timer.abort_handle());
    }

    /// `clearToastTimers` (`notice-surface.mjs:125`): no toast in the queue expires after this.
    pub(super) fn cancel_toast_timers(&mut self) {
        for (_, timer) in self.toast_timers.drain() {
            timer.abort();
        }
    }

    /// The spinner the runtime section shows, if any.
    pub(super) fn spinner(&self) -> Option<&Value> {
        self.projected.sections.runtime.as_ref().and_then(|runtime| runtime.spinner.as_ref())
    }

    /// `set({ spinner: { ...spinner, ...fields } })`: nothing while no spinner is shown.
    pub(super) fn patch_spinner<'a>(&mut self, fields: impl IntoIterator<Item = (&'a str, Value)>) {
        if self.spinner().is_none() {
            return;
        }
        let fields = fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
        self.accept_view(Change::Section(Section::Spinner(fields)), Vec::new());
    }

    /// The stats section: the totals as they stand, with the turns the session closed (set({ stats })).
    pub(super) fn publish_stats(&mut self) {
        let context = easyhub_app_protocol::v2::thread::ThreadContext { stats: Some(self.stats.json(self.turns_closed)), ..Default::default() };
        self.accept_view(Change::Section(Section::Context(context)), Vec::new());
    }

    /// A compaction changed the context: the reading it published measured the context before it.
    pub(in crate::session) fn context_compacted(&mut self) {
        if self.stats.compacted() {
            self.publish_stats();
        }
    }
}

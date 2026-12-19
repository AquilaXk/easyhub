//! Actor construction, boot and shutdown.

use super::*;

impl SessionActor {
    pub fn new(init: ActorInit) -> Self {
        let ActorInit { id, deps, cell, feed, epoch, lineage, log_id, acked_end, state, surface, ch } = init;
        // The owner's start is stamped by the first session of the process (`PENDING_PROCESS_START_MS`).
        pending::owner_started_ms(deps.clock.now_ms());
        let (jobs_tx, jobs_rx) = mpsc::unbounded_channel();
        let goal_watch = super::super::goal_lane::GoalWatch::new(state.sections.goal.as_ref());
        let stats = super::super::stats::SessionStats::opened(state.header.get("usageReadout"));
        #[cfg(any(test, feature = "test-support"))]
        let (prompt_marks, record_marks) = (cell.prompt_marks.clone(), cell.record_marks.clone());
        Self {
            goal_watch,
            surface,
            feed_id: FeedId::from(id.as_str()),
            #[cfg(any(test, feature = "test-support"))]
            outbox: Outbox::numbered_on(deps.limits, record_marks),
            #[cfg(not(any(test, feature = "test-support")))]
            outbox: Outbox::new(deps.limits),
            slot: None,
            seed: None,
            uncreated: false,
            id,
            cell,
            feed,
            deferred_frames: 0,
            view_built_ms: 0,
            epoch,
            seq: 0,
            frames: Default::default(),
            lineage,
            log_id,
            acked_end,
            // A session is born with its count (`SessionDirectory::create`). One without it was written by an earlier build
            // or a migration: its calls carry their providers' ids, those that left its context and those of rows it has
            // since cleared too, so every call from here on enters past them, whatever rows it holds now.
            call_epoch: Arc::new(std::sync::atomic::AtomicU64::new(
                state.header.get(easyhub_protocol::tool_call_ids::CALL_EPOCH_KEY).and_then(Value::as_u64).unwrap_or(1),
            )),
            calls_entered: !state.header.contains_key(easyhub_protocol::tool_call_ids::CALL_EPOCH_KEY) || !state.window.is_empty() || state.has_older,
            projected: state.clone(),
            acked: state,
            retry_due: false,
            writes_landed: Vec::new(),
            unit_jobs: std::collections::VecDeque::from([units::UnitJob::Tail]),
            unit_reading: false,
            settled_texts: Vec::new(),
            committed_texts: Vec::new(),
            closing_pending: 0,
            close_marked: None,
            compacted: Vec::new(),
            tail: std::collections::VecDeque::new(),
            // Every record stored before the actor began is older than this, and is the first read's to carry.
            tail_older: acked_end > 0,
            tail_next: acked_end,
            calls: Arc::default(),
            provisional_tool_identities: Default::default(),
            committed_tool_calls: Default::default(),
            committed_call_records: Default::default(),
            tail_unread: None,
            starting_end: None,
            rebase_cut: None,
            save_failure: Arc::from(""),
            deferred_start: None,
            idle_clearing: false,
            clear_holds: 0,
            carry: None,
            projects: None,
            move_base: None,
            idle_cleared: false,
            pre_switch_compacted: None,
            admitted_pick: None,
            start_hold: deps.start_hold.clone(),
            core_busy_hold: None,
            coverage: None,
            book: ApprovalBook::default(),
            ops: OpTable::default(),
            run: None,
            first_turn_prewarm_done: false,
            room_questions_moved: false,
            room_approvals_resolved: Vec::new(),
            turn_prewarm_armed: false,
            live_workspace_reads: 0,
            head_cwd: String::new(),
            head_follows: 0,
            head_task: None,
            turns_closed: 0,
            stats,
            steer_marked: Vec::new(),
            abort_ended: Default::default(),
            detached: Default::default(),
            detached_failures: Default::default(),
            restored_queue: false,
            held_display: None,
            route_status: None,
            status_passes: 0,
            status_applied: 0,
            route_move: None,
            route_queue: Default::default(),
            route_moves: 0,
            cards: Default::default(),
            listened: Default::default(),
            suppressed: Default::default(),
            pending_work: None,
            stops: Default::default(),
            drain_held: false,
            resumed_tools: None,
            deleting: false,
            tombstoned: false,
            closed_acks: Vec::new(),
            goal_suppressed: String::new(),
            goal_scheduled: false,
            settling: false,
            settling_wake: false,
            agent_done: Vec::new(),
            completed_reasons: None,
            starting: false,
            starting_wake: false,
            wake_handoffs: 0,
            submitter: None,
            submissions: Submissions::default(),
            submission_lookup: None,
            submission_looked: None,
            storing: false,
            goal_checking: false,
            recovering: false,
            opened: None,
            idle_evict_at: None,
            rest_at: None,
            only_read: false,
            receipts_asked: None,
            receipts_shed_at: None,
            receipts_unlistable: false,
            idle_acks: Vec::new(),
            unload_stopped: None,
            retention_seen: None,
            goal_deferred: false,
            goal_tail: None,
            toast_timers: std::collections::HashMap::new(),
            usage_unsaved: None,
            usage_save_armed: false,
            draft_queue: std::collections::VecDeque::new(),
            draft_busy: false,
            draft_busy_fenced: false,
            producers: ProducerPlaces::default(),
            ended_run: None,
            draft_stopped: std::collections::HashSet::new(),
            drafts_after_save: Vec::new(),
            draft_results: std::collections::HashMap::new(),
            ended_drafts: std::collections::HashMap::new(),
            drafts_removing: std::collections::HashSet::new(),
            sweep_due: None,
            draft_backoff: None,
            draft_retry: None,
            unload_due: false,
            unload_owed: false,
            shutting_down: false,
            exit_failed: None,
            after_publish: Vec::new(),
            reconciles: Vec::new(),
            releasing: false,
            replies_after_publish: Vec::new(),
            active_calls: std::collections::BTreeMap::new(),
            early_results: std::collections::HashMap::new(),
            setup_changes: 0,
            #[cfg(any(test, feature = "test-support"))]
            prompt_appends: prompt_history::AppendQueue::numbered_on(prompt_marks),
            #[cfg(not(any(test, feature = "test-support")))]
            prompt_appends: Default::default(),
            delete_closed: None,
            delete_mark: None,
            delete_marked: None,
            generation: 0,
            pending: false,
            indeterminate: false,
            save_risk: SaveRisk::default(),
            published_storage: StorageState::Ok,
            runtime_held: std::sync::atomic::AtomicBool::new(false),
            ch,
            jobs_tx,
            jobs_rx,
            quota: super::super::quota_lane::QuotaLane::new(&deps.quota),
            retry_claim: String::new(),
            quota_pending: None,
            quota_answered: None,
            compactions: 0,
            compaction_seq: 0,
            idle_clear_compaction: None,
            given_up: Vec::new(),
            side_asks: turn_ops::SideAsks::default(),
            compact_scheduled: false,
            manual_compact_due: false,
            drain_handbacks: None,
            after_compaction: None,
            pending_retry: None,
            retry_hidden: false,
            transcript_rewritten: false,
            prefix_guard: Arc::default(),
            prune_deferred: false,
            prunes: Default::default(),
            conversation_rows: 0,
            retry_provenance: None,
            retry_prior: None,
            runs_begun: 0,
            usage_incremental: false,
            runtime: 0,
            deps,
        }
    }

    /// Takes the slot the actor holds until it ends ([`super::super::directory::SlotLease`]).
    pub(crate) fn hold(&mut self, slot: super::super::directory::SlotLease) {
        self.slot = Some(slot);
    }

    /// Attaches the open-time `refresh_resumed_tools` gate before the actor runs or its handle is published.
    pub(in crate::session) fn arm_resumed_tools(&mut self, gate: Arc<super::super::handle::ResumedToolsGate>) {
        self.resumed_tools = Some(gate);
    }

    pub async fn run(mut self, init: Init) {
        let mut settings = self.boot(init);
        self.stepped();
        loop {
            let deadline = self.book.next_deadline();
            let producers_open = self.outbox.producer_room() && self.producers.places.len() < self.ch.prod_rx.max_capacity();
            let marking = self.delete_closed.is_none() && self.delete_mark.is_some();
            tokio::select! {
                biased;
                // First: a write announces before it answers, so a read sent after the answer sees the change counted.
                Some(announced) = settings_changed(&mut settings) => { self.stepping(); self.on_settings_changed(announced) }
                Some(ctl) = self.ch.ctl_rx.recv() => { self.stepping(); self.on_ctl(ctl) }
                go = mark_go(&mut self.delete_mark), if marking => { self.stepping(); self.mark_deleted(go.ok()) }
                Some(msg) = self.ch.dur_rx.recv() => { self.stepping(); self.on_durability(msg) }
                Some(done) = self.jobs_rx.recv() => { self.stepping(); self.on_job(done) }
                // The core's hold moved while a queue drain waits on it: the pump below drains once it is open (a release, a
                // cancelled drain).
                Ok(()) = self.start_hold.changed(), if self.drain_held => self.stepping(),
                () = resumed_tools_settled(self.resumed_tools.as_deref()), if self.resumed_tools.is_some() => {
                    self.stepping();
                    let cancelled = self.resumed_tools.take().is_some_and(|gate| gate.is_cancelled());
                    if cancelled || self.cell.closed.load(SeqCst) || self.shutting_down {
                        self.drain_held = false;
                    }
                }
                _ = sleep_until(deadline), if deadline.is_some() => { self.stepping(); self.on_deadline() }
                _ = sleep_until(self.idle_evict_at), if self.idle_evict_at.is_some() => { self.stepping(); self.on_idle_evict() }
                _ = sleep_until(self.rest_at), if self.rest_at.is_some() => { self.stepping(); self.on_rest() }
                _ = sleep_until(self.frames.due()), if self.frames.due().is_some() => {
                    self.stepping();
                    let flushed = self.frames.flush();
                    self.publish_frame(flushed);
                }
                Some(msg) = self.ch.prod_rx.recv(), if producers_open => { self.stepping(); self.on_producer(msg) }
                Some(msg) = self.ch.inbox_rx.recv(), if !self.recovering && self.submission_lookup.is_none() && !self.prune_holds() => { self.stepping(); self.take_inbox(msg).await }
                else => break,
            }
            self.apply_ready_producers();
            if self.producers.places.is_empty()
                && let Some((turn, outcome)) = self.ended_run.take()
            {
                self.run_ended(turn, outcome);
            }
            // Under the inbox's own hold: a lookup, the recovery or a prune's granted deletes hold every write behind them.
            while self.route_move.is_none()
                && !self.recovering
                && self.submission_lookup.is_none()
                && !self.prune_holds()
                && let Some(msg) = self.route_queue.pop_front()
            {
                self.take_inbox(msg).await;
            }
            self.pump();
            if self.take_landed_end() {
                self.pump();
            }
            let flushed = if self.outbox.is_empty() { self.frames.chain_end() } else { None };
            self.publish_frame(flushed);
            if self.unload_due && self.outbox.is_empty() && self.save_risk.unknown.is_empty() && !self.pruning() {
                self.unload_due = false;
                if self.tombstoned {
                    self.try_unload();
                } else if self.idle_evict_at.is_none() || !self.idle_acks.is_empty() {
                    self.on_idle_evict();
                }
            }
            if !self.closed_acks.is_empty() && !self.unload_due {
                self.try_unload();
            }
            // Not at once: an unload now could leave under the caller whose write settled the outcome.
            if self.unload_owed && self.outbox.is_empty() && !self.save_risk.outstanding() {
                self.unload_owed = false;
                self.arm_idle_evict();
            }
            if let Some(follow) = &settings {
                follow.shown();
            }
            self.hold_core_while_busy();
            self.publish_flags();
            self.stepped();
            if self.cell.closed.load(SeqCst)
                && self.outbox.is_empty()
                && !self.unload_due
                && self.delete_closed.is_none()
                && self.delete_mark.is_none()
                && !self.end_prunes()
            {
                break;
            }
        }
        self.wind_down();
    }

    pub(super) fn boot(&mut self, init: Init) -> Option<SettingsFollow> {
        let mut created_at = None;
        self.restored_queue = matches!(init, Init::Open { .. });
        match init {
            Init::Create(create) => {
                let InitCreate { session, tx, value, seed, settings, kept } = *create;
                self.seed = seed;
                self.uncreated = true;
                created_at = settings;
                self.projected.status_pending = true;
                self.acked.status_pending = true;
                let reply = if kept { Effect::Kept { tx, value } } else { Effect::Reply { op: None, tx, value } };
                self.accept_record(session, Class::Normal, Display::None, Vec::new(), vec![reply]);
            }
            Init::Open { fenced, ready } => {
                self.only_read = true;
                for op in fenced {
                    self.ops.fence(&OpId::from(op)).expect("a loading actor has seen no op");
                }
                self.opened = Some(ready);
                self.normalize_stale_compacting();
                self.recover();
                if !self.recovering {
                    self.recovery_ended();
                }
            }
        }
        // The session is installed (created or resumed): `syncSessionCompaction` (`boot/infrastructure.mjs`).
        self.sync_compaction();
        self.seed_route_config();
        self.seed_todo();
        self.runtime = RUNTIMES.fetch_add(1, SeqCst) + 1;
        self.deps.runtime_hooks.started(&self.id, self.runtime);
        self.load_persisted_prompts();
        self.pump();
        self.cell.queue_holds_work.store(self.queue_holds_work(), SeqCst);
        // Nobody watches it until a client attaches (a worker, a headless run never does): it starts on the idle clock.
        self.arm_idle_evict();
        // `applyResolvedCwd` of the opened session's cwd (`resume.mjs:158`): unchanged.
        self.cwd_applied(false);
        if let Some(agents) = self.agents_with_scope() {
            self.accept_view(Change::Section(Section::Agents(agents)), Vec::new());
        }
        // The state starts with the resume this thread waits on (`getQuotaResume`, `context-state.mjs`).
        self.publish_quota_resume();
        self.read_agent_status(false);
        self.reconcile_offloads();
        self.read_context_display();
        self.read_live_workspace();
        self.follow_head();
        created_at.or_else(|| self.deps.compaction.settings_changes(&self.id).map(SettingsFollow::begin))
    }

    pub(super) fn publish_flags(&mut self) {
        self.cell.turn_held.store(self.ask_lock_held(), SeqCst);
        self.cell.turn_pending.store(self.turn_pending(), SeqCst);
        self.cell.queue_holds_work.store(self.queue_holds_work(), SeqCst);
        self.cell.ui_busy.store(self.ui_busy(), SeqCst);
        self.cell.compacting.store(self.compactions > 0, SeqCst);
        self.cell.gated.store(self.compaction_held(), SeqCst);
        self.note_retention_facts();
        #[cfg(any(test, feature = "test-support"))]
        {
            self.cell.busy.store(self.turn_busy(), SeqCst);
            self.cell.retry_blocked.store(self.retry_blocked(), SeqCst);
            self.cell.goal_pending.store(self.goal_scheduled, SeqCst);
            self.cell.recovered.store(!self.recovering && self.outbox.is_empty(), SeqCst);
            self.cell
                .drafts_settled
                .store(self.draft_queue.is_empty() && !self.draft_busy && self.drafts_removing.is_empty() && self.sweep_due.is_none(), SeqCst);
            // A job's sender is dropped only after its report is sent: read first, so an empty inbox is not one read before
            // the report arrived.
            self.cell.jobs_settled.store(self.jobs_tx.strong_count() == 1 && self.jobs_rx.is_empty(), SeqCst);
            self.cell.unacked.store(self.outbox.unacked(), SeqCst);
            self.cell.handed.store(self.outbox.handed().len(), SeqCst);
            self.cell.stepped.notify_waiters();
        }
    }

    pub(super) fn wind_down(mut self) {
        if let Some(retry) = self.draft_retry.take() {
            retry.abort();
        }
        if self.draft_backoff.is_some() {
            tracing::warn!("session {}: it ends owing draft file writes; the next open takes them", self.id.as_str());
        }
        self.cancel_toast_timers();
        self.deps.runtime_hooks.stopped(&self.id, self.runtime);
        self.deps.snapshots.runtime_stopped(&self.id);
        let usage = self.deps.gateway_usage.clone();
        tokio::spawn(async move { usage.settle().await });
        let stopped = self.unload_stopped.take();
        drop(self);
        if let Some(stopped) = stopped {
            let _ = stopped.send(());
        }
    }

    // ───────────── prompt history ─────────────

    pub(super) fn cwd(&self) -> String {
        self.acked.header.get("cwd").and_then(Value::as_str).unwrap_or_default().to_owned()
    }
}

//! Control-plane events, approvals and deadlines.

use super::*;

impl SessionActor {
    // ───────────── control lane ─────────────

    pub(super) fn on_ctl(&mut self, ctl: Ctl) {
        match ctl {
            Ctl::Approval { turn, ask, reply } => {
                if !self.asks_for(&turn, &ask) {
                    let _ = reply.send(ApprovalResolution::Cancelled { at: self.deps.clock.now_ms() });
                    return;
                }
                // A session with no approval surface asks nobody (Node's headless runtime has
                // no `toolApprovalHook`).
                if super::super::session_options::approval_implicit(&self.acked.header) {
                    let _ = reply.send(ApprovalResolution::Unavailable { at: self.deps.clock.now_ms() });
                    return;
                }
                // A tool asks only after the turn produced output (`approveToolRequest` commits the prompt).
                self.prompt_committed();
                self.request_approval(turn, ask, reply);
            }
            Ctl::Abort { turn } => self.abort_requests(turn),
            Ctl::Detach { call_id } => {
                self.detached.insert(call_id);
            }
            Ctl::Released { call_id } => self.released(&call_id),
            Ctl::SettleDetachedResult { call_id, result_iid, body } => self.settle_detached_result(&call_id, &result_iid, body),
            Ctl::StopBusy(reply) => {
                let _ = reply.send(self.stop_busy());
            }
            Ctl::StopRun { turn, named, restore_prompt, canceller, unreadable, reply } => {
                let _ = reply.send(self.stop_run(&turn, named, restore_prompt, &canceller, unreadable));
            }
            Ctl::StopQueued { qid, canceller, reply } => {
                let _ = reply.send(self.stop_queued(&qid, &canceller));
            }
            Ctl::StopWork { submissions, reply } => {
                let _ = reply.send(self.stop_submissions(&submissions));
            }
            // What an earlier process left queued runs at the first resume: the restore alone starts no turn
            // (`restoreLeadSteeringFromDisk`, `steering.mjs:291`), the resume's release drains it once (`resume.mjs:72`).
            // A resume also drains the rows the thread holds queued now.
            Ctl::Resumed => {
                // The view coming restarts the idle clock (`addSubscriber`'s `onViewersChange`, `idleClock.refresh`): an unload the
                // deadline decided before the client's attach is counted is void ([`Self::idle_checked`]).
                self.arm_idle_evict();
                self.arm_rest();
                let refresh_cancelled = self.sync_resumed_tools();
                let restored = std::mem::take(&mut self.restored_queue);
                if !refresh_cancelled && (restored || !self.projected.queued_rows().is_empty()) {
                    self.start_next_queued();
                }
                // The session boundary of the resume (`rearmGoalContinuationOnSessionBoundaries`): the continuation queued before it
                // is dropped, the Goal is read again and its continuation decided once the boundary has settled.
                self.cancel_goal_entries(None);
                self.refresh_goal();
                self.schedule_goal_continuation();
            }
            Ctl::Prioritize { queued } => {
                self.prioritize(&queued);
                if let Some(active) = self.cell.run.load_full() {
                    let mut steers = active.steers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    for queued in steers.drain(..) {
                        if !self.steer_marked.contains(&queued) {
                            self.steer_marked.push(queued);
                        }
                    }
                }
            }
            Ctl::Decide(decision, arbitrated) => self.decided(decision, arbitrated),
            Ctl::RunEnded { turn, outcome } => self.run_ended(turn, outcome),
            Ctl::RetryStorage => {
                let _ = self.ch.dur_tx.try_send(ToDurability::Retry);
            }
            Ctl::Held(keys, told) => {
                let held = keys.iter().map(|key| ((*key).to_owned(), self.projected.header.get(*key).cloned().unwrap_or(Value::Null))).collect();
                let _ = told.send(held);
            }
            Ctl::Reconcile(told) => {
                if !self.indeterminate && self.save_risk.unknown.is_empty() {
                    let _ = told.send(Ok(()));
                } else if self.ch.dur_tx.try_send(ToDurability::Retry).is_ok() {
                    self.reconciles.push(told);
                } else {
                    let _ = told.send(Err(CoreError::StorageIndeterminate { scope: "thread".into() }));
                }
            }
            Ctl::RefreshSurface => self.refresh_surface(),
            Ctl::CwdApplied { changed } => self.cwd_applied(changed),
            Ctl::Unsubscribed => self.try_unload(),
            Ctl::Closed(taken) => {
                if let Some(titles) = &self.deps.titles {
                    titles.session_disposed(self.id.as_str());
                }
                if let Some(directory) = self.ch.directory.upgrade()
                    && let Some(handle) = directory.loaded_handle(&self.id)
                {
                    handle.resumed_tools.cancel();
                }
                self.resumed_tools = None;
                self.drain_held = false;
                self.tombstoned = true;
                self.closed_acks.push(taken);
                self.try_unload();
            }
            Ctl::Delete { abort, idle, guard, closed, mark, marked } => self.delete(&abort, idle, guard, closed, mark, marked),
            Ctl::Shutdown(done) => {
                self.cell.close();
                self.resumed_tools = None;
                self.drain_held = false;
                self.cell.abort_compaction(&easyhub_agent::cancel::Abort::runtime_close(self.id.as_str(), "cli-exit"));
                // Node's exit drain: what a failed write left is written once more, in accept order.
                self.shutting_down = true;
                self.retry_due |= self.outbox.awaits_retry();
                if let Some(run) = &self.run {
                    // Teardown's `quiesce('cli-exit')`.
                    run.cancel.abort_with(&easyhub_agent::cancel::Abort::runtime_close(self.id.as_str(), "cli-exit"));
                }
                let _ = done.send(self.close_work("exit"));
            }
        }
    }

    pub(super) fn abort_requests(&mut self, turn: TurnId) {
        self.show_stopping(&turn);
        if let Some(text) = self.run.as_ref().filter(|run| run.turn == turn).map(|run| format!("Error: {}", run.cancel.reason())) {
            for call in self.book.open_asks().filter_map(|ask| ask.call_id.as_ref()) {
                Arc::make_mut(&mut self.abort_ended).insert(call.as_str().to_owned(), text.clone());
            }
            let now = self.deps.clock.now_ms();
            for aid in self.book.take_run(&turn) {
                let interrupted = ApprovalResolution::Interrupted { at: now };
                self.book.answer(aid, &interrupted);
                self.resolve(aid, &turn, interrupted);
            }
        }
    }

    pub(super) fn decided(&mut self, decision: easyhub_core_api::thread::Decision, arbitrated: Option<oneshot::Sender<Result<bool, CoreError>>>) {
        let device = self.deps.devices.describe(decision.connection);
        let at = self.deps.clock.now_ms();
        let shown = self.cell.shown_approval.load_full();
        let refused = super::super::approval_notification::refuses_remote_allow(decision.origin, shown.as_deref(), &decision.request, &decision.result);
        let outcome = match (!refused).then(|| self.book.validate(&decision.request, &decision.result, device, at, decision.origin)) {
            Some(Ok(Some(mut accepted))) => {
                easyhub_core_base::approvals::word_as_the_persons(&mut accepted.resolution);
                self.resolve(accepted.aid, &accepted.rid, accepted.resolution);
                Ok(true)
            }
            None | Some(Ok(None)) => Ok(false),
            Some(Err(error)) => Err(error),
        };
        match (arbitrated, outcome) {
            (Some(arbitrated), outcome) => {
                let _ = arbitrated.send(outcome);
            }
            (None, Err(error)) => self.deps.server_requests.response_rejected(decision.connection, error),
            (None, Ok(_)) => {}
        }
    }

    /// Re-derives the tool-policy surface from the acked header; runs see the new value on
    /// their next authorize.
    pub(super) fn refresh_surface(&self) {
        let next = self.deps.surfaces.surface(&self.id, &self.acked.header);
        self.surface.send_if_modified(|current| {
            let changed = **current != next;
            if changed {
                *current = Arc::new(next);
            }
            changed
        });
    }

    /// Persists a resolution through the control reserve; applied at its ack.
    pub(super) fn resolve(&mut self, aid: ApprovalId, rid: &TurnId, resolution: ApprovalResolution) {
        let (phase, by_client) = match &resolution {
            ApprovalResolution::TimedOut { .. } => (ApprovalPhase::Expired, None),
            ApprovalResolution::Decided { device, .. } => (ApprovalPhase::Decided, Text::try_from(device.as_str()).ok()),
            _ => (ApprovalPhase::Decided, None),
        };
        let record = Record::Approval(ApprovalRecord {
            aid: id(&aid.0.to_string()),
            rid: id(rid.as_str()),
            phase,
            by_client,
            at: self.deps.clock.now_ms(),
            op: None,
            body: Some(Slot::Inline(serde_json::to_value(&resolution).expect("protocol types serialize"))),
        });
        self.accept_record(record, Class::Control, Display::None, Vec::new(), vec![Effect::Resolved(aid, resolution)]);
    }

    pub(super) fn on_deadline(&mut self) {
        let now = tokio::time::Instant::now();
        let at = self.deps.clock.now_ms();
        for (aid, rid) in self.book.expired(now) {
            self.resolve(aid, &rid, ApprovalResolution::TimedOut { at });
        }
    }

    /// A route saved while a turn runs is held for the next turn (`pendingRoute`, written
    /// with Node's `session.heldRoute`).
    pub(super) fn route_held(&self) -> bool {
        self.acked.header.get("pendingRoute").is_some_and(Value::is_object)
    }
}

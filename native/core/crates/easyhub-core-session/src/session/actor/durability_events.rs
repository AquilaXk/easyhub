//! Durability acknowledgements, failures and retries.

use super::*;

impl SessionActor {
    // ───────────── durability ─────────────

    pub(super) fn settle_save_notice(&self, was_outstanding: bool) {
        if was_outstanding && !self.save_risk.outstanding() {
            tracing::info!(session = self.id.as_str(), "the conversation save failure is resolved: the session's warning is withdrawn");
            self.deps.notices.save_resolved(self.id.as_str());
        }
    }

    pub(super) fn on_durability(&mut self, msg: FromDurability) {
        match msg {
            FromDurability::Acked { generation, ordinals } => self.durability_acked(generation, ordinals),
            FromDurability::Failed { generation, entries, error } => self.durability_failed(generation, entries, error),
            FromDurability::Pending(pending) => self.pending = pending,
            FromDurability::Retried(result) => self.durability_retried(result),
            FromDurability::Redacted => {}
        }
    }

    pub(super) fn durability_acked(&mut self, generation: u64, ordinals: Vec<(u64, u64)>) {
        if generation != self.generation {
            return;
        }
        self.indeterminate = false;
        let owed = self.save_risk.outstanding();
        self.save_risk.acked(&ordinals);
        for &(id, ordinal) in &ordinals {
            self.outbox.acked(id, ordinal);
            if let Some((rid, call)) = self.draft_results.remove(&id) {
                let journal = match self.run.as_mut().filter(|run| run.turn.as_str() == rid) {
                    Some(run) => Some(&mut run.journal),
                    None => self.ended_drafts.get_mut(&rid).map(|(journal, _)| journal),
                };
                if let Some(journal) = journal {
                    journal.result_landed(&call);
                }
            }
        }
        if owed {
            tracing::info!(
                session = self.id.as_str(),
                generation,
                records = ordinals.len(),
                ?ordinals,
                unsaved = self.save_risk.retained.len(),
                "a commit was acknowledged while earlier records were unsaved"
            );
        }
        if !self.outbox.has_unsaved() {
            for rid in std::mem::take(&mut self.drafts_after_save) {
                self.ended_drafts.remove(&rid);
                self.draft_push(super::super::turn_draft::DraftWrite::Remove { rid }, None);
            }
        }
        self.settle_save_notice(owed);
    }

    pub(super) fn durability_failed(&mut self, generation: u64, entries: Vec<u64>, error: super::super::seams::BarrierError) {
        if generation != self.generation {
            return;
        }
        let (units, kinds) = self.outbox.batch_summary(&entries);
        let (outcome, stage, said) = match &error {
            super::super::seams::BarrierError::Failed { io_kind, cause } => ("not_applied", io_kind.clone(), cause.clone()),
            super::super::seams::BarrierError::Indeterminate { io_kind, cause } => ("unknown", io_kind.clone(), cause.clone()),
        };
        tracing::warn!(
            session = self.id.as_str(),
            generation,
            ?units,
            ?entries,
            records = kinds.len(),
            ?kinds,
            stage = &*stage,
            outcome,
            cause = &*said,
            "a commit failed"
        );
        let retain = matches!(error, super::super::seams::BarrierError::Failed { .. });
        if !retain {
            self.save_risk.unknown.extend(self.outbox.attempted_conversation(&entries));
        }
        let (error, cause) = match error {
            super::super::seams::BarrierError::Failed { io_kind, cause } => (CoreError::BarrierFailed { scope: "thread".into(), io_kind }, cause),
            super::super::seams::BarrierError::Indeterminate { cause, .. } => {
                self.indeterminate = true;
                (CoreError::StorageIndeterminate { scope: "thread".into() }, cause)
            }
        };
        if self.cell.closed.load(SeqCst) && !self.close_undone() {
            self.exit_unwritten(error, &cause);
            return;
        }
        if std::mem::take(&mut self.unload_due) {
            tracing::warn!("session {}: its close failed on a write; it stays open with its unwritten records held", self.id.as_str());
            self.unload_owed = true;
            self.answer_idle();
        }
        self.answer_closes();
        self.hold_failed(&error, cause, retain);
        self.save_risk.retained.extend(self.outbox.unsaved_conversation());
        tracing::warn!(
            session = self.id.as_str(),
            generation,
            unsaved = self.outbox.unsaved_records().count(),
            unknown = self.save_risk.unknown.len(),
            "records left unsaved by the failed commit"
        );
        if self.save_risk.outstanding() {
            self.deps.notices.save_failed(self.id.as_str());
        }
    }

    pub(super) fn durability_retried(&mut self, result: Result<(), super::super::seams::BarrierError>) {
        self.indeterminate = result.is_err();
        for told in self.reconciles.drain(..) {
            let _ = told.send(result.as_ref().map(|_| ()).map_err(|_| CoreError::StorageIndeterminate { scope: "thread".into() }));
        }
        match &result {
            Ok(()) => {
                let owed = self.save_risk.outstanding();
                tracing::info!(
                    session = self.id.as_str(),
                    reconciled = ?self.save_risk.unknown,
                    unsaved = self.save_risk.retained.len(),
                    "the log's unknown outcome was reconciled"
                );
                self.save_risk.unknown.clear();
                self.settle_save_notice(owed);
            }
            Err(error) => {
                tracing::warn!(session = self.id.as_str(), ?error, "the log's unknown outcome could not be reconciled");
                if self.outbox.is_empty() && std::mem::take(&mut self.unload_due) {
                    if self.cell.closed.load(SeqCst) {
                        self.close_undone();
                    }
                    self.unload_owed = true;
                    self.answer_closes();
                    self.answer_idle();
                }
            }
        }
    }
}

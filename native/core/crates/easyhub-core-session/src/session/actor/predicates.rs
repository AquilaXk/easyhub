//! Busy, held and gating predicates.

use super::*;

impl SessionActor {
    /// A turn runs, is starting (its input row's facts being read), is settling, or a dequeued
    /// Goal entry is being checked.
    pub(super) fn turn_busy(&self) -> bool {
        self.turn_held() || self.turn_pending()
    }

    /// A Project move being carried out holds an admitted start; one only recorded does not: the move waits for the start
    /// ([`Self::begin_due_move`]), and a prompt sent while it is recorded queues ([`Self::drain_gated`]).
    pub(super) fn starts_gated(&self) -> bool {
        self.turn_unsettled() || self.compaction_held() || self.idle_clearing || self.clear_holds > 0 || self.carrying() || self.prune_holds()
    }

    pub(super) fn sync_resumed_tools(&mut self) -> bool {
        let active_handle = (!self.cell.closed.load(SeqCst) && !self.shutting_down && !self.deleting && !self.tombstoned)
            .then(|| self.ch.directory.upgrade().and_then(|dir| dir.loaded_handle(&self.id)))
            .flatten()
            .filter(|handle| Arc::ptr_eq(&handle.cell, &self.cell));
        let live =
            active_handle.is_some_and(|handle| !handle.resumed_tools.is_cancelled()) && !self.resumed_tools.as_ref().is_some_and(|gate| gate.is_cancelled());
        if !live {
            self.resumed_tools = None;
            self.drain_held = false;
            return true;
        }
        false
    }

    pub(super) fn drain_gated(&self) -> bool {
        // A manual compaction holds the queue too (`commandBusy`, `drain.mjs` `mayStartDrain`); a turn already admitted goes on.
        // So does a Project move, recorded or under way: what queued behind it runs where the session is wanted.
        self.starts_gated()
            || self.move_held()
            || self.compacting()
            || self.core_hold() != StartHold::Open
            || self.resumed_tools.as_ref().is_some_and(|gate| gate.is_in_flight() || gate.is_cancelled())
    }

    /// The core's hold on new turn starts as it reads now.
    pub(super) fn core_hold(&self) -> StartHold {
        *self.start_hold.borrow()
    }

    /// A turn runs, is starting or is settling: what Node's ask lock is held for. A Project move being carried out holds the
    /// session the same way: a prompt sent meanwhile queues behind it.
    pub(super) fn turn_held(&self) -> bool {
        self.run.is_some() || self.starting || self.settling || self.deferred_start.is_some() || self.carrying()
    }

    /// What Node's ask lock is held for: [`Self::turn_held`] but for a completion wake, which Node
    /// runs only for its current session (`notification-bus.mjs:50`); the idle delete still
    /// refuses such a run as `busy` from the run itself. A wake holds none from its start to its
    /// settlement: the idle delete answers the same whichever of the wake's steps it meets.
    pub(super) fn ask_lock_held(&self) -> bool {
        self.run.as_ref().is_some_and(|run| !run.wake) || (self.starting && !self.starting_wake) || (self.settling && !self.settling_wake) || self.carrying()
    }

    /// A turn is about to start (a dequeued Goal entry is checked, a quota resume is pending):
    /// Node's turn waiting for the ask lock.
    pub(super) fn turn_pending(&self) -> bool {
        self.goal_checking || self.quota_pending.is_some()
    }

    /// Node's `state.busy`: set when `runTurn` begins, cleared when the turn closes, before its
    /// Goal settlement (`publishTurnClose`). A Project move being carried out counts as one: what a running turn refuses or
    /// puts off (a compaction, a rewind, a clear) it does too.
    pub(super) fn ui_busy(&self) -> bool {
        self.run.is_some() || self.starting || self.carrying() || self.ask_marked()
    }

    #[cfg(test)]
    pub(super) fn ask_marked(&self) -> bool {
        self.cell.ask_marked.load(SeqCst)
    }

    #[cfg(not(test))]
    pub(super) fn ask_marked(&self) -> bool {
        false
    }

    pub(super) fn active(&self, turn: &TurnId) -> bool {
        self.run.as_ref().is_some_and(|run| &run.turn == turn)
    }

    /// `ask` of run `turn` is put to the person: the run still runs, or its call went on past it ([`Ctl::Detach`]).
    pub(super) fn asks_for(&self, turn: &TurnId, ask: &ApprovalAsk) -> bool {
        self.active(turn) || ask.call_id.as_ref().is_some_and(|call| self.detached.contains(call.as_str()))
    }

    /// `awaitPreviousTurnDurable` (`ask-turn-open.mjs:41`), which every ask passes: the previous turn's records
    /// (through its `turnCoverage`) have not all landed, or the crashed runs are still being finalized.
    pub(super) fn turn_unsettled(&self) -> bool {
        self.outbox.has_unsaved() || self.recovering || self.coverage.is_some_and(|id| self.outbox.contains(id))
    }

    /// The scheduled compaction runs (`afterCompaction`): what holds an ask back as a queued prompt.
    pub(super) fn compaction_held(&self) -> bool {
        self.after_compaction.is_some()
    }

    /// A compaction owns the session (`commandBusy`): one runs that is not given up ([`Self::given_up`]).
    pub(super) fn compacting(&self) -> bool {
        self.compactions as usize > self.given_up.len()
    }

    /// Whether a completion may wake this idle thread: the session did not turn
    /// `autoWakeCompletions` off (`infrastructure.mjs:154`, default on at
    /// `runtime-core.mjs:31`), its owner is not closing (`notification-bus.mjs:27-31`), and its
    /// last turn did not stop on provider quota: a wake would fail the same way, so the
    /// completion waits for that turn's retry or the user's next message.
    pub(super) fn completion_wake(&self) -> bool {
        !self.cell.closed.load(SeqCst)
            && self.acked.header.get(super::super::session_options::AUTO_WAKE_COMPLETIONS) != Some(&Value::Bool(false))
            && !self.quota_stopped()
    }

    /// A worker turn of submission `submission` waits to start, and it is a wake ([`TurnKind::Wake`]).
    pub(super) fn waiting_wake(&self, submission: Option<&str>) -> bool {
        let waiting = self.cell.agent_starts.lock().unwrap_or_else(|p| p.into_inner());
        submission.and_then(|submission| waiting.get(submission)).is_some_and(|start| start.turn.kind == TurnKind::Wake)
    }
}

//! Turn launch, task and save-risk support types.

use super::*;

/// The sender of a user prompt (`transcriptMeta.device`, `options.restorable`).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Submitter {
    pub(super) device: String,
    /// The composer may take the prompt back when the turn is stopped (Node's `options.restorable !== false`).
    pub(super) restorable: bool,
}

/// A turn start (any: a client's, a queued one, a completion wake, a Goal turn) waiting for the previous turn's
/// records to land.
pub(super) struct DeferredStart {
    pub(super) input: TurnInput,
    pub(super) body: Value,
    pub(super) op_ref: Option<OpRef>,
    pub(super) reply: Option<Effect>,
    pub(super) prompt: Option<String>,
    pub(super) wake: bool,
    /// The fresh save `awaitPreviousTurnDurable` makes for it is underway: one more failure refuses it.
    pub(super) retried: bool,
    pub(super) work: WorkRef,
}

pub(super) struct RunSlot {
    pub(super) turn: TurnId,
    /// The work this run executes (the inputs it claimed, those it took at a boundary included), which a Stop of the run freezes.
    pub(super) work: WorkRef,
    /// Each entry the run took at a boundary, as its own unit of work: a targeted Stop freezes only the unit it targets.
    pub(super) injected: Vec<WorkRef>,
    /// The Stop that froze this run's work: its outcome is settled once the run's close is accepted.
    pub(super) stop: Option<String>,
    /// A Stop ended the run with the `interrupt` reason, which leaves no interruption marker in the history: the end is
    /// recorded on the turn's last row instead, with its cause when a message took the turn over.
    pub(super) interrupt_end: Option<InterruptEnd>,
    /// The run's draft as streamed, which its `draft` records hold redacted.
    pub(super) journal: super::super::turn_draft::DraftJournal,
    /// The prompt the run started on: what a stop may hand back.
    pub(super) prompt: Arc<PromptState>,
    /// The provider of the route the turn started with (`routeMeta.provider`): a route change
    /// during the turn does not move the notices its end raises.
    pub(super) provider: String,
    /// That route as the turn's transcript meta states it (`createTranscriptRouteMetadata`: `modelId`, the display
    /// `model`, `provider`), which the live end of a failure spreads into its row (`routeMeta`, `turn.mjs:139`).
    pub(super) route_meta: serde_json::Map<String, Value>,
    /// The pending Goal reminder's revision the turn carries.
    pub(super) goal_reminder: Option<u64>,
    /// The prompt-settings notice revision the run carried.
    pub(super) notice: super::super::prompt_notice::CarriedNotice,
    /// The id of the run's input row.
    pub(super) input_item: easyhub_core_api::ids::ItemId,
    /// An automatic Goal turn (`promptSource === 'goal-continuation'`).
    pub(super) automatic: bool,
    /// A completion wake. Node wakes only the session it has current, so a wake of any other
    /// thread has no Node counterpart holding the ask lock (see [`Actor::ask_lock_held`]).
    pub(super) wake: bool,
    /// The run's input shows no row (a kickoff, a retained retry): Node pushes none, so no immediate flush publishes the
    /// turn's start (frame-batched-store.mjs `flushImmediate`); its busy spinner shows with the runtime's next change.
    pub(super) hidden: bool,
    /// Tool results the turn committed (its tool cards).
    pub(super) tool_calls: u64,
    pub(super) cancel: easyhub_agent::cancel::Cancel,
    /// The token `cancel` wraps: what bounds the turn's own lane jobs.
    pub(super) token: CancellationToken,
    pub(super) input: watch::Sender<InputState>,
    /// The run's input never became durable: no terminal record follows.
    pub(super) start_failed: bool,
    /// A worker's turn: told the run's final result, then its outcome.
    pub(super) agent: Option<ActorAgentCompletion>,
    /// The host submissions steered into this run (`turnSettlements`, `steering.mjs:219`): each
    /// is answered with this run's outcome, as the turn it joined settles.
    pub(super) joined: Vec<oneshot::Sender<RunOutcome>>,
    /// The run's `onSensitiveValuesMarked` subscription (`ask-turn-state.mjs:104`).
    pub(super) _marks: Box<dyn Send>,
    /// The turn's last model row (`session.messages` ends with it): the input row until the run
    /// commits another. A failed turn's completion is written onto it.
    pub(super) last_model: Option<ItemRecord>,
    /// When the run began (`askStartedAt`) and the input row's `meta.transcript` (`transcriptMeta`): what a
    /// failure record that no end item states is built from.
    pub(super) started_at: i64,
    pub(super) transcript: Value,
    /// The turn's review: its end names the checkpoint the review records under.
    pub(super) review: super::super::turn_snapshot::TurnSnapshot,
    /// What the turn's stream and cards counted, for the live end of a failure.
    pub(super) live: super::super::live_end::LiveCounts,
    /// `completionVerb` (`pickDoneVerb(stats.turns)` at `beginTurn`).
    pub(super) verb: &'static str,
    /// The spinner's `liveCall` (`turn-live-call.mjs`).
    pub(super) live_call: super::super::live_call::LiveCall,
    /// The session's input and output tokens as the turn began (`turn.inputBaseline`, `turn.outputBaseline`).
    pub(super) tokens_at_start: (u64, u64),
    /// The port's first-output mark ([`RunPort::schedule_title`]), set when the run ends.
    pub(super) shown: Arc<watch::Sender<bool>>,
    /// The run's registration with the core's lifecycle ([`super::super::BusyHold::run`]), held for the run's life: a confirmed stop's abort
    /// cancels it.
    pub(super) _core_abort: Box<dyn Send + Sync>,
}

/// What a failed turn's close reads of its run ([`SessionActor::close_failed`]).
pub(super) struct FailedClose<'a> {
    /// The turn's start was refused ([`RunSlot::start_failed`]): no row and no record of it is stored, so no end is.
    pub(super) refused: bool,
    pub(super) error: &'a TurnError,
    /// The route the turn started with: the live end's route (`turn.routeMeta`, `turn.mjs:555`), which a route change during
    /// the turn does not move. The durable completion reads the session's route at the close instead (ailedTurnCompletion).
    pub(super) start_provider: &'a str,
    pub(super) route_meta: &'a serde_json::Map<String, Value>,
    /// The turn's last model row, which the completion is recorded on.
    pub(super) last: Option<&'a ItemRecord>,
    pub(super) started_at: i64,
    /// The input row's `meta.transcript` (`transcriptMeta`).
    pub(super) transcript: &'a Value,
    pub(super) live: &'a mut super::super::live_end::LiveCounts,
}

/// What a finished turn's close reads of its run ([`SessionActor::close_done`]).
pub(super) struct DoneClose<'a> {
    /// A stop handed the prompt back to a composer: a cancelled turn then shows no end (`reclaimed`, `turn.mjs:610`).
    /// So does a turn whose start was refused ([`RunSlot::start_failed`]): nothing of it is stored, and no end is.
    pub(super) reclaimed: bool,
    /// A cancelled end no interruption marker stands for in the history: it is recorded on the turn's last row.
    pub(super) interrupt_end: Option<InterruptEnd>,
    /// `turnOutcome`: `done` or `cancelled`.
    pub(super) status: &'static str,
    /// The turn's own `completionVerb`.
    pub(super) verb: &'static str,
    /// `turn.askResult.content`: what the run's final result says.
    pub(super) result: &'a str,
    /// The route the turn started with (`turn.routeMeta`).
    pub(super) route_meta: &'a serde_json::Map<String, Value>,
    /// The turn's last model row: the final reply, whose completion names the turn's verb.
    pub(super) last: Option<&'a ItemRecord>,
    pub(super) started_at: i64,
    /// The input row's `meta.transcript` (`transcriptMeta`).
    pub(super) transcript: &'a Value,
    pub(super) live: &'a mut super::super::live_end::LiveCounts,
}

pub(super) struct TurnLaunch {
    pub(super) turn: TurnId,
    pub(super) admitted_pick: Option<Value>,
    pub(super) input: TurnInput,
    pub(super) input_iid: easyhub_core_api::ids::ItemId,
    pub(super) input_body: Value,
    pub(super) input_rx: watch::Receiver<InputState>,
    pub(super) token: CancellationToken,
    pub(super) cancel: easyhub_agent::cancel::Cancel,
    pub(super) shown: Arc<watch::Sender<bool>>,
    pub(super) review: super::super::turn_snapshot::TurnSnapshot,
    pub(super) agent_turn: Option<super::super::seams::AgentTurn>,
    pub(super) skill_selection: Option<String>,
    pub(super) goal_reminder: Option<super::super::goal_reminder::GoalReminder>,
    pub(super) notice: super::super::prompt_notice::CarriedNotice,
    pub(super) unattended: bool,
}

pub(super) struct TurnTask {
    pub(super) warm: super::super::turn_warm::WarmNote,
    pub(super) hooks: Arc<dyn super::super::lifecycle_hooks::LifecycleHooks>,
    pub(super) thread: ThreadId,
    /// The header as the turn began: the state's allocation, held and not copied.
    pub(super) header: Arc<easyhub_store::schema::record::Header>,
    pub(super) review: super::super::turn_snapshot::TurnSnapshot,
    pub(super) cancel: easyhub_agent::cancel::Cancel,
    pub(super) ctl: mpsc::Sender<Ctl>,
    pub(super) turn: TurnId,
}

impl TurnTask {
    pub(super) async fn run(
        self,
        admission: impl std::future::Future<Output = Result<Box<dyn Send>, easyhub_scm::error::ScmFailure>>,
        future: impl std::future::Future<Output = RunOutcome>,
    ) {
        let Self { warm, hooks, thread, header, review, cancel, ctl, turn } = self;
        let warm = warm.begin().await;
        let (outcome, admitted) = match admission.await {
            Ok(guard) => (future.await, Some(guard)),
            Err(easyhub_scm::error::ScmFailure::Cancelled) => (RunOutcome::Interrupted, None),
            Err(failure) => {
                let message = super::super::worktree::thrown_message(&failure);
                (RunOutcome::Failed(TurnError { message, data: json!({}), provider_error: None }), None)
            }
        };
        let failure = match &outcome {
            RunOutcome::Completed(_) => None,
            RunOutcome::Failed(error) => Some(easyhub_mcp::hooks::stop_failure_type(&error.message)),
            RunOutcome::Interrupted => Some("unknown"),
        };
        if let Some(error_type) = failure {
            tokio::spawn(async move { hooks.stop_failure(&thread, &header, error_type).await });
        }
        review.finish(&cancel).await;
        drop(warm);
        let _ = ctl.send(Ctl::RunEnded { turn, outcome }).await;
        drop(admitted);
    }
}

pub(super) async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => easyhub_rt::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

pub(super) async fn resumed_tools_settled(gate: Option<&super::super::handle::ResumedToolsGate>) {
    match gate {
        Some(gate) => gate.settled().await,
        None => std::future::pending().await,
    }
}

/// A delete's go for its mark; an error when the delete dropped it.
pub(super) async fn mark_go(
    mark: &mut Option<oneshot::Receiver<serde_json::Map<String, Value>>>,
) -> Result<serde_json::Map<String, Value>, oneshot::error::RecvError> {
    match mark {
        Some(mark) => mark.await,
        None => std::future::pending().await,
    }
}

/// Evidence behind this session's standing save warning. Outbox entries can disappear when a request is refused
/// or a durability task is lost; neither event proves that a record was saved.
#[derive(Default)]
pub(super) struct SaveRisk {
    /// Accepted records still owed a write, even if the outbox eventually loses them.
    pub(super) retained: std::collections::BTreeSet<u64>,
    /// Attempted records whose outcome must be reconciled, including records no longer owed a retry.
    pub(super) unknown: std::collections::BTreeSet<u64>,
}

impl SaveRisk {
    pub(super) fn outstanding(&self) -> bool {
        !self.retained.is_empty() || !self.unknown.is_empty()
    }

    pub(super) fn acked(&mut self, ordinals: &[(u64, u64)]) {
        for &(id, _) in ordinals {
            self.retained.remove(&id);
        }
        // The writer reconciles its pending rollback before it can append and acknowledge anything new.
        if !ordinals.is_empty() {
            self.unknown.clear();
        }
    }
}

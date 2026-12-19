//! Actor state, channels, shared constants and the `SessionActor` structure.

use super::*;

pub(super) type EncodedBundle = (EncodedRecord, Vec<Shown>, Option<Record>, Vec<ThreadItem>);
pub(super) type ActorAgentCompletion = (Option<Arc<dyn Fn(&TurnResult) + Send + Sync>>, oneshot::Sender<RunOutcome>);
pub(super) type DraftQueueEntry = (super::super::turn_draft::DraftWrite, Option<oneshot::Sender<Result<(), RunError>>>);

/// The notice a safety refusal ends a turn with (`completeTurn`, `turn.mjs`); the desktop translates it by this text.
pub(super) const REFUSAL_NOTICE: &str = "The model refused to respond (safety refusal) — retry or rephrase your prompt.";

/// The header key of the session's saved provider state (Node `session.providerState`).
pub(super) const PROVIDER_STATE: &str = "providerState";

/// The notes of a streaming reply that change only an in-progress item's text: published without rebuilding the view
/// ([`SessionActor::publish_notes`]).
pub(super) const STREAMING_DELTAS: [&str; 2] = ["item/agentMessage/delta", "item/reasoning/textDelta"];

/// How long, and over how many frames, a stream may run on the last view before it is rebuilt.
pub(super) const VIEW_DEFER_MS: i64 = 250;

pub(super) const VIEW_DEFER_FRAMES: usize = 256;

/// What the desktop host throws when the runtime refuses a rename (`session-host-lifecycle.ts:228`).
pub(super) const SESSION_NOT_AVAILABLE: &str = "Session is not available.";

/// What the desktop host throws for a title that is empty once normalized (`session-host-lifecycle.ts:226`).
pub(super) const SESSION_TITLE_INVALID: &str = "Session title is invalid.";

/// What Node's IPC and remote methods threw for a title `sessionDisplayName` refuses (`ipc-validation.ts:1043`); with the
/// Node host gone the core is the first place a phone's rename is checked.
pub(super) const TITLE_INVALID: &str = "title is invalid.";

/// How long a thread nobody watches may sit quiet before it unloads (`idleEvictMs` of
/// `session-service.mjs`: `EASYHUB_SESSION_IDLE_EVICT_MS`, default 5 minutes; 10 here, with every other idle release a person may come back to): one nobody ever watched, or one its last
/// subscriber left (`retainedAt`).
pub(in crate::session) const IDLE_EVICT: Duration = Duration::from_secs(10 * 60);

/// The same for a worker (an agent task's session): nobody opens it again once its result is handed back, and a loaded thread
/// holds its window, feed ring and model context. Codex unloads a thread nobody follows after 60 s (`thread_unload_delay`).
pub(in crate::session) const WORKER_IDLE_EVICT: Duration = Duration::from_secs(60);

/// `STATUS_SETTLE_MS` (`session-status-scheduler.mjs:14`): the beat a status pass waits after its
/// first mark, here the load's.
pub(in crate::session) const STATUS_SETTLE: Duration = Duration::from_millis(16);

/// How long a route move waits for its new route's context status before it is accepted without it.
pub(super) const ROUTE_STATUS_DEADLINE: Duration = Duration::from_secs(10);

/// The header keys that move the route's context window (`applyRouteContextWindow`).
pub(super) const WINDOW_KEYS: [&str; 7] =
    ["provider", "model", "contextWindow", "rawContextWindow", "effectiveContextWindowPercent", "compactBoundaryTokens", "autoCompactTokenLimit"];

/// The header keys the workflow section is read from ([`SessionState::workflow`]).
pub(super) const WORKFLOW_KEYS: [&str; 4] = ["workflow", "orchestrationMode", "pendingWorkflowId", "pendingOrchestrationMode"];

/// How many committed receipts the actor keeps in memory (`SUBMISSION_ID_MEMORY`, `session-flow/queue.mjs`). A cache only:
/// a miss asks the store's submission index, which keeps every receipt for the thread's life.
pub(super) const SUBMISSION_MEMORY: usize = 256;

/// `pushToast`'s default `ttlMs` (`notice-surface.mjs:10`).
pub(super) const TOAST_TTL: std::time::Duration = std::time::Duration::from_millis(3000);

/// An opened session asks its producers what they still hold when it carries this many completion receipts
/// ([`SessionActor::receipts_due`]); fewer are not worth the listing.
pub(super) const RECEIPTS_SHED_MIN: usize = 64;

/// A loaded session asks again after this many more.
pub(super) const RECEIPTS_SHED_EVERY: usize = 256;

/// `saveSession`'s debounce (`store.mjs`: "debounced (150 ms) unless `opts.immediate`").
pub(super) const USAGE_SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

/// How long a draft file whose removal failed first waits before it is removed again ([`SessionActor::draft_failed`]); each
/// round that still owes a write doubles the wait, up to [`DRAFT_RETRY_MAX`].
pub(super) const DRAFT_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) const DRAFT_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(300);

pub(crate) struct ActorChannels {
    pub ctl_rx: mpsc::Receiver<Ctl>,
    pub inbox_rx: mpsc::Receiver<Inbox>,
    /// The inbox's sending side, for what must be read in the order of the completions that arrive in it; weak, so the
    /// inbox closes with its handle.
    pub inbox: mpsc::WeakSender<Inbox>,
    pub prod_tx: mpsc::Sender<ProducerMsg>,
    pub prod_rx: mpsc::Receiver<ProducerMsg>,
    pub dur_tx: mpsc::Sender<ToDurability>,
    pub dur_rx: mpsc::Receiver<FromDurability>,
    /// The directory the thread unloads from.
    pub directory: std::sync::Weak<super::super::directory::DirInner>,
    /// This actor's part of a replay's settled signal.
    #[cfg(feature = "replay-settled")]
    pub settled: Option<Arc<super::super::replay_settled::Lane>>,
}

// Preparation may finish in any order. Only a ready prefix may affect the actor:
// even a draft marker must not overtake a commit whose attachment read is pending.
#[derive(Default)]
pub(super) struct ProducerPlaces {
    pub(super) front: u64,
    pub(super) places: std::collections::VecDeque<Option<PreparedProducer>>,
}

pub(super) enum PreparedProducer {
    Message(Box<ProducerMsg>),
    Job(Box<JobDone>),
}

impl ProducerPlaces {
    pub(super) fn reserve(&mut self) -> u64 {
        let place = self.front + self.places.len() as u64;
        self.places.push_back(None);
        place
    }

    pub(super) fn put(&mut self, place: u64, msg: PreparedProducer) {
        self.places[(place - self.front) as usize] = Some(msg);
    }

    pub(super) fn pop(&mut self) -> Option<PreparedProducer> {
        let msg = self.places.front_mut()?.take()?;
        self.places.pop_front();
        self.front += 1;
        Some(msg)
    }
}

#[derive(Clone, Debug)]
pub(in crate::session) struct ProvisionalToolIdentity {
    pub(in crate::session) item_id: easyhub_core_api::ids::ItemId,
    pub(in crate::session) started_at: Option<i64>,
    pub(in crate::session) at: Option<i64>,
}

pub(crate) struct SessionActor {
    /// The directory slot the actor holds from its launch to its end. The first field, so it is released before anything else
    /// the actor holds is dropped, the create's reply among them: whoever learns the actor ended finds the slot gone.
    pub(super) slot: Option<super::super::directory::SlotLease>,
    pub(super) id: ThreadId,
    /// The create's seed until the thread's first record is acknowledged (`Init::Create`).
    pub(super) seed: Option<super::super::seams::SeededThread>,
    /// A created thread whose `session` record has not settled yet: its failure ends the thread.
    pub(super) uncreated: bool,
    pub(super) deps: Arc<SessionDeps>,
    pub(super) cell: Arc<ControlCell>,
    pub(super) feed: Arc<dyn Feed>,
    pub(super) feed_id: FeedId,
    pub(super) epoch: FeedEpoch,
    pub(super) seq: u64,
    /// Frames published since the view was last built ([`Self::publish_notes`] defers the view across streaming deltas), and
    /// when it was built.
    pub(super) deferred_frames: usize,
    pub(super) view_built_ms: i64,
    /// Node's frame publication of this session's state, announced as `thread/frame` (`phone_frame.rs`).
    pub(super) frames: super::super::phone_frame::Frames,
    pub(super) lineage: Lineage,
    pub(super) log_id: String,
    pub(super) acked_end: u64,
    pub(super) acked: SessionState,
    pub(super) projected: SessionState,
    pub(super) outbox: Outbox,
    /// Records released unsaved (a failed barrier) are handed again with the next records (`retry_due`).
    pub(super) retry_due: bool,
    /// [`Inbox::WritesLanded`] waiters, each with the last entry accepted before it: answered once every record up to that
    /// entry is stored, or with the next failed barrier.
    pub(super) writes_landed: Vec<(u64, oneshot::Sender<Result<(), RunError>>)>,
    /// The line of unit reads (`units.rs`), and whether one is being read.
    pub(super) unit_jobs: std::collections::VecDeque<units::UnitJob>,
    pub(super) unit_reading: bool,
    /// The text items of the running turn that settled before a tool call ([`RunShown::TextSettled`]): at the turn's
    /// close, one no record of the turn holds is stored as a record of its own.
    pub(super) settled_texts: Vec<easyhub_core_api::ids::ItemId>,
    /// The rows of the running turn whose commit was accepted, stored or not yet: a text one of them holds is that
    /// record's, or the settle's when its record cannot be written ([`Change::Settled`]).
    pub(super) committed_texts: Vec<easyhub_core_api::ids::ItemId>,
    /// The places in the line that what is released next waits for ([`units::UnitJob::Closing`]): behind a compaction's
    /// divider, and where the line stood when a turn's terminal record was first held for it (`close_marked`).
    pub(super) closing_pending: usize,
    pub(super) close_marked: Option<u64>,
    /// The running turns a stored compaction ran in: what such a turn stores that is no message is read from the
    /// records, which tell what the compaction left of the turn.
    pub(super) compacted: Vec<String>,
    /// The newest stored records as a page of them reads, oldest first: what a positioned snapshot carries. `tail_older`:
    /// records older than them are stored. `tail_next`: one past the newest record the line has read; a subscription
    /// that follows the tail holds every record from there on.
    pub(super) tail: std::collections::VecDeque<Arc<super::super::reads::StoredUnit>>,
    pub(super) tail_older: bool,
    pub(super) tail_next: u64,
    /// The calls of the running turns, folded from the released entries (`units.rs`): how each reads in a stored
    /// record's unit until its turn ends. A demand's read holds the calls as they stood when it began.
    pub(super) calls: Arc<super::super::window::Calls>,
    /// Provisional tool-call identities (`call_id -> ProvisionalToolIdentity`) preserved across assistant
    /// commits and later stored-record rereads (`UnitJob::Record` on tool results, `Tail`, `Held`, `Demand`).
    pub(super) provisional_tool_identities: std::collections::HashMap<String, ProvisionalToolIdentity>,
    /// Tool call IDs whose assistant record has been durably stored (mapping to stored record ordinal), so late
    /// duplicate `ItemStarted` notifications cannot recreate a provisional live card and partial rewinds retain
    /// pre-rewind entries. In-flight records still encoding/flushing are checked via `self.outbox.records()` so an
    /// encode failure never leaves stale entries behind.
    pub(super) committed_tool_calls: std::collections::HashMap<String, u64>,
    /// Assistant record `iid` for each committed tool call, so amending a tool-result row can re-read its call card.
    pub(super) committed_call_records: std::collections::HashMap<String, String>,
    /// The read of the newest stored records that failed, until one succeeds: a positioned snapshot is not attached on
    /// it ([`Inbox::TailReady`]).
    pub(super) tail_unread: Option<CoreError>,
    /// The turn whose input row is being accepted ahead of its `started` record, with where it stores its end.
    pub(super) starting_end: Option<(TurnId, TurnEndForm)>,
    /// The lowest ordinal a rewind or a clear released since the last publish removed from: the positioned grants are
    /// rebased below it once the history change is published.
    pub(super) rebase_cut: Option<u64>,
    /// The cause of the last failed barrier, which the next turn's refusal names.
    pub(super) save_failure: Arc<str>,
    /// A turn asked while records are unsaved (`awaitPreviousTurnDurable`): it starts once they land, and is refused
    /// if their retry fails.
    pub(super) deferred_start: Option<DeferredStart>,
    /// The idle auto-clear works on the start in `deferred_start`: its meter check or its compaction is under way, and no
    /// turn starts meanwhile ([`Self::starts_gated`]).
    pub(super) idle_clearing: bool,
    /// Clears the gate released whose copy-and-clear is under way ([`Waiting::Plan`]): no turn starts meanwhile, so a prompt
    /// queued behind the clear runs after it ([`Inbox::ClearSettled`]).
    pub(in crate::session) clear_holds: usize,
    /// The Project move being carried out ([`project_move`]): it holds the session as a running turn does.
    pub(super) carry: Option<project_move::Carry>,
    /// The registered Projects' identities as the last Project move request named them: what the session's own Project is
    /// read against.
    pub(super) projects: Option<Vec<String>>,
    /// While a Project move is recorded or under way: the prompts that were queued when that began. What queued since is
    /// released through the queue's gate when it ends ([`Self::follow_move_hold`]).
    pub(super) move_base: Option<Vec<String>>,
    /// The idle auto-clear has run for the start about to be taken again: it is decided once, never twice for one start.
    pub(super) idle_cleared: bool,
    /// The admitted start that already attempted a pre-switch compaction.
    pub(super) pre_switch_compacted: Option<String>,
    /// Even the absence of a pending pick is frozen across the asynchronous start gates.
    pub(super) admitted_pick: Option<(String, Option<Value>)>,
    /// The core's hold on new turn starts ([`SessionDeps::start_hold`]), read once where a start is decided: a client's
    /// `turn/start` ([`Self::turn_start`]) and a queue drain ([`Self::drain_gated`]). An in-core start waited it out before it
    /// was admitted (`SessionHandle::turn_start`).
    pub(super) start_hold: watch::Receiver<StartHold>,
    /// The session's hold on the core while it is busy ([`Self::core_busy`], [`SessionDeps::core_work`]).
    pub(super) core_busy_hold: Option<Box<dyn super::super::BusyHold>>,
    /// The outbox entry of the last closed turn's `turnCoverage` record: the turn is settled once it is gone.
    pub(super) coverage: Option<u64>,
    pub(super) book: ApprovalBook,
    pub(super) ops: OpTable,
    pub(super) run: Option<RunSlot>,
    /// `rt.codeGraphFirstTurnPrewarmDone`: the runtime's first turn armed the code-graph warm.
    pub(super) first_turn_prewarm_done: bool,
    /// A room member's handed-off questions moved in the changes being published.
    pub(super) room_questions_moved: bool,
    /// A room member's approvals resolved in the changes being published.
    pub(super) room_approvals_resolved: Vec<String>,
    /// The running turn is that first turn and has not shown visible output yet.
    pub(super) turn_prewarm_armed: bool,
    /// The live-workspace reads started; only the latest one's answer is published.
    pub(super) live_workspace_reads: u64,
    /// The checkout whose HEAD the session follows (its header's `cwd`), the follows started, and the task that waits on the
    /// shared HEAD watch (ended with the session, or when its `cwd` moves).
    pub(super) head_cwd: String,
    pub(super) head_follows: u64,
    pub(super) head_task: Option<HeadTask>,
    /// `stats.turns`: the turns this thread closed with an end (`publishTurnClose`), which `pickDoneVerb` reads.
    pub(super) turns_closed: usize,
    /// state.stats (usage totals), folded from each model call's usage event.
    pub(super) stats: super::super::stats::SessionStats,
    pub(super) steer_marked: Vec<QueuedId>,
    /// The calls of the running turn whose wait for the person its abort ended, by call id, with what their card reads: the
    /// abort's `Error: <reason>`, which Node's question and approval waits settle with (`runAbortable`, ask-user-tool.mjs:249,
    /// before-hook.mjs:162) and its eager entry notices to the card (`notifyEarlyResult`, eager-dispatch/entry.mjs:39-44).
    /// Shared with every record encode of the turn, which reads it off the actor.
    pub(super) abort_ended: Arc<std::collections::HashMap<String, String>>,
    /// The calls, by id, that their runs let go of to go on in the background ([`Ctl::Detach`]): their approvals are
    /// asked and answered whether or not their run still runs.
    pub(super) detached: std::collections::HashSet<String>,
    /// By detached call id: the provisional result row a failed turn recorded its completion on, and that completion,
    /// which the call's final result carries over ([`Self::settle_detached_result`]).
    pub(super) detached_failures: std::collections::HashMap<String, (ItemRecord, Value)>,
    /// Opened from the store, not yet resumed: the first resume drains the restored queue.
    pub(super) restored_queue: bool,
    /// The context display fields a running turn published, held for the turn's end ([`Self::on_context_section`]).
    pub(super) held_display: Option<ThreadContext>,
    /// What a route move read for the header it is about to write ([`Self::route_status_read`]), taken by the step that accepts the
    /// move: the new route's status, or `None` when the read failed.
    pub(super) route_status: Option<Option<(u64, Value)>>,
    /// The status passes started, and the newest pass whose result was applied: a result older than that is dropped, whatever its
    /// arrival order.
    pub(super) status_passes: u64,
    pub(super) status_applied: u64,
    /// The route move whose new figures are being read off the actor ([`Self::start_route_move`]).
    pub(super) route_move: Option<PendingMove>,
    /// The header writes that arrived while a route move was pending, in order: they follow it, as Node's route writes queue behind
    /// the one in flight (`routeWrite`, routes-write.mjs:112,129).
    pub(super) route_queue: std::collections::VecDeque<Inbox>,
    /// The count of route moves started, which names each pending one.
    pub(super) route_moves: u64,
    /// Which completions showed a live card (Node's per-session execution dedup).
    pub(super) cards: super::super::cards::CardGate,
    /// Executions the session's listener took: their queued copy is `suppressDisplay`, and names the card that stands
    /// for it (none when an earlier card does).
    pub(super) listened: std::collections::HashMap<String, Option<String>>,
    /// Executions whose queued copy a turn took in: its input row shows no row live.
    pub(super) suppressed: std::collections::HashSet<String>,
    /// The work of the start being read (its provenance or its input row): what a Stop then freezes. A deferred start holds its
    /// own ([`DeferredStart::work`]).
    pub(super) pending_work: Option<WorkRef>,
    /// The user Stops and the identities each froze ([`super::super::stop::StopBook`]).
    pub(super) stops: super::super::stop::StopBook,
    /// A queue drain waited for [`Self::drain_gated`]: the pump runs it once starts are free.
    pub(super) drain_held: bool,
    /// Open-time `refresh_resumed_tools` gate holding resumed queue drains until the refreshed tool surface lands.
    pub(super) resumed_tools: Option<Arc<super::super::handle::ResumedToolsGate>>,
    /// A delete closed the thread (`Ctl::Delete`): no run starts again.
    pub(super) deleting: bool,
    /// The thread's tombstone landed (`Ctl::Closed`).
    pub(super) tombstoned: bool,
    /// The closes not answered yet: each is answered once this session has left memory, or is known to stay
    /// ([`Self::answer_closes`]). Node's `closeSession` returns after `_clearSessionRuntime`, so a resume that follows it
    /// loads the session anew and never meets the closed runtime.
    pub(super) closed_acks: Vec<oneshot::Sender<()>>,
    /// The Goal a user prompt is archiving, masked from the lane until the archive lands.
    pub(super) goal_suppressed: String,
    /// A continuation decision is on its way.
    pub(super) goal_scheduled: bool,
    /// The Goal the lane last saw and the deadline warning it last delivered.
    pub(super) goal_watch: super::super::goal_lane::GoalWatch,
    /// A turn ended and its settlement (`turn_settled`) is not back yet: no turn starts.
    pub(super) settling: bool,
    /// The settling turn is a completion wake (see [`Self::ask_lock_held`]).
    pub(super) settling_wake: bool,
    /// A worker's settling turn, and the host submissions steered into it: its outcome, told once
    /// the settlement is back.
    pub(super) agent_done: Vec<(oneshot::Sender<RunOutcome>, RunOutcome)>,
    /// The last completed run's id, stop reason and termination reason (`ask-turn-commit.mjs`): its `turn/completed`
    /// carries the two, which the run record does not keep.
    pub(super) completed_reasons: Option<(String, Option<String>, Option<String>)>,
    /// A turn's input row facts are being read: it starts next, no other turn does.
    pub(super) starting: bool,
    /// The starting turn is a completion wake (see [`Self::ask_lock_held`]).
    pub(super) starting_wake: bool,
    /// How many wakes this worker handed to the agent tool ([`super::super::WorkerWakes`]): each hand-off's number
    /// (`ControlCell::wake_handoff`).
    pub(super) wake_handoffs: u64,
    /// Who sent the prompt the next run starts on: its device, and whether the composer may take it back. Set where the
    /// prompt is admitted (`turn/start`, a queued entry that starts), read when the run's input row is built.
    pub(super) submitter: Option<Submitter>,
    /// `createSubmissionMemory`: the receipts of the thread's submissions by `clientSubmissionId`, so a retried send joins
    /// the original instead of posting the prompt twice; the store's submission index holds every receipt.
    pub(super) submissions: Submissions,
    /// The parameters of the request whose receipt is being read from the store (a send's, a stored patch's): the inbox
    /// waits, so what came after it is taken after it, and a prune holds what they name ([`Self::prune_held`]).
    pub(super) submission_lookup: Option<Value>,
    /// The submission the store holds no receipt of, while its send is admitted ([`Self::mutation`] does not ask again).
    pub(super) submission_looked: Option<String>,
    /// The mutation in hand is a stored patch's ([`Self::stored_patch`]): it is answered at its own record's barrier,
    /// and a precondition that does not hold is its failure, not a reply.
    pub(super) storing: bool,
    /// A dequeued Goal entry waits on `shouldRunGoalContinuation`: no other turn starts.
    pub(super) goal_checking: bool,
    /// The runs the process died in are being finalized (`recover`): requests wait for them, so the first read or turn
    /// sees the recovered conversation (Node recovers before the session is returned).
    pub(super) recovering: bool,
    /// The opener waiting for the open-time recovery.
    pub(super) opened: Option<oneshot::Sender<()>>,
    /// When a thread nobody watches, quiet since, is unloaded (Node's `idleEvictMs` deadline
    /// on the idle clock); `None` while it is not waiting for that.
    pub(super) idle_evict_at: Option<tokio::time::Instant>,
    /// When a watched thread, off the idle clock, is looked at for having gone quiet ([`Self::on_rest`]).
    pub(super) rest_at: Option<tokio::time::Instant>,
    /// Loaded by an open (a read, a status pass, a carried mark), and no turn has run since: what a sidebar's read loads.
    pub(super) only_read: bool,
    /// The completion receipts held when the producers were last asked what they still hold, while their answer is awaited:
    /// a receipt recorded after the question is not theirs to let go.
    pub(super) receipts_asked: Option<std::collections::HashSet<String>>,
    /// How many it held when the last answer was taken; the next question is due a step past it.
    pub(super) receipts_shed_at: Option<usize>,
    /// The producers never list what they hold in this process ([`super::super::completion_holders::Holding::Never`]): they
    /// are not asked again.
    pub(super) receipts_unlistable: bool,
    /// The releases waiting for the idle decision they asked for ([`Inbox::IdleRelease`]): answered once the thread stays, or has
    /// left the directory; dropped with the actor.
    pub(super) idle_acks: Vec<oneshot::Sender<()>>,
    /// Lets the directory start close work only after the previous actor has disposed of its runtime.
    pub(super) unload_stopped: Option<oneshot::Sender<()>>,
    /// What an archive preparation of this thread must not cross, as the last step left it ([`super::super::archive_trees::RetentionMark`]).
    pub(super) retention_seen: Option<super::super::archive_trees::RetentionFacts>,
    /// A continuation was asked for while that check ran; it is decided once the check is back.
    pub(super) goal_deferred: bool,
    /// The last Goal runtime call: each waits for the one before.
    pub(super) goal_tail: Option<tokio::task::JoinHandle<()>>,
    /// The expiry timer of each toast in the queue (`toastTimers`), by toast id: `thread/clear` and the thread's close cancel them.
    pub(super) toast_timers: std::collections::HashMap<String, tokio::task::AbortHandle>,
    /// The turn's usage books not yet written, and whether their debounced write is armed (Node's per-iteration
    /// `saveSession` is debounced, `store.mjs` `saveSession`; the turn's terminal save writes what is still waiting).
    pub(super) usage_unsaved: Option<HeaderChange>,
    pub(super) usage_save_armed: bool,
    /// The draft file writes not run yet, in order (one runs at a time, [`Self::draft_pump`]), with the producer's ack.
    pub(super) draft_queue: std::collections::VecDeque<DraftQueueEntry>,
    pub(super) draft_busy: bool,
    /// The draft write running is a run's own step (it has the producer's ack): no record is handed on until it lands.
    pub(super) draft_busy_fenced: bool,
    pub(super) producers: ProducerPlaces,
    /// The run's end, taken while rows it sent before it were still being prepared, or while the prompt row its Stop hands back
    /// was still being saved: it is applied ([`Self::run_ended`]) once they are accepted, or that save landed or failed, as if
    /// it came after them.
    pub(super) ended_run: Option<(TurnId, RunOutcome)>,
    /// Runs whose draft could neither be redacted nor removed: nothing more of them is written (`failClosed`,
    /// `turn-checkpoint.mjs:310`).
    pub(super) draft_stopped: std::collections::HashSet<String>,
    /// Ended runs whose drafts wait for the held records (their end records among them) to land.
    pub(super) drafts_after_save: Vec<String>,
    /// The tool rows accepted and not yet on disk whose call has a result in its run's draft, by outbox entry: the run and
    /// the call's id. A result leaves its run's draft only when the write of its call's row is acknowledged
    /// ([`Self::durability_acked`]), on a retry or after the run ended as well: until then the draft is the one place a
    /// rewrite or a recovery finds it.
    pub(super) draft_results: std::collections::HashMap<u64, (String, String)>,
    /// How many times calls have left the session's model context (`easyhub_protocol::tool_call_ids::distinct_id`), shared
    /// with the runs' ports: a run tells its own count before the rewrite that takes calls out, and the header keeps
    /// the count each such record leaves.
    pub(super) call_epoch: Arc<std::sync::atomic::AtomicU64>,
    /// A call may have entered at the count the header keeps: the next record that takes rows out of the context counts.
    pub(super) calls_entered: bool,
    /// The drafts of ended runs still on disk, by run id: what each holds and the run's mark subscription, so a value marked
    /// before the file goes is taken out of it ([`JobDone::SensitiveMarked`]).
    pub(super) ended_drafts: std::collections::HashMap<String, (super::super::turn_draft::DraftJournal, Box<dyn Send>)>,
    /// Drafts whose removal failed, by run id: removed again on the retry schedule until it succeeds.
    pub(super) drafts_removing: std::collections::HashSet<String>,
    /// The open's sweep failed: it runs again on the retry schedule, keeping these runs' drafts.
    pub(super) sweep_due: Option<Vec<String>>,
    /// While a draft write is owed: the wait before the next round ([`DRAFT_RETRY`] doubling up to [`DRAFT_RETRY_MAX`]).
    pub(super) draft_backoff: Option<std::time::Duration>,
    /// The armed round of owed draft writes; aborted when the session ends.
    pub(super) draft_retry: Option<tokio::task::JoinHandle<()>>,
    /// The session unloads once everything it accepted is on disk ([`Self::unload`]).
    pub(super) unload_due: bool,
    /// An unload did not happen for a write's outcome: the write or reconcile it waited for failed, or it found the outcome
    /// owed with no retry to wait on ([`Self::unload`]). Its idle clock, left unarmed, starts over once the outbox is empty
    /// and nothing is owed.
    pub(super) unload_owed: bool,
    /// Core shutdown stops the thread (`Ctl::Shutdown`).
    pub(super) shutting_down: bool,
    /// Shutdown's write failed: nothing more is written ([`Self::exit_unwritten`]).
    pub(super) exit_failed: Option<CoreError>,
    /// Callers released by this pump's entries ([`Effect::AfterPublish`]), told once its frames are published.
    pub(super) after_publish: Vec<oneshot::Sender<Result<(), CoreError>>>,
    /// The callers waiting for the log's unknown outcome to be reconciled ([`Ctl::Reconcile`]), told by the retry's answer.
    pub(super) reconciles: Vec<oneshot::Sender<Result<(), CoreError>>>,
    pub(super) releasing: bool,
    pub(super) replies_after_publish: Vec<(Waiter, Value)>,
    /// The surfaced tool calls running now (`createActiveToolTracker`'s `activeToolCalls`), by call id: category, count and start.
    pub(super) active_calls: std::collections::BTreeMap<String, (&'static str, i64, i64)>,
    /// The early results whose card was not shown yet, by call id: each closes its card when the card is shown, unless the
    /// call's committed result was shown first. Emptied when the turn ends.
    pub(super) early_results: std::collections::HashMap<String, (ItemRecord, ThreadItem)>,
    /// How many settings changes this thread announced (`setupChangeSeq`).
    pub(super) setup_changes: u64,
    /// The prompt-history appends not on disk yet, and their write-behind and retry (`prompt-history-store.mjs`).
    pub(super) prompt_appends: prompt_history::AppendQueue,
    /// Answered once the deleted thread's turn ended.
    pub(super) delete_closed: Option<oneshot::Sender<Result<(), &'static str>>>,
    /// The delete's go for the mark with the header change to append, awaited once `delete_closed` answered.
    pub(super) delete_mark: Option<oneshot::Receiver<serde_json::Map<String, Value>>>,
    /// Answered at the mark's ack.
    pub(super) delete_marked: Option<oneshot::Sender<Result<(), RunError>>>,
    pub(super) generation: u64,
    pub(super) pending: bool,
    pub(super) indeterminate: bool,
    pub(super) save_risk: SaveRisk,
    pub(super) published_storage: StorageState,
    /// A hidden input's start changed the runtime and no runtime note published it yet (`RunSlot::hidden`): a snapshot shows the
    /// runtime as last published, idle, as Node's store held it (a kickoff sets no busy until the turn's next runtime change).
    pub(super) runtime_held: std::sync::atomic::AtomicBool,
    pub(super) ch: ActorChannels,
    pub(super) jobs_tx: mpsc::UnboundedSender<JobDone>,
    pub(super) jobs_rx: mpsc::UnboundedReceiver<JobDone>,
    /// The tool-policy surface every run's authorize requests carry.
    pub(super) surface: watch::Sender<Arc<SessionSurface>>,
    /// The quota-settlement guard and its store calls.
    pub(super) quota: super::super::quota_lane::QuotaLane,
    /// `retryClaim`: the `<thread>\0<turnKey>` of the retry already admitted, so a late second
    /// click cannot enqueue another.
    pub(super) retry_claim: String,
    /// `flags.quotaResumePending`: a quota resume revives the Goal and holds the next turn back.
    pub(super) quota_pending: Option<Arc<super::super::quota_lane::ResumeToken>>,
    /// The generation of the queued resume this session last answered (fired, superseded or
    /// found unreplayable). Node cancels that entry synchronously; here the cancel lands on the
    /// quota lane after, so until then the entry is read as gone.
    pub(super) quota_answered: Option<u64>,
    /// `state.commandBusy` / `flags.autoClearRunning`: compactions running.
    pub(super) compactions: u32,
    /// The number the last compaction started took ([`JobDone::CompactionEnded`]).
    pub(super) compaction_seq: u64,
    /// The compaction the idle auto-clear waits on, until it ends or the wait gives up ([`Self::idle_clear_ended`]).
    pub(super) idle_clear_compaction: Option<u64>,
    /// Compactions still running that no longer own the session: an idle clear's whose wait gave up at its bound
    /// (`compactWithinTimeout` bounds the wait, not the compaction). They hold nothing back, and the next compaction to
    /// start aborts them ([`Self::compacting`]).
    pub(super) given_up: Vec<u64>,
    /// The side questions in flight (`thread/askSide`).
    pub(super) side_asks: turn_ops::SideAsks,
    /// `pendingCompactSessionIds` holds this session: the session tool scheduled a compaction for
    /// when the turn settles.
    pub(super) compact_scheduled: bool,
    /// A user's `/compact` asked while a turn ran (`scheduleCompactForTurnEnd`): it runs once the session is idle, holds no
    /// command and shows nothing queued, after the turn and its queued follow-ups.
    pub(super) manual_compact_due: bool,
    /// While a drain runs: the queue's ids in order as it started, and the entries it handed back so far
    /// ([`Self::hand_back_all`]).
    pub(super) drain_handbacks: Option<(Vec<String>, Vec<super::super::state::Queued>)>,
    /// The scheduled compaction runs (`createCompactionGate`'s tail).
    pub(super) after_compaction: Option<AfterCompaction>,
    /// A retry the compaction held, released while another turn it held ran: it is the next turn
    /// (Node's retry ask waits on the ask lock behind that turn).
    pub(super) pending_retry: Option<super::super::quota_lane::RetryTurn>,
    /// The next run's input row shows no bubble: it is already on screen (a retained retry's `suppressDisplay`), or it is
    /// for the model alone (a kickoff).
    pub(super) retry_hidden: bool,
    /// The transcript was rewritten (a compaction, a rewind, a clear, a restarted context) since its lineage
    /// was named: the next turn names a new one (`mintTranscriptEpoch`, `turn-checkpoint.mjs`).
    pub(super) transcript_rewritten: bool,
    /// The prefix guard of this actor incarnation, handed to each of its runs; it ends with the actor.
    pub(super) prefix_guard: Arc<super::super::seams::PrefixGuardSlot>,
    /// A compaction's prune a running turn stopped: it runs once that turn has ended (`offload_prune`).
    pub(super) prune_deferred: bool,
    /// The prunes that run off the actor, one at a time, each ended before the actor ends (`offload_prune`).
    pub(super) prunes: offload_prune::Prunes,
    /// The user conversation rows this actor has taken (a prompt, a carried or posted user row): an inheritance decided on
    /// an empty heir writes only while the count still stands ([`Inbox::ConversationRows`]).
    pub(super) conversation_rows: u64,
    /// `None`: not read yet; `Some(None)`: the failed turn has none.
    pub(super) retry_provenance: Option<Option<Value>>,
    /// The failed message a retained retry resends (`retainedUserTurn`): the retry row keeps its id and carries its
    /// recorded completions. Taken by the next turn start like `retry_provenance`.
    pub(super) retry_prior: Option<super::super::quota_lane::Prior>,
    /// Turns begun so far: a manual compaction's commit is refused when one began since its read.
    pub(super) runs_begun: u64,
    /// A model call of the running turn already counted its own usage (`usageMetricsTurnIncremental`),
    /// so the turn's end adds no totals.
    pub(super) usage_incremental: bool,
    /// This runtime's identity among every runtime of the process ([`RUNTIMES`]), minted at boot: its start and stop name it,
    /// since a reopened thread's runtime can start before the earlier one's stop lands.
    pub(super) runtime: u64,
}

/// The runtimes started in this process: each actor's identity is the next count.
pub(super) static RUNTIMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn input_row(
    (iid, turn): (&easyhub_core_api::ids::ItemId, &TurnId),
    op: Option<OpRef>,
    body: Value,
    facts: RowFacts,
    input: &TurnInput,
    has_submitter: bool,
    hidden: bool,
) -> ItemRecord {
    let shown = display_text(input);
    let shown_blank = has_submitter && !facts.visible && facts.prompt.is_none() && !shown.is_empty();
    let listed = facts.visible || shown_blank;
    ItemRecord {
        iid: id(iid.as_str()),
        turn: Some(id(turn.as_str())),
        role: Some(Text::try_from("user").expect("short")),
        form: Form::Message,
        model: true,
        visible: listed && !hidden,
        archive: None,
        op,
        prompt: facts.prompt.or_else(|| shown_blank.then_some(shown)).filter(|_| !hidden).map(Slot::Inline),
        refs: Vec::new().try_into().expect("empty list fits"),
        body: Slot::Inline(body),
    }
}

pub(super) fn prompt_state(input: &TurnInput, submitter: Option<&Submitter>, wake: bool) -> Arc<PromptState> {
    Arc::new(PromptState::new(PromptFacts {
        text: display_text(input),
        ids: input.options.as_ref().and_then(|options| options.client_submission_id.clone()).filter(|id| !id.is_empty()).into_iter().collect(),
        device: submitter.map(|submitter| submitter.device.clone()).unwrap_or_default(),
        restorable: submitter.is_some_and(|submitter| submitter.restorable) && !wake,
        committed: false,
        shown_commit: None,
        entry: json!({ "message": input.prompt, "options": input.options }),
        user_stopped: false,
        reclaim: None,
    }))
}

/// Construction inputs for [`SessionActor::new`].
pub struct ActorInit {
    pub id: ThreadId,
    pub deps: Arc<SessionDeps>,
    pub cell: Arc<ControlCell>,
    pub feed: Arc<dyn Feed>,
    pub epoch: FeedEpoch,
    pub lineage: Lineage,
    pub log_id: String,
    pub acked_end: u64,
    pub state: SessionState,
    pub surface: watch::Sender<Arc<SessionSurface>>,
    pub ch: ActorChannels,
}

pub(super) struct TaskNotificationInput<'a> {
    pub(super) surface: &'a str,
    pub(super) task_id: String,
    pub(super) status: String,
    pub(super) text: String,
    pub(super) origin: Option<&'static str>,
    pub(super) hop: u32,
    pub(super) live: bool,
    pub(super) durable: Option<oneshot::Sender<Result<(), RunError>>>,
}

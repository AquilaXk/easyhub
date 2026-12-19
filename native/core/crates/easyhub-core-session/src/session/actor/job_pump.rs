//! Job results, outbox pump and record release.

use super::*;

/// A crashed run's id, what it left, and the end it is closed with when it stores its end as a record.
pub(crate) type RecoveredRun = (String, super::super::seams::CrashedRows, Option<serde_json::Map<String, Value>>);

/// Results of lane jobs the actor submitted.
pub(crate) enum JobDone {
    /// A clear whose plan the gate held has ended ([`ClearHold`]): turns may start again.
    ClearSettled,
    /// The carry of a Project move the actor began ended ([`project_move`]).
    ProjectMoved(Result<(), CoreError>),
    /// What the runs the process died in leave, by run id ([`SessionActor::recover`]).
    /// Each crashed run with what it left, and the end it is closed with when it stores its end as a record.
    Recovered(Vec<RecoveredRun>),
    /// A send of submission `id` got its answer ([`Submissions::admit`]): `answer` when it succeeded, its receipt.
    SubmissionSettled {
        id: String,
        answer: Option<Value>,
    },
    /// The answer a retry `req` with an op of its own joined a pending send for (`None`: the send's waiter was dropped):
    /// its op settles with it before the retry hears it.
    SubmissionJoined {
        req: CoreRequest,
        tx: Waiter,
        answer: Option<Result<Value, CoreError>>,
    },
    /// The store's receipt of submission `id`, read for the send `req` ([`SessionActor::look_up_submission`]).
    SubmissionLooked {
        id: String,
        req: CoreRequest,
        tx: Waiter,
        found: Result<Option<Value>, CoreError>,
    },
    /// The journal's record of the operation of the stored patch `req`, read for it ([`SessionActor::look_up_stored`]).
    StoredLooked {
        req: CoreRequest,
        tx: Waiter,
        attempt: easyhub_core_ports::ports::threads::Attempt,
        found: Result<Option<super::super::seams::StoredOp>, CoreError>,
    },
    Encoded {
        id: u64,
        /// The encoding, the live items, and the record as the log stores it when that differs.
        result: Result<Box<EncodedBundle>, CoreError>,
    },
    /// The items of a call's early result row, and the row (`None`: the cpu lane could not run it).
    EarlyShown {
        place: u64,
        turn: TurnId,
        shown: Option<Box<(Vec<Shown>, ItemRecord)>>,
    },
    PromptSession {
        session: Vec<String>,
        publish: bool,
    },
    PromptPersisted(Vec<String>),
    /// The records whose rows a durable compaction took out of the context ([`SessionActor::mark_archived`]).
    Archived(Vec<u64>),
    /// A read of the line of unit reads ended (`units.rs`).
    UnitsRead(Box<units::UnitsRead>),
    /// The recovery's records are durable (or failed): requests are served again.
    RecoveryDone(Result<(), RunError>),
    /// A prompt-history append job ended: the list as the writer saw it, and the appends that did
    /// not land (the write failed, or the lane refused or dropped the job).
    PromptFlushed {
        list: Option<Vec<String>>,
        unwritten: Vec<String>,
    },
    /// A wait of the prompt-history appends ended.
    PromptRetryDue(u64),
    /// A toast's time ran out (pushToast's timer).
    ToastExpired(String),
    /// The debounce of the turn's usage writes ran out ([`USAGE_SAVE_DEBOUNCE`]).
    UsageSaveDue,
    /// A draft file write ran ([`SessionActor::draft_pump`]).
    DraftWritten {
        write: super::super::turn_draft::DraftWrite,
        result: Result<(), CoreError>,
        ack: Option<oneshot::Sender<Result<(), RunError>>>,
    },
    /// The end record of run `.0` is durable: its draft file goes.
    DraftEnded(String),
    /// [`DRAFT_RETRY`] passed: the draft removals and the sweep that failed run again.
    DraftRetryDue,
    ApprovalId {
        turn: TurnId,
        ask: ApprovalAsk,
        reply: oneshot::Sender<ApprovalResolution>,
        result: Result<ApprovalId, CoreError>,
        /// `approvalSurface` of the asking session: `None` for a top-level one.
        surface: Option<super::super::delegation::ApprovalSurface>,
    },
    /// The running turn's session gained a sensitive value.
    SensitiveMarked,
    /// A Goal runtime answer for the lane (`None`: the call failed, nothing is published).
    GoalSeen(Option<Option<Goal>>),
    /// `goalTurnSettled`'s Goal.
    GoalSettled(Option<Option<Goal>>),
    /// `goalContinuation`'s decision.
    GoalDecision(Option<easyhub_core_goal::goal::Continuation>),
    /// The user prompt's archive of a finished Goal landed (its id, masked meanwhile).
    GoalArchived(String),
    /// `shouldRunGoalContinuation`'s reads for a dequeued Goal entry (`None`: the call failed).
    GoalEntryChecked {
        entry: Value,
        seen: Option<GoalCheck>,
    },
    /// A drain's reads for the Goal entries it would take: the drain goes on with them.
    SteerGoalsChecked {
        turn: TurnId,
        request: DrainRequest,
        reply: oneshot::Sender<Vec<SteerInput>>,
        checked: std::collections::HashMap<String, bool>,
        seen: Vec<(String, Value, Option<GoalCheck>)>,
    },
    /// `goalControl`'s answer for the request that asked.
    GoalControlled {
        op: Option<OpId>,
        tx: Waiter,
        result: Result<Value, easyhub_core_goal::goal::GoalError>,
    },
    /// A run's committed row with its facts read.
    CommitFacts {
        place: u64,
        turn: TurnId,
        item: ItemCommit,
        turn_final: bool,
        facts: RowFacts,
        ack: oneshot::Sender<Result<(), RunError>>,
    },
    /// A run's row whose facts could never be read (the io lane cannot run the job): the run hears it was not applied.
    CommitUnread {
        place: u64,
        turn: TurnId,
        item: ItemCommit,
        ack: oneshot::Sender<Result<(), RunError>>,
        error: CoreError,
    },
    /// A starting turn's input row with its facts read.
    InputFacts(Box<InputStart>),
    /// A starting turn whose input row's facts could never be read: the turn does not start, and its waiter hears why.
    InputUnread {
        reply: Option<Effect>,
        error: CoreError,
    },
    /// The failed turn's provenance read for a plain retry start.
    RetryProvenance(Box<RetryWait>),
    /// A user Stop's record landed (`Ok`) or failed to be saved.
    StopDurable {
        sid: String,
        result: Result<(), RunError>,
    },
    /// The Goal the runtime shows, read for the pending reminder the starting turn carries.
    ReminderGoal(Box<InputStart>, Option<Goal>),
    /// The quota-failed turn has nothing a resume could replay.
    QuotaUnresumable(TurnId),
    /// `agentStatusState()` read on load or after a job of this thread changed; `listener`: the
    /// status listener's read (see `read_agent_status`).
    AgentStatus {
        agents: easyhub_app_protocol::v2::thread::ThreadAgents,
        listener: bool,
    },
    /// The context status the load's status pass read (`read_context_display`), `null` for none.
    /// `pass` numbers the status pass that read it ([`SessionActor::next_status_pass`]).
    ContextStatus(u64, Value),
    /// The new route's context status a pending route move `seq` read ([`SessionActor::start_route_move`]); `None` when the
    /// read failed or missed its deadline.
    RouteStatus {
        seq: u64,
        status: Option<Value>,
    },
    /// The session's live workspace (`read_live_workspace`).
    LiveWorkspace(u64, Option<Value>),
    /// The follow of the checkout's HEAD that `follow_head` number `seq` made (`None`: outside a git checkout, or no file watcher).
    HeadFollowing(u64, Option<easyhub_scm::head_watch::HeadFollow>),
    /// HEAD of the checkout follow `seq` holds was written outside the session (`git switch`, `git branch -m`, a detach).
    HeadMoved(u64),
    /// The idle deadline found the thread quiet; `working`: its background work still runs.
    IdleChecked {
        working: bool,
    },
    /// A turn operation's answer (`session/turn_ops.rs`) for the request that asked.
    Replied {
        op: Option<OpId>,
        tx: Waiter,
        result: Result<Value, CoreError>,
    },
    /// A side question's answer (`thread/askSide`); `background`: one the client asked on its own.
    SideAnswered {
        background: bool,
        op: Option<OpId>,
        tx: Waiter,
        result: Result<Value, CoreError>,
    },
    /// Manual compaction `id` ran and its PostCompact hook did: one that changed the history re-marks the Goal reminder.
    /// `requested`: a user's own request (`is_user_compaction`), which is told when nothing changed.
    Compacted {
        id: u64,
        op: Option<OpId>,
        tx: Waiter,
        result: Value,
        recover: bool,
        requested: bool,
    },
    /// Manual compaction `id` ended (its answer follows).
    CompactionEnded(u64),
    /// The compaction the session tool scheduled answered.
    ScheduledCompactionEnded,
    /// The idle auto-clear's check of the thread's context meter answered: whether the turn waiting to start is to be
    /// preceded by a compaction.
    IdleClearChecked(bool),
    /// The idle auto-clear's compaction ended (`None`) or was given up: the turn waiting to start goes on, and a skipped
    /// clear says why.
    IdleClearEnded(Option<String>),
    /// The claim window of the desktop request `id` ended.
    SetupUiExpired(String),
    /// `retainedRetryInput()` for a `turn/retryFailed` that passed its first gates.
    RetryChecked {
        op: Option<OpId>,
        tx: Waiter,
        key: String,
        retained: Option<super::super::quota_lane::Retained>,
        provenance: Option<Value>,
    },
    /// `retainedRetryInput()` for a scheduler fire that passed its first gates.
    QuotaFireChecked {
        generation: u64,
        tx: oneshot::Sender<Result<super::super::quota_resume_scheduler::FireOutcome, String>>,
        retained: Option<super::super::quota_lane::Retained>,
        provenance: Option<Value>,
    },
    /// `reactivateUsageLimitedGoal` of a Goal resume answered.
    Resumed(Box<ResumeDone>),
    /// The model context a manual compaction's commit reconciles with (`commitSessionCompaction`).
    CompactionRows(Box<CommitRows>),
    /// The Goal the runtime shows, read for a pre-send compaction's reminder.
    CompactionReminder(Box<compaction_reminder::ReminderRead>),
    /// A durable compaction's prune starts (`pruneCompactedOffloads`): told when done.
    PruneOffloads(oneshot::Sender<()>),
    /// The old tool-result sidecars of the prune under way, listed: the actor decides, the scan and the deletes run off it.
    PruneListed(Vec<std::path::PathBuf>),
    /// The prune under way asks for its deletes: answered with what the session holds now, or none.
    PruneGrant(oneshot::Sender<Option<offload_prune::Held>>),
    /// The prune under way ended.
    Pruned,
}

/// A manual compaction's result and the context read to reconcile it with.
pub(crate) struct CommitRows {
    pub(super) snapshot: Vec<easyhub_core_api::ids::ItemId>,
    pub(super) compaction: super::super::run::Compaction,
    pub(super) header: Option<super::super::turn_ops::CompactionHeader>,
    /// `runs_begun` when the read started: a turn begun since owns the context.
    pub(super) begun: u64,
    pub(super) rows: Result<Vec<(easyhub_core_api::ids::ItemId, Value)>, CoreError>,
    pub(super) tx: oneshot::Sender<Result<super::super::turn_ops::CompactionCommit, CoreError>>,
}

/// `reactivateUsageLimitedGoal`'s answer with what the resume carries to settle it.
pub(crate) struct ResumeDone {
    pub(super) op: Option<OpId>,
    pub(super) tx: Waiter,
    pub(super) key: String,
    pub(super) goal_id: String,
    pub(super) generation: Option<u64>,
    pub(super) token: Arc<super::super::quota_lane::ResumeToken>,
    pub(super) result: Result<Option<Goal>, easyhub_core_goal::goal::error::GoalError>,
}

pub(crate) struct InputStart {
    /// The work this start owns: a Stop that froze it while the row was read finishes it here, and it never runs.
    pub(super) work: WorkRef,
    pub(super) admitted_pick: Option<Value>,
    pub(super) input: TurnInput,
    pub(super) body: Value,
    pub(super) facts: RowFacts,
    pub(super) op_ref: Option<OpRef>,
    pub(super) reply: Option<Effect>,
    pub(super) prompt: Option<String>,
    pub(super) wake: bool,
    pub(super) agent: Option<super::super::control::AgentStart>,
    pub(super) routine: Option<super::super::control::RoutineStart>,
}

impl SessionActor {
    /// Asks the producers what they still hold once the session's completion receipts have grown by a step: at its open
    /// when it carries [`RECEIPTS_SHED_MIN`], and after every [`RECEIPTS_SHED_EVERY`] more, so a session that stays loaded for
    /// days sheds too. One question is out at a time, every answer puts the next a step further (one that let go of
    /// nothing too), and producers that never list in this process are asked once: no record a session accepts repeats a
    /// question whose answer cannot have changed.
    pub(super) fn receipts_due(&mut self) {
        if self.receipts_asked.is_some() || self.receipts_unlistable || self.recovering || self.deleting || self.tombstoned || self.uncreated {
            return;
        }
        let held = easyhub_store::completion_receipts::count(&self.projected.header);
        let due = self.receipts_shed_at.map_or(RECEIPTS_SHED_MIN, |at| at + RECEIPTS_SHED_EVERY);
        if held < due {
            return;
        }
        let Some(holders) = self.deps.completion_holders.bound() else { return };
        self.receipts_asked = Some(easyhub_store::completion_receipts::ids(&self.projected.header).map(str::to_owned).collect());
        let (inbox, id) = (self.ch.inbox.clone(), self.id.clone());
        drop(tokio::spawn(async move {
            let held = super::super::completion_holders::held_receipts(&*holders, &id).await;
            if let Some(inbox) = inbox.upgrade() {
                let _ = inbox.send(Inbox::CompletionsHeld(held)).await;
            }
        }));
    }

    /// The producers' answer: every receipt they were asked about and no longer hold leaves the header, as one header
    /// change. A receipt recorded since the question stays, and so does that of a completion a user Stop made terminal
    /// (`stoppedWork` consumes its redelivery through it).
    pub(super) fn receipts_listed(&mut self, held: super::super::completion_holders::Holding<std::collections::HashSet<String>>) {
        use super::super::completion_holders::Holding;
        let Some(asked) = self.receipts_asked.take() else { return };
        let held = match held {
            Holding::Held(held) if !(self.recovering || self.deleting || self.tombstoned) => held,
            Holding::Never => {
                self.receipts_unlistable = true;
                return;
            }
            // Not listed this time: asked again once the receipts have grown by a step, not by the next record.
            Holding::Held(_) | Holding::Later => {
                self.receipts_shed_at = Some(easyhub_store::completion_receipts::count(&self.projected.header));
                return;
            }
        };
        let header = &self.projected.header;
        let stopped = |qid: &str| easyhub_store::work_stops::stopped(&**header, &easyhub_store::work_stops::queued(qid)).is_some();
        let gone: Vec<String> = easyhub_store::completion_receipts::ids(&**header)
            .filter(|qid| asked.contains(*qid) && !held.contains(*qid) && !stopped(qid))
            .map(str::to_owned)
            .collect();
        if !gone.is_empty() {
            let meta = Record::Meta(MetaRecord { op: None, change: Slot::Inline(easyhub_store::completion_receipts::shed(gone)) });
            self.accept_record(meta, Class::Normal, Display::None, Vec::new(), Vec::new());
        }
        self.receipts_shed_at = Some(easyhub_store::completion_receipts::count(&self.projected.header));
    }

    pub(super) fn on_job(&mut self, done: JobDone) {
        let place = match &done {
            JobDone::EarlyShown { place, .. } | JobDone::CommitFacts { place, .. } | JobDone::CommitUnread { place, .. } => Some(*place),
            _ => None,
        };
        if let Some(place) = place {
            self.producers.put(place, PreparedProducer::Job(Box::new(done)));
            return;
        }
        self.apply_job(done);
    }

    pub(super) fn apply_job(&mut self, done: JobDone) {
        match done {
            JobDone::Recovered(ended) => self.recovered(ended),
            JobDone::SubmissionSettled { id, answer } => self.submissions.settled(&id, answer),
            JobDone::SubmissionJoined { req, tx, answer } => self.submission_joined(req, tx, answer),
            JobDone::SubmissionLooked { id, req, tx, found } => self.lookup_answered(id, req, tx, found),
            JobDone::StoredLooked { req, tx, attempt, found } => self.stored_looked(req, tx, attempt, found),
            // An encode is pure and its entry's id is never reused: a result whose entry a failed barrier dropped finds
            // none, and one whose entry was kept through a held barrier still lands.
            JobDone::Encoded { id, result } => self.encode_done(id, result.map(|bundle| *bundle)),
            // A list computed off the actor can land after a mark that its rows predate: it takes the marks here.
            JobDone::PromptSession { session, publish } => {
                let session = self.redacted_session_prompts(&session);
                self.accept_view(Change::PromptSession { session, publish }, Vec::new())
            }
            JobDone::PromptPersisted(persisted) => {
                let persisted = self.redacted_prompts(&persisted);
                self.accept_view(Change::PromptPersisted(persisted), Vec::new())
            }
            JobDone::Archived(ordinals) => self.show_archived(ordinals),
            JobDone::UnitsRead(read) => self.units_read(*read),
            JobDone::PromptFlushed { list, unwritten } => {
                if let Some(list) = list {
                    let list = self.redacted_prompts(&list);
                    self.accept_view(Change::PromptPersisted(list), Vec::new());
                }
                let next = self.prompt_appends.flushed(unwritten);
                self.run_prompt_step(next);
            }
            // A write that went with an earlier header write disarmed it: nothing is waiting.
            JobDone::UsageSaveDue => {
                if self.usage_save_armed {
                    self.save_usage();
                }
            }
            JobDone::DraftWritten { write, result, ack } => {
                self.draft_busy = false;
                self.draft_busy_fenced = false;
                match &result {
                    Err(error) => self.draft_failed(&write, error),
                    Ok(()) => self.draft_settled(&write),
                }
                if let Some(ack) = ack {
                    let _ = ack.send(Ok(()));
                }
                self.draft_pump();
            }
            JobDone::DraftRetryDue => self.draft_retry(),
            JobDone::DraftEnded(rid) => {
                self.draft_stopped.remove(&rid);
                // A barrier passes records a failed save holds: the end record may still be unsaved, and the draft is
                // what a restart recovers it from, so it goes once the held records land.
                if self.outbox.has_unsaved() {
                    self.drafts_after_save.push(rid);
                } else {
                    self.ended_drafts.remove(&rid);
                    self.draft_push(super::super::turn_draft::DraftWrite::Remove { rid }, None);
                }
            }
            // A timer cancelled after it fired (its job already queued) finds no owner: its toast is gone.
            JobDone::ToastExpired(id) => {
                if self.toast_timers.remove(&id).is_some() {
                    let mut toasts = self.projected.sections.runtime.as_ref().map(|runtime| runtime.toasts.clone()).unwrap_or_default();
                    toasts.retain(|toast| toast.get("id").and_then(Value::as_str) != Some(id.as_str()));
                    self.accept_view(Change::Section(Section::Toasts(toasts)), Vec::new());
                }
            }
            JobDone::PromptRetryDue(epoch) => {
                if let Some(batch) = self.prompt_appends.due(epoch) {
                    self.flush_prompts(batch);
                }
            }
            JobDone::ApprovalId { turn, ask, reply, result, surface } => self.approval_id(turn, ask, reply, result, surface),
            // Today's `ingestSessionTurn(turn.session)` on a mark (`ask-turn-state.mjs:104`):
            // the search rows get a replacement under the new version, once what the turn
            // committed so far is durable.
            JobDone::SensitiveMarked => self.sensitive_marked(),
            JobDone::GoalSeen(Some(goal)) => {
                self.publish_goal(goal);
            }
            JobDone::GoalSettled(goal) => self.goal_turn_settled(goal),
            JobDone::GoalSeen(None) => {}
            JobDone::EarlyShown { turn, shown, .. } => {
                if let Some(boxed) = shown {
                    let (shown, record) = *boxed;
                    self.early_shown(&turn, &record, shown);
                }
            }
            JobDone::CommitFacts { turn, item, turn_final, facts, ack, .. } => {
                if self.active(&turn) {
                    // A response commits as one message under its first segment's id, whose rows are its segments'
                    // (`meta.segments`): each of them is this commit's.
                    let segments = item.body.pointer("/meta/segments").and_then(Value::as_array).into_iter().flatten();
                    let named = segments.filter_map(|segment| segment.get("id").and_then(Value::as_str)).map(easyhub_core_api::ids::ItemId::from);
                    self.committed_texts.extend(std::iter::once(item.iid.clone()).chain(named));
                }
                self.mark_committing(&turn, &item);
                self.commit_with_facts(turn, item, turn_final, facts, ack);
            }
            JobDone::RecoveryDone(done) => {
                if let Err(error) = done {
                    tracing::warn!("[session] the recovered turn of {} could not be saved: {error:?}", self.id.as_str());
                }
                self.recovery_ended();
            }
            JobDone::CommitUnread { turn, item, ack, error, .. } => {
                self.mark_committing(&turn, &item);
                tracing::warn!(thread = %self.id, "a run's row was not committed: its facts could not be read ({error:?})");
                let _ = ack.send(Err(RunError::NotApplied));
            }
            JobDone::InputUnread { reply, error } => self.input_unread(reply, error),
            JobDone::InputFacts(start) => {
                // `snapshotPendingGoalReminder` reads the Goal at request preparation, after the
                // earlier Goal calls of this thread.
                let (goals, thread) = (self.deps.goals.clone(), self.id.clone());
                self.goal_call(Box::pin(async move {
                    let goal = goals.stored_goal(&thread).await.ok().flatten();
                    JobDone::ReminderGoal(start, goal)
                }));
            }
            JobDone::ReminderGoal(start, goal) => {
                // The read is over: the start's work rides it from here.
                self.pending_work = None;
                self.start_run_read(*start, goal)
            }
            JobDone::StopDurable { sid, result } => self.stop_durable(&sid, result),
            JobDone::RetryProvenance(wait) => self.retry_provenance_read(wait),
            JobDone::Replied { op, tx, result } => self.replied(op, tx, result),
            JobDone::SideAnswered { background, op, tx, result } => self.side_answered(background, op, tx, result),
            JobDone::Compacted { id, op, tx, result, recover, requested } => self.compacted(id, op, tx, result, recover, requested),
            JobDone::CompactionEnded(id) => {
                self.compactions = self.compactions.saturating_sub(1);
                self.given_up.retain(|given_up| *given_up != id);
                if self.idle_clear_compaction == Some(id) {
                    self.idle_clear_compaction = None;
                }
                if !self.compacting() {
                    self.end_command_status();
                    // What queued behind the command goes on (`drain.mjs`: the commandBusy release re-kicks the queue).
                    self.start_next_queued();
                }
                // A busy change (`updateEntryBusy`'s `onBusyChange`): the idle clock starts over.
                self.try_unload();
            }
            JobDone::ScheduledCompactionEnded => self.scheduled_compaction_ended(),
            JobDone::ProjectMoved(result) => self.project_moved(result),
            JobDone::ClearSettled => {
                self.clear_holds = self.clear_holds.saturating_sub(1);
                if self.clear_holds == 0 && !self.deleting {
                    self.start_next_queued();
                }
            }
            JobDone::IdleClearChecked(due) => self.idle_clear_checked(due),
            JobDone::IdleClearEnded(skipped) => self.idle_clear_ended(skipped),
            JobDone::SetupUiExpired(id) => self.setup_ui_settled(&id),
            JobDone::RetryChecked { op, tx, key, retained, provenance } => self.retry_checked(op, tx, key, retained, provenance),
            JobDone::QuotaFireChecked { generation, tx, retained, provenance } => self.quota_fire_checked(generation, tx, retained, provenance),
            JobDone::Resumed(done) => self.resumed(*done),
            JobDone::CompactionRows(done) => self.compaction_rows(*done),
            JobDone::CompactionReminder(read) => self.compaction_reminder_read(*read),
            JobDone::PruneOffloads(told) => self.prune_offloads(told),
            JobDone::PruneListed(candidates) => self.prune_listed(candidates),
            JobDone::PruneGrant(grant) => self.prune_grant(grant),
            JobDone::Pruned => self.pruned(),
            JobDone::QuotaUnresumable(turn) => {
                self.notice(Some(&turn), super::super::quota_lane::UNRESUMABLE, "warn");
            }
            JobDone::AgentStatus { agents, listener } => self.agent_status(agents, listener),
            JobDone::ContextStatus(pass, status) => self.context_display(pass, &status),
            JobDone::RouteStatus { seq, status } => self.route_status_read(seq, status),
            JobDone::LiveWorkspace(read, workspace) => {
                let workspace = super::super::thread_settings::with_project_move(workspace, &self.projected.header);
                if read == self.live_workspace_reads && !self.tombstoned && !self.cell.closed.load(SeqCst) && self.projected.sections.workspace != workspace {
                    self.accept_view(Change::Section(Section::Workspace(workspace)), Vec::new());
                }
            }
            JobDone::HeadFollowing(seq, follow) => self.head_following(seq, follow),
            JobDone::HeadMoved(seq) => {
                if seq == self.head_follows {
                    self.read_live_workspace();
                }
            }
            JobDone::IdleChecked { working } => self.idle_checked(working),
            JobDone::GoalDecision(decision) => self.goal_decision(decision),
            JobDone::GoalEntryChecked { entry, seen } => self.goal_entry_checked(entry, seen),
            JobDone::SteerGoalsChecked { turn, request, reply, mut checked, seen } => {
                for (qid, entry, read) in seen {
                    let due = self.goal_due(&entry, read);
                    checked.insert(qid, due);
                }
                self.take_steers(turn, request, reply, checked);
            }
            JobDone::GoalControlled { op, tx, result } => self.goal_controlled(op, tx, result),
            JobDone::GoalArchived(id) => {
                // `settle`: the mask lifts and the lane shows the record as it now is.
                if self.goal_suppressed == id {
                    self.goal_suppressed.clear();
                }
                self.refresh_goal();
            }
        }
    }

    pub(super) fn lookup_answered(&mut self, id: String, req: CoreRequest, tx: Waiter, found: Result<Option<Value>, CoreError>) {
        self.submission_lookup = None;
        match found {
            Ok(Some(answer)) => {
                self.submissions.remember(&id, answer.clone());
                self.answer_op(&req, tx, answer);
            }
            Ok(None) => {
                self.submission_looked = Some(id);
                if let Err((error, tx)) = self.mutation(req, tx) {
                    let _ = tx.send(Err(error));
                }
                self.submission_looked = None;
            }
            Err(error) => {
                if let Some(op) = &req.op {
                    self.ops.failed(op, &error);
                }
                let _ = tx.send(Err(error));
            }
        }
    }

    pub(super) fn encode_done(&mut self, id: u64, result: Result<EncodedBundle, CoreError>) {
        match result {
            Ok((encoded, shown, stored, unit)) => {
                if let Some(entry) = self.outbox.get_mut(id)
                    && let Change::Record { display, .. } = &mut entry.change
                    && !shown.is_empty()
                {
                    *display = Display::Items(shown);
                }
                self.outbox.encoded(id, encoded, stored, unit);
                if self.outbox.has_unsaved() || self.outbox.awaits_retry() {
                    self.retry_due = true;
                }
            }
            Err(error) => {
                for entry in self.outbox.remove_unit(id) {
                    let gone = entry.id;
                    self.fail_entry(entry, &error);
                    for dependent in self.outbox.remove_needing(gone) {
                        self.fail_entry(dependent, &error);
                    }
                }
                self.rebuild_projected();
            }
        }
    }

    pub(super) fn sensitive_marked(&mut self) {
        self.redact_prompts();
        let marks = self.deps.sensitive.clone();
        let mut rewrites = Vec::new();
        for (rid, (journal, _)) in &mut self.ended_drafts {
            rewrites.push((rid.clone(), journal.reset(&*marks, &self.id)));
        }
        for (rid, body) in rewrites {
            self.outbox.drop_drafts(&rid);
            self.draft_push(super::super::turn_draft::DraftWrite::Replace { rid, body }, None);
        }
        if self.run.is_some() {
            let marks = self.deps.sensitive.clone();
            if let Some(run) = self.run.as_mut()
                && run.journal.written()
            {
                let body = run.journal.reset(&*marks, &self.id);
                let rid = run.turn.as_str().to_owned();
                self.outbox.drop_drafts(&rid);
                self.draft_push(super::super::turn_draft::DraftWrite::Replace { rid, body }, None);
            }
            let ack = self.ingest_when_durable();
            self.outbox.push(None, Change::Barrier, Vec::new(), vec![Effect::ItemAck(ack)]);
        }
    }

    pub(super) fn goal_turn_settled(&mut self, goal: Option<Option<Goal>>) {
        self.settling = false;
        for (done, outcome) in std::mem::take(&mut self.agent_done) {
            let _ = done.send(outcome);
        }
        self.finish_quota_settlement(goal.clone().flatten().as_ref());
        let active = goal.and_then(|goal| self.publish_goal(goal)).is_some_and(|goal| goal_lane_status(&goal) == "active");
        if self.deleting {
            return;
        }
        if std::mem::take(&mut self.compact_scheduled) | self.cell.pending_compact.swap(false, SeqCst) {
            return self.run_scheduled_compaction(active);
        }
        self.start_next_queued();
        if active {
            self.schedule_goal_continuation();
        }
        self.try_unload();
    }

    pub(super) fn input_unread(&mut self, reply: Option<Effect>, error: CoreError) {
        tracing::warn!(thread = %self.id, "a turn did not start: its input row's facts could not be read ({error:?})");
        self.starting = false;
        if let Some(work) = self.pending_work.take()
            && let Some(sid) = self.stop_or_latched(&work)
        {
            return self.finish_stopped_start(work, reply, &sid);
        }
        self.submitter = None;
        self.retry_provenance = None;
        self.retry_prior = None;
        self.refuse_start(reply, &error);
    }

    pub(super) fn retry_provenance_read(&mut self, wait: Box<RetryWait>) {
        let RetryWait { input, body, op_ref, reply, prompt, wake, provenance, prior, work } = *wait;
        self.starting = false;
        self.pending_work = None;
        if self.deleting {
            self.refuse_start(reply, &CoreError::ThreadClosing { thread_id: self.id.clone() });
            return;
        }
        self.retry_provenance = Some(provenance);
        self.retry_prior = prior;
        self.start_run_with(DeferredStart { input, body, op_ref, reply, prompt, wake, retried: false, work });
    }

    // ───────────── the Goal lane ─────────────

    /// Hands encoded records to the durability task in order, releases what is ready, and
    /// publishes the released frames and the storage state.
    pub(super) fn pump(&mut self) {
        if let Some(error) = self.exit_failed.clone()
            && !self.outbox.is_empty()
        {
            self.fail_all(error);
        }
        if !self.hand_off() {
            return;
        }
        let (notes, header_moved) = self.release_ready();
        self.publish_released(notes, header_moved);
        self.begin_due_move();
        self.follow_move_hold();
        if !self.starts_gated() {
            if let Some(start) = self.deferred_start.take() {
                self.start_run_with(start);
            } else if !self.drain_gated() && std::mem::take(&mut self.drain_held) {
                self.start_next_queued();
            }
        }
    }

    /// `false` when the durability task is gone and every entry was failed.
    pub(super) fn hand_off(&mut self) -> bool {
        let units = if self.draft_fenced() { Vec::new() } else { self.outbox.handoff(self.ch.dur_tx.capacity(), std::mem::take(&mut self.retry_due)) };
        for unit in units {
            let msg = ToDurability::Append { generation: self.generation, records: unit.records };
            if self.ch.dur_tx.try_send(msg).is_err() {
                self.indeterminate = true;
                tracing::error!(
                    session = self.id.as_str(),
                    generation = self.generation,
                    unsaved = self.outbox.unsaved_records().count(),
                    retained = ?self.save_risk.retained,
                    unknown = ?self.save_risk.unknown,
                    "durability task lost at handoff"
                );
                self.fail_all(CoreError::StorageIndeterminate { scope: "thread".into() });
                return false;
            }
        }
        true
    }

    pub(super) fn release_ready(&mut self) -> (Vec<Note>, bool) {
        let mut notes = Vec::new();
        let mut header_moved = false;
        // Keep a drained prompt's dequeue paired while the idle auto-clear meter check is running or about to hand off into deferred_start.
        if !self.starting && !((self.idle_clearing || (self.deferred_start.is_some() && !self.starts_gated())) && !self.compacting()) {
            self.outbox.unpair_pending();
        }
        self.releasing = true;
        loop {
            // A turn's terminal record is released once the line has delivered everything stored before it: no state,
            // in a frame or in a snapshot, shows the turn ended without its last output and its end. What is released
            // so far goes out first, then the line; a read still in flight leaves the record for the pump that follows it.
            // It waits for the line as it stood then, not for what is asked of the line meanwhile. A compaction's divider
            // is delivered the same way before anything released after its record (the runtime leaving `compacting`).
            let closing = self.outbox.closes_turn_next();
            if closing.is_some() || self.closing_pending > 0 {
                if !notes.is_empty() {
                    fold_room_view(&mut notes);
                    self.publish(std::mem::take(&mut notes));
                }
                self.releasing = false;
                self.next_unit_job();
                self.releasing = true;
                // Marked once for each terminal record: one withdrawn since leaves the next turn's its own mark.
                if closing.is_some() && self.closing_pending == 0 && self.close_marked != closing && (self.unit_reading || !self.unit_jobs.is_empty()) {
                    self.close_marked = closing;
                    self.closing_pending += 1;
                    self.unit_jobs.push_back(units::UnitJob::Closing);
                }
                if self.closing_pending > 0 {
                    break;
                }
            }
            // A drained prompt's dequeue goes out when nothing waits in the line: the unit of the row its start stored then
            // follows the frame that takes the prompt off the queue before any other frame, so no client holds the prompt in
            // neither the queue nor the rows. What is released so far goes out first, then the line; a read in flight holds
            // the dequeue for the pump that follows it.
            if self.outbox.paired_next() && self.line_busy() {
                if !notes.is_empty() {
                    fold_room_view(&mut notes);
                    self.publish(std::mem::take(&mut notes));
                }
                self.releasing = false;
                self.next_unit_job();
                self.releasing = true;
                if self.line_busy() {
                    break;
                }
            }
            let Some(ready) = self.outbox.pop_ready() else { break };
            match ready {
                Ready::Release(entry, ordinal) => header_moved |= self.release(entry, ordinal, &mut notes),
                Ready::Show(entry) => header_moved |= self.release(entry, None, &mut notes),
                Ready::Settle(entry, ordinal) => self.settle(entry, ordinal),
            }
            // A history change is out, and the grants rebased ([`Self::publish_notes`]), before anything released after
            // it: no frame of the new lineage is delivered by a grant of the old one.
            if self.rebase_cut.is_some() {
                fold_room_view(&mut notes);
                self.publish(std::mem::take(&mut notes));
            }
        }
        self.releasing = false;
        // Both states have folded everything accepted, each into a copy of its own header: they say the same again, and hold
        // it once.
        if self.outbox.is_empty() && !Arc::ptr_eq(&self.projected.header, &self.acked.header) && self.projected.header == self.acked.header {
            self.projected.header = self.acked.header.clone();
        }
        if self.outbox.is_empty() {
            self.projected.share_window(&self.acked);
        }
        if !self.writes_landed.is_empty() {
            let (landed, waiting): (Vec<_>, Vec<_>) =
                std::mem::take(&mut self.writes_landed).into_iter().partition(|(through, _)| !self.outbox.unwritten_through(*through));
            self.writes_landed = waiting;
            for (_, tx) in landed {
                let _ = tx.send(Ok(()));
            }
        }
        (notes, header_moved)
    }

    pub(super) fn publish_released(&mut self, mut notes: Vec<Note>, header_moved: bool) {
        fold_room_view(&mut notes);
        let storage = self.storage();
        if storage != self.published_storage {
            self.published_storage = storage;
            notes.push(self.storage_note());
        }
        if !notes.is_empty() || header_moved {
            self.publish(notes);
        }
        // The units of the records this release stored go out behind the frames it published.
        self.next_unit_job();
        for released in self.after_publish.drain(..) {
            let _ = released.send(Ok(()));
        }
        self.publish_cell();
        for (tx, value) in self.replies_after_publish.drain(..) {
            let _ = tx.send(Ok(Reply::Value(value)));
        }
    }

    /// An entry shown before it settled (or held by a failed barrier) settles: a record's rows get the ordinal it was written
    /// at, and the effects it still holds run (a held entry ran its own at the failure).
    pub(super) fn settle(&mut self, entry: Entry, ordinal: Option<u64>) {
        self.saved(&entry, ordinal);
        // What [`Self::release`] does at a durable compaction's ordinal: the rows it took out of the context show it.
        if entry.shown && archives_rows(&entry.change, ordinal) {
            self.mark_archived();
        }
        if let Some(ordinal) = ordinal {
            self.stored(&entry.change, &entry.unit, ordinal);
        }
        for effect in entry.effects {
            self.effect_done(effect);
        }
    }

    /// A record released unsaved is durable now: its rows get the ordinal it was written at.
    pub(super) fn saved(&mut self, entry: &Entry, ordinal: Option<u64>) {
        let Some(ordinal) = ordinal else { return };
        self.acked_end = self.acked_end.max(ordinal + 1);
        if let Change::Record { display: Display::Items(shown), .. } = &entry.change {
            for item in shown.iter().filter_map(|shown| match shown {
                Shown::Item(item) => Some(item),
                Shown::Update(_) => None,
            }) {
                for state in [&mut self.acked, &mut self.projected] {
                    if let Some(row) = state.window.iter_mut().find(|row| row.item.id() == item.id()) {
                        row.ordinal = Some(ordinal);
                    }
                }
            }
        }
    }

    pub(super) fn storage(&self) -> StorageState {
        if self.indeterminate {
            StorageState::Indeterminate
        } else if self.pending {
            StorageState::DurabilityPending
        } else {
            StorageState::Ok
        }
    }

    /// Applies a released entry to the acked state; `true` when it changed the stored header. The view (`thread/read`, a
    /// snapshot's summary) is published then even when no note carries the change: Node's rows read the live session
    /// (`session-catalog.mjs`), as after a compaction that shows nothing live.
    pub(super) fn release(&mut self, mut entry: Entry, ordinal: Option<u64>, notes: &mut Vec<Note>) -> bool {
        let first_note = notes.len();
        // The workspace shown carries the Project move of the header as released, whatever was accepted since it was read: a
        // move whose record is not released, or whose save failed, is never shown.
        if let Change::Section(Section::Workspace(workspace)) = &mut entry.change {
            *workspace = super::super::thread_settings::with_project_move(workspace.take(), &self.acked.header);
        }
        let title = self.acked.sections.title.clone();
        let prompts = self.acked.prompt_history.clone();
        let queue_rows = self.acked.queued_rows();
        let asked = |acked: &SessionState| acked.sections.approvals.as_ref().and_then(|approvals| approvals.handoff_questions.clone());
        let asked_before = asked(&self.acked);
        // A settled segment shows only when no row of its item is in view now (`Change::Settled`): its note is told then.
        // A positioned subscription is sent no row by it: the text is its reply's record's, which reaches it as that
        // record's unit, and until then it holds the text as it streamed.
        if let Change::Settled { turn, item } = &entry.change
            && !self.acked.window.iter().any(|row| row.item.id() == item.id())
        {
            let told = ItemNotificationParams { thread_id: self.id.clone(), turn_id: turn.clone(), item: item.clone(), room_view: None };
            notes.push(Note::new("item/completed", &told).of_record(self.acked.history_rev, &self.id, turn));
        }
        let header_before = self.acked.header.clone();
        let browser_approval_resolved = matches!(
            &entry.change,
            Change::Record { record, .. }
                if matches!(
                    &**record,
                    Record::Approval(approval)
                        if approval.phase != ApprovalPhase::Requested
                            && self.acked.approvals.get(approval.aid.as_str()).is_some_and(|row| row.browser)
                )
        );
        if let Change::Record { record, .. } = &entry.change
            && let Record::Rewind(rewind) = &**record
        {
            self.rebase_cut = Some(self.rebase_cut.map_or(rewind.to_ordinal, |cut| cut.min(rewind.to_ordinal)));
            // The stored tail a positioned snapshot carries ends where the history now ends.
            self.tail.retain(|unit| unit.ordinal < rewind.to_ordinal);
            // A record committed and not yet sent that the rewind removed is no occurrence of the new lineage.
            self.unit_jobs.retain(|job| !matches!(job, units::UnitJob::Unit(unit) if unit.ordinal >= rewind.to_ordinal));
        }
        self.acked.apply(&entry.change, ordinal);
        // A room member's handed-off questions moved: its room is published again once this view
        // is out (`noteMemberRows`).
        if asked(&self.acked) != asked_before && easyhub_core_base::rooms::ids::room_member_of_session(self.id.as_str()).is_some() {
            self.room_questions_moved = true;
        }
        // A room member's approval resolved: its room stops showing it once this view is out.
        if let Change::Record { record, .. } = &entry.change
            && let Record::Approval(approval) = &**record
            && approval.phase != ApprovalPhase::Requested
            && easyhub_core_base::rooms::ids::room_member_of_session(self.id.as_str()).is_some()
        {
            self.room_approvals_resolved.push(approval.aid.as_str().to_owned());
        }
        if let Some(ordinal) = ordinal {
            self.acked_end = self.acked_end.max(ordinal + 1);
        }
        if let Change::EarlyResult { row, update } = &entry.change {
            self.early_result(row, update.clone(), notes);
            if let Some(turn) = self.running(row) {
                self.call_ended(turn, update, false);
            }
        }
        self.fold_shown_items(&entry.change, ordinal, notes);
        let header_moved = matches!(&entry.change, Change::Record { record, .. } if matches!(**record, Record::Meta(_) | Record::Session(_)));
        let queue_moved = matches!(&entry.change, Change::Record { record, .. } if matches!(**record, Record::Queue(_) | Record::WorkStop(_)));
        if header_moved {
            self.publish_live_header();
            self.refresh_surface();
            // `sessionRecords.onChange`: this session's stored record changed.
            self.deps.agent_signals.session_record(self.id.as_str());
            self.sync_wake_pending();
        } else if !Arc::ptr_eq(&header_before, &self.acked.header) {
            // A fold of its own changed the header (a completion's receipt, a Stop's `stoppedWork` and `owedStops`): the cell
            // is the acked header for its readers, and would otherwise keep the map from before for good.
            self.publish_live_header();
            self.sync_wake_pending();
        } else if queue_moved {
            self.sync_wake_pending();
        }
        notes.extend(entry.notes);
        self.tell_visible_items(&entry.change, notes);
        // A note that tells a record's rows is, for a positioned subscription, the feed moving on and no row: the record
        // reaches it as its unit, once stored and by its grant alone ([`Self::stored`]).
        if matches!(&entry.change, Change::Record { .. } | Change::EarlyResult { .. } | Change::Archived(_) | Change::Card(_)) {
            let lineage = self.acked.history_rev;
            for note in notes[first_note..].iter_mut().filter(|note| note.method == "item/completed" && note.positioned.is_none()) {
                *note = note.clone().of_record(lineage, &self.id, &TurnId::from(""));
            }
        }
        if let Some(ordinal) = ordinal {
            self.stored(&entry.change, &entry.unit, ordinal);
        }
        self.derived_notes(&entry.change, &title, &queue_rows, browser_approval_resolved, notes);
        // The list is replaced whole when an entry moves it: the same list is no change, with nothing compared.
        if !Arc::ptr_eq(&prompts, &self.acked.prompt_history)
            && let Some(change) = prompt_history::change(&prompts, &self.acked.prompt_history)
        {
            notes.push(Note::new("thread/promptHistory/updated", &ThreadSectionParams { thread_id: self.id.clone(), value: change }));
        }
        // A durable compaction that took rows out of the context: the rows in view show it, as a reopened window does.
        if archives_rows(&entry.change, ordinal) {
            self.mark_archived();
        }
        for effect in entry.effects {
            self.effect_done(effect);
        }
        header_moved
    }

    pub(super) fn effect_done(&mut self, effect: Effect) {
        match effect {
            // A stored receipt's entry is withdrawn by a failed barrier, never held: it comes here at its record's ordinal.
            Effect::Kept { tx, value } => self.effect_done(Effect::Reply { op: None, tx, value }),
            Effect::Stored { op, tx, value } => self.effect_done(Effect::Reply { op, tx, value }),
            Effect::Reply { op, tx, value } => {
                // The first reply of a created thread is its `session` record's: the thread exists.
                self.uncreated = false;
                if let Some(seed) = self.seed.take() {
                    seed.keep();
                }
                if let Some(op) = &op {
                    self.ops.applied(op, &value);
                }
                // A change released by the pump is answered once its view is published (`replies_after_publish`).
                match tx {
                    Some(tx) if self.releasing => self.replies_after_publish.push((tx, value)),
                    Some(tx) => {
                        let _ = tx.send(Ok(Reply::Value(value)));
                    }
                    None => {}
                }
            }
            Effect::InputDurable => {
                if let Some(run) = &self.run {
                    run.input.send_replace(InputState::Durable);
                }
            }
            Effect::ItemAck(tx) | Effect::MarkAck(tx) => {
                let _ = tx.send(Ok(()));
            }
            Effect::PublishApproval(request) => {
                self.deps.server_requests.publish(request);
                // `approveToolRequest` sets the spinner's `tool-approval` before `requestToolApproval` (turn.mjs:295-296): the
                // request's frame shows that mode, however the run's mark and this effect reached the actor.
                if self.run.is_some() && self.spinner().is_some_and(|spinner| spinner.get("mode").and_then(Value::as_str) != Some("tool-approval")) {
                    self.patch_spinner([("mode", json!("tool-approval"))]);
                }
                // `set({ toolApproval })` flushes immediately (`draft-store.mjs:69-71`).
                let mark = super::super::phone_frame::Mark { immediate: true, ..Default::default() };
                let flushed = self.frames.mark(mark, tokio::time::Instant::now());
                self.publish_frame(flushed);
            }
            Effect::Resolved(aid, resolution) => {
                self.book.resolved(aid, &resolution);
                self.deps.server_requests.resolved(&aid.request_id(), resolved_frame(&self.id, aid, &resolution));
            }
            Effect::RecomputePrompts { publish } => self.recompute_prompts(publish),
            // The failed end is in the acked window, where the settlement reads it; the Goal settles after.
            Effect::TurnClosed { turn, settle } => {
                self.begin_quota_settlement(&turn);
                self.settle_goal(settle);
            }
            Effect::AfterPublish(tx) => self.after_publish.push(tx),
            Effect::Decided(_) => {}
            Effect::Draft(write, ack) => self.draft_push(write, ack),
            Effect::WakeNotification { qid, task_id } => self.wake_queued_notification(&qid, task_id.as_deref()),
        }
    }
}

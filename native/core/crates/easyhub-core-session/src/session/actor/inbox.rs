//! Actor inbox messages and inbox-driven notifications.

use super::*;

/// A request routed to the actor.
pub(crate) enum Inbox {
    /// `onGoalStatusChange`: the thread's visible Goal changed.
    GoalChanged(Option<Goal>),
    /// A completion as the session's listeners receive it (`{content, meta}`): shown as a live
    /// card when the card gates admit it.
    CompletionCard {
        content: String,
        meta: Value,
    },
    /// The setup tool's desktop request `id` (`notifySessionUi(.., { kind: 'setup-ui', id })`,
    /// taken by the session store's `setup-ui` action): the thread shows it as `setupUiRequest`
    /// until it is settled or `window` (its claim window) ends.
    SetupUiRequest {
        id: String,
        window: std::time::Duration,
    },
    /// The desktop request `id` can no longer be claimed (claimed, or ended unclaimed).
    SetupUiSettled {
        id: String,
    },
    /// `TaskNotifier`: a detached job of this thread finished.
    TaskNotification {
        surface: String,
        task_id: String,
        status: String,
        text: String,
        /// `Some(ORIGIN_CHANNEL)`: a channel notification, queued as an entry of its own
        /// (unique id, no execution) through this same path.
        origin: Option<&'static str>,
        /// The bot-chain hop of the turn that started the job (0: none): the entry carries it as `transcriptMeta.hop`.
        hop: u32,
        /// The thread was loaded when the job finished (Node's owner is the runtime's live
        /// session, `notification-bus.mjs:41`); one opened for the completion is never woken.
        live: bool,
        /// Answered once the queued entry is durable (Node's `settlePendingMessageWrites` after
        /// `enqueuePendingMessage`), or once the same entry, already queued, is.
        durable: Option<oneshot::Sender<Result<(), RunError>>>,
    },
    /// An agent status signal (`agent_activity.rs`): `named`, the job board's, a job of this thread was added or finished;
    /// otherwise one from a source that names no session.
    AgentActivity {
        named: bool,
    },
    /// The receipts of the executions a producer still holds for this session ([`SessionActor::receipts_due`]). It
    /// arrives here, behind every [`Inbox::TaskNotification`] sent before the producers were asked: a completion a
    /// producer no longer lists was either taken in by then or is listed as on its way.
    CompletionsHeld(super::super::completion_holders::Holding<std::collections::HashSet<String>>),
    /// A value marked in a session whose text this thread holds reached it (`SensitiveMarks::carry`): what the thread
    /// stored goes as for a mark of its own, whether a turn runs or not.
    SensitiveCarried,
    Request {
        req: CoreRequest,
        tx: Waiter,
    },
    /// A `thread/header/patch` its caller counts only once its own record is committed ([`SessionActor::stored_patch`]).
    /// The attempt goes beside the request, not in it: an operation's parameters are the same each time it is sent.
    StoredPatch {
        req: CoreRequest,
        tx: Waiter,
        attempt: easyhub_core_ports::ports::threads::Attempt,
    },
    /// The op store of this thread's scope (`ThreadOps`): the actor is the scope's only writer.
    Op {
        call: super::super::thread_ops::OpCall,
        tx: Waiter,
    },
    /// Answered once everything accepted so far is on disk, a write a failed save held going again with it (`Ok`), or
    /// once that write fails (`Err`): a fork copies durable history, so it first makes the one fresh save a turn start makes.
    WritesLanded {
        tx: oneshot::Sender<Result<(), RunError>>,
    },
    /// `thread/window/set`: read in the line of unit reads and installed at the feed's position then (`units.rs`).
    WindowDemand {
        params: easyhub_app_protocol::v2::thread::ThreadWindowSetParams,
        cancel: CancellationToken,
        tx: Waiter,
    },
    /// Answered once the stored records read for the positioned subscriptions so far are read: a positioned snapshot
    /// attached from then on carries them.
    TailReady {
        tx: oneshot::Sender<Result<(), CoreError>>,
    },
    /// An acknowledged source for fork, or the idle history a clear must protect.
    ForkPlan {
        idle: bool,
        tx: oneshot::Sender<Result<ForkSource, CoreError>>,
    },
    /// The revision an idle history stands at, for a rewind whose target the stored history resolved.
    RewindRevision {
        tx: oneshot::Sender<Result<HistoryRevision, CoreError>>,
    },
    /// The handle finished the outside reads/writes; decide against that same history.
    CheckedHistory {
        req: CoreRequest,
        revision: HistoryRevision,
        tx: Waiter,
    },
    /// The model rows of records not yet stored, in order (`session.messages` holds them in memory): a body by item id.
    UnsavedRows {
        tx: oneshot::Sender<Vec<(String, Value, bool)>>,
    },
    /// The count of user conversation rows the actor has taken ([`SessionActor::room_rows_commit`]).
    ConversationRows {
        tx: oneshot::Sender<u64>,
    },
    /// What `scheduleQuotaResume` reads of the session.
    QuotaFacts {
        tx: oneshot::Sender<super::super::quota_lane::ResumeCheck>,
    },
    /// `cancelQuotaResume`: the explicit cancel of the pending resume.
    QuotaCancelled {
        tx: oneshot::Sender<()>,
    },
    /// `subscribeQuotaResume`: the queued resume of this thread (or of every thread) changed.
    QuotaResumeChanged,
    /// `fireQuotaResume({ generation })`: the scheduler fires the queued resume of `generation`.
    QuotaResumeFire {
        generation: u64,
        tx: oneshot::Sender<Result<super::super::quota_resume_scheduler::FireOutcome, String>>,
    },
    /// `commitSessionCompaction`: a manual compaction's result, committed when no turn runs.
    /// `snapshot`: the model context (item ids) the compaction was planned on.
    CommitCompaction {
        snapshot: Vec<easyhub_core_api::ids::ItemId>,
        compaction: super::super::run::Compaction,
        header: Option<super::super::turn_ops::CompactionHeader>,
        tx: oneshot::Sender<Result<super::super::turn_ops::CompactionCommit, CoreError>>,
    },
    /// `pushNotice(text, tone)` of the hosted runtime with no `transcript` option: the polished
    /// text as a toast of the session. Answered once the toast is in the session's state.
    PushToast {
        text: String,
        tone: String,
        tx: oneshot::Sender<Result<(), CoreError>>,
    },
    /// `HeaderUpdates::update_header`: `update` computes a header change on the actor, from the
    /// header as projected, and the change is written as the next record; answered once durable.
    UpdateHeader {
        update: easyhub_core_ports::ports::threads::HeaderUpdate,
        tx: Waiter,
    },
    /// `setSessionProject`: the session is wanted in the registered Project `target` (`None`: the task workspace), among the
    /// registered Projects' identities `projects`. What it means for the session is decided here ([`project_move`]).
    ProjectMove {
        target: Option<String>,
        projects: Vec<String>,
        tx: Waiter,
    },
    /// [`Inbox::UpdateHeader`] whose change awaits an outside read (a route change's skill listing): the actor awaits
    /// it with no other message handled, so every other writer queues behind it, as behind Node's one synchronous pass.
    /// The step must not call the same session's actor.
    UpdateHeaderAwaiting {
        update: AwaitingHeaderUpdate,
        tx: Waiter,
    },
    /// The end of a test's marked turn (`ControlCell::ask_marked`; Node's `markSessionDone`): the mark is cleared and
    /// the prune the turn stopped runs, as a turn's end runs it (`run_ended`).
    #[cfg(test)]
    AskEnded,
    /// The idle deadline, come now: a test on the real clock does not wait out [`IDLE_EVICT`]. The unload is decided as the
    /// deadline's is: a thread that is watched, working or busy stays.
    #[cfg(any(test, feature = "test-support"))]
    IdleDue,
    /// [`Inbox::IdleDue`] for a caller that waits for the decision: answered once the thread stays loaded or has left the
    /// directory (an archive of a tree lets go of what it opened before the next tree starts).
    IdleRelease(oneshot::Sender<()>),
}

/// A route move waiting for its new route's context status: applied, with those figures, when the read returns.
pub(super) struct PendingMove {
    pub(super) seq: u64,
    /// The status pass its read is ([`SessionActor::next_status_pass`]).
    pub(super) pass: u64,
    pub(super) apply: MoveApply,
}

/// What a pending route move writes once its figures are read.
pub(super) enum MoveApply {
    /// A `thread/header/patch` request, handled as it would have been.
    Request { req: CoreRequest, tx: Waiter },
    /// The change an [`Inbox::UpdateHeaderAwaiting`] computed.
    Change { change: easyhub_store::schema::record::HeaderChange, tx: Waiter },
}

/// Whether `msg` writes the thread's header: such a message waits behind a pending route move.
pub(super) fn writes_header(msg: &Inbox) -> bool {
    match msg {
        Inbox::UpdateHeader { .. } | Inbox::UpdateHeaderAwaiting { .. } | Inbox::StoredPatch { .. } | Inbox::ProjectMove { .. } => true,
        Inbox::Request { req, .. } => req.method.as_str() == "thread/header/patch",
        _ => false,
    }
}

/// The end of a continuation decision's task, sent however it ends: armed until the decision is returned, it reports a task that
/// failed, panicked or was dropped as no decision ([`JobDone::GoalDecision`]`(None)`), which clears the pending-decision state
/// (`goal_scheduled`) so the thread is not counted busy for a decision that will never come.
pub(super) struct DecisionEnd(pub(super) Option<mpsc::UnboundedSender<JobDone>>);

impl Drop for DecisionEnd {
    fn drop(&mut self) {
        if let Some(jobs) = self.0.take() {
            let _ = jobs.send(JobDone::GoalDecision(None));
        }
    }
}

impl SessionActor {
    // ───────────── inbox ─────────────

    pub(super) fn on_inbox(&mut self, msg: Inbox) {
        match msg {
            Inbox::GoalChanged(goal) => self.goal_changed(goal),
            Inbox::CompletionCard { content, meta } => self.completion_card(&content, &meta),
            Inbox::SetupUiRequest { id, window } => self.setup_ui_request(id, window),
            Inbox::SetupUiSettled { id } => self.setup_ui_settled(&id),
            Inbox::TaskNotification { surface, task_id, status, text, origin, hop, live, durable } => {
                self.task_notification(TaskNotificationInput { surface: &surface, task_id, status, text, origin, hop, live, durable })
            }
            Inbox::AgentActivity { named } => self.agent_activity(named),
            Inbox::CompletionsHeld(held) => self.receipts_listed(held),
            Inbox::SensitiveCarried => {
                self.redact_prompts();
                // The log now (a queued batch rewrites it before it appends anyway); the search rows once what is
                // queued is durable. A running turn's own listener does the same; the second pass finds nothing.
                let _ = self.ch.dur_tx.try_send(ToDurability::Redact);
                let ack = self.ingest_when_durable();
                self.outbox.push(None, Change::Barrier, Vec::new(), vec![Effect::ItemAck(ack)]);
            }
            Inbox::WritesLanded { tx } => self.when_writes_landed(tx),
            Inbox::ForkPlan { idle, tx } => {
                // A person's clear (the idle plan) waits out the scheduled compaction, as Node's `afterCompaction(clear)`
                // does: its copy is then of the conversation the compaction left.
                if idle && let Some(after) = &mut self.after_compaction {
                    after.waiting.push(Waiting::Plan(tx));
                    #[cfg(any(test, feature = "test-support"))]
                    self.cell.gate_holds.fetch_add(1, SeqCst);
                } else {
                    let _ = tx.send(self.fork_plan(idle));
                }
            }
            Inbox::RewindRevision { tx } => {
                let _ = tx.send(self.history_revision(true));
            }
            Inbox::CheckedHistory { req, revision, tx } => {
                let checked = self.history_revision(true).and_then(|actual| if actual == revision { Ok(()) } else { Err(history_conflict()) });
                match checked {
                    Ok(()) => self.on_inbox(Inbox::Request { req, tx }),
                    Err(error) => {
                        let _ = tx.send(Err(error));
                    }
                }
            }
            Inbox::ConversationRows { tx } => {
                let _ = tx.send(self.conversation_rows);
            }
            Inbox::UnsavedRows { tx } => {
                let rows = self
                    .outbox
                    .unsaved_records()
                    .filter_map(|record| match &**record {
                        Record::Item(item) if item.form == Form::Message && item.model => Some((item.iid.as_str(), &item.body, false)),
                        Record::Amend(amend) => Some((amend.iid.as_str(), &amend.body, true)),
                        _ => None,
                    })
                    .filter_map(|(iid, body, amend)| match body {
                        Slot::Inline(body) => Some((iid.to_owned(), body.clone(), amend)),
                        Slot::Blob(_) => None,
                    })
                    .collect();
                let _ = tx.send(rows);
            }
            Inbox::CommitCompaction { snapshot, compaction, header, tx } => self.commit_compaction(snapshot, compaction, header, tx),
            Inbox::PushToast { text, tone, tx } => {
                // The caller is told when the toast is published, not when it is queued: an earlier unacknowledged record holds it back.
                self.push_toast(&super::super::live_rows::polish_notice_text(&text), &tone, None, vec![Effect::AfterPublish(tx)]);
            }
            Inbox::QuotaFacts { tx } => {
                let _ = tx.send(self.resume_check());
            }
            Inbox::WindowDemand { params, cancel, tx } => self.unit_job(units::UnitJob::Demand(Box::new(units::WindowAsk { params, cancel, tx }))),
            Inbox::TailReady { tx } => self.tail_ready(tx),
            Inbox::QuotaCancelled { tx } => {
                self.quota_cancel_now();
                let (settlement, id) = (self.quota.settlement.clone(), self.id.as_str().to_owned());
                self.quota.call(async move {
                    if let Err(error) = settlement.cancel_resume(&id).await {
                        tracing::warn!("a quota resume was cancelled in memory but its entry was not removed: {error:?}");
                    }
                    let _ = tx.send(());
                });
            }
            Inbox::QuotaResumeChanged => self.publish_quota_resume(),
            Inbox::QuotaResumeFire { generation, tx } => self.quota_fire(generation, tx),
            Inbox::Op { call, tx } => self.op_call(call, tx),
            Inbox::UpdateHeader { update, tx } => self.update_header(update, tx),
            Inbox::ProjectMove { target, projects, tx } => self.project_move(target, projects, tx),
            // Awaited by the run loop, which handles it before this match.
            Inbox::UpdateHeaderAwaiting { .. } => unreachable!("the run loop awaits it"),
            #[cfg(test)]
            Inbox::AskEnded => {
                self.cell.ask_marked.store(false, SeqCst);
                self.run_deferred_prune();
            }
            #[cfg(any(test, feature = "test-support"))]
            Inbox::IdleDue => self.on_idle_evict(),
            Inbox::IdleRelease(ack) => {
                self.idle_acks.push(ack);
                self.on_idle_evict();
            }
            Inbox::StoredPatch { req, tx, attempt } => self.stored_patch(req, tx, attempt),
            Inbox::Request { req, tx } => {
                let tx = match &req.op {
                    Some(op) => {
                        let digest = ops::replay_key(&req);
                        match self.ops.admit(op, &digest, tx) {
                            Admit::New(tx) => tx,
                            Admit::Handled => return,
                        }
                    }
                    None => tx,
                };
                if let Err((error, tx)) = self.mutation(req, tx) {
                    let _ = tx.send(Err(error));
                }
            }
        }
    }

    /// A message from the inbox. While a route move is pending, a header write waits behind it; a `thread/header/patch` that moves
    /// the route window becomes the next pending move.
    pub(super) async fn take_inbox(&mut self, msg: Inbox) {
        if self.route_move.is_some() && writes_header(&msg) {
            self.route_queue.push_back(msg);
            return;
        }
        match msg {
            Inbox::UpdateHeaderAwaiting { update, tx } => self.update_header_awaiting(update, tx).await,
            Inbox::Request { req, tx } => match self.window_move_header(&req) {
                Some(header) => self.start_route_move(MoveApply::Request { req, tx }, header),
                None => self.on_inbox(Inbox::Request { req, tx }),
            },
            msg => self.on_inbox(msg),
        }
    }

    /// `pushAsyncAgentResponse` behind Node's card gates (`execution-delivery.mjs`): the completion's card, a new row or
    /// the last inbound agent card extended. The card is a record of its own from the moment it shows (a display record,
    /// amended when a later completion extends it), so it is one occurrence where it showed, live and reopened; the
    /// completion's queued copy names it, and the row its turn stores shows nothing beside it.
    pub(super) fn completion_card(&mut self, content: &str, meta: &Value) {
        let Some(card) = self.cards.admit(content, meta) else { return };
        let shown = if card { self.store_card(content, meta) } else { None };
        // The listener queues this completion's model copy itself, with no row of its own
        // (`suppressDisplay`): its card (or the earlier one it would duplicate) stands for it.
        if let Some(execution) = meta.get("execution_id").and_then(Value::as_str).filter(|e| !e.is_empty()) {
            self.listened.insert(execution.to_owned(), shown);
        }
    }

    /// The card of a completion, stored as the completion itself (the row is built from it on every read): its id.
    pub(super) fn store_card(&mut self, content: &str, meta: &Value) -> Option<String> {
        let previous = match self.projected.live.last() {
            Some(live) => Some(live.item.clone()),
            None => self.projected.window.back().map(|row| (*row.item).clone()),
        };
        let completion = super::super::transcript::Completion { content, meta };
        let id = new_id();
        let now = self.deps.clock.now_ms();
        let (row, extends) = super::super::transcript::agent_response_row(&completion, &id, previous.as_ref(), now)?;
        if !extends {
            self.show_stored(None, &id, super::super::transcript::stored_card(&completion, &id, now))?;
            return Some(id);
        }
        // The card extended is a record: an amend adds this completion to it, and the row in view is replaced where it stands.
        let id = row.get("id").and_then(Value::as_str)?.to_owned();
        let iid = text(&id, "itemId").ok()?;
        let mut card = super::super::transcript::row_item(
            row.clone(),
            &super::super::transcript::RowCtx { turn: None, message: None, counts_prompt: false, source: None },
        );
        super::super::reads::mark_history_position(&mut card, &id, 0);
        let note =
            Note::new("item/completed", &ItemNotificationParams { thread_id: self.id.clone(), turn_id: TurnId::from(""), item: card.clone(), room_view: None });
        let body = super::super::transcript::stored_extension(&completion, now);
        let amend = Record::Amend(AmendRecord { iid, op: None, refs: Vec::new().try_into().expect("empty list fits"), body: Slot::Inline(body) });
        let entry = self.accept_record_entry(amend, Class::Normal, Display::None, Vec::new(), Vec::new());
        self.accept_view_after(Some(entry), Change::Card(card), vec![note], Vec::new());
        Some(id)
    }

    /// A row the transcript keeps that is no message of the conversation (a notice, a completion's card): a display
    /// record of its own, shown as it is stored, which a reopen reads back where it stands. Its outbox entry.
    pub(super) fn show_stored(&mut self, turn: Option<&TurnId>, id: &str, row: Value) -> Option<u64> {
        self.show_stored_then(turn, id, row, Vec::new()).ok()
    }

    /// [`Self::show_stored`] with `effects` that run when the record is released; they are handed back when no record
    /// can be made of the row.
    pub(super) fn show_stored_then(&mut self, turn: Option<&TurnId>, id: &str, row: Value, effects: Vec<Effect>) -> Result<u64, Vec<Effect>> {
        let Some((record, shown)) = Self::display_record(turn, id, row) else { return Err(effects) };
        Ok(self.accept_record_entry(Record::Item(record), Class::Normal, Display::Items(shown), Vec::new(), effects))
    }

    /// A turn's end, stored as a record of the turn ([`TurnEndForm::Display`]): the end row the transcript holds when
    /// the turn closes, which every reader shows from this record and from no message of the turn.
    pub(super) fn store_end(&mut self, turn: &TurnId, row: serde_json::Map<String, Value>, effects: Vec<Effect>) -> Result<u64, Vec<Effect>> {
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        self.show_stored_then(Some(turn), &id, Value::Object(row), effects)
    }

    pub(super) fn display_record(turn: Option<&TurnId>, id: &str, row: Value) -> Option<(ItemRecord, Vec<Shown>)> {
        let record = ItemRecord {
            iid: text(id, "itemId").ok()?,
            turn: turn.map(|turn| text(turn.as_str(), "turnId")).transpose().ok()?,
            role: None,
            form: Form::Display,
            model: false,
            visible: true,
            archive: None,
            op: None,
            prompt: None,
            refs: Vec::new().try_into().expect("empty list fits"),
            body: Slot::Inline(row),
        };
        let Slot::Inline(body) = &record.body else { return None };
        let shown = super::super::transcript::display_item(&record, body).map(Shown::Item).into_iter().collect();
        Some((record, shown))
    }

    /// A notice the user reads in the transcript (`pushNotice(text, tone, {transcript: true})`): `{kind: 'notice', id,
    /// text, tone}`, stored, of `turn` when a turn says it; `text` is already polished. Its row's id.
    pub(super) fn notice(&mut self, turn: Option<&TurnId>, text: &str, tone: &str) -> Option<String> {
        let id = new_id();
        self.show_stored(turn, &id, json!({ "kind": "notice", "id": id, "text": text, "tone": tone }))?;
        Some(id)
    }

    /// Whether a card stands for the completion's row `body`: the row then shows nothing. The row names the card for as
    /// long as its record is in the history ([`Self::with_facts`]).
    pub(super) fn card_stands(&self, body: &Value) -> bool {
        body.pointer(CARD_ID).is_some_and(Value::is_string)
    }

    pub(super) fn task_notification(&mut self, input: TaskNotificationInput<'_>) {
        let TaskNotificationInput { surface, task_id, status, text, origin, hop, live, durable } = input;
        // The listener's card for this completion is this notification's to use, whether or not it queues anything.
        let listened = self.listened.remove(&task_id);
        // A closing or closed owner never queues a completion (`notification-bus.mjs` `notifySessionCompletion`: `if
        // (!open) return handled`): the close cancels the session's shells, and their completions must not enqueue
        // model work for it.
        if origin.is_none()
            && (self.deleting || self.tombstoned || self.cell.closed.load(SeqCst) || self.acked.header.get("closed") == Some(&Value::Bool(true)))
        {
            if let Some(durable) = durable {
                let _ = durable.send(Err(RunError::NotApplied));
            }
            return;
        }
        let now = self.deps.clock.now_ms();
        let built = match origin {
            None => completions::entry(surface, &task_id, &status, &text, now, hop),
            Some(_) => completions::channel_entry(&text, now).map(|entry| (new_id(), entry)),
        };
        let Some((qid, mut entry)) = built else {
            if let Some(durable) = durable {
                let _ = durable.send(Err(RunError::NotApplied));
            }
            return;
        };
        let acks = |durable: Option<oneshot::Sender<Result<(), RunError>>>| durable.map(Effect::ItemAck).into_iter().collect::<Vec<_>>();
        // Queued by the listener that showed it (`execution-delivery.mjs` `suppressDisplay`).
        if let Some(card) = listened {
            entry["suppressDisplay"] = Value::Bool(true);
            if let Some(card) = card {
                entry["cardId"] = Value::String(card);
            }
        }
        // A receipt can be projected by a result released unsaved. A durable marker must
        // follow that result: unlike a view barrier it cannot pass held records, and its
        // MarkAck fails rather than reporting an unsaved receipt as consumed.
        if easyhub_store::completion_receipts::contains(&self.projected.header, &qid) {
            if let Some(durable) = durable {
                let marker = Record::Meta(MetaRecord { op: None, change: Slot::Inline(HeaderChange::default()) });
                self.accept_record(marker, Class::Control, Display::None, Vec::new(), vec![Effect::MarkAck(durable)]);
            }
            return;
        }
        // A completion a user Stop froze is consumed whatever its record's save did: delivered again, it is never queued. Its
        // owner hears no consumption this process could not save.
        if self.stops.latched_identity(&easyhub_store::work_stops::queued(&qid)).is_some() {
            if let Some(durable) = durable {
                let _ = durable.send(Err(RunError::NotApplied));
            }
            return;
        }
        // The same completion queued twice is one entry; its waiter follows that enqueue.
        if self.projected.queue.iter().any(|q| q.qid == qid) {
            if durable.is_some() {
                self.outbox.push(None, Change::Barrier, Vec::new(), acks(durable));
            }
            return;
        }
        let mut effects = Vec::new();
        if live && origin.is_none() && self.run.is_some() {
            let wake_task_id = easyhub_js::js_trim(&task_id);
            let wake_task_id = (!wake_task_id.is_empty()).then(|| wake_task_id.to_owned());
            effects.push(Effect::WakeNotification { qid: qid.clone(), task_id: wake_task_id });
        }
        effects.extend(acks(durable));
        let record = Record::Queue(QueueRecord { qid: id(&qid), action: QueueAction::Enqueue, reason: None, op: None, entry: Some(Slot::Inline(entry)) });
        self.accept_record(record, Class::Normal, Display::None, Vec::new(), effects);
        // A running turn takes the completion where it next takes its queue; once durable, a deliverable completion
        // ends its passive waits so it reaches the turn now.
        if live && self.run.is_none() {
            self.start_next_queued();
        }
    }
}

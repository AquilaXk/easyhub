//! Projected view publication and frame notes.

use super::*;

impl SessionActor {
    pub(super) fn fold_shown_items(&mut self, change: &Change, ordinal: Option<u64>, notes: &mut Vec<Note>) {
        let Change::Record { record, display: Display::Items(shown) } = change else { return };
        match &**record {
            Record::Item(row) => {
                for shown in shown {
                    match shown {
                        Shown::Item(item) => {
                            let folded = match item {
                                ThreadItem::ToolCall { run, .. } => {
                                    run.call_id.as_ref().and_then(|call| self.early_results.remove(call)).and_then(|(_, update)| self.fold_early(&update))
                                }
                                _ => None,
                            };
                            self.track_active_tool(folded.as_ref().unwrap_or(item));
                            if let Some(ordinal) = ordinal
                                && let Some(projected) = self.projected.window.iter_mut().find(|projected| projected.item.id() == item.id())
                            {
                                projected.ordinal = Some(ordinal);
                            }
                        }
                        Shown::Update(update) => {
                            if let ThreadItem::ToolCall { run, .. } = update
                                && let Some(call) = &run.call_id
                            {
                                self.early_results.remove(call);
                            }
                            self.track_active_tool(update);
                            if let Some(merged) = self.acked.shown_for(update) {
                                notes.push(item_completed(&self.id, row, &merged));
                            }
                        }
                    }
                }
            }
            Record::Amend(_) => {
                for shown in shown {
                    let Shown::Update(update @ ThreadItem::ToolCall { run, .. }) = shown else { continue };
                    if let Some(call) = &run.call_id {
                        self.early_results.remove(call);
                    }
                    self.track_active_tool(update);
                    if let Some(merged) = self.acked.shown_for(update) {
                        let turn_id = match &*merged {
                            ThreadItem::ToolCall { meta, .. } => meta.turn_id.clone().unwrap_or_else(|| TurnId::from("")),
                            _ => TurnId::from(""),
                        };
                        notes.push(Note::new(
                            "item/completed",
                            &ItemNotificationParams { thread_id: self.id.clone(), turn_id, item: (*merged).clone(), room_view: None },
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn tell_visible_items(&self, change: &Change, notes: &mut Vec<Note>) {
        if let Change::Record { record, display: Display::Items(shown) } = change
            && let Record::Item(row) = &**record
            && row.visible
        {
            for shown in shown {
                let Shown::Item(item) = shown else { continue };
                let told = self.acked.window.iter().find(|held| held.item.id() == item.id()).map_or_else(|| item.clone(), |held| (*held.item).clone());
                notes.push(item_completed(&self.id, row, &told));
            }
        }
    }

    pub(super) fn derived_notes(
        &self,
        change: &Change,
        title_before: &Option<String>,
        queue_before: &[Value],
        browser_approval_resolved: bool,
        notes: &mut Vec<Note>,
    ) {
        let thread = &self.id;
        match change {
            Change::Record { record, .. } => match &**record {
                Record::Run(run) => {
                    if let Some(mut turn) = turn_of(run) {
                        if let Some((_, stop, termination)) =
                            self.completed_reasons.as_ref().filter(|(rid, ..)| run.phase == RunPhase::Completed && rid == run.rid.as_str())
                        {
                            turn.stop_reason = stop.clone();
                            turn.termination_reason = termination.clone();
                        }
                        let method = if run.phase == RunPhase::Started { "turn/started" } else { "turn/completed" };
                        notes.push(Note::new(method, &TurnNotificationParams { thread_id: thread.clone(), turn }));
                        // The runtime changes at both ends: busy with its spinner as the turn begins, idle as it ends. A hidden
                        // input's start is published with the runtime's next change (`RunSlot::hidden`).
                        let hidden_start =
                            run.phase == RunPhase::Started && self.run.as_ref().is_some_and(|slot| slot.hidden && slot.turn.as_str() == run.rid.as_str());
                        if hidden_start {
                            self.runtime_held.store(true, SeqCst);
                        } else {
                            notes.push(self.runtime_note());
                        }
                    }
                }
                // An entry edited where it stands changes no row of the queue, and a queued completion or notification is no row of it:
                // Node publishes `queued` only when it changes (`isQueuedEntryVisible`, `drain-enqueue.mjs`).
                Record::Queue(queue) if queue.action != QueueAction::Update && self.acked.queued_rows() != queue_before => {
                    notes.push(Note::new("thread/queue/changed", &ThreadQueueChangedParams { thread_id: thread.clone(), queued: self.acked.queued_rows() }));
                }
                Record::Approval(approval) if approval.phase != ApprovalPhase::Requested && !browser_approval_resolved => {
                    notes.push(self.section_note(&Section::Approvals(self.acked.sections.approvals.clone().unwrap_or_default())));
                }
                Record::Meta(_) | Record::Session(_) => {
                    if let Record::Meta(meta) = &**record
                        && let easyhub_store::schema::blob::Slot::Inline(header) = &meta.change
                    {
                        // `toolMode` is runtime state (Node's `runtime.toolMode`), moved by `thread/setToolMode` in the header.
                        if header.set.contains_key("toolMode") {
                            notes.push(self.runtime_note());
                        }
                        if WORKFLOW_KEYS.iter().any(|key| header.set.contains_key(*key) || header.unset.iter().any(|unset| unset.as_str() == *key)) {
                            notes.push(self.workflow_note());
                        }
                    }
                    if self.acked.sections.title != *title_before
                        && let Some(title) = &self.acked.sections.title
                    {
                        notes.push(Note::new("thread/name/updated", &ThreadNameUpdatedParams { thread_id: thread.clone(), title: title.clone() }));
                    }
                }
                _ => {}
            },
            Change::Section(section) => notes.push(self.section_note(section)),
            _ => {}
        }
    }

    pub(super) fn section_note(&self, section: &Section) -> Note {
        fn note<T: Serialize>(method: &'static str, thread: &ThreadId, value: T) -> Note {
            Note::new(method, &ThreadSectionParams { thread_id: thread.clone(), value })
        }
        let t = &self.id;
        match section {
            Section::Runtime(_)
            | Section::ProgressHint(_)
            | Section::Spinner(_)
            | Section::SpinnerQuiet(_)
            | Section::Command(_)
            | Section::Toasts(_)
            | Section::ActiveTools(_)
            | Section::SetupChanged(_) => self.runtime_note(),
            Section::Route(_) | Section::TurnEffort(_) => note("thread/route/updated", t, self.acked.route()),
            Section::Context(_) => note("thread/context/updated", t, self.acked.context()),
            Section::Todo(v) => note("thread/todo/updated", t, v),
            Section::Goal(Some(v)) => Note::new("thread/goal/updated", &ThreadValueParams { thread_id: t.clone(), value: v.clone() }),
            Section::Goal(None) => Note::new("thread/goal/cleared", &ThreadIdParams { thread_id: t.clone() }),
            Section::QuotaResume(v) => note("thread/quotaResume/updated", t, v),
            Section::Agents(v) => note("thread/agents/updated", t, v),
            Section::ShellJobs(v) => note("thread/shellJobs/updated", t, v),
            Section::Workspace(v) => note("thread/workspace/updated", t, v),
            Section::Approvals(v) => note("thread/approvals/updated", t, v),
            Section::PromptRestore(v) => note("thread/promptRestore", t, v),
            Section::ProviderAccount(v) => note("thread/providerAccount/changed", t, v),
            Section::Remote(v) => note("thread/remote/updated", t, v),
            Section::SetupUiRequest(v) => note("thread/setupUiRequest/updated", t, v),
            Section::RoomView(v) => note("thread/roomView/updated", t, v),
        }
    }

    /// The runtime section with the storage state as it is now, the held start still held (see [`Self::view`]).
    pub(super) fn storage_note(&self) -> Note {
        let mut value = self.acked.runtime(self.storage());
        if self.runtime_held.load(SeqCst) {
            value.busy = false;
            value.spinner = None;
        }
        Note::new("thread/runtime/updated", &ThreadSectionParams { thread_id: self.id.clone(), value })
    }

    /// The workflow section as the header and a staged workflow's published meta give it ([`SessionState::workflow`]).
    pub(super) fn workflow_note(&self) -> Note {
        Note::new("thread/workflow/updated", &ThreadSectionParams { thread_id: self.id.clone(), value: self.acked.workflow() })
    }

    pub(super) fn runtime_note(&self) -> Note {
        self.runtime_held.store(false, SeqCst);
        Note::new("thread/runtime/updated", &ThreadSectionParams { thread_id: self.id.clone(), value: self.acked.runtime(self.storage()) })
    }

    /// A step began (a replay's settled signal, `replay_settled.rs`).
    pub(super) fn stepping(&self) {
        #[cfg(feature = "replay-settled")]
        if let Some(lane) = &self.ch.settled {
            lane.stepping();
        }
    }

    /// A step ended (a replay's settled signal): idle when it left nothing in flight, every record acknowledged by the store, every
    /// job reported (the actor holds the only strong sender left: a job waiting on the clock or a registration holds a weak one).
    pub(super) fn stepped(&self) {
        #[cfg(feature = "replay-settled")]
        if let Some(lane) = &self.ch.settled {
            let left = if !self.outbox.is_empty() {
                Some("a record not yet acknowledged by its store")
            } else if self.jobs_tx.strong_count() > 1 {
                Some("a job in flight")
            } else if !self.jobs_rx.is_empty() {
                Some("a job's answer not yet taken")
            } else {
                None
            };
            lane.stepped(left);
        }
    }

    pub(super) fn publish(&mut self, notes: Vec<Note>) {
        let now = tokio::time::Instant::now();
        let mut out = Vec::with_capacity(notes.len() + 1);
        // `settleTurn` flushes after the turn's close was set (`publishTurnClose`, turn.mjs:605-664: the idle runtime among
        // it), so the runtime note the close put right behind the completion goes in the completion's frame, not in one of its own.
        // That frame goes out there, before anything the chain changes next (`flushEmit`): what the same release holds after it (the
        // next turn's start, whose rows a positioned subscription gets as their unit behind the release) waits for a frame of its own.
        let mut settling = false;
        for note in notes {
            let Some(mut mark) = super::super::phone_frame::mark_of(&note) else {
                out.push(note);
                continue;
            };
            if settling && note.method != "thread/runtime/updated" {
                settling = false;
                let flushed = self.frames.flush();
                self.push_frame(flushed, &mut out);
            }
            let closes = settling;
            settling = std::mem::take(&mut mark.now);
            self.frames.mark(mark, now);
            out.push(note);
            if closes {
                let flushed = self.frames.flush();
                self.push_frame(flushed, &mut out);
            }
        }
        if settling {
            let flushed = self.frames.flush();
            self.push_frame(flushed, &mut out);
        }
        self.publish_notes(out);
    }

    pub(super) fn publish_frame(&mut self, flushed: Option<bool>) {
        let mut notes = Vec::new();
        self.push_frame(flushed, &mut notes);
        if !notes.is_empty() {
            self.publish_notes(notes);
        }
    }

    /// `thread/frame`: one of Node's publications of the session's state (`phone_frame.rs`). None once a delete closed the thread:
    /// Node's host dropped a deleted session's subscription and projection (`forgetDeletedSession`, `session-host-lifecycle.ts` at
    /// b6f10295a), so the turn the delete stopped published no further state to a phone.
    pub(super) fn push_frame(&self, flushed: Option<bool>, notes: &mut Vec<Note>) {
        let Some(structure_changed) = flushed else { return };
        if self.deleting {
            return;
        }
        let params = easyhub_app_protocol::v2::thread::ThreadFrameParams { thread_id: self.id.clone(), structure_changed };
        notes.push(Note::new("thread/frame", &params));
    }

    pub(super) fn publish_notes(&mut self, mut notes: Vec<Note>) {
        // A deleted session leaves its viewers before its turn is stopped (`deleteSessionLocked`
        // drops the projection first): the stopped turn's rows reach no client.
        if self.deleting {
            notes.retain(|note| !(note.method.starts_with("item/") || note.method.starts_with("turn/")));
        }
        let start = self.seq + 1;
        let frames: Vec<FeedFrame> = notes
            .iter()
            .enumerate()
            .map(|(i, note)| {
                let seq = start + i as u64;
                super::super::frames::feed_frame(note, &self.feed_id, &self.epoch, seq)
            })
            .collect();
        self.seq += frames.len() as u64;
        let now = self.deps.clock.now_ms();
        let streaming_only = !notes.is_empty() && notes.iter().all(|note| STREAMING_DELTAS.contains(&note.method));
        if streaming_only
            && self.feed.defers()
            && self.deferred_frames + frames.len() <= VIEW_DEFER_FRAMES
            && now.saturating_sub(self.view_built_ms) < VIEW_DEFER_MS
        {
            self.deferred_frames += frames.len();
            // The actor is the feed's only producer and assigns contiguous seqs.
            let _ = self.feed.publish_deferred(&frames);
        } else {
            let view = Arc::new(self.view());
            self.cell.view.store(view.clone());
            // The actor is the feed's only producer and assigns contiguous seqs.
            let _ = self.feed.publish(&frames, Some(view));
            self.deferred_frames = 0;
            self.view_built_ms = now;
            // The history change is out: no frame of the new lineage is delivered by a grant of the old one.
            if let Some(cut) = self.rebase_cut.take() {
                self.rebase_grants(cut);
            }
        }
        let resolved = std::mem::take(&mut self.room_approvals_resolved);
        let moved = std::mem::take(&mut self.room_questions_moved);
        if let Some(member) = easyhub_core_base::rooms::ids::room_member_of_session(self.id.as_str()) {
            for approval in &resolved {
                self.deps.room_members.approval_resolved(&member.room_id, approval);
            }
            if moved {
                self.deps.room_members.questions_moved(&member.room_id);
            }
        }
    }

    /// After a rewind or a clear that removed the records from `cut` on: each positioned subscription keeps what it held
    /// below `cut` in the new lineage. A range cut through ends where the transcript now ends; one wholly removed is
    /// retired; a followed tail follows on from `cut`, the removed rows' surviving predecessor or the new start.
    pub(super) fn rebase_grants(&self, cut: u64) {
        let lineage = self.acked.history_rev;
        self.feed.rebase(&mut |sub, held, version, at| {
            if held.lineage == lineage {
                return None;
            }
            let mut removed = Vec::new();
            let mut ranges = Vec::new();
            for range in &held.ranges {
                if range.first >= cut {
                    removed.push(range.id.to_string());
                    continue;
                }
                let mut kept = range.clone();
                if kept.last >= cut {
                    kept.last = cut - 1;
                    kept.newer = None;
                    // The record the range now ends at is not known here: a read of it starts over from its first.
                    kept.to = kept.from.clone();
                }
                ranges.push(kept);
            }
            let tail_from = held.tail_from.map(|from| from.min(cut));
            let params = easyhub_app_protocol::v2::thread::ThreadWindowChangedParams {
                thread_id: self.id.clone(),
                subscription_id: easyhub_protocol::SubscriptionId::from(sub.as_str()),
                request_id: None,
                window_version: version,
                lineage,
                at_feed_position: easyhub_app_protocol::v2::feed::FeedPosition { epoch: at.epoch.clone(), seq: at.seq },
                ranges: super::super::window::wire_ranges(&ranges),
                removed,
                added: Vec::new(),
                follow_tail: tail_from.is_some(),
            };
            let told = super::super::frames::frame(&Note::new(super::super::window::WINDOW_CHANGED, &params), &self.feed_id, &at.epoch, at.seq);
            Some((easyhub_core_api::feed::GrantAsk { lineage, ranges, tail_from }, told))
        });
    }

    pub(super) fn view(&self) -> SessionView {
        let mut view = SessionView::build(
            self.feed_id.clone(),
            self.deps.transcript.summary(&self.id, &super::super::archive_trees::resolved_header(&self.deps.archive, self.id.as_str(), &self.acked.header)),
            &self.acked,
            self.storage(),
            None,
        );
        view.tail = super::super::view::StoredTail {
            units: self.tail.iter().map(|unit| self.settled_unit(unit)).collect(),
            older: self.tail_older,
            next: self.tail_next,
            budget: self.feed.frame_budget(),
        };
        if self.runtime_held.load(SeqCst)
            && let Some(runtime) = view.state.runtime.as_mut()
        {
            runtime.busy = false;
            runtime.spinner = None;
            runtime.turn_id = None;
        }
        view
    }

    /// The control cell follows the projected state.
    pub(super) fn publish_cell(&self) {
        // A test reads the queue with the unacknowledged count: the count it finds is never older than the queue beside it.
        #[cfg(any(test, feature = "test-support"))]
        self.cell.unacked.store(self.outbox.unacked(), SeqCst);
        let queued: std::collections::HashSet<String> = self.projected.queue.iter().map(|q| q.qid.clone()).collect();
        if **self.cell.queued.load() != queued {
            self.cell.queued.store(Arc::new(queued));
        }
        if **self.cell.queue.load() != self.projected.queue {
            self.cell.queue.store(Arc::new(self.projected.queue.clone()));
        }
        let approvals: std::collections::HashSet<u64> = self.book.decidable().into_iter().map(|aid| aid.0).collect();
        if **self.cell.approvals.load() != approvals {
            self.cell.approvals.store(Arc::new(approvals));
            // `onSessionApprovalWaitChange`: the wait this session's turn holds changed.
            self.deps.agent_signals.approval_wait(self.id.as_str());
        }
        let takeover = super::super::secret_input::takeover_hold(self.book.open_requests());
        if **self.cell.takeover.load() != takeover {
            self.cell.takeover.store(Arc::new(takeover));
        }
        let shown = self.book.shown();
        if self.cell.shown_approval.load().as_ref().map(|request| request.id) != shown.map(|request| request.id) {
            self.cell.shown_approval.store(shown.cloned().map(Arc::new));
            self.cell.live_changed();
            // `runtime.subscribe`: a state change its watchers read (a send's approval wait).
            self.cell.shown_changed.send_modify(|seq| *seq += 1);
        }
    }
}

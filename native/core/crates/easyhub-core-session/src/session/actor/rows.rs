//! Row commits, live tool calls and early results.

use super::*;

impl SessionActor {
    // ───────────── producers ─────────────

    /// A row's facts (`user_facts`) read the prompt-attachment store: an interactive-io lane job whose answer comes back
    /// as `done(Ok((body, facts)))`. A full lane is waited out, never refused: the row (a reply, a turn's input) is not lost
    /// to a busy lane; `done(Err)` names the lane when the job can never run.
    pub(super) fn with_facts(&self, body: Value, done: impl FnOnce(Result<(Value, RowFacts), CoreError>) -> JobDone + Send + 'static) {
        let (store, jobs) = (self.deps.attachments.clone(), self.jobs_tx.clone());
        // The card a completion's row names stands for it while its record is in the history. One in view is; one that
        // left the view is looked for among the stored records, and a row whose card is gone shows itself.
        let card = body.pointer(CARD_ID).and_then(Value::as_str).filter(|card| !self.projected.window.iter().any(|row| row.item.id().as_str() == *card));
        let unseen = card.map(|card| (card.to_owned(), self.deps.store.clone(), self.id.clone()));
        easyhub_core_base::support::lane_job(
            self.deps.lanes.io,
            "row-facts",
            // Never cancelled: the row (a reply, a turn's input) must reach the actor, not be lost to a cancel.
            &CancellationToken::new(),
            move |lane| {
                let mut body = body;
                let facts = store.facts(lane, &mut body);
                if let Some((card, records, thread)) = unseen
                    && !matches!(records.history_row(lane, &thread, &card), Ok(Some(_)))
                    && let Some(transcript) = body.pointer_mut("/meta/transcript").and_then(Value::as_object_mut)
                {
                    transcript.shift_remove("cardId");
                    transcript.insert("cardCut".into(), Value::Bool(true));
                }
                (body, facts)
            },
            move |read| drop(jobs.send(done(read))),
        );
    }

    /// Stamps live provisional tool-call identities (`call:*` ids and original timestamps) onto an
    /// assistant record's `/meta/transcript/provisionalToolCalls` so evicted cards and reloaded threads
    /// resolve the exact `item/completed` item id and timestamps across read RPCs and transcript units.
    pub(super) fn stamp_provisional_tool_identities(&self, body: &mut Value) {
        let call_ids: Vec<String> = ["toolCalls", "tool_calls"]
            .into_iter()
            .filter_map(|key| body.get(key).and_then(Value::as_array))
            .flatten()
            .filter_map(|call| call.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_owned))
            .collect();
        if call_ids.is_empty() {
            return;
        }
        let mut stamped = serde_json::Map::new();
        for call_id in call_ids {
            let identity = self.provisional_tool_identities.get(&call_id).cloned().or_else(|| {
                self.projected.live.iter().find_map(|live| match &live.item {
                    ThreadItem::ToolCall { id, run, meta, .. } if run.result.is_none() && run.call_id.as_deref() == Some(call_id.as_str()) => {
                        Some(ProvisionalToolIdentity { item_id: id.clone(), started_at: run.started_at, at: meta.at })
                    }
                    _ => None,
                })
            });
            let Some(identity) = identity else { continue };
            let mut entry = serde_json::Map::new();
            entry.insert("itemId".into(), Value::String(identity.item_id.as_str().to_owned()));
            if let Some(started_at) = identity.started_at {
                entry.insert("startedAt".into(), Value::from(started_at));
            }
            if let Some(at) = identity.at {
                entry.insert("at".into(), Value::from(at));
            }
            stamped.insert(call_id, Value::Object(entry));
        }
        if stamped.is_empty() {
            return;
        }
        let Some(root) = body.as_object_mut() else { return };
        let meta = root.entry("meta").or_insert_with(|| Value::Object(serde_json::Map::new()));
        let Some(meta_obj) = meta.as_object_mut() else { return };
        let transcript = meta_obj.entry("transcript").or_insert_with(|| Value::Object(serde_json::Map::new()));
        let Some(transcript_obj) = transcript.as_object_mut() else { return };
        transcript_obj.insert("provisionalToolCalls".into(), Value::Object(stamped));
    }

    /// A run's committed row, its facts read.
    pub(super) fn commit_with_facts(
        &mut self,
        turn: TurnId,
        mut item: ItemCommit,
        turn_final: bool,
        facts: RowFacts,
        ack: oneshot::Sender<Result<(), RunError>>,
    ) {
        if !self.active(&turn) {
            let _ = ack.send(Err(RunError::NotApplied));
            return;
        }
        let is_assistant = item.role.as_deref() == Some("assistant");
        if is_assistant {
            self.stamp_provisional_tool_identities(&mut item.body);
        }
        let display = self.row_display(item.role.as_deref(), &item.body);
        // A provider batch of tool calls opens its cards as the assistant row that holds them is committed
        // (`openToolCalls`): the live end counts the ones Node would give a card.
        if is_assistant && let Some(calls) = item.body.get("toolCalls").and_then(Value::as_array) {
            let now = self.deps.clock.now_ms();
            if let Some(run) = self.run.as_mut() {
                run.live.tool_batch(calls, self.deps.builtin_skills.as_ref(), now);
            }
        }
        if item.role.as_deref() == Some("tool")
            && let Some(run) = self.run.as_mut()
        {
            run.tool_calls += 1;
        }
        // Node's catalog row counts this row once the turn settles (`ActiveRun::unsaved_messages`).
        if item.model
            && matches!(item.role.as_deref(), Some("user" | "assistant"))
            && let Some(active) = self.cell.run.load().as_ref()
        {
            active.unsaved_messages.fetch_add(1, SeqCst);
        }
        // The row of a call whose result the draft holds, whoever commits it (the call-order commit, a rerun that settled
        // first, a stopped turn's finalization): the draft gives the result up once this row is on disk.
        let drafted = (item.role.as_deref() == Some("tool"))
            .then(|| item.body.get("toolCallId").and_then(Value::as_str))
            .flatten()
            .filter(|call| self.run.as_ref().is_some_and(|run| run.turn.as_str() == turn.as_str() && run.journal.holds_result(call)))
            .map(str::to_owned);
        match self.item_record(&turn, item, facts, None) {
            Ok(record) => {
                if let (Record::Item(row), Some(run)) = (&record, self.run.as_mut())
                    && row.model
                {
                    run.last_model = Some(row.clone());
                }
                let entry = self.accept_record_with_final(record, Class::Normal, display, Vec::new(), vec![Effect::ItemAck(ack)], turn_final);
                if let Some(call) = drafted {
                    self.draft_results.insert(entry, (turn.as_str().to_owned(), call));
                }
                if is_assistant {
                    self.withdraw_live_tool_calls(&turn);
                }
            }
            Err(_) => {
                let _ = ack.send(Err(RunError::NotApplied));
            }
        }
    }

    /// The call `call_id` its run let go of ended ([`Ctl::Released`]): its approvals still open close, as nobody waits
    /// for them any more, and it is no longer asked for.
    pub(super) fn released(&mut self, call_id: &str) {
        self.detached.remove(call_id);
        self.detached_failures.remove(call_id);
        let at = self.deps.clock.now_ms();
        for (aid, rid) in self.book.take_where(|_, ask| ask.call_id.as_ref().is_some_and(|call| call.as_str() == call_id)) {
            self.resolve(aid, &rid, ApprovalResolution::Cancelled { at });
        }
    }

    /// Replaces the provisional background-handoff tool row `result_iid` of detached call `call_id` with its final
    /// stored tool-result body once the background call finishes.
    pub(super) fn settle_detached_result(&mut self, call_id: &str, result_iid: &str, body: Value) {
        if self.tombstoned || self.deleting || self.shutting_down || !self.detached.contains(call_id) {
            return;
        }
        let Ok(iid) = text(result_iid, "iid") else { return };
        let Some(update) = super::super::transcript::tool_result_update(&body) else { return };
        // A turn still running fails on the final result, not on the provisional row it cached.
        if let Some(last) = self.run.as_mut().and_then(|run| run.last_model.as_mut()).filter(|last| last.iid == iid) {
            last.body = Slot::Inline(body.clone());
        }
        let failed = self.detached_failures.remove(call_id).and_then(|(last, completion)| {
            Self::amend_transcript(&ItemRecord { body: Slot::Inline(body.clone()), ..last }, "completion", completion).map(|(record, _)| record)
        });
        let amend = failed
            .unwrap_or_else(|| Record::Amend(AmendRecord { iid, op: None, refs: Vec::new().try_into().expect("empty list fits"), body: Slot::Inline(body) }));
        self.accept_record_entry(amend, Class::Normal, Display::Items(vec![Shown::Update(update)]), Vec::new(), Vec::new());
    }

    pub(super) fn sync_compaction(&mut self) {
        let mut set = serde_json::Map::new();
        if let Some(synced) = self.deps.compaction.synced_compaction(&self.projected.header, true) {
            set.insert("compaction".into(), synced);
        }
        // A resumed session re-derives its cache policy from the saved auto-clear (`_resumeClaimedSession`'s
        // `refreshSessionProviderCacheOpts`); a completed turn's install finds it already current.
        if let Some(opts) = self.deps.compaction.synced_cache_opts(&self.projected.header) {
            set.insert("providerCacheOpts".into(), opts);
        }
        if !set.is_empty() {
            self.accept_header(Some(easyhub_store::schema::record::HeaderChange { set, ..Default::default() }));
        }
    }

    /// A call's result exists (`onToolResult` of Node's `__earlyNotify`): its card closes now, before its row is committed in
    /// call order. It goes out in order with what the turn showed before it, and is resolved at its show ([`Self::early_result`]).
    pub(super) fn early_shown(&mut self, turn: &TurnId, row: &ItemRecord, shown: Vec<Shown>) {
        if !self.active(turn) {
            return;
        }
        let at = self.deps.clock.now_ms();
        let verb = self.run.as_ref().map(|slot| slot.verb);
        let transcript = self.run.as_ref().map(|slot| slot.transcript.clone());
        for update in shown.into_iter().filter_map(|shown| match shown {
            Shown::Update(update) => Some(update),
            Shown::Item(_) => None,
        }) {
            let update = super::super::live_end::live_result(
                super::super::live_end::live_form(update, None, verb, transcript.as_ref(), None, at),
                at,
                &self.abort_ended,
            );
            self.outbox.push(None, Change::EarlyResult { row: Box::new(row.clone()), update }, Vec::new(), Vec::new());
        }
    }

    pub(super) fn early_result(&mut self, row: &ItemRecord, update: ThreadItem, notes: &mut Vec<Note>) {
        let ThreadItem::ToolCall { run, .. } = &update else { return };
        let Some(call) = run.call_id.clone() else { return };
        if self.acked.shown_for(&update).is_none() {
            self.early_results.insert(call, (row.clone(), update));
            return;
        }
        if let Some(closed) = self.fold_early(&update) {
            notes.push(item_completed(&self.id, row, &closed));
            self.track_active_tool(&closed);
        }
    }

    /// Folds an early result into its shown card when the card has no result yet: the closed card, now in the acked state.
    /// Nothing when the card is not shown or already has its result (the committed one is final).
    pub(super) fn fold_early(&mut self, update: &ThreadItem) -> Option<ThreadItem> {
        let card = self.acked.shown_for(update)?;
        if !matches!(&*card, ThreadItem::ToolCall { run, .. } if run.result.is_none()) {
            return None;
        }
        let closed = super::super::seams::merge_update(&card, update);
        self.acked.apply(&Change::Card(closed.clone()), None);
        Some(closed)
    }

    /// `markToolCallActive` / `markToolCallDone` (active-tool-summary.mjs) from the shown tool rows: a live call with no result yet is
    /// running; its result ends it. Only the surfaced categories (Shell, Web Research, Agent: `classifyToolCategory`) are tracked, each call by
    /// its work units (`aggregateToolCategoryEntries`: a search of three queries counts three).
    pub(super) fn track_active_tool(&mut self, item: &ThreadItem) {
        let ThreadItem::ToolCall { name, input, run, .. } = item else { return };
        let (Some(call_id), Some(true)) = (run.call_id.as_deref(), run.live) else { return };
        if run.result.is_none() {
            // `openToolCard`: the category and its work-unit count (`activeCount`) decide what is tracked.
            let Some((category, count)) = easyhub_protocol::tool_units::surfaced_tool_units(name, input) else { return };
            self.active_calls.insert(call_id.to_owned(), (category, count, self.deps.clock.now_ms()));
            self.publish_active_tools();
        } else if self.active_calls.remove(call_id).is_some() {
            self.publish_active_tools();
        }
    }

    /// `recomputeActiveToolSummary`: `count:startedAt` of Shell, Web Research and Agent in that order, and the per-tool counts; published
    /// when the summary differs from the held one.
    pub(super) fn publish_active_tools(&mut self) {
        const SURFACED: [(&str, &str); 3] = [("Shell", "shell"), ("Web Research", "web_search"), ("Agent", "agent")];
        let mut totals = [(0_i64, 0_i64); 3];
        for (category, count, started) in self.active_calls.values() {
            let Some(at) = SURFACED.iter().position(|(surfaced, _)| surfaced == category) else { continue };
            totals[at].0 += (*count).max(1);
            if *started > 0 && (totals[at].1 == 0 || *started < totals[at].1) {
                totals[at].1 = *started;
            }
        }
        let next = totals
            .iter()
            .any(|(count, _)| *count > 0)
            .then(|| totals.iter().map(|(count, started)| format!("{count}:{started}")).collect::<Vec<_>>().join(":"));
        if next == self.projected.sections.runtime.as_ref().and_then(|runtime| runtime.active_tool_summary.clone()) {
            return;
        }
        let active = next.map(|summary| {
            let mut tools = serde_json::Map::new();
            for ((_, key), (count, started)) in SURFACED.iter().zip(totals) {
                if count > 0 {
                    tools.insert((*key).to_owned(), json!({ "count": count, "startedAt": started }));
                }
            }
            (summary, Value::Object(tools))
        });
        self.accept_view(Change::Section(Section::ActiveTools(active)), Vec::new());
    }

    /// `clearActiveToolSummary`: the turn ended, no call is running (and no early result waits for its card).
    pub(super) fn clear_active_tools(&mut self) {
        self.early_results.clear();
        let held = self.projected.sections.runtime.as_ref().is_some_and(|runtime| runtime.active_tool_summary.is_some() || runtime.active_tools.is_some());
        if self.active_calls.is_empty() && !held {
            return;
        }
        self.active_calls.clear();
        if held {
            self.accept_view(Change::Section(Section::ActiveTools(None)), Vec::new());
        }
    }

    /// A finished thinking row: a display record of the turn, no message of it.
    pub(super) fn show_reasoning(&mut self, turn: &TurnId, id: &str, content: &[String]) {
        self.show_stored(Some(turn), id, json!({ "kind": "reasoning", "id": id, "content": content }));
    }

    /// Emits `item/completed` with `meta.status = Interrupted` and `meta.ext.withdrawn = true` for every
    /// uncommitted provisional `ThreadItem::ToolCall` still live for `turn`, removing it from `live`.
    pub(in crate::session) fn withdraw_live_tool_calls(&mut self, turn: &TurnId) {
        let dead_calls: Vec<ThreadItem> = self
            .projected
            .live
            .iter()
            .filter(|live| {
                live.turn == *turn
                    && matches!(
                        &live.item,
                        ThreadItem::ToolCall { run, .. }
                            if !run.call_id.as_deref().is_some_and(|call_id| self.tool_call_committed_or_in_flight(call_id))
                    )
            })
            .map(|live| live.item.clone())
            .collect();
        for mut item in dead_calls {
            let id = item.id().clone();
            if let ThreadItem::ToolCall { run, meta, .. } = &mut item {
                if let Some(call_id) = run.call_id.as_deref()
                    && !self.tool_call_committed_or_in_flight(call_id)
                {
                    self.provisional_tool_identities.remove(call_id);
                }
                meta.status = Some(easyhub_protocol::ItemStatus::Interrupted);
                meta.ext.insert("withdrawn".into(), Value::Bool(true));
            }
            let note = Note::new("item/completed", &ItemNotificationParams { thread_id: self.id.clone(), turn_id: turn.clone(), item, room_view: None });
            self.accept_view(Change::LiveEnded(id), vec![note]);
        }
    }

    /// A live-only row of the run, before the row `before` when it is in view, else last.
    pub(super) fn show_live(&mut self, turn: TurnId, item: ThreadItem, before: Option<easyhub_core_api::ids::ItemId>) {
        let note = Note::new("item/completed", &ItemNotificationParams { thread_id: self.id.clone(), turn_id: turn, item: item.clone(), room_view: None });
        self.accept_view(Change::Shown { item, before }, vec![note]);
    }

    /// The live display of a user row: the row of a completion the listener showed is durable
    /// but shows no row of its own.
    pub(super) fn row_display(&mut self, role: Option<&str>, body: &Value) -> Display {
        if role != Some("user") {
            return Display::None;
        }
        if let Some(execution) = body.pointer("/meta/execution/id").and_then(Value::as_str)
            && self.suppressed.remove(execution)
        {
            // A card the history no longer holds stands for nothing: the row shows.
            let cut = body.pointer("/meta/transcript/cardCut") == Some(&Value::Bool(true));
            return if cut { Display::None } else { Display::Suppressed };
        }
        // The queue ids a steered row took in: it shows nothing when every one was queued for the
        // model alone.
        let ids: Vec<&str> = body.pointer("/meta/submissionIds").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        let hidden = ids.iter().filter(|id| self.suppressed.remove(**id)).count();
        if !ids.is_empty() && hidden == ids.len() { Display::Suppressed } else { Display::None }
    }

    /// The row of a run's commit. `facts`: the classification migration writes too, read from the
    /// body ([`Self::with_facts`]).
    pub(super) fn item_record(&self, turn: &TurnId, mut item: ItemCommit, facts: RowFacts, op: Option<OpRef>) -> Result<Record, CoreError> {
        let (visible, prompt) = (item.visible && facts.visible && !self.card_stands(&item.body), item.prompt.take().or(facts.prompt));
        Ok(Record::Item(ItemRecord {
            iid: text(item.iid.as_str(), "itemId")?,
            turn: Some(text(turn.as_str(), "turnId")?),
            role: item.role.as_deref().map(|role| text(role, "role")).transpose()?,
            form: Form::Message,
            model: item.model,
            visible,
            archive: None,
            op,
            prompt: prompt.map(Slot::Inline),
            refs: Vec::new().try_into().expect("empty list fits"),
            body: Slot::Inline(item.body),
        }))
    }
}

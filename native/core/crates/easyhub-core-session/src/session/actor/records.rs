//! Record acceptance, header moves and notification folding.

use super::*;

/// A room log's row and its room view leave as one notification: the view rides on the row's `item/completed` as
/// `roomView`; a cleared view is `roomView: null`, distinct from an absent one (unchanged). A view with no row in its
/// pass stays its own notification.
pub(super) fn fold_room_view(notes: &mut Vec<Note>) {
    // Each view goes to the last row before it; of the views one row takes, the last.
    let mut views: Vec<(usize, bytes::Bytes)> = Vec::new();
    let mut folded = vec![false; notes.len()];
    let mut row = None;
    for (at, note) in notes.iter().enumerate() {
        if note.method == "item/completed" {
            row = Some(at);
        }
        if note.method != "thread/roomView/updated" {
            continue;
        }
        let Some(row) = row else { continue };
        let Some(view) = serde_json::from_slice::<Value>(&note.params).ok().and_then(|section| section.get("value").map(super::super::frames::encode)) else {
            continue;
        };
        folded[at] = true;
        match views.last_mut() {
            Some((last, held)) if *last == row => *held = view,
            _ => views.push((row, view)),
        }
    }
    for (row, view) in views {
        notes[row].with_room_view(&view);
    }
    let mut at = 0;
    notes.retain(|_| {
        at += 1;
        !folded[at - 1]
    });
}

pub(super) fn archives_rows(change: &Change, ordinal: Option<u64>) -> bool {
    if ordinal.is_none() {
        return false;
    }
    let Change::Record { record, .. } = change else { return false };
    let Record::Compacted(compacted) = &**record else { return false };
    compacted.dropped.is_some() || compacted.dropped_count != Some(0)
}

/// Where a completion's stored row names the card that stands for it.
pub(super) const CARD_ID: &str = "/meta/transcript/cardId";

/// `item/completed` of an item a history row shows.
pub(super) fn item_completed(thread: &ThreadId, row: &ItemRecord, item: &ThreadItem) -> Note {
    Note::new(
        "item/completed",
        &ItemNotificationParams {
            thread_id: thread.clone(),
            turn_id: TurnId::from(row.turn.as_ref().map_or("", |turn| turn.as_str())),
            item: item.clone(),
            room_view: None,
        },
    )
}

/// The execution of a queued completion whose copy shows no row of its own.
pub(super) fn suppressed_execution(entry: &Value) -> Option<String> {
    if entry.get("suppressDisplay") != Some(&Value::Bool(true)) {
        return None;
    }
    entry.pointer("/execution/id").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_owned)
}

/// Which parts of the session's route state a record's header change moves.
pub(super) struct HeaderMoves {
    pub(super) window: bool,
    pub(super) held: bool,
    pub(super) todo: bool,
    pub(super) cwd: bool,
    pub(super) route: bool,
    pub(super) choice: bool,
    /// The record's Project move or its failure: the workspace the state shows carries them.
    pub(super) project_move: bool,
}

impl HeaderMoves {
    pub(super) fn of(record: &Record, header: &easyhub_store::schema::record::Header) -> Self {
        let moved = |keys: &[&str]| match record {
            Record::Meta(MetaRecord { change: Slot::Inline(change), .. }) => keys.iter().any(|key| {
                change.set.get(*key).is_some_and(|value| header.get(*key) != Some(value))
                    || (change.unset.iter().any(|unset| unset.as_str() == *key) && header.contains_key(*key))
            }),
            _ => false,
        };
        let held = moved(&["pendingRoute"]);
        let cwd = moved(&["cwd"]);
        Self {
            window: moved(&WINDOW_KEYS),
            held,
            todo: moved(&["todo"]),
            cwd,
            route: moved(&["provider", "model", "effort", "autoEffort", "effortAuto", "fast", "modelParameters", "selectedContextWindow"]) || cwd || held,
            choice: moved(&["contextPercent", "contextTokens"]),
            project_move: moved(&[super::super::thread_settings::PENDING_PROJECT_MOVE, super::super::thread_settings::PROJECT_MOVE_FAILED]),
        }
    }
}

pub(super) fn assistant_record_has_call_id(record: &Record, call_id: &str) -> bool {
    let Record::Item(item) = record else { return false };
    if !item.role.as_ref().is_some_and(|role| role.as_str() == "assistant") {
        return false;
    }
    let Slot::Inline(body) = &item.body else { return false };
    ["toolCalls", "tool_calls"].into_iter().any(|key| {
        body.get(key).and_then(Value::as_array).is_some_and(|calls| calls.iter().any(|call| call.get("id").and_then(Value::as_str) == Some(call_id)))
    })
}

impl SessionActor {
    // ───────────── accept, encode, hand off, release ─────────────

    /// Applies `change` to the projected state and appends it to the outbox; a durable record
    /// goes to cpu-interactive for its encode.
    pub(super) fn accept_record(&mut self, record: Record, class: Class, display: Display, notes: Vec<Note>, effects: Vec<Effect>) {
        self.accept_record_entry(record, class, display, notes, effects);
    }

    /// [`Self::accept_record`], answering the outbox entry the record took, for a view that stands on it
    /// ([`Self::accept_view_after`]).
    pub(super) fn accept_record_entry(&mut self, record: Record, class: Class, display: Display, notes: Vec<Note>, effects: Vec<Effect>) -> u64 {
        self.accept_record_with_final(record, class, display, notes, effects, false)
    }

    pub(super) fn accept_record_with_final(
        &mut self,
        record: Record,
        class: Class,
        display: Display,
        notes: Vec<Note>,
        effects: Vec<Effect>,
        turn_final: bool,
    ) -> u64 {
        let record = Arc::new(record);
        // Rows leave the model context with a compaction or a rewind; a call enters it with the assistant row that makes it.
        let rows_leave = matches!(&*record, Record::Compacted(_) | Record::Rewind(_));
        if let Record::Item(item) = &*record
            && item.role.as_ref().is_some_and(|role| role.as_str() == "assistant")
            && let Slot::Inline(body) = &item.body
            && body.get("toolCalls").and_then(Value::as_array).is_some_and(|calls| !calls.is_empty())
        {
            self.calls_entered = true;
        }
        if let Record::Item(item) = &*record
            && item.model
            && item.form == Form::Message
            && item.role.as_ref().is_some_and(|role| role.as_str() == "user")
            && match &item.body {
                Slot::Inline(body) => super::super::route_session::has_user_conversation(std::slice::from_ref(body)),
                Slot::Blob(_) => true,
            }
        {
            self.conversation_rows += 1;
        }
        let shown = !matches!(display, Display::Suppressed);
        let moves = HeaderMoves::of(&record, &self.projected.header);
        let window_before = (self.projected.header.get("contextWindow").cloned(), self.projected.header.get("rawContextWindow").cloned());
        let change = Change::Record { record: record.clone(), display };
        let queue_len_before = self.projected.queue.len();
        self.projected.apply(&change, None);
        if self.projected.queue.len() != queue_len_before
            || matches!(&*record, Record::Queue(_) | Record::WorkStop(_))
            || self.projected.header.get("pendingRoute").is_some_and(Value::is_object)
        {
            self.sync_wake_pending();
        }
        if moves.cwd {
            self.follow_head();
        }
        let entry = self.outbox.push(Some((record.clone(), class)), change, notes, effects);
        if self.outbox.has_unsaved() || self.outbox.awaits_retry() {
            self.retry_due = true;
        }
        self.submit_encode(entry, record, shown, turn_final);
        self.follow_header_moves(entry, &moves, &window_before);
        self.receipts_due();
        if rows_leave {
            self.calls_left(class);
        }
        entry
    }

    /// Rows of another session are copied into this one (a fork, an inherited conversation, a kept copy), and their calls
    /// keep the ids they entered that session under, the highest at the count `epoch`. This session counts no lower from
    /// here on, whatever its own header carried, so a call that enters it after those rows left its context equals none
    /// of them. `Some`: the count to store with the rows, when the header keeps a lower one.
    pub(super) fn calls_copied(&mut self, epoch: u64) -> Option<u64> {
        let held = self.projected.header.get(easyhub_protocol::tool_call_ids::CALL_EPOCH_KEY).and_then(Value::as_u64).unwrap_or(0);
        let count = self.call_epoch.fetch_max(epoch, SeqCst).max(epoch);
        (count > held).then_some(count)
    }

    /// Rows left the model context, the calls among them: the header keeps a count no lower than the one any of them
    /// entered at, so a call that enters after the next start is told apart from them as one that enters now is. The
    /// count moves when a call may have entered at the one kept, and to what a run told ([`RunPort::call_epoch`]).
    pub(super) fn calls_left(&mut self, class: Class) {
        use easyhub_protocol::tool_call_ids::CALL_EPOCH_KEY;
        let epoch = if std::mem::take(&mut self.calls_entered) { self.call_epoch.fetch_add(1, SeqCst) + 1 } else { self.call_epoch.load(SeqCst) };
        if self.projected.header.get(CALL_EPOCH_KEY).and_then(Value::as_u64).unwrap_or(0) >= epoch {
            return;
        }
        let mut set = serde_json::Map::new();
        set.insert(CALL_EPOCH_KEY.into(), json!(epoch));
        let meta = Record::Meta(MetaRecord { op: None, change: Slot::Inline(HeaderChange { set, ..Default::default() }) });
        self.accept_record(meta, class, Display::None, Vec::new(), Vec::new());
    }

    pub(super) fn follow_header_moves(&mut self, entry: u64, moves: &HeaderMoves, window_before: &(Option<Value>, Option<Value>)) {
        if moves.window && (self.projected.header.get("contextWindow").cloned(), self.projected.header.get("rawContextWindow").cloned()) != *window_before {
            self.held_display = None;
        }
        let figures = match self.route_status.take().filter(|_| moves.window) {
            Some(Some((pass, status))) => {
                self.apply_measurement(pass, &status);
                Some(self.display_figures(&status))
            }
            Some(None) => Some(self.unread_figures(window_before)),
            None => None,
        };
        if moves.window || moves.held || moves.choice {
            let context = figures.clone().unwrap_or_default();
            self.accept_view_after(Some(entry), Change::Section(Section::Context(context)), Vec::new(), Vec::new());
        }
        if moves.route {
            let route = self.deps.compaction.route_config(&self.projected.header);
            self.accept_view_after(Some(entry), Change::Section(Section::Route(route)), Vec::new(), Vec::new());
        }
        if moves.window {
            if figures.is_none() {
                self.read_context_display();
            }
            if let Some(agents) = self.agents_with_scope() {
                self.accept_view_after(Some(entry), Change::Section(Section::Agents(agents)), Vec::new(), Vec::new());
            }
            self.read_agent_status(false);
        }
        // The workspace is shown again behind the record that moved the Project move: it shows the move only once that record
        // is released, and nothing when its save fails.
        if moves.project_move {
            let workspace = self.projected.sections.workspace.clone();
            self.accept_view_after(Some(entry), Change::Section(Section::Workspace(workspace)), Vec::new(), Vec::new());
        }
        if moves.todo {
            let todo = easyhub_core_ports::ports::todo_list::snapshot_of(&self.projected.header);
            if self.projected.sections.todo != todo {
                self.accept_view_after(Some(entry), Change::Section(Section::Todo(todo)), Vec::new(), Vec::new());
            }
        }
    }

    /// A header change the run's usage reports make, as one meta record; nothing when it changes nothing.
    pub(super) fn accept_header(&mut self, change: Option<HeaderChange>) {
        // What waits for the debounce is older: it is written first, so this change is not overwritten by it.
        self.save_usage();
        if let Some(change) = change {
            let meta = Record::Meta(MetaRecord { op: None, change: Slot::Inline(change) });
            self.accept_record(meta, Class::Normal, Display::None, Vec::new(), Vec::new());
        }
    }

    pub(super) fn defer_header(&mut self, change: Option<HeaderChange>) {
        let Some(change) = change else { return };
        let meta = Arc::new(Record::Meta(MetaRecord { op: None, change: Slot::Inline(change.clone()) }));
        self.projected.apply(&Change::Record { record: meta, display: Display::None }, None);
        let unsaved = self.usage_unsaved.get_or_insert_with(HeaderChange::default);
        for key in change.unset {
            unsaved.set.shift_remove(&key);
            if !unsaved.unset.contains(&key) {
                unsaved.unset.push(key);
            }
        }
        for (key, value) in change.set {
            unsaved.unset.retain(|unset| unset != &key);
            unsaved.set.insert(key, value);
        }
        self.publish_live_header();
        if !self.usage_save_armed {
            self.usage_save_armed = true;
            let jobs = self.jobs_tx.clone();
            let due = self.deps.clock.sleep(USAGE_SAVE_DEBOUNCE);
            drop(tokio::spawn(async move {
                due.await;
                let _ = jobs.send(JobDone::UsageSaveDue);
            }));
        }
    }

    /// Writes the usage books still waiting for their debounce.
    pub(super) fn save_usage(&mut self) {
        self.usage_save_armed = false;
        if let Some(change) = self.usage_unsaved.take() {
            let meta = Record::Meta(MetaRecord { op: None, change: Slot::Inline(change) });
            self.accept_record(meta, Class::Normal, Display::None, Vec::new(), Vec::new());
        }
    }

    /// The live header: the stored one with the usage books still waiting for their write.
    pub(super) fn publish_live_header(&self) {
        // With no book waiting the live header is the stored one: the cell holds the state's allocation, not a copy of it.
        let Some(unsaved) = &self.usage_unsaved else {
            return self.cell.header.store(self.acked.header.clone());
        };
        let mut header = Header::clone(&self.acked.header);
        for key in &unsaved.unset {
            header.shift_remove(key);
        }
        for (key, value) in &unsaved.set {
            header.insert(key.clone(), value.clone());
        }
        self.cell.header.store(Arc::new(header));
    }

    /// A view-only change, released in order with the records around it.
    pub(super) fn accept_view(&mut self, change: Change, notes: Vec<Note>) {
        self.accept_view_with(change, notes, Vec::new());
    }

    /// [`Self::accept_view`], with `effects` that run when the change is released.
    pub(super) fn accept_view_with(&mut self, change: Change, notes: Vec<Note>, effects: Vec<Effect>) {
        self.accept_view_after(None, change, notes, effects);
    }

    pub(super) fn tool_call_committed_or_in_flight(&self, call_id: &str) -> bool {
        self.committed_tool_calls.contains_key(call_id) || self.outbox.records().any(|record| assistant_record_has_call_id(record, call_id))
    }

    /// [`Self::accept_view_with`] for a view that stands on the record `needs` accepted before it: it is released
    /// after that record and dropped, failed, with it when the record cannot be encoded. A workspace carries the header's
    /// Project move as each state holds it: the projected header's here, the released header's when it is released
    /// ([`Self::release`]).
    pub(super) fn accept_view_after(&mut self, needs: Option<u64>, change: Change, mut notes: Vec<Note>, effects: Vec<Effect>) {
        let change = match change {
            Change::Section(Section::Workspace(workspace)) => {
                Change::Section(Section::Workspace(super::super::thread_settings::with_project_move(workspace, &self.projected.header)))
            }
            Change::ItemStarted { turn, mut item } => {
                if let ThreadItem::ToolCall { id, run, meta, .. } = &mut item {
                    if let Some(call_id) = run.call_id.as_deref()
                        && (self.tool_call_committed_or_in_flight(call_id)
                            || self
                                .projected
                                .window
                                .iter()
                                .any(|row| matches!(&*row.item, ThreadItem::ToolCall { run, .. } if run.call_id.as_deref() == Some(call_id)))
                            || self
                                .acked
                                .window
                                .iter()
                                .any(|row| matches!(&*row.item, ThreadItem::ToolCall { run, .. } if run.call_id.as_deref() == Some(call_id))))
                    {
                        return;
                    }
                    let mut replaced_call_id: Option<String> = None;
                    let existing = self
                        .projected
                        .live
                        .iter()
                        .find_map(|live| match &live.item {
                            ThreadItem::ToolCall { id: live_id, run: live_run, meta: live_meta, .. } if live_id == id => {
                                if live_run.call_id != run.call_id {
                                    replaced_call_id = live_run.call_id.clone();
                                }
                                Some((live_run.started_at, live_meta.at))
                            }
                            _ => None,
                        })
                        .or_else(|| {
                            run.call_id.as_deref().and_then(|cid| self.provisional_tool_identities.get(cid)).map(|identity| (identity.started_at, identity.at))
                        });
                    if let Some(old_call_id) = replaced_call_id {
                        self.provisional_tool_identities.remove(&old_call_id);
                    }
                    let now = self.deps.clock.now_ms();
                    run.live = Some(true);
                    run.completed_count = Some(0);
                    run.started_at = existing.and_then(|(started, _)| started).or(run.started_at).or(Some(now));
                    meta.at = existing.and_then(|(_, at)| at).or(meta.at).or(Some(now));
                    meta.turn_id.get_or_insert_with(|| turn.clone());
                    meta.ext.insert("provisional".into(), Value::Bool(true));
                    if let Some(call_id) = run.call_id.as_deref() {
                        self.provisional_tool_identities
                            .insert(call_id.to_owned(), ProvisionalToolIdentity { item_id: id.clone(), started_at: run.started_at, at: meta.at });
                    }
                    for note in &mut notes {
                        if note.method == "item/started" {
                            *note = Note::new(
                                "item/started",
                                &ItemNotificationParams { thread_id: self.id.clone(), turn_id: turn.clone(), item: item.clone(), room_view: None },
                            );
                        }
                    }
                }
                Change::ItemStarted { turn, item }
            }
            change => change,
        };
        self.projected.apply(&change, None);
        match needs {
            Some(needs) => self.outbox.push_after(needs, change, notes, effects),
            None => self.outbox.push(None, change, notes, effects),
        };
    }

    /// Where the turn of `row` stores its end: its `started` record's mark, which the turn whose input row is accepted
    /// ahead of that record has already.
    pub(super) fn end_form(&self, row: &ItemRecord) -> Option<TurnEndForm> {
        let turn = row.turn.as_ref()?.as_str();
        let starting = || self.starting_end.as_ref().filter(|(starting, _)| starting.as_str() == turn).map(|(_, end)| *end);
        self.projected.turn_ends.get(turn).copied().or_else(starting)
    }

    /// `shown`: whether the record's items show live (a suppressed row shows none).
    pub(super) fn submit_encode(&mut self, entry: u64, record: Arc<Record>, shown: bool, turn_final: bool) {
        let deps = self.deps.clone();
        let jobs = self.jobs_tx.clone();
        let thread = self.id.clone();
        // The open turn's `completionVerb`, which its live rows carry.
        let verb = self.run.as_ref().map(|slot| slot.verb);
        // What recovery commits of a crashed turn shows as a reopened history shows it, not as a live turn; so does a
        // display record, which is the row it shows.
        let live = !self.recovering && !matches!(&*record, Record::Item(row) if row.form == Form::Display);
        let turn = self.run.as_ref().map(|slot| slot.transcript.clone());
        let abort_ended = Arc::clone(&self.abort_ended);
        let at = self.deps.clock.now_ms();
        // A reply the history does not stamp shows at the time its row first showed (`streamingTail.at`), else now.
        let reply_at = self.run.as_mut().and_then(|slot| slot.live.tail_at(at)).unwrap_or(at);
        let end = match &*record {
            Record::Item(row) => self.end_form(row),
            _ => None,
        };
        let mut provisional_calls = std::collections::HashMap::new();
        if let Record::Item(row) = &*record
            && row.role.as_ref().is_some_and(|role| role.as_str() == "assistant")
            && let easyhub_store::schema::blob::Slot::Inline(body) = &row.body
        {
            for key in ["toolCalls", "tool_calls"] {
                if let Some(calls) = body.get(key).and_then(Value::as_array) {
                    for call_id in calls.iter().filter_map(|call| call.get("id").and_then(Value::as_str)).filter(|id| !id.is_empty()) {
                        if let Some(identity) = self.provisional_tool_identities.get(call_id) {
                            provisional_calls.insert(call_id.to_owned(), identity.clone());
                        } else if live
                            && let Some(identity) = self.projected.live.iter().find_map(|live_item| match &live_item.item {
                                ThreadItem::ToolCall { id, run, meta, .. } if run.result.is_none() && run.call_id.as_deref() == Some(call_id) => {
                                    Some(ProvisionalToolIdentity { item_id: id.clone(), started_at: run.started_at, at: meta.at })
                                }
                                _ => None,
                            })
                        {
                            provisional_calls.insert(call_id.to_owned(), identity);
                        }
                    }
                }
            }
        }
        // A full cpu lane is waited out: the record is a row of the thread, never dropped for a busy lane.
        let encode = move |lane: &easyhub_rt::InLane<easyhub_rt::CpuInteractive>| {
            // The log holds the record as the sensitive projection stores it; the live rows show it as committed.
            let stored = deps.sensitive.stored(&thread, &record);
            let result = deps.codec.encode(lane, stored.as_ref().unwrap_or(&record)).map(|encoded| {
                let Record::Item(row) = &*record else {
                    return (encoded, Vec::new(), Vec::new());
                };
                // The record's unit: its rows as a page of the log reads them, from this commit and no later read.
                let mut unit: Vec<ThreadItem> = match stored.as_ref().unwrap_or(&record) {
                    Record::Item(logged) if logged.visible => deps.transcript.rows_as(lane, logged, end).into_iter().map(|(item, _)| item).collect(),
                    _ => Vec::new(),
                };
                if !provisional_calls.is_empty() {
                    for item in &mut unit {
                        if let ThreadItem::ToolCall { id, run, meta, .. } = item
                            && let Some(identity) = run.call_id.as_deref().and_then(|cid| provisional_calls.get(cid))
                        {
                            *id = identity.item_id.clone();
                            if identity.started_at.is_some() {
                                run.started_at = identity.started_at;
                            }
                            if identity.at.is_some() {
                                meta.at = identity.at;
                            }
                        }
                    }
                }
                if live
                    && turn_final
                    && let Some(ThreadItem::AgentMessage { meta, .. }) = unit.iter_mut().rev().find(|item| matches!(item, ThreadItem::AgentMessage { .. }))
                {
                    meta.ext.insert("turnFinal".into(), json!(true));
                }
                if !shown {
                    return (encoded, Vec::new(), unit);
                }
                // A turn's end is written once, when the turn closes ([`Self::close_done`], [`Self::close_failed`]): a
                // message a running turn commits shows none, whatever completion it carries (its own, an earlier
                // attempt's, a marker's) and however its turn stores its end. A sealed reply recovery commits has no
                // close: its end shows as history shows it.
                let mut shown: Vec<Shown> = deps
                    .transcript
                    .items_as(lane, row, end)
                    .into_iter()
                    // A row of no turn (an heir's carried conversation) has no close: its end shows as history shows it.
                    .filter(|shown| !live || row.turn.is_none() || !matches!(shown, Shown::Item(ThreadItem::TurnEnd { .. })))
                    .map(|shown| {
                        if !live {
                            return shown;
                        }
                        let (attempt, raw) = match &row.body {
                            easyhub_store::schema::blob::Slot::Inline(body) => {
                                (body.pointer("/meta/transcript/attemptId").and_then(Value::as_str), body.get("content").and_then(Value::as_str))
                            }
                            _ => (None, None),
                        };
                        let live = |item| super::super::live_end::live_form(item, attempt, verb, turn.as_ref(), raw, reply_at);
                        match shown {
                            Shown::Item(item) => {
                                let mut item = live(item);
                                if let ThreadItem::ToolCall { id, run, meta, .. } = &mut item
                                    && run.result.is_none()
                                    && let Some(identity) = run.call_id.as_deref().and_then(|cid| provisional_calls.get(cid))
                                {
                                    *id = identity.item_id.clone();
                                    if identity.started_at.is_some() {
                                        run.started_at = identity.started_at;
                                    }
                                    if identity.at.is_some() {
                                        meta.at = identity.at;
                                    }
                                }
                                Shown::Item(item)
                            }
                            Shown::Update(item) => Shown::Update(super::super::live_end::live_result(live(item), at, &abort_ended)),
                        }
                    })
                    .collect();
                if live
                    && turn_final
                    && let Some(Shown::Item(ThreadItem::AgentMessage { meta, .. })) =
                        shown.iter_mut().rev().find(|item| matches!(item, Shown::Item(ThreadItem::AgentMessage { .. })))
                {
                    meta.ext.insert("turnFinal".into(), json!(true));
                }
                (encoded, shown, unit)
            });
            result.map(|(encoded, shown, unit)| (encoded, shown, stored, unit))
        };
        // Never cancelled: the record is the actor's to commit whatever becomes of its turn.
        easyhub_core_base::support::lane_job(self.deps.lanes.cpu, "record-encode", &CancellationToken::new(), encode, move |result| {
            let _ = jobs.send(JobDone::Encoded { id: entry, result: result.and_then(|encoded| encoded).map(Box::new) });
        });
    }

    pub(super) fn rebuild_projected(&mut self) {
        let mut projected = self.acked.clone();
        for change in self.outbox.changes() {
            projected.apply(change, None);
        }
        projected.sections.workspace = super::super::thread_settings::with_project_move(projected.sections.workspace.take(), &projected.header);
        self.projected = projected;
    }
}

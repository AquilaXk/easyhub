//! Streaming reply state (`Reply`), update handling, tool cards, permissions, and turn close for [`super::run`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use easyhub_agent::handed::Judged;
use easyhub_core_api::domain::approval::{ApprovalAsk, ApprovalKind};
use easyhub_core_api::domain::provider::{ToolCall, UsdTicks};
use easyhub_core_review::turn_review::line_diff::LineDiffer;
use easyhub_core_run::run_host::progress::{RunProgress, StreamKind};
use easyhub_core_session::session::run::{RunError, new_item_id};
use easyhub_protocol::{ApprovalRemember, ApprovalResolution, ItemId, ItemMeta, MaybeBlob, ThreadItem, ToolCallId};
use easyhub_rt::TaskClass;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::launch::{Draft, LaunchedResult, ModelTime, chosen_option, cost_of, options_of, outcome, rejection};
use super::{TurnContext, WithheldToolResult};
use crate::rows::{self, AgentTool, Picture};
use crate::runs::ShownImage;
use crate::session::{AgentSession, Background, ContextUse};
use crate::surface::{CallMark, TurnSurface, TurnUsage};

pub(super) struct Call {
    /// The call's id in the turn's rows.
    pub(super) id: String,
    pub(super) tool: AgentTool,
    /// Its tool row is committed.
    pub(super) closed: bool,
    /// Its assistant card was opened as a `media` tool call.
    pub(super) opened_as_media: bool,
}

/// State of mid-turn compaction when a live `usage_update` reaches EasyHub's trigger.
#[derive(Clone, Copy, Debug)]
pub(super) enum MidTurnCompact {
    /// Context crossed the trigger while quiet; wait to see whether the agent finishes (`Incoming::Response`) or starts new work.
    Armed { due: crate::runs::Due, effective_window: u64 },
    /// Work was open when the trigger was crossed, or new work began after arming; roll over at the next provably quiet point.
    Trigger { due: crate::runs::Due, effective_window: u64 },
    /// Quiet point reached: `session/cancel` was sent and the loop is observing updates until the agent answers the prompt.
    Cancelling { due: crate::runs::Due, effective_window: u64 },
}

#[derive(Clone, Copy)]
pub(super) enum TextClose {
    Plain,
    FinalOrDefer,
}

pub(super) struct Reply<'a> {
    pub(super) session: &'a Arc<AgentSession>,
    pub(super) surface: Arc<dyn TurnSurface>,
    pub(super) context: &'a TurnContext,
    pub(super) replying: bool,
    pub(super) cwd: String,
    /// How many times calls have left the session's model context, as the session counted at the turn's start.
    pub(super) epoch: u64,
    pub(super) text: Option<(ItemId, String)>,
    /// White space the agent sent before any text of an item: it opens none.
    pub(super) blank: String,
    pub(super) reasoning: Option<(ItemId, String)>,
    /// The turn's calls by the agent's id of each.
    pub(super) calls: HashMap<String, Call>,
    /// The agent's call ids in the order it made them.
    pub(super) order: Vec<String>,
    /// Results shown here of calls an earlier turn made.
    pub(super) late: u64,
    pub(super) last_text: String,
    /// The step the spinner was last told of.
    pub(super) marked: Option<CallMark>,
    pub(super) model_time: ModelTime,
    pub(super) plans: u64,
    /// Calls of EasyHub tools the agent made through the session's server.
    pub(super) handed: u64,
    /// How many of those run now, and their tasks.
    pub(super) running: usize,
    /// How many of those are the writes of the agent's plans.
    pub(super) planning: usize,
    pub(super) launches: Vec<tokio::task::JoinHandle<()>>,
    /// Where a call of a EasyHub tool tells the turn it ended, with its result row and answer.
    pub(super) launched: tokio::sync::mpsc::UnboundedSender<LaunchedResult>,
    /// Ends the calls of EasyHub tools still running where they are: the turn's cancel, or its end on a failure.
    pub(super) stop: CancellationToken,
    /// Lets the calls of EasyHub tools still running go on as background tasks: the turn ends without them.
    pub(super) release: CancellationToken,
    /// Pictures the agent's messages showed.
    pub(super) pictures: u64,
    /// The cards of the pictures the turn showed.
    pub(super) shown: HashSet<String>,
    /// The agent's ids of its own reports of those calls: EasyHub shows each as its tool's call, once.
    pub(super) reports: HashSet<String>,
    /// The names of the tools the session's server lists, as last read in this turn.
    pub(super) listed: Option<Vec<String>>,
    /// The `tools/list` digest observed when `listed` was populated.
    pub(super) tools_digest: Option<String>,
    /// Everything the agent said in the turn.
    pub(super) said: String,
    pub(super) differ: LineDiffer,
    /// The latest unreported context report actually observed and surfaced by this turn, with its report count.
    pub(super) seen_context: Option<(u64, ContextUse)>,
    /// The window the session was last told the agent holds its context in.
    pub(super) window: Option<u64>,
    /// The occupancy the session was last told the agent's context holds.
    pub(super) occupancy: Option<u64>,
    /// The estimated tokens of the tool answers handed to the agent since that occupancy was told: what its next
    /// request holds beyond the reading.
    pub(super) appended: u64,
    /// Per-step context tracker accumulating unmetered tool step tokens between live `usage_update` readings.
    pub(super) step_context: crate::guards::StepContextTracker,
    /// Mid-turn compaction state once the agent's context, as read or as its next request is estimated, reaches EasyHub's trigger.
    pub(super) mid_turn_compact: Option<MidTurnCompact>,
    /// Whether this segment has already observed a live `usage_update` with `used > 0`.
    pub(super) saw_live_usage: bool,
    /// Set when a fresh post-rollover session's first live `usage_update` is already at or over the trigger.
    pub(super) mid_turn_disabled: bool,
    /// Completed EasyHub tool results committed locally and withheld with a compaction refusal.
    pub(super) withheld_tool_results: Vec<WithheldToolResult>,
    /// The cost the agent reported in `usage_update` during this turn.
    pub(super) cost: Option<UsdTicks>,
    /// Chunk-safe buffer holding potential failure/quota notices across split stream chunks before emitting to the user.
    pub(super) notice_buf: crate::fallback::QuotaNoticeBuffer,
    pub(super) draft: Draft,
}

impl Reply<'_> {
    pub(super) fn agent(&self) -> &str {
        &self.session.preset.id
    }

    /// What the cards of the agent's own tools' calls are named after.
    fn cards(&self) -> &str {
        &self.session.preset.tool_prefix
    }

    fn meta(&self) -> ItemMeta {
        ItemMeta { turn_id: Some(self.context.turn.clone()), ..ItemMeta::default() }
    }

    /// Tells the spinner the step the turn is at, once per change: it reads as a turn of the loop does. A surface that
    /// is gone has no spinner to tell.
    pub(super) async fn mark(&mut self, mark: CallMark) {
        self.model_time.mark(mark, (self.context.now_ms)());
        self.show_mark(mark).await;
    }

    /// Tells the spinner the step the turn is at, once per change, with no change to the agent's time.
    pub(super) async fn show_mark(&mut self, mark: CallMark) {
        if self.marked != Some(mark) {
            self.marked = Some(mark);
            let _ = self.surface.call_mark(mark).await;
        }
    }

    /// The step after a call ended: another call still runs, or the calls are over and the agent goes on.
    pub(super) async fn mark_after_call(&mut self) {
        let running = self.calls_open();
        self.mark(if running { CallMark::ToolCall } else { CallMark::ToolPhaseCompleted }).await;
    }

    /// A call the agent waits on has not been answered yet: one of a EasyHub tool still runs, or one of its own is open. The
    /// writes of its plans are none: it waits on no answer to a plan.
    pub(super) fn calls_open(&self) -> bool {
        self.running > self.planning || self.calls.values().any(|call| !call.closed)
    }

    /// Calls of EasyHub tools run: the spinner shows them running, or waiting on the user for as long as the session's
    /// `progress` counts an approval wait. Where the only one is a plan's write, the agent waits on none of them: they
    /// are shown, and its time goes on.
    pub(super) async fn calls_progress(&mut self, progress: Option<&watch::Receiver<RunProgress>>) {
        let now = (self.context.now_ms)();
        let waiting = progress.is_some_and(|progress| progress.borrow().snapshot(now).is_some_and(|snapshot| snapshot.awaiting_user));
        let mark = if waiting { CallMark::ToolApproval } else { CallMark::ToolCall };
        if self.calls_open() {
            self.mark(mark).await;
        } else {
            self.show_mark(mark).await;
        }
    }

    /// Waits for `work` of the session's own pipeline on a call. The spinner shows the call running, and waiting on
    /// the user for as long as the pipeline holds an approval open (the session's progress counts that wait).
    async fn piped<T>(&mut self, work: impl std::future::Future<Output = T>) -> T {
        self.mark(CallMark::ToolCall).await;
        let mut progress = self.context.progress.as_ref().map(watch::Sender::subscribe);
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                outcome = &mut work => break outcome,
                Some(Ok(())) = async { Some(progress.as_mut()?.changed().await) } => {
                    let now = (self.context.now_ms)();
                    let waiting = progress.as_ref().is_some_and(|progress| progress.borrow().snapshot(now).is_some_and(|snapshot| snapshot.awaiting_user));
                    self.mark(if waiting { CallMark::ToolApproval } else { CallMark::ToolCall }).await;
                }
            }
        }
    }

    /// The agent reported its context or cost: the window it names is the session's, and any reported cost is kept. `report` is
    /// the reading as the session routed it; a null `update` is a report owed from before the turn. The reading is the turn's to
    /// acknowledge ([`Self::acknowledge`]) once the surface took what it changed.
    pub(super) async fn context_reported(&mut self, update: &Value, report: Option<(u64, ContextUse)>, is_live: bool) -> Result<(), RunError> {
        let cost_changed = match cost_of(update) {
            Some(cost) => {
                let changed = self.cost != Some(cost);
                self.cost = Some(cost);
                changed
            }
            None => false,
        };
        if let Some((count, mut context)) = report {
            let active_model = self.session.models().current;
            context.size = self.session.preset.quirks.effective_context_window_for(&self.context.model, active_model.as_deref(), context.size);
            if self.window != Some(context.size) {
                self.window = Some(context.size);
                self.surface.window(context.size, self.context.selected_window).await?;
            }
            let occupancy_changed = self.occupancy != Some(context.used) && context.used > 0;
            if is_live && context.used > 0 {
                // The reading is of a request the agent made with every answer handed to it before.
                self.appended = 0;
            }
            if is_live {
                self.step_context.record_metered(context.used, context.size);
            }
            if occupancy_changed || cost_changed {
                if context.used > 0 {
                    self.occupancy = Some(context.used);
                }
                let usage = TurnUsage {
                    context: Some(context),
                    cost: self.cost,
                    model: self.context.model.clone(),
                    started_at_ms: (self.context.now_ms)(),
                    ..TurnUsage::default()
                };
                self.surface.context_update(usage).await?;
            }
            self.seen_context = Some((count, context));
            let effective = self.context.selected_window.map_or(context.size, |selected| selected.min(context.size));
            let auto_config = (!self.replying)
                .then(|| self.context.mid_turn_compaction.as_ref().and_then(|cfg| (cfg.trigger)(effective).map(|trigger| (trigger, cfg.after_rollover))))
                .flatten();
            if let Some((trigger, after_rollover)) = auto_config {
                if is_live && context.used > 0 {
                    let first_live = !self.saw_live_usage;
                    self.saw_live_usage = true;
                    if first_live && after_rollover && context.used >= trigger {
                        self.mid_turn_disabled = true;
                        if matches!(self.mid_turn_compact, Some(MidTurnCompact::Armed { .. } | MidTurnCompact::Trigger { .. })) {
                            self.mid_turn_compact = None;
                        }
                    }
                }
                if is_live && !self.mid_turn_disabled && context.used >= trigger {
                    let due = crate::runs::Due { used: context.used, trigger };
                    self.mid_turn_compact = Some(match self.mid_turn_compact {
                        Some(MidTurnCompact::Cancelling { .. }) => MidTurnCompact::Cancelling { due, effective_window: effective },
                        Some(MidTurnCompact::Trigger { .. }) => MidTurnCompact::Trigger { due, effective_window: effective },
                        _ if !self.is_quiet() => MidTurnCompact::Trigger { due, effective_window: effective },
                        _ => MidTurnCompact::Armed { due, effective_window: effective },
                    });
                } else if is_live
                    && context.used > 0
                    && context.used < trigger
                    && matches!(self.mid_turn_compact, Some(MidTurnCompact::Armed { .. } | MidTurnCompact::Trigger { .. }))
                {
                    // The agent compacted its own context before the prompt was cancelled: nothing is left to compact.
                    self.mid_turn_compact = None;
                }
            }
        } else if cost_changed {
            let usage = TurnUsage { cost: self.cost, model: self.context.model.clone(), started_at_ms: (self.context.now_ms)(), ..TurnUsage::default() };
            self.surface.context_update(usage).await?;
        }
        Ok(())
    }

    /// Marks the readings of its context this turn handed to its surface as told; each was told after all before it, and those
    /// after the last stay owed to a later turn.
    pub(super) fn acknowledge(&self) {
        if let Some((count, _)) = self.seen_context {
            self.session.mark_context_reported(count);
        }
    }

    /// Tells the turn's owner of a tool result the turn gained.
    pub(super) fn result_told(&self, diff: Option<String>) {
        if let Some(hook) = &self.context.on_tool_result {
            hook(diff);
        }
    }

    pub(super) async fn end_reasoning(&mut self) -> Result<(), RunError> {
        match self.reasoning.take() {
            Some((item, text)) => self.surface.reasoning_completed(item, text).await,
            None => Ok(()),
        }
    }

    pub(super) fn mark_output(&self) {
        if let Some(flag) = &self.context.output_produced {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Commits an assistant row of `text` and the `calls` it makes. The row holds what the progress record held of the
    /// reply, and text it holds is the turn's last word so far.
    pub(super) async fn commit_assistant(
        &mut self,
        surface: &dyn TurnSurface,
        item: ItemId,
        text: &str,
        calls: Vec<(String, String, Value)>,
    ) -> Result<(), RunError> {
        self.mark_output();
        self.draft.message_committed();
        if !text.trim().is_empty() {
            self.last_text = text.to_owned();
            if !calls.is_empty()
                && let Some(transcript) = &self.context.transcript
            {
                transcript.assistant_text(text);
            }
        }
        surface.commit(rows::assistant(item, text, calls)).await
    }

    /// Commits the text shown so far as an assistant row of its own.
    pub(super) async fn end_text(&mut self, surface: &dyn TurnSurface) -> Result<(), RunError> {
        self.blank.clear();
        let Some((item, text)) = self.text.take() else { return Ok(()) };
        self.commit_assistant(surface, item, &text, Vec::new()).await
    }

    /// Closes trailing text at turn end: plain commit on error/cancel/compact/refusal/cut-short, final commit when the
    /// turn ends here, or deferred into `context.defer_final` when an outer loop still decides whether to continue.
    async fn end_text_close(&mut self, surface: &dyn TurnSurface, mode: TextClose) -> Result<(), RunError> {
        self.blank.clear();
        let Some((item, text)) = self.text.take() else { return Ok(()) };
        self.mark_output();
        self.draft.message_committed();
        if !text.trim().is_empty() {
            self.last_text = text.to_owned();
        }
        let commit = rows::assistant(item, &text, Vec::new());
        if matches!(mode, TextClose::FinalOrDefer)
            && let Some(slot) = &self.context.defer_final
        {
            *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(commit);
            return Ok(());
        }
        let res = match mode {
            TextClose::Plain => surface.commit(commit.clone()).await,
            TextClose::FinalOrDefer => surface.commit_final(commit.clone()).await,
        };
        if matches!(res, Err(RunError::Cancelled)) {
            let _ = surface.closing().commit(commit).await;
            return Err(RunError::Cancelled);
        }
        res
    }

    /// Writes the turn's progress record of what it streamed since the last one, when that is due or `now`.
    pub(super) async fn write_draft(&mut self, now: bool) -> Result<(), RunError> {
        if !now && self.draft.due().is_none_or(|due| due > tokio::time::Instant::now()) {
            return Ok(());
        }
        match self.draft.take() {
            Some(body) => self.surface.draft(body).await,
            None => Ok(()),
        }
    }

    /// Shows any buffered non-quota text held back as a possible notice: the agent went on after it, so it is the reply's.
    pub(super) async fn show_held(&mut self) -> Result<(), RunError> {
        let flushed = self.notice_buf.flush_non_quota();
        if !flushed.is_empty() {
            return self.text(&flushed).await;
        }
        Ok(())
    }

    /// An item is opened by the first chunk that shows something, so none is left open with nothing to commit.
    pub(super) async fn text(&mut self, chunk: &str) -> Result<(), RunError> {
        self.said.push_str(chunk);
        if self.text.is_none() && chunk.trim().is_empty() {
            self.blank.push_str(chunk);
            return Ok(());
        }
        self.mark_output();
        self.context.mark(|progress, now| progress.stream_delta(StreamKind::Text, now));
        self.mark(CallMark::Streaming).await;
        self.note_chunk();
        let shown = match &mut self.text {
            Some((_, text)) => {
                text.push_str(chunk);
                chunk.to_owned()
            }
            None => {
                self.end_reasoning().await?;
                let item = new_item_id();
                self.surface
                    .item_started(ThreadItem::AgentMessage {
                        id: item.clone(),
                        text: MaybeBlob::Inline(String::new()),
                        imported_tool_runs: Vec::new(),
                        meta: self.meta(),
                    })
                    .await?;
                let text = std::mem::take(&mut self.blank) + chunk;
                self.text = Some((item, text.clone()));
                text
            }
        };
        self.draft.text.push_str(&shown);
        let (item, _) = self.text.as_ref().expect("the text item is open");
        self.surface.delta(item.clone(), shown).await?;
        self.write_draft(false).await
    }

    /// A chunk of the agent's output or thought arrived; the turn's first is logged, so the log times the wait for it.
    fn note_chunk(&mut self) {
        if self.model_time.chunk() {
            easyhub_rt::turn_trace!("[acp] agent session {} gave the first output of its turn", self.session.session_id);
        }
    }

    async fn thought(&mut self, chunk: &str) -> Result<(), RunError> {
        self.context.mark(|progress, now| progress.stream_delta(StreamKind::Reasoning, now));
        self.mark(CallMark::Streaming).await;
        self.note_chunk();
        let surface = self.surface.clone();
        self.end_text(surface.as_ref()).await?;
        if self.reasoning.is_none() {
            let item = new_item_id();
            self.surface.item_started(ThreadItem::Reasoning { id: item.clone(), summary: Vec::new(), content: Vec::new(), meta: self.meta() }).await?;
            self.reasoning = Some((item, String::new()));
        }
        let (item, text) = self.reasoning.as_mut().expect("the reasoning item was just opened");
        text.push_str(chunk);
        let item = item.clone();
        self.draft.reasoning.push_str(chunk);
        self.surface.reasoning_delta(item, chunk.to_owned()).await?;
        self.write_draft(false).await
    }

    /// The result of a call an earlier turn made, which that turn closed as still running: an item of its own that
    /// names the earlier call, so no call id is in two turns.
    async fn late_result(&mut self, agent_id: &str, mut earlier: Background) -> Result<(), RunError> {
        self.end_reasoning().await?;
        let surface = self.surface.clone();
        self.end_text(surface.as_ref()).await?;
        let id = self.session.call_id(agent_id, self.context.turn.as_str(), self.epoch);
        self.late += 1;
        let (name, arguments) = earlier.tool.late_card(self.cards(), &earlier.id);
        let opened_as_media = name == "media";
        let embed = opened_as_media && earlier.tool.status != "failed";
        let pictures = if embed { earlier.tool.pictures() } else { Vec::new() };
        let prompt_aspect = if embed { earlier.tool.picture_request() } else { (String::new(), None) };
        if embed {
            earlier.tool.drop_pictures();
        }
        self.commit_assistant(surface.as_ref(), new_item_id(), "", vec![(id.clone(), name, arguments)]).await?;
        let mut extra = Vec::new();
        let result_text = if embed && !pictures.is_empty() {
            let (prompt, aspect) = prompt_aspect;
            let mut iter = pictures.into_iter().enumerate();
            let first_kept = match iter.next() {
                Some((n, pic)) => self.keep_picture(pic, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await,
                None => None,
            };
            extra.extend(iter.map(|(n, pic)| (n, pic, prompt.clone(), aspect.clone())));
            match first_kept {
                Some(kept) => rows::picture_result(&kept, &prompt, (&self.session.preset.provider, &self.context.model)),
                None => earlier.tool.result_text(),
            }
        } else {
            earlier.tool.result_text()
        };
        self.commit_result(rows::tool_result(new_item_id(), &id, result_text, earlier.tool.status == "failed", earlier.tool.diff(&self.differ))).await?;
        for (n, pic, prompt, aspect) in extra {
            let _ = self.show_picture(pic, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await?;
        }
        if !embed {
            self.show_pictures_of(agent_id, &earlier.tool).await?;
        }
        Ok(())
    }

    /// The item and text of the assistant row a new call is made under: the text shown before it, settled, or a new item.
    pub(super) async fn text_before_call(&mut self) -> Result<(ItemId, String), RunError> {
        self.end_reasoning().await?;
        self.blank.clear();
        match self.text.take() {
            Some((item, text)) => {
                self.surface.text_settled(item.clone()).await?;
                Ok((item, text))
            }
            None => Ok((new_item_id(), String::new())),
        }
    }

    /// The call's state after `update`; a call first heard of gets its card: the assistant row that makes it,
    /// under the item of the text shown before it. `None` for an update of no call of this turn.
    async fn call(&mut self, update: &Value) -> Result<Option<String>, RunError> {
        let Some(agent_id) = update.get("toolCallId").and_then(Value::as_str).map(str::to_owned) else { return Ok(None) };
        self.context.mark(|progress, now| progress.stream_delta(StreamKind::Tool, now));
        if self.reports.contains(&agent_id) {
            if update.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call") {
                self.arm_mid_turn_trigger();
            }
            return Ok(None);
        }
        if !self.calls.contains_key(&agent_id) && self.is_easyhub_call(update).await {
            self.reports.insert(agent_id);
            self.arm_mid_turn_trigger();
            return Ok(None);
        }
        let was_closed = self.calls.get(&agent_id).is_some_and(|call| call.closed);
        let handled = self.call_card(update).await?;
        if handled.is_some() && !was_closed {
            self.arm_mid_turn_trigger();
        }
        Ok(handled)
    }

    /// [`Self::call`] for a call that is shown as the agent's own, whatever it is a call of.
    async fn call_card(&mut self, update: &Value) -> Result<Option<String>, RunError> {
        let Some(agent_id) = update.get("toolCallId").and_then(Value::as_str).map(str::to_owned) else { return Ok(None) };
        if let Some(call) = self.calls.get_mut(&agent_id) {
            // A call whose result row is stored has a later report that changes its result shown as a result of its own.
            let shown = call.closed.then(|| (call.tool.status.clone(), call.tool.result_text(), call.tool.diff(&self.differ)));
            call.tool.merge(update);
            if let Some(shown) = shown {
                if shown != (call.tool.status.clone(), call.tool.result_text(), call.tool.diff(&self.differ)) {
                    self.result_updated(&agent_id).await?;
                } else {
                    self.show_pictures(&agent_id).await?;
                }
                return Ok(Some(agent_id));
            }
        } else if let Some(ended) = self.session.background_update(&agent_id, update) {
            if ended && let Some(earlier) = self.session.background_shown(&agent_id) {
                self.late_result(&agent_id, earlier).await?;
            }
            return Ok(None);
        } else {
            let mut tool = AgentTool { id: agent_id.clone(), ..AgentTool::default() };
            tool.merge(update);
            let (item, text) = self.text_before_call().await?;
            let id = self.session.call_id(&agent_id, self.context.turn.as_str(), self.epoch);
            let (name, arguments) = tool.card(self.cards());
            let opened_as_media = name == "media";
            self.context.mark(|progress, now| progress.tool_call(Some(&name), now));
            // The call is the turn's once its row is stored, and from then on the turn's end gives it a result: a row
            // the session did not take leaves no call to close, so no result is written for a call that is not there.
            let surface = self.surface.clone();
            self.commit_assistant(surface.as_ref(), item, &text, vec![(id.clone(), name, arguments)]).await?;
            self.mark(CallMark::ToolCall).await;
            self.order.push(agent_id.clone());
            self.calls.insert(agent_id.clone(), Call { id, tool, closed: false, opened_as_media });
        }
        let ended = self.calls.get(&agent_id).is_some_and(|call| !call.closed && call.tool.ended());
        if ended {
            let surface = self.surface.clone();
            self.close_call(surface.as_ref(), &agent_id, None).await?;
            self.show_pictures(&agent_id).await?;
            self.mark_after_call().await;
            // The agent ran the call itself: it holds the call's result as it tells of its end.
            if !self.calls_open() {
                self.model_time.resume((self.context.now_ms)());
            }
        }
        Ok(Some(agent_id))
    }

    /// The result of the call `agent_id` changed after its result row was stored: an item of its own that names the call
    /// shows the new result, as a call has one result row.
    async fn result_updated(&mut self, agent_id: &str) -> Result<(), RunError> {
        self.end_reasoning().await?;
        let surface = self.surface.clone();
        self.end_text(surface.as_ref()).await?;
        let cards = self.cards().to_owned();
        let (earlier, tool, name, arguments, embed, pictures, prompt_aspect) = {
            let Some(call) = self.calls.get_mut(agent_id) else { return Ok(()) };
            let (name, arguments) = call.tool.late_card(&cards, &call.id);
            let embed = name == "media" && call.tool.status != "failed";
            let pictures = if embed { call.tool.pictures() } else { Vec::new() };
            let prompt_aspect = if embed { call.tool.picture_request() } else { (String::new(), None) };
            if embed {
                call.tool.drop_pictures();
            }
            (call.id.clone(), call.tool.clone(), name, arguments, embed, pictures, prompt_aspect)
        };
        self.late += 1;
        let id = format!("{earlier}.update-{}", self.late);
        self.commit_assistant(surface.as_ref(), new_item_id(), "", vec![(id.clone(), name, arguments)]).await?;
        let mut extra = Vec::new();
        let result_text = if embed && !pictures.is_empty() {
            let (prompt, aspect) = prompt_aspect;
            let mut iter = pictures.into_iter().enumerate();
            let first_kept = match iter.next() {
                Some((n, pic)) => self.keep_picture(pic, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await,
                None => None,
            };
            extra.extend(iter.map(|(n, pic)| (n, pic, prompt.clone(), aspect.clone())));
            match first_kept {
                Some(kept) => rows::picture_result(&kept, &prompt, (&self.session.preset.provider, &self.context.model)),
                None => tool.result_text(),
            }
        } else {
            tool.result_text()
        };
        self.commit_result(rows::tool_result(new_item_id(), &id, result_text, tool.status == "failed", tool.diff(&self.differ))).await?;
        for (n, pic, prompt, aspect) in extra {
            let _ = self.show_picture(pic, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await?;
        }
        self.show_pictures(agent_id).await
    }

    /// Keeps the pictures the result of the call `agent_id` shows, each shown as a picture's card; their bytes leave the
    /// call.
    async fn show_pictures(&mut self, agent_id: &str) -> Result<(), RunError> {
        let Some(call) = self.calls.get_mut(agent_id) else { return Ok(()) };
        let tool = call.tool.clone();
        call.tool.drop_pictures();
        self.show_pictures_of(agent_id, &tool).await
    }

    /// [`Self::show_pictures`] of `tool`, the agent's call `agent_id`: each picture's card is named after the call, so
    /// it is the same card whatever report of the call showed it.
    async fn show_pictures_of(&mut self, agent_id: &str, tool: &AgentTool) -> Result<(), RunError> {
        let (prompt, aspect) = tool.picture_request();
        for (n, picture) in tool.pictures().into_iter().enumerate() {
            let _ = self.show_picture(picture, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await?;
        }
        Ok(())
    }

    /// Keeps `picture`, made from `prompt` at `aspect` where the agent says, as EasyHub keeps a picture it made. Returns
    /// `None` if storage is unavailable, the picture cannot be read, or `card` was already kept.
    async fn keep_picture(&mut self, picture: Picture, prompt: &str, aspect: Option<&str>, card: &str) -> Option<crate::runs::KeptImage> {
        let pictures = self.context.pictures.clone()?;
        if self.shown.contains(card) {
            return None;
        }
        let (bytes, mime) = pictures.bytes(picture, &self.session.cwd).await?;
        let options = aspect.map_or_else(|| json!({}), |aspect| json!({ "aspect": aspect }));
        let (lane, model) = (self.session.preset.provider.clone(), self.context.model.clone());
        let shown = ShownImage { bytes, mime, prompt: prompt.to_owned(), options, provider: lane, model };
        let kept = pictures.keep.keep_image(shown).await?;
        self.shown.insert(card.to_owned());
        Some(kept)
    }

    /// Keeps `picture`, made from `prompt` at `aspect` where the agent says, as EasyHub keeps a picture it made, and shows it
    /// as the card of the call `card` of EasyHub's `media` tool that made it. Returns whether a card was shown.
    async fn show_picture(&mut self, picture: Picture, prompt: &str, aspect: Option<&str>, card: &str) -> Result<bool, RunError> {
        let Some(kept) = self.keep_picture(picture, prompt, aspect, card).await else { return Ok(false) };
        self.end_reasoning().await?;
        let surface = self.surface.clone();
        self.end_text(surface.as_ref()).await?;
        let id = self.session.call_id(card, self.context.turn.as_str(), self.epoch);
        let (lane, model) = (self.session.preset.provider.clone(), self.context.model.clone());
        let (name, arguments, result) = rows::picture_card(&kept, prompt, aspect, (&lane, &model));
        self.commit_assistant(surface.as_ref(), new_item_id(), "", vec![(id.clone(), name, arguments)]).await?;
        self.commit_result(rows::tool_result(new_item_id(), &id, result, false, None)).await?;
        Ok(true)
    }

    /// Commits the call's tool row: its own result, or `instead` for a call the turn ends before the agent did.
    async fn close_call(&mut self, surface: &dyn TurnSurface, agent_id: &str, instead: Option<(&str, bool)>) -> Result<(), RunError> {
        let (call_id, embed_media, failed, pictures, prompt_aspect, fallback_text, diff) = {
            let Some(call) = self.calls.get_mut(agent_id) else { return Ok(()) };
            call.closed = true;
            // Embed `picture_result` directly on this call only when its assistant card was opened as `media`;
            // otherwise let `show_pictures` emit a standalone `media` artifact card once.
            let embed_media = instead.is_none() && call.opened_as_media && call.tool.status != "failed";
            let pictures = if embed_media { call.tool.pictures() } else { Vec::new() };
            let prompt_aspect = if embed_media { call.tool.picture_request() } else { (String::new(), None) };
            if embed_media {
                call.tool.drop_pictures();
            }
            let (text, failed) = match instead {
                Some((text, failed)) => (text.to_owned(), failed),
                None => (call.tool.result_text(), call.tool.status == "failed"),
            };
            let diff = call.tool.diff(&self.differ);
            (call.id.clone(), embed_media, failed, pictures, prompt_aspect, text, diff)
        };
        if embed_media && !pictures.is_empty() {
            let (prompt, aspect) = prompt_aspect;
            let mut iter = pictures.into_iter().enumerate();
            let first_kept = match iter.next() {
                Some((n, pic)) => self.keep_picture(pic, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await,
                None => None,
            };
            let result = match first_kept {
                Some(kept) => rows::picture_result(&kept, &prompt, (&self.session.preset.provider, &self.context.model)),
                None => fallback_text,
            };
            let row = rows::tool_result(new_item_id(), &call_id, result, failed, diff.clone());
            self.result_told(diff);
            surface.commit(row).await?;
            for (n, pic) in iter {
                let _ = self.show_picture(pic, &prompt, aspect.as_deref(), &format!("{agent_id}-picture-{}", n + 1)).await?;
            }
            return Ok(());
        }
        let step_tokens = easyhub_js::token_estimate::estimate_tokens(&fallback_text);
        if instead.is_none() && step_tokens > 0 {
            self.step_context.record_unmetered_tokens(step_tokens);
            self.next_request_due(step_tokens);
            self.appended = self.appended.saturating_add(step_tokens);
        }
        let row = rows::tool_result(new_item_id(), &call_id, fallback_text, failed, diff.clone());
        self.result_told(diff);
        surface.commit(row).await
    }

    async fn plan(&mut self, update: &Value) -> Result<(), RunError> {
        self.end_reasoning().await?;
        let surface = self.surface.clone();
        self.end_text(surface.as_ref()).await?;
        self.plans += 1;
        let id = self.session.call_id(&format!("plan-{}", self.plans), self.context.turn.as_str(), self.epoch);
        let (arguments, text) = rows::plan(update);
        let name = crate::mcp::STEP_LIST_TOOL;
        self.commit_assistant(surface.as_ref(), new_item_id(), "", vec![(id.clone(), name.to_owned(), arguments.clone())]).await?;
        // The session has one step list, the one its `todo` tool keeps: where the agent is handed that tool, its own
        // plan is written into the same list by the same call, launched beside the turn's other work so it never
        // stalls the turn loop. A session that hands no tools shows the plan as the call's card only.
        match self.context.calls.clone() {
            Some(calls) if !arguments["items"].as_array().is_none_or(Vec::is_empty) => {
                let call = ToolCall { id: id.clone(), name: name.to_owned(), arguments, native_type: None };
                let gone = self.session.gone().clone();
                let stop = self.stop.clone();
                let ended = self.launched.clone();
                // The plan is the agent's notice, not a call it waits on: its write takes nothing of the agent's time.
                self.running += 1;
                self.planning += 1;
                self.show_mark(CallMark::ToolCall).await;
                self.launches.push(easyhub_rt::spawn(
                    "acp.handed-plan",
                    TaskClass::Work,
                    easyhub_rt::carry_task_locals(async move {
                        let outcome = tokio::select! {
                            biased;
                            outcome = calls.call_by(call, None) => Some(outcome),
                            () = gone.cancelled() => None,
                            () = stop.cancelled() => None,
                        };
                        let row = match outcome {
                            Some(written) => rows::tool_message(new_item_id(), &written.message),
                            None => rows::tool_result(new_item_id(), &id, text, false, None),
                        };
                        let _ = ended.send(LaunchedResult { row, skill_bodies: Vec::new(), committed: None, reply: None });
                    }),
                ));
                Ok(())
            }
            _ => self.commit_result(rows::tool_result(new_item_id(), &id, text, false, None)).await,
        }
    }

    /// A chunk of the agent's message whose `content` is no text: a picture is kept and shown as a picture's card (or a
    /// textual placeholder when storage is unavailable, never raw base64), and other content shows as the text it reads
    /// as ([`rows::block_text`]).
    async fn content_chunk(&mut self, content: Option<&Value>) -> Result<(), RunError> {
        let Some(content) = content.filter(|content| content.get("type").and_then(Value::as_str) != Some("text")) else { return Ok(()) };
        if let Some(picture) = rows::picture(content) {
            self.pictures += 1;
            let card = format!("picture-{}", self.pictures);
            if self.show_picture(picture, "", None, &card).await? {
                return Ok(());
            }
            return match rows::image_fallback_text(content) {
                Some(text) => self.text(&text).await,
                None => Ok(()),
            };
        }
        match rows::block_text(content) {
            Some(text) => self.text(&text).await,
            None => Ok(()),
        }
    }

    pub(super) async fn update(&mut self, update: &Value, report: Option<(u64, ContextUse)>, is_live: bool) -> Result<(), RunError> {
        let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or_default();
        let chunk = || update.pointer("/content/text").and_then(Value::as_str).filter(|text| !text.is_empty());
        if matches!(kind, "agent_thought_chunk" | "tool_call" | "tool_call_update" | "plan") {
            self.show_held().await?;
        }
        match kind {
            "agent_message_chunk" => match chunk() {
                Some(text) => match self.notice_buf.push(&self.session.preset.quirks, text) {
                    crate::fallback::ChunkScan::Emit(safe) => {
                        if !safe.is_empty() {
                            self.text(&safe).await?;
                        }
                        Ok(())
                    }
                    crate::fallback::ChunkScan::CapturedNotice { emit_before, .. } => {
                        if !emit_before.is_empty() {
                            self.text(&emit_before).await?;
                        }
                        Ok(())
                    }
                },
                None => {
                    self.show_held().await?;
                    self.content_chunk(update.get("content")).await
                }
            },
            "agent_thought_chunk" => {
                match chunk().map(str::to_owned).or_else(|| update.get("content").and_then(|c| rows::block_text(c).or_else(|| rows::image_fallback_text(c)))) {
                    Some(text) => self.thought(&text).await,
                    None => Ok(()),
                }
            }
            "tool_call" | "tool_call_update" => self.call(update).await.map(drop),
            "plan" => self.plan(update).await,
            "usage_update" => self.context_reported(update, report, is_live).await,
            _ => Ok(()),
        }
    }

    /// `session/request_permission`: the session's permissions' answer as the agent's option, or the user's, asked on
    /// the session's approval card. A tool the user approved for the rest of the session is answered without a card.
    pub(super) async fn permission(&mut self, params: &Value) -> Result<Value, RunError> {
        let request = params.get("toolCall").cloned().unwrap_or(Value::Null);
        let options = options_of(params);
        let once = options.iter().find(|(_, kind)| kind == "allow_once").map(|(id, _)| id.clone());
        let lasting = options.iter().find(|(_, kind)| kind == "allow_always").map(|(id, _)| id.clone());
        // Every call of a EasyHub tool is asked about by that tool's own pipeline, which asks the user what it must: the
        // agent's question about the tool is answered yes for good, which grants nothing that pipeline does not judge
        // again, and the agent stops asking.
        if (lasting.is_some() || once.is_some()) && self.is_easyhub_call(&request).await {
            if let Some(id) = request.get("toolCallId").and_then(Value::as_str) {
                self.reports.insert(id.to_owned());
            }
            return Ok(outcome(lasting.or(once)));
        }
        if let Some(id) = request.get("toolCallId").and_then(Value::as_str) {
            // The question is the user's to answer: the call gets its card.
            self.reports.remove(id);
        }
        let was_closed = request.get("toolCallId").and_then(Value::as_str).and_then(|id| self.calls.get(id)).is_some_and(|call| call.closed);
        let Some(agent_id) = self.call_card(&request).await? else { return Ok(outcome(None)) };
        if !was_closed {
            self.arm_mid_turn_trigger();
        }
        let call = &self.calls[&agent_id];
        let name = call.tool.name(self.cards());
        let key = call.tool.grant_key(self.agent());
        // Work of a kind EasyHub has a tool for (a read, an edit, a command) is judged first, as a call of that tool is
        // in this session: its surface, its PreToolUse hooks and its human gate, on every file the call touches. In
        // non-bot sessions where plain tool calls pass unless a hook or surface stops them, unclassified agent tools
        // (e.g. external MCP resources) go through the same session gate instead of forcing an approval card. What
        // they allow or refuse is answered so, for this one call; what they would ask the user about is asked on the
        // call's card, and so is what they would run only changed, as the agent's call cannot be.
        let mut remembered = true;
        if let Some(calls) = self.context.calls.clone() {
            let (id, shown) = (call.id.clone(), if call.tool.title.is_empty() { name.clone() } else { call.tool.title.clone() });
            let judged = match call.tool.as_session_call() {
                Some((tool, arguments)) => self.piped(calls.judge(&id, tool, &arguments)).await,
                None => {
                    let tool = call.tool.outside_policy_name(self.agent());
                    let arguments = call.tool.outside_arguments();
                    self.piped(calls.judge_outside(&id, &tool, &arguments)).await
                }
            };
            match judged {
                Judged::Allowed => {
                    // Only auto-approve one-call options; lasting-only requests still ask on the card.
                    if let Some(allow) = once.clone() {
                        self.mark(CallMark::ToolCall).await;
                        return Ok(outcome(Some(allow)));
                    }
                }
                Judged::Refused(refusal) => {
                    self.mark(CallMark::ToolCall).await;
                    let _ =
                        self.surface.notice(format!("{}'s call \"{shown}\" was not allowed in this session: {refusal}", self.session.preset.label), true).await;
                    return Ok(outcome(rejection(&options)));
                }
                Judged::Cancelled => return Ok(outcome(None)),
                Judged::Asks => {}
                Judged::Changed => remembered = false,
            }
        }
        // What the user approved for the rest of the session answers, for this one call, what would otherwise be asked
        // on a card: the approval is remembered under the policy's key of the action, and covers what that key covers.
        let granted = |key: &easyhub_tools::policy::GrantKey| self.session.grants.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(key);
        if remembered && once.is_some() && key.as_ref().is_some_and(granted) {
            return Ok(outcome(once));
        }
        let call = &self.calls[&agent_id];
        let always = lasting.is_some();
        // The agent offers no approval for one call: the user is asked for the lasting one, and told that it is.
        let lasting_only = once.is_none() && always;
        // The card's wording is the client's: the agent and whether its call has a title are data here.
        let title = Some(call.tool.title.clone()).filter(|title| !title.is_empty());
        let shown = title.clone().unwrap_or_else(|| name.clone());
        let preset = &self.session.preset;
        let ask = ApprovalAsk {
            kind: ApprovalKind::Tool,
            call_id: Some(ToolCallId::from(call.id.clone())),
            tool: Some(name.clone()),
            action_kind: None,
            reason: title.clone(),
            payload: json!({
                "name": name,
                "args": call.tool.arguments(),
                "cwd": self.cwd,
                "kind": "approval",
                "reason": title,
                "agent": { "id": preset.id, "label": preset.label },
                "untitled": title.is_none(),
                "lastingOnly": lasting_only,
            }),
            // "Session" is EasyHub's to remember, offered for what the policy remembers; "Always" is the agent's own
            // lasting rule, offered where the agent offers it.
            remember: [(key.is_some() && !lasting_only).then_some(ApprovalRemember::Session), always.then_some(ApprovalRemember::Always)]
                .into_iter()
                .flatten()
                .collect(),
            expires_after: None,
        };
        // The wait reads as the loop's approval wait does: the spinner's mark, and a counted wait of the progress.
        self.mark(CallMark::ToolApproval).await;
        self.context.mark(|progress, now| progress.approval_wait(true, now));
        let resolution = self.surface.approve(ask).await;
        self.context.mark(|progress, now| progress.approval_wait(false, now));
        // Answered, the call runs or is refused: the agent's next report of it tells which.
        self.mark(CallMark::ToolCall).await;
        if let (ApprovalResolution::Decided { decision, .. }, Some(key)) = (&resolution, key)
            && decision.approved
            && matches!(decision.remember, Some(ApprovalRemember::Session | ApprovalRemember::Agent | ApprovalRemember::Always))
        {
            self.session.grants.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key);
        }
        if matches!(resolution, ApprovalResolution::Unavailable { .. }) {
            let notice = format!("{}'s call \"{shown}\" was not allowed: this session has nobody to approve it.", self.session.preset.label);
            let _ = self.surface.notice(notice, true).await;
        }
        Ok(outcome(chosen_option(&resolution, &options, lasting_only)))
    }

    /// Surfaces a one-time notice per session for any tools excluded by `Rule::Gemini` schema repair on this session's MCP server.
    pub(super) async fn report_tool_exclusions(&mut self) {
        let fresh = self.session.take_unwarned_exclusions();
        if fresh.is_empty() {
            return;
        }
        let summary = fresh.iter().map(|(name, reason)| format!("{name} ({reason})")).collect::<Vec<_>>().join(", ");
        let _ = self.surface.notice(format!("Excluded incompatible tool(s) from {}: {summary}.", self.session.preset.label), true).await;
    }

    /// Closes what the reply left open on `surface`; `open_calls` is the result a call still running gets. The
    /// calls it closed that way are returned by the agent's id of each. Every close step is attempted even after an
    /// earlier write failure, and the first error (if any) is returned so normal completion can fail honestly instead
    /// of silently dropping the terminal reply.
    pub(super) async fn close(&mut self, surface: &dyn TurnSurface, open_calls: (&str, bool), text: TextClose) -> Result<Vec<(String, Background)>, RunError> {
        let mut first_err: Option<RunError> = None;
        if let Some((item, text)) = self.reasoning.take()
            && let Err(err) = surface.reasoning_completed(item, text).await
            && first_err.is_none()
        {
            first_err = Some(err);
        }
        let open: Vec<String> = self.order.iter().filter(|id| self.calls.get(*id).is_some_and(|call| !call.closed)).cloned().collect();
        for id in &open {
            if let Err(err) = self.close_call(surface, id, Some(open_calls)).await
                && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        let text_mode = if first_err.is_some() { TextClose::Plain } else { text };
        if let Err(err) = self.end_text_close(surface, text_mode).await
            && first_err.is_none()
        {
            first_err = Some(err);
        }
        let background =
            open.into_iter().filter_map(|agent_id| self.calls.remove(&agent_id).map(|call| (agent_id, Background { id: call.id, tool: call.tool }))).collect();
        match first_err {
            Some(err) => Err(err),
            None => Ok(background),
        }
    }
}

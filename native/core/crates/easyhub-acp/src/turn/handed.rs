//! EasyHub MCP tool handoff, steer delivery, mid-turn compaction checks, and launch draining on [`super::reply::Reply`].

use easyhub_agent::agent_tool::scope::Scope;
use easyhub_core_session::session::ItemCommit;
use easyhub_core_session::session::run::{RunError, new_item_id};
use easyhub_rt::TaskClass;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::WithheldToolResult;
use super::launch::{Due, Launch, LaunchedResult, answer_tokens, computer_coordinate_space, image_output_for, until};
use super::reply::{MidTurnCompact, Reply};
use crate::mcp::ToolAsk;
use crate::rows;
use crate::surface::{CallMark, TurnSurface};

impl Reply<'_> {
    /// `call` (a `tool_call`, a `tool_call_update` or a permission request's `toolCall`) is the agent's call of a tool
    /// of this session's EasyHub server: the session shows that call itself, and its pipeline asks the user what it must.
    /// Told by the agent's structured fields alone, each compared whole: `_meta.mcp.server` with the server's name and
    /// `_meta.mcp.tool` with a tool the server lists, else `rawInput.ServerName` and `rawInput.ToolName` so, else the
    /// call's `name` with the name the agent gives such a tool. What the call's title or any other text says decides
    /// nothing.
    pub(super) async fn is_easyhub_call(&mut self, call: &Value) -> bool {
        let Some(handed) = self.session.handed.clone() else { return false };
        let server_and_tool = |server: &str, tool: &str| {
            call.pointer(server)
                .and_then(Value::as_str)
                .map(|server| (server == crate::mcp::SERVER_NAME).then(|| call.pointer(tool).and_then(Value::as_str).unwrap_or_default().to_owned()))
        };
        let named = server_and_tool("/_meta/mcp/server", "/_meta/mcp/tool").or_else(|| server_and_tool("/rawInput/ServerName", "/rawInput/ToolName"));
        let name = call.get("name").and_then(Value::as_str);
        let format = self.session.preset.quirks.mcp_tool_name.as_deref();
        let mcp_prefix = format!("mcp_{}_", crate::mcp::SERVER_NAME);
        let is_listed = |listed: &[String]| match &named {
            // The agent names the server: that name alone decides (accepting both bare and `mcp_easyhub_`-prefixed names).
            Some(tool) => tool.as_ref().is_some_and(|tool| {
                let bare = tool.strip_prefix(&mcp_prefix).unwrap_or(tool.as_str());
                listed.iter().any(|entry| entry == tool || entry == bare)
            }),
            None => match (name, format) {
                (Some(name), Some(format)) => listed.iter().any(|tool| format.replace("{server}", crate::mcp::SERVER_NAME).replace("{tool}", tool) == name),
                _ => false,
            },
        };
        // The server's listing is read only for a call that names the server: the agent's own tools cost no read.
        let names_server = match (&named, name, format) {
            (Some(tool), ..) => tool.is_some(),
            (None, Some(name), Some(format)) => {
                let server = format.replace("{server}", crate::mcp::SERVER_NAME);
                name.starts_with(server.split("{tool}").next().unwrap_or_default())
            }
            _ => false,
        };
        if !names_server {
            return false;
        }
        let current_digest = self.session.served_tools_digest();
        if self.tools_digest != current_digest {
            self.tools_digest = current_digest;
            self.listed = None;
        }
        if self.listed.as_deref().is_some_and(is_listed) {
            return true;
        }
        // The session's surface may have moved since it was last read: a name it does not hold is looked for once more.
        let definitions = tokio::select! {
            biased;
            () = self.context.cancel.cancelled() => return false,
            () = self.session.gone().cancelled() => return false,
            definitions = handed.tools.definitions(&handed.thread) => definitions,
        };
        let Ok(tools) = definitions else { return false };
        let listed: Vec<String> = tools.into_iter().map(|tool| tool.name).collect();
        let found = is_listed(&listed);
        self.listed = Some(listed);
        found
    }

    /// Opens the card of the agent's call of the EasyHub tool `name` with `arguments`: the assistant row that makes it,
    /// under the item of the text shown before it. Returns the call's id in the rows.
    async fn open_handed(&mut self, name: &str, arguments: &Value) -> Result<String, RunError> {
        let (item, text) = self.text_before_call().await?;
        self.handed += 1;
        let id = self.session.call_id(&format!("easyhub-{}", self.handed), self.context.turn.as_str(), self.epoch);
        self.context.mark(|progress, now| progress.tool_call(Some(name), now));
        let surface = self.surface.clone();
        self.commit_assistant(surface.as_ref(), item, &text, vec![(id.clone(), name.to_owned(), arguments.clone())]).await?;
        Ok(id)
    }

    /// Sends a call's answer to the agent: once the last of its open calls is answered, the agent has the turn back.
    async fn send_answer(
        &mut self,
        answer_tx: tokio::sync::oneshot::Sender<Value>,
        name: &str,
        mut answer: Value,
        protected_from: usize,
        max_inline_text_bytes: Option<usize>,
        artifacts: Option<&dyn easyhub_agent::offload::ArtifactStore>,
    ) -> bool {
        if let Some(max_bytes) = max_inline_text_bytes.filter(|b| *b > 0) {
            crate::mcp::enforce_answer_text_budget(&mut answer, name, protected_from, max_bytes, artifacts).await;
        }
        let sent = answer_tx.send(answer).is_ok();
        if !sent {
            tracing::warn!("[acp] {} gave up its call of {} before it was answered; the call's row holds its answer", self.agent(), name);
        } else if !self.calls_open() {
            self.model_time.resume((self.context.now_ms)());
        }
        sent
    }

    /// Delivers `base` to `ask`, attaching ready mid-turn steers once no sibling EasyHub tool call awaits an answer
    /// (`self.running == self.planning`), or immediately when every ready steer is a task notification so any wait
    /// ended by a notification delivers it with this step's tool results. Steers are peeked for attachment resolution,
    /// then atomically claimed and committed BEFORE `ask.answer.send` so a concurrently stopped submission is never
    /// delivered to the agent without being recorded, while a racing Stop or `due` expiration during attachment
    /// resolution leaves queued entries untouched.
    pub(super) async fn deliver_answer(&mut self, ask: ToolAsk, base: Value, due: Due, handed_off: bool) -> Result<(), RunError> {
        let name = ask.name;
        let base_len = base.get("content").and_then(Value::as_array).map_or(0, Vec::len);
        let max_inline_text_bytes = self.session.preset.quirks.max_inline_text_bytes;
        let artifacts = self.context.calls.as_ref().and_then(|calls| calls.artifacts());
        let expired = || due.answer.is_some_and(|deadline| tokio::time::Instant::now() >= deadline);
        if handed_off || expired() || ask.answer.is_closed() || self.context.cancel.is_cancelled() || self.session.gone().is_cancelled() {
            self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
            return Ok(());
        }
        let peeked = tokio::select! {
            biased;
            () = self.context.cancel.cancelled() => None,
            () = self.session.gone().cancelled() => None,
            () = until(due.answer) => None,
            steers = self.surface.peek_steers() => Some(steers),
        };
        let steers = match peeked {
            None | Some(Err(RunError::Cancelled)) => {
                self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
                return Ok(());
            }
            Some(Ok(steers)) if steers.is_empty() => {
                self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
                return Ok(());
            }
            Some(Ok(steers)) => steers,
            Some(Err(error)) => {
                self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
                return Err(error);
            }
        };
        if self.running > self.planning && !steers.iter().all(|steer| steer.task_notification) {
            self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
            return Ok(());
        }
        let fallback = crate::runs::NoAttachments;
        let attachments: &dyn crate::runs::Attachments = self.context.attachments.as_deref().unwrap_or(&fallback);
        let capabilities = (self.session.images, self.session.embedded);
        let resolved = tokio::select! {
            biased;
            () = self.context.cancel.cancelled() => None,
            () = self.session.gone().cancelled() => None,
            () = until(due.answer) => None,
            resolved = async {
                let mut entries = Vec::with_capacity(steers.len());
                for steer in &steers {
                    let (blocks, left, attached) =
                        crate::mcp::steer_blocks(std::slice::from_ref(steer), capabilities, attachments, max_inline_text_bytes).await;
                    entries.push((steer, blocks, left, attached));
                }
                entries
            } => Some(resolved),
        };
        let Some(mut resolved) = resolved else {
            self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
            return Ok(());
        };
        if expired() || ask.answer.is_closed() || self.context.cancel.is_cancelled() || self.session.gone().is_cancelled() {
            self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
            return Ok(());
        }
        let queued_ids = steers.iter().flat_map(|steer| steer.queued_ids.iter().cloned()).collect();
        // Bound pre-dequeue waiting by turn stop, session loss, and the MCP call deadline without
        // ever dropping `commit_fut` mid-commit: once the actor dequeues, the committed steers are
        // returned and delivered rather than discarded.
        let commit_cancel = self.context.cancel.child_token();
        let surface = self.surface.clone();
        let commit_fut = surface.commit_steers(queued_ids, (self.context.now_ms)(), commit_cancel.clone());
        tokio::pin!(commit_fut);
        let commit_result = loop {
            tokio::select! {
                biased;
                res = &mut commit_fut => break res,
                () = self.session.gone().cancelled(), if !commit_cancel.is_cancelled() => commit_cancel.cancel(),
                () = until(due.answer), if !commit_cancel.is_cancelled() => commit_cancel.cancel(),
            }
        };
        let claimed = match commit_result {
            Ok(claimed) if claimed.is_empty() => {
                self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
                return Ok(());
            }
            Ok(claimed) => claimed,
            Err(RunError::Cancelled) => {
                self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
                return Ok(());
            }
            Err(error) => {
                self.send_answer(ask.answer, &name, base, base_len, max_inline_text_bytes, artifacts.as_deref()).await;
                return Err(error);
            }
        };
        let mut steer_blocks = Vec::new();
        let mut left_out = crate::runs::LeftOut::default();
        let mut attached_paths = Vec::new();
        for entry in &claimed {
            if let Some(pos) =
                resolved.iter().position(|(steer, _, _, _)| steer.queued_ids == entry.queued_ids && steer.task_notification == entry.task_notification)
            {
                let (_, mut entry_blocks, entry_left, mut entry_attached) = resolved.remove(pos);
                steer_blocks.append(&mut entry_blocks);
                left_out.images += entry_left.images;
                left_out.files.extend(entry_left.files);
                attached_paths.append(&mut entry_attached);
            }
        }
        for path in attached_paths {
            self.session.allow_attached(&path);
        }
        if let Some(transcript) = &self.context.transcript {
            for entry in &claimed {
                if !entry.task_notification {
                    let content = match &entry.content {
                        easyhub_core_api::domain::provider::Content::Text(text) => Value::String(text.to_string()),
                        easyhub_core_api::domain::provider::Content::Parts(parts) => {
                            Value::Array(parts.iter().map(easyhub_agent::message_row::part_row).collect())
                        }
                    };
                    transcript.user(&content);
                }
            }
        }
        let mut answer = base;
        if let Some(blocks) = answer.get_mut("content").and_then(Value::as_array_mut) {
            blocks.append(&mut steer_blocks);
        } else {
            answer["content"] = Value::Array(steer_blocks);
        }
        if !self.send_answer(ask.answer, &name, answer, base_len, max_inline_text_bytes, artifacts.as_deref()).await {
            return Ok(());
        }
        left_out.notify(self.surface.closing().as_ref(), &self.session.preset.label, self.session.images).await;
        Ok(())
    }

    /// A call the agent made of a EasyHub tool through the session's server: shown as that tool's call and run through
    /// EasyHub's pipeline as a task beside the turn's other work ([`Launch`]), so the agent's other calls run beside it
    /// and its reports and questions are taken meanwhile. A call of a tool the session's surface does not hold is
    /// refused, and the same call made again while it goes on is answered with its task: neither has a card, and
    /// neither runs.
    pub(super) async fn handed(&mut self, ask: ToolAsk) -> Result<(), RunError> {
        // The agent waits on the call from its receipt: the lookup of the tool and the commit of its row are the turn's.
        let received = (self.context.now_ms)();
        let Some(handed) = self.session.handed.clone() else {
            ask.refuse("This session hands out no tools.");
            return Ok(());
        };
        if let Some(ex) = self.session.excluded_tools().into_iter().find(|ex| ex.name == ask.name) {
            let why = format!("{} is excluded from this session because its schema is incompatible ({}).", ask.name, ex.reason);
            ask.refuse(&why);
            return Ok(());
        }
        // The agent is handed the session's surface as it is now, and nothing beyond it.
        let definitions = tokio::select! {
            biased;
            () = self.context.cancel.cancelled() => {
                ask.refuse("Cancelled");
                return Ok(());
            }
            () = self.session.gone().cancelled() => {
                ask.refuse("The agent's session ended before this call did.");
                return Ok(());
            }
            definitions = handed.tools.definitions(&handed.thread) => definitions,
        };
        match definitions {
            Ok(tools) => {
                let Some(tool) = tools.iter().find(|tool| tool.name == ask.name) else {
                    let why = format!("{} is not a tool of this session.", ask.name);
                    ask.refuse(&why);
                    return Ok(());
                };
                if let Err(reason) = crate::mcp::check_tool_schema_for_gemini(tool) {
                    let why = format!("{} is excluded from this session because its schema is incompatible ({reason}).", ask.name);
                    ask.refuse(&why);
                    return Ok(());
                }
            }
            Err(message) => {
                ask.refuse(&message);
                return Ok(());
            }
        }
        let due = Due::of(self.session.preset.quirks.mcp_call_deadline, ask.received);
        let running = |task: &str| handed.tools.tasks().get(task, &Scope::default()).is_some_and(|row| !row.is_terminal());
        if let Some(task) = self.session.kept_call(&ask.name, &ask.arguments, running) {
            self.model_time.mark(CallMark::ToolCall, received);
            let base = crate::mcp::result_text(crate::mcp::kept_again(&ask.name, &task), false);
            return self.deliver_answer(ask, base, due, false).await;
        }
        let id = match self.open_handed(&ask.name, &ask.arguments).await {
            Ok(id) => id,
            Err(error) => {
                ask.refuse("The session stopped taking this turn's work; the call was not run.");
                return Err(error);
            }
        };
        let Some(calls) = self.context.calls.clone() else {
            let outcome = crate::mcp::unrun(&id, "This turn runs no EasyHub tools.");
            let stored = self.commit_result(rows::tool_message(new_item_id(), &outcome.message)).await;
            let answer =
                crate::mcp::rendered(&outcome, &ask.name, image_output_for(self.session, self.context.fit.as_ref()), &crate::runs::NoAttachments, None).await;
            if stored.is_err() {
                let _ = ask.answer.send(answer);
                return stored;
            }
            return self.deliver_answer(ask, answer, due, false).await;
        };
        let launch = Launch {
            ask,
            id,
            handover: handed,
            calls,
            session: self.session.clone(),
            coordinate_space: computer_coordinate_space(self.session, &self.context.model),
            attachments: self.context.attachments.clone(),
            cwd: self.cwd.clone(),
            stop: self.stop.clone(),
            release: self.release.clone(),
            ended: self.launched.clone(),
            fit: self.context.fit.clone(),
        };
        self.running += 1;
        self.model_time.mark(CallMark::ToolCall, received);
        self.show_mark(CallMark::ToolCall).await;
        self.launches.push(easyhub_rt::spawn("acp.handed-call", TaskClass::Work, easyhub_rt::carry_task_locals(launch.run(due))));
        Ok(())
    }

    /// A call of a EasyHub tool ended: store its result row and deliver its answer (with ready steers once no sibling
    /// calls remain in flight), or return the ask when this completion reaches a quiet mid-turn compaction point so
    /// the caller can send `session/cancel` before refusing the MCP answer.
    pub(super) async fn launch_ended(&mut self, finished: LaunchedResult) -> Result<Option<ToolAsk>, RunError> {
        self.running -= 1;
        // Only a plan's write ends with no answer for the agent.
        if finished.reply.is_none() {
            self.planning -= 1;
        }
        self.context.mark(|progress, now| progress.tool_call(None, now));
        let mut stored = self.commit_result(finished.row).await;
        if stored.is_ok() {
            if let Some(committed) = finished.committed {
                let _ = committed.send(());
            }
            for body in finished.skill_bodies {
                if let Err(err) = self.commit_result(rows::skill_body(new_item_id(), body)).await {
                    stored = Err(err);
                    break;
                }
            }
        }
        self.mark_after_call().await;
        let Some(reply) = finished.reply else {
            return stored.map(|()| None);
        };
        if stored.is_err() || reply.aborted {
            if reply.ask.answer.send(reply.answer).is_err() {
                tracing::warn!("[acp] {} gave up its call of {} before it was answered; the call's row holds its answer", self.agent(), reply.ask.name);
            }
            return stored.map(|()| None);
        }
        let handing = answer_tokens(&reply.answer);
        self.next_request_due(handing);
        if self.is_quiet() && matches!(self.mid_turn_compact, Some(MidTurnCompact::Trigger { .. })) {
            let mut answer = reply.answer;
            let base_len = answer.get("content").and_then(Value::as_array).map_or(0, Vec::len);
            if let Some(max_bytes) = self.session.preset.quirks.max_inline_text_bytes.filter(|b| *b > 0) {
                let artifacts = self.context.calls.as_ref().and_then(|calls| calls.artifacts());
                crate::mcp::enforce_answer_text_budget(&mut answer, &reply.ask.name, base_len, max_bytes, artifacts.as_deref()).await;
            }
            let content = answer.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
            let is_error = answer.get("isError").and_then(Value::as_bool).unwrap_or(false);
            self.withheld_tool_results.push(WithheldToolResult { tool_name: reply.ask.name.clone(), is_error, content });
            return Ok(Some(reply.ask));
        }
        self.step_context.record_unmetered_tokens(handing);
        self.appended += handing;
        self.deliver_answer(reply.ask, reply.answer, reply.due, reply.handed_off).await.map(|()| None)
    }

    /// Decides the compaction before the agent's next request rather than after it: that request holds the context last
    /// read, the answers handed to it since, and the `handing` tokens of the answer about to be handed. Once that
    /// reaches the session's trigger the turn rolls over at its next quiet point, as for a reading that reached it, and
    /// the answer that would cross it is never handed.
    pub(super) fn next_request_due(&mut self, handing: u64) {
        if self.replying || self.mid_turn_disabled || matches!(self.mid_turn_compact, Some(MidTurnCompact::Trigger { .. } | MidTurnCompact::Cancelling { .. }))
        {
            return;
        }
        let (Some(used), Some((_, context)), Some(compaction)) = (self.occupancy, self.seen_context, self.context.mid_turn_compaction.as_ref()) else {
            return;
        };
        if compaction.after_rollover && !self.saw_live_usage {
            return;
        }
        let effective = self.context.selected_window.map_or(context.size, |selected| selected.min(context.size));
        let Some(trigger) = (compaction.trigger)(effective) else { return };
        let next = used + self.appended + handing;
        if next >= trigger {
            self.mid_turn_compact = Some(MidTurnCompact::Trigger { due: crate::runs::Due { used: next, trigger }, effective_window: effective });
        }
    }

    pub(super) fn arm_mid_turn_trigger(&mut self) {
        if let Some(MidTurnCompact::Armed { due, effective_window }) = self.mid_turn_compact {
            self.mid_turn_compact = Some(MidTurnCompact::Trigger { due, effective_window });
        }
    }

    fn has_open_agent_calls(&self) -> bool {
        self.calls.values().any(|call| !call.closed) || self.session.has_open_background_calls()
    }

    pub(super) fn is_quiet(&self) -> bool {
        self.running == 0 && !self.has_open_agent_calls()
    }

    /// Ends the calls of EasyHub tools still running as `end` tells them to (the turn's stop, or its release of them),
    /// stores their result rows on `surface`, and sends their answers.
    pub(super) async fn launches_ended(
        &mut self,
        surface: &dyn TurnSurface,
        end: &CancellationToken,
        rows: &mut tokio::sync::mpsc::UnboundedReceiver<LaunchedResult>,
    ) {
        end.cancel();
        for launch in std::mem::take(&mut self.launches) {
            let _ = launch.await;
        }
        while let Ok(finished) = rows.try_recv() {
            self.running = self.running.saturating_sub(1);
            self.result_told(finished.row.body.get("uiDiff").and_then(Value::as_str).map(str::to_owned));
            if surface.commit(finished.row).await.is_ok()
                && let Some(committed) = finished.committed
            {
                let _ = committed.send(());
            }
            for body in finished.skill_bodies {
                let _ = surface.commit(rows::skill_body(new_item_id(), body)).await;
            }
            match finished.reply {
                Some(reply) => {
                    let _ = reply.ask.answer.send(reply.answer);
                }
                None => self.planning = self.planning.saturating_sub(1),
            }
        }
    }

    /// Stores the result row of a call whose assistant row is stored. A stop of the turn that lands while the row is on
    /// its way refuses it on the turn's own surface; the surface that outlives the turn's token takes it then, so a
    /// stored call is never left without its result.
    pub(super) async fn commit_result(&self, row: ItemCommit) -> Result<(), RunError> {
        if row.visible {
            self.mark_output();
        }
        self.result_told(row.body.get("uiDiff").and_then(Value::as_str).map(str::to_owned));
        if self.context.cancel.is_cancelled() {
            return self.surface.closing().commit(row).await;
        }
        match self.surface.commit(row.clone()).await {
            Err(_) if self.context.cancel.is_cancelled() => self.surface.closing().commit(row).await,
            committed => committed,
        }
    }
}

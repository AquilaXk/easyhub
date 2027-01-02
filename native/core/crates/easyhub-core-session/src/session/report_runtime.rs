//! A session as the task-report watchers see it (`materializeSession` / `runtime.getState()` /
//! `runtime.subscribe` / `loadSession(id).messages`, `agent-task-sessions.mjs`): whether a turn
//! runs, the submissions queued behind it, a signal on every turn start and end, and the stored
//! model messages.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;

/// Coordinates single-report delivery for a bot-started task session that launched
/// `include_in_report` background commands.
///
/// The session reports back ONCE only after its main turn has settled AND every registered
/// `include_in_report` background command has completed.
#[derive(Default)]
pub struct BotTaskReportGate {
    state: Mutex<BotTaskReportState>,
}

#[derive(Default)]
struct BotTaskReportState {
    turn_settled: bool,
    pending_commands: HashSet<String>,
    reported: bool,
}

impl BotTaskReportGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a background command marked `include_in_report: true`.
    pub fn track_command(&self, command_id: impl Into<String>) {
        let id = command_id.into();
        if !id.trim().is_empty() {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).pending_commands.insert(id);
        }
    }

    /// Marks the main turn settled; returns `true` if the single report should fire now.
    pub fn mark_turn_settled(&self) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.turn_settled = true;
        Self::try_claim_report(&mut st)
    }

    /// Marks a tracked `include_in_report` command finished; returns `true` if this was the
    /// final pending command after turn settle and the single report should fire now.
    pub fn mark_command_finished(&self, command_id: &str) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending_commands.remove(command_id);
        Self::try_claim_report(&mut st)
    }

    pub fn pending_count(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).pending_commands.len()
    }

    fn try_claim_report(st: &mut BotTaskReportState) -> bool {
        if st.reported || !st.turn_settled || !st.pending_commands.is_empty() {
            return false;
        }
        st.reported = true;
        true
    }
}

use easyhub_agent::agent_tool::flow::seams::{TurnListener, TurnOutcome, TurnSource, TurnStart};
use easyhub_core_api::CoreError;
use easyhub_core_api::call::CallContext;
use easyhub_core_api::ids::ThreadId;
use easyhub_services::task_reports::follow::RuntimeView;
use serde_json::Value;
use tokio::sync::mpsc;

use super::SessionDirectory;
use super::SessionHandle;

/// The runtime view of a loaded session.
struct HandleRuntime {
    handle: Arc<SessionHandle>,
    directory: Arc<SessionDirectory>,
}

/// Forwards each turn start and end of the session to the subscriber.
struct Changes(mpsc::UnboundedSender<()>);

impl TurnListener for Changes {
    fn turn_started(&self, _: TurnStart) {
        let _ = self.0.send(());
    }

    fn turn_settled(&self, _: TurnOutcome) {
        let _ = self.0.send(());
    }
}

impl RuntimeView for HandleRuntime {
    /// `state.busy`: a turn runs.
    fn busy(&self) -> bool {
        self.handle.cell.run.load().is_some()
    }

    /// `state.queued[].id`: the client submission ids of the entries queued behind the turn.
    fn queued_ids(&self) -> Vec<String> {
        self.handle
            .cell
            .queue
            .load()
            .iter()
            .filter_map(|queued| queued.entry.pointer("/options/clientSubmissionId").and_then(Value::as_str).map(str::to_owned))
            .collect()
    }

    /// `state.toolApproval.id` ([`super::room_approval::tool_approval`]'s id).
    fn tool_approval_id(&self) -> Option<String> {
        let shown = self.handle.cell.shown_approval.load_full()?;
        Some(easyhub_js::value_to_string(&super::room_approval::tool_approval(&shown)["id"]))
    }

    /// `runtime.subscribe`: a message when a turn starts or ends and when the approval the session
    /// shows changes; the observation ends once the receiver is dropped.
    fn subscribe(&self) -> mpsc::UnboundedReceiver<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (watched, approvals) = (tx.clone(), tx.clone());
        let mut shown = self.handle.cell.shown_changed.subscribe();
        let unobserve = self.directory.observe_session_turns(self.handle.id.as_str(), Arc::new(Changes(tx)));
        drop(easyhub_rt::spawn("task-report-subscription", easyhub_rt::TaskClass::Work, async move {
            loop {
                tokio::select! {
                    () = watched.closed() => break,
                    changed = shown.changed() => {
                        if changed.is_err() || approvals.send(()).is_err() {
                            break;
                        }
                    }
                }
            }
            if let Some(unobserve) = unobserve {
                unobserve();
            }
        }));
        rx
    }
}

impl SessionDirectory {
    /// `service.materializeSession(id)` as a runtime view: the session opened here; `Err` when it
    /// cannot be opened.
    pub async fn report_runtime(self: &Arc<Self>, id: &ThreadId) -> Result<Arc<dyn RuntimeView>, CoreError> {
        let handle = self.open_handle(id, &CallContext::internal("task-report")).await?;
        Ok(Arc::new(HandleRuntime { handle, directory: self.clone() }))
    }

    /// `loadSession(id)?.messages`: the session's stored model messages; `None` when it does not
    /// exist.
    pub async fn session_messages(&self, id: &ThreadId) -> Result<Option<Vec<Value>>, CoreError> {
        if self.try_stored_header(id).await?.is_none() {
            return Ok(None);
        }
        let mut rows = self.rows_of(id.as_str()).await?;
        // Node names a turn's first row by its submission id (`checkpointId: options.id`,
        // snapshot-tracker.mjs), which the core keeps as `clientSubmissionId` beside the item's own.
        for row in &mut rows {
            if let Some(meta) = row.pointer_mut("/meta/transcript").and_then(Value::as_object_mut)
                && meta.contains_key("checkpointId")
                && let Some(submission) = meta.get("clientSubmissionId").filter(|id| id.as_str().is_some_and(|id| !id.is_empty())).cloned()
            {
                meta.insert("checkpointId".into(), submission);
            }
        }
        Ok(Some(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::BotTaskReportGate;

    #[test]
    fn bot_task_session_reports_back_once_after_all_include_in_report_commands_finish() {
        let gate = BotTaskReportGate::new();
        gate.track_command("cmd-1");
        gate.track_command("cmd-2");
        assert_eq!(gate.pending_count(), 2);

        // Main turn settles while background commands still run: must NOT report yet.
        assert!(!gate.mark_turn_settled());
        // First command finishes while second still runs: must NOT report yet.
        assert!(!gate.mark_command_finished("cmd-1"));
        // Final command finishes: fires report ONCE.
        assert!(gate.mark_command_finished("cmd-2"));
        // Repeated signals never emit a duplicate report.
        assert!(!gate.mark_command_finished("cmd-2"));
        assert!(!gate.mark_turn_settled());
    }
}

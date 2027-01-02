//! One turn of an agent. A prompt's turn sends the prompt and shows what the agent streams back
//! until the agent closes the prompt. The turn of a reply the agent began on its own shows what
//! has arrived of it and ends: it waits on nothing, so a prompt queued behind it is never held.
//!
//! Every wait of a turn ends with the turn's cancel, the agent's exit or its pipe closing, and
//! every item a turn starts and every call it shows is settled however the turn ends.

mod handed;
mod launch;
mod reply;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use easyhub_agent::handed::HandedCalls;
use easyhub_core_review::turn_review::line_diff::LineDiffer;
use easyhub_core_run::run_host::progress::{RunProgress, StreamKind};
use easyhub_core_session::session::ItemCommit;
use easyhub_core_session::session::run::RunError;
use easyhub_core_session::session::transcript_writer::TurnTranscript;
use easyhub_protocol::TurnId;
use easyhub_store::schema::record::HeaderChange;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
use easyhub_protocol::{ApprovalResolution, ItemId};

pub(crate) use self::launch::local_file_path;
use self::launch::{Draft, LaunchedResult, ModelTime, until};
pub use self::launch::{PICTURE_MAX_BYTES, Pictures, chosen_option, cut_short};
use self::reply::{MidTurnCompact, Reply, TextClose};

use crate::connection::{Incoming, RpcError};
use crate::session::{AgentSession, ContextUse};
use crate::surface::{TurnSurface, TurnUsage};

/// What a turn sends the agent.
pub enum Ask {
    /// `session/prompt` with these content blocks.
    Prompt(Vec<Value>),
    /// Nothing: the agent began a reply on its own, and the turn shows what has arrived of it.
    Reply,
}

/// A completed EasyHub tool call whose result was committed locally, then withheld from the agent with a compaction
/// refusal so the turn could roll over. If mid-turn compaction fails and the turn continues on the same session,
/// these results are delivered in the continuation prompt so the agent sees them without re-running the call.
#[derive(Clone, Debug, PartialEq)]
pub struct WithheldToolResult {
    pub tool_name: String,
    pub is_error: bool,
    pub content: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TurnEnd {
    Completed {
        /// The text of the reply's last part.
        text: String,
        stop_reason: Option<String>,
        tool_calls: u64,
    },
    /// The agent's context reached EasyHub's compaction trigger mid-turn at a quiet point; the old prompt was cancelled
    /// and its response observed so the caller can compact EasyHub's transcript and continue on a fresh session.
    CompactNeeded {
        due: crate::runs::Due,
        effective_window: u64,
        tool_calls: u64,
        withheld_tool_results: Vec<WithheldToolResult>,
    },
    Interrupted,
    Failed {
        message: String,
        code: Option<i64>,
        /// The agent itself reported the failure for the prompt (its error answer or its notice), as against one of
        /// the turn's own (the process ended, a step before the prompt failed).
        reported: bool,
    },
    /// The agent answered that the signed-in account may not use it; `message` is what it said.
    Refused {
        message: String,
    },
}

/// Callback returning EasyHub's mid-turn automatic compaction trigger (in tokens) for a live effective context window.
pub type MidTurnCompactionTrigger = Arc<dyn Fn(u64) -> Option<u64> + Send + Sync>;

/// Mid-turn automatic compaction configuration for a single ACP turn segment.
#[derive(Clone)]
pub struct MidTurnCompaction {
    pub trigger: MidTurnCompactionTrigger,
    /// Set on fresh sessions opened after a mid-turn rollover: if the session's first live `usage_update` is already
    /// at or over the trigger, mid-turn rollover is disabled for the rest of the turn.
    pub after_rollover: bool,
    /// Set by a turn that sent the rollover's `session/cancel` and then ended without rolling over (the agent failed or
    /// answered otherwise, its process ended, or the user stopped the turn): the agent's session holds answers EasyHub
    /// gave only to move it to a fresh session, and is not to be continued.
    pub left_behind: Arc<std::sync::atomic::AtomicBool>,
}

/// What a turn is told besides its prompt.
pub struct TurnContext {
    pub turn: TurnId,
    /// The model the route names, for the usage report.
    pub model: String,
    /// The effort the route names: the tier the agent runs a model it lists at several (`tiers`).
    pub effort: Option<String>,
    pub now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub cancel: CancellationToken,
    /// The session's progress cell, which the worker views and a watchdog read; `None` where nothing reads one.
    pub progress: Option<watch::Sender<RunProgress>>,
    /// The session's tools as this turn runs a call of one; `None` for a turn that runs none.
    pub calls: Option<Arc<HandedCalls>>,
    /// Told each tool result the turn gains, with its card diff: the hook of the job that owns a sub-agent's turn.
    pub on_tool_result: Option<ToolResultHook>,
    /// The header change that records the agent's session with the conversation. It is saved once the prompt is
    /// written to the agent and never before: a session is recorded only as holding what the prompt carried to it.
    pub record: Option<HeaderChange>,
    /// The window the user selected for the session, below the agent's own: it sets the effective window and the
    /// compaction boundary, and the agent's reports move only the raw window.
    pub selected_window: Option<u64>,
    /// The session's attachments, used to resolve `AttachmentRef` parts in mid-turn steers and tool results.
    pub attachments: Option<Arc<dyn crate::runs::Attachments>>,
    /// Where the pictures the agent shows are kept; `None` for a turn whose pictures are shown nowhere.
    pub pictures: Option<Pictures>,
    /// The session's conversation transcript writer for mid-turn assistant text and human steers.
    pub transcript: Option<TurnTranscript>,
    /// Set once the turn emits any visible output (text, reasoning, tool call, image card, or visible row).
    pub output_produced: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Live automatic compaction policy for mid-turn `usage_update` readings; `None` when mid-turn compaction is off.
    pub mid_turn_compaction: Option<MidTurnCompaction>,
    /// Slot for an outer turn loop that may continue after this round (steers, completion reminder, Stop hook):
    /// a normal completion hands its trailing assistant commit here instead of committing before the outer loop decides.
    pub defer_final: Option<Arc<std::sync::Mutex<Option<ItemCommit>>>>,
    /// The lane the images of the turn's tool results are fitted on.
    pub fit: Arc<dyn easyhub_core_api::domain::ext::ToolImageFitter>,
}

/// What a turn's owner hears of each tool result: its card diff, where it has one.
pub type ToolResultHook = Arc<dyn Fn(Option<String>) + Send + Sync>;

impl TurnContext {
    pub(super) fn mark(&self, change: impl FnOnce(&mut RunProgress, i64)) {
        if let Some(progress) = &self.progress {
            let now = (self.now_ms)();
            progress.send_modify(|progress| change(progress, now));
        }
    }

    pub(crate) fn settle_progress(&self, end: &TurnEnd) {
        let stage = if matches!(end, TurnEnd::Failed { .. } | TurnEnd::Refused { .. }) { "error" } else { "done" };
        self.mark(|progress, now| progress.settle(stage, now, false));
    }
}

enum Ended {
    /// The agent closed the prompt, or what had arrived of a reply it began on its own is shown (`None`).
    Agent(Option<Result<Value, RpcError>>),
    /// Mid-turn compaction triggered before the agent could start another round; the agent's answer of the cancel.
    Compact(crate::runs::Due, u64, Value),
    Stopped,
    /// The agent's process stopped responding past the configured hung-process timeout.
    Hung,
    /// The agent's process ended.
    Gone,
    /// The session stopped taking the turn's reports: it is closing, or the run was cancelled.
    Surface,
}

/// What the turn reports of its tokens: the prompt answer's usage, and the agent's own report of its context
/// (`reported`). `None` for a turn that has neither. `(started_at_ms, request_ms, run_ms)`: when the turn started, how
/// long the agent had it (what its speed is read over), and how long the whole turn ran (what the ledger records it over).
fn usage_of(
    answer: &Value,
    reported: Option<ContextUse>,
    cost: Option<easyhub_core_api::domain::provider::UsdTicks>,
    context: &TurnContext,
    (started_at_ms, request_ms, run_ms): (i64, u64, u64),
    tool_calls: u64,
) -> Option<TurnUsage> {
    let usage = answer.get("usage").filter(|usage| usage.is_object());
    if usage.is_none() && reported.is_none() && cost.is_none() {
        return None;
    }
    let count = |key: &str| usage.and_then(|usage| usage.get(key)).and_then(Value::as_u64);
    Some(TurnUsage {
        input_tokens: count("inputTokens").unwrap_or(0),
        output_tokens: count("outputTokens").unwrap_or(0),
        cached_read_tokens: count("cachedReadTokens").unwrap_or(0),
        cached_write_tokens: count("cachedWriteTokens").unwrap_or(0),
        thought_tokens: count("thoughtTokens"),
        total_tokens: count("totalTokens"),
        context: reported,
        model: context.model.clone(),
        tool_calls,
        started_at_ms,
        request_ms,
        run_ms,
        cost,
    })
}

/// A turn's timing at its end `now_ms`, the agent having had it for `request_ms`: `(started_at_ms, request_ms, run_ms)` of
/// [`usage_of`].
fn timing_of(started_at_ms: i64, request_ms: u64, now_ms: i64) -> (i64, u64, u64) {
    (started_at_ms, request_ms, (now_ms - started_at_ms).max(0) as u64)
}

/// The protocol's answer to a request about a resource the agent does not hold (`RESOURCE_NOT_FOUND`): the code a
/// turn whose agent lost its session fails with, and the one an agent answers a prompt of a session it lost with.
pub(crate) const SESSION_NOT_FOUND: i64 = -32002;
// WHY: Internal error code distinguishing a hung agent process timeout so `runs` can replace it cleanly and continue the turn.
pub(crate) const HUNG_PROCESS_CODE: i64 = -32098;

/// The turn failed with what the agent said, `message`, any structured `data`, and the error code it answered with, if
/// any. A failure that says the sign-in no longer holds is the protocol's `AUTH_REQUIRED`, and one that says the
/// agent's session is gone is [`SESSION_NOT_FOUND`], whatever code the agent gave it.
fn failure(quirks: &crate::preset::Quirks, message: String, data: Option<String>, code: Option<i64>) -> TurnEnd {
    let says = |markers: &[String]| {
        markers.iter().any(|marker| message.contains(marker.as_str()) || data.as_deref().is_some_and(|detail| detail.contains(marker.as_str())))
    };
    let code = if says(&quirks.signed_out_failures) {
        Some(crate::agents::AUTH_REQUIRED)
    } else if says(&quirks.lost_session_failures) {
        Some(SESSION_NOT_FOUND)
    } else {
        code
    };
    let message = match data {
        Some(detail) if !detail.is_empty() && !message.contains(&detail) => format!("{message}: {detail}"),
        _ => message,
    };
    TurnEnd::Failed { message, code, reported: true }
}

async fn handle_permission_request(
    reply: &mut Reply<'_>,
    session: &Arc<AgentSession>,
    context: &TurnContext,
    id: Value,
    params: Value,
) -> Result<Option<Ended>, RunError> {
    // A session that is gone or a turn that is cancelled while its question is open drops the pending
    // permission future (releasing any held approval request) and answers cancelled.
    let answered = tokio::select! {
        biased;
        () = context.cancel.cancelled() => Err(Ended::Stopped),
        () = session.gone().cancelled() => Err(Ended::Gone),
        answered = reply.permission(&params) => Ok(answered),
    };
    match answered {
        // A shared server goes on with its other sessions: its question is not left without an answer.
        Err(end) => {
            context.mark(|progress, now| progress.approval_wait(false, now));
            session.refuse(id);
            Ok(Some(end))
        }
        Ok(Ok(_)) if context.cancel.is_cancelled() => {
            session.refuse(id);
            Ok(Some(Ended::Stopped))
        }
        // The answer goes in behind what was written to the agent before it; one still waiting there when the turn is
        // stopped goes in cancelled: no approval reaches the agent after the turn's stop. An input that takes nothing any
        // more ends the turn as its session's end.
        Ok(Ok(answer)) => Ok((!session.answer_permission(id, answer, &context.cancel)).then_some(Ended::Gone)),
        Ok(Err(error)) => {
            session.refuse(id);
            Err(error)
        }
    }
}

/// Runs one turn on `session` and reports it to `surface`.
pub async fn run(session: &Arc<AgentSession>, surface: Arc<dyn TurnSurface>, ask: Ask, context: TurnContext) -> TurnEnd {
    Box::pin(run_inner(session, surface, ask, context, None)).await
}

/// Runs one turn on `session`, replacing a hung agent process if no protocol activity arrives within `hung_timeout`
/// while the turn waits on the agent with no open tool calls.
pub async fn run_with_hung_timeout(
    session: &Arc<AgentSession>,
    surface: Arc<dyn TurnSurface>,
    ask: Ask,
    context: TurnContext,
    hung_timeout: Option<std::time::Duration>,
) -> TurnEnd {
    Box::pin(run_inner(session, surface, ask, context, hung_timeout)).await
}

async fn send_turn_prompt(
    session: &Arc<AgentSession>,
    surface: &Arc<dyn TurnSurface>,
    context: &TurnContext,
    ask: Ask,
    record: Option<HeaderChange>,
) -> Option<Option<u64>> {
    match ask {
        Ask::Prompt(blocks) => {
            // The prompt is the turn's request: the watchdog times the agent's first answer from its send, as it times a
            // provider's from the request's start.
            context.mark(|progress, now| progress.stage_change("requesting", now));
            let sent = tokio::select! {
                biased;
                () = context.cancel.cancelled() => None,
                sent = session.prompt(blocks) => Some(sent),
            };
            match sent {
                Some(Ok(id)) => {
                    // Written, the prompt is the agent's: what is left to wait for is its first answer.
                    easyhub_rt::turn_trace!("[acp] agent session {} holds the turn's prompt", session.session_id);
                    session.mark_handoff_sent();
                    context.mark(|progress, now| progress.stream_delta(StreamKind::Transport, now));
                    // The agent holds the prompt: its session is the conversation's from here. A record that cannot be
                    // saved leaves the conversation naming no session, and the next turn hands it over again.
                    if let Some(change) = record {
                        let on = if context.cancel.is_cancelled() { surface.closing() } else { surface.clone() };
                        if let Err(error) = on.save_header(change).await {
                            tracing::warn!("[acp] the agent's session could not be saved with the conversation: {error:?}");
                        }
                    }
                    Some(Some(id))
                }
                // The process ended, or its input closed, while the prompt was written: it may have read the prompt and
                // written to it before it ended. The session is ended (on a shared server it alone leaves it), and the
                // turn reads what was sent of it up to its end and fails as one whose agent exited.
                Some(Err(_)) => {
                    session.end();
                    Some(None)
                }
                // The turn was stopped while the prompt was still going into the agent's input: how much of it the agent
                // holds is unknown.
                None => None,
            }
        }
        Ask::Reply => Some(None),
    }
}

async fn handle_launched_row(reply: &mut Reply<'_>, session: &Arc<AgentSession>, row: LaunchedResult) -> bool {
    match reply.launch_ended(row).await {
        Ok(Some(ask)) => {
            if let Some(MidTurnCompact::Trigger { due, effective_window }) = reply.mid_turn_compact {
                reply.mid_turn_compact = Some(MidTurnCompact::Cancelling { due, effective_window });
                session.tell("session/cancel", json!({ "sessionId": session.session_id }));
            }
            ask.refuse("Context compacted; continuing in a fresh session.");
            true
        }
        Ok(None) => true,
        Err(_) => false,
    }
}

enum NextEvent {
    Incoming(Incoming),
    Continue,
    End(Ended),
}

struct TurnLoopState<'a> {
    session: &'a Arc<AgentSession>,
    surface: &'a Arc<dyn TurnSurface>,
    context: &'a TurnContext,
    prompt: Option<u64>,
    replying: bool,
    hung_timeout: Option<std::time::Duration>,
    queued: &'a mut VecDeque<Incoming>,
    stream: &'a mut mpsc::UnboundedReceiver<Incoming>,
    launched_rows: &'a mut mpsc::UnboundedReceiver<LaunchedResult>,
    progress_rx: &'a mut Option<watch::Receiver<RunProgress>>,
}

async fn wait_hung(timeout: Option<std::time::Duration>) {
    match timeout {
        Some(limit) => easyhub_rt::time::sleep(limit).await,
        None => std::future::pending().await,
    }
}

async fn await_next_event(reply: &mut Reply<'_>, state: &mut TurnLoopState<'_>) -> NextEvent {
    if let Some(incoming) = state.queued.pop_front() {
        return NextEvent::Incoming(incoming);
    }
    if state.context.cancel.is_cancelled() {
        return NextEvent::End(Ended::Stopped);
    }
    // A reply the agent began on its own is shown as far as it has arrived, once its launched tools finish.
    if state.replying && reply.running == 0 {
        return match state.stream.try_recv() {
            Ok(incoming) => NextEvent::Incoming(incoming),
            Err(_) => NextEvent::End(Ended::Agent(None)),
        };
    }
    // What streamed since the last progress record is written once it is due, whether or not more arrives.
    let due = reply.draft.due();
    let running = reply.running > 0;
    let hung_limit = (!running && !reply.calls_open() && !state.replying).then_some(state.hung_timeout).flatten();
    let slot = (!running && !state.replying).then(|| state.context.calls.as_ref().and_then(|c| c.slot())).flatten();
    if let Some(slot) = slot {
        enum IdleEvent {
            Incoming(Incoming),
            Ended(Ended),
            WriteDraft,
        }
        let mut idle: Option<IdleEvent> = None;
        let idle_slot = &mut idle;
        let cancel = &state.context.cancel;
        let yielded = slot
            .run_yielded(
                Box::pin(async {
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => {
                            *idle_slot = Some(IdleEvent::Ended(Ended::Stopped));
                            false
                        }
                        next = state.stream.recv() => match next {
                            Some(incoming) => {
                                *idle_slot = Some(IdleEvent::Incoming(incoming));
                                true
                            }
                            None => {
                                *idle_slot = Some(IdleEvent::Ended(Ended::Gone));
                                false
                            }
                        },
                        () = wait_hung(hung_limit) => {
                            *idle_slot = Some(IdleEvent::Ended(Ended::Hung));
                            false
                        }
                        () = until(due) => {
                            *idle_slot = Some(IdleEvent::WriteDraft);
                            true
                        }
                    }
                }),
                None,
            )
            .await;
        if yielded.is_err() {
            return NextEvent::End(Ended::Stopped);
        }
        return match idle {
            Some(IdleEvent::Incoming(incoming)) => NextEvent::Incoming(incoming),
            Some(IdleEvent::Ended(ended)) => NextEvent::End(ended),
            Some(IdleEvent::WriteDraft) => {
                if reply.write_draft(true).await.is_err() {
                    NextEvent::End(Ended::Surface)
                } else {
                    NextEvent::Continue
                }
            }
            None => NextEvent::End(Ended::Stopped),
        };
    }
    tokio::select! {
        biased;
        () = state.context.cancel.cancelled() => NextEvent::End(Ended::Stopped),
        Some(row) = state.launched_rows.recv() => {
            if !handle_launched_row(reply, state.session, row).await {
                NextEvent::End(Ended::Surface)
            } else {
                NextEvent::Continue
            }
        }
        Some(Ok(())) = async {
            if running {
                Some(state.progress_rx.as_mut()?.changed().await)
            } else {
                std::future::pending().await
            }
        } => {
            reply.calls_progress(state.progress_rx.as_ref()).await;
            NextEvent::Continue
        }
        next = state.stream.recv() => match next {
            Some(incoming) => NextEvent::Incoming(incoming),
            None => NextEvent::End(Ended::Gone),
        },
        () = wait_hung(hung_limit) => NextEvent::End(Ended::Hung),
        () = until(due) => {
            if reply.write_draft(true).await.is_err() {
                NextEvent::End(Ended::Surface)
            } else {
                NextEvent::Continue
            }
        }
    }
}

async fn dispatch_incoming(
    reply: &mut Reply<'_>,
    session: &Arc<AgentSession>,
    context: &TurnContext,
    prompt: Option<u64>,
    backlog: bool,
    incoming: Incoming,
) -> Result<Option<Ended>, RunError> {
    match incoming {
        Incoming::Notification { method, params, report } if method == "session/update" => {
            let update = params.get("update").unwrap_or(&Value::Null);
            // What the agent says once its prompt is cancelled for a compaction is its answer to the cancel
            // ("The request was cancelled by the client."), no part of the turn: it is neither shown nor stored,
            // or the summary would read it as the work having been interrupted.
            let acknowledges_cancel = matches!(reply.mid_turn_compact, Some(MidTurnCompact::Cancelling { .. }))
                && matches!(update.get("sessionUpdate").and_then(Value::as_str), Some("agent_message_chunk" | "agent_thought_chunk"));
            // A stopped turn tells no more readings: it acknowledges the prefix it told, and a reading it reads after the
            // stop stays in `Routing::owed`, which holds every routed reading no turn acknowledged, for a later turn to
            // tell. Its cost is this turn's.
            let report = report.filter(|_| !context.cancel.is_cancelled());
            if !acknowledges_cancel {
                reply.update(update, report, !backlog).await?;
            }
            Ok(None)
        }
        Incoming::Request { id, params, .. } => match reply.mid_turn_compact {
            Some(MidTurnCompact::Cancelling { .. }) => {
                session.refuse(id);
                Ok(None)
            }
            _ => handle_permission_request(reply, session, context, id, params).await,
        },
        Incoming::Response { id, result } if Some(id) == prompt => match reply.mid_turn_compact {
            Some(MidTurnCompact::Cancelling { due, effective_window }) if matches!(&result, Ok(answer) if answer.get("stopReason").and_then(Value::as_str) == Some("cancelled")) => {
                Ok(Some(Ended::Compact(due, effective_window, result.unwrap_or_default())))
            }
            _ => Ok(Some(Ended::Agent(Some(result)))),
        },
        Incoming::Tool(ask) => {
            if context.cancel.is_cancelled() {
                ask.refuse("Cancelled");
                return Ok(Some(Ended::Stopped));
            }
            match reply.mid_turn_compact {
                Some(MidTurnCompact::Cancelling { .. }) => {
                    ask.refuse("Context compacted; continuing in a fresh session.");
                    Ok(None)
                }
                Some(MidTurnCompact::Armed { due, effective_window } | MidTurnCompact::Trigger { due, effective_window }) if reply.is_quiet() => {
                    reply.mid_turn_compact = Some(MidTurnCompact::Cancelling { due, effective_window });
                    session.tell("session/cancel", json!({ "sessionId": session.session_id }));
                    ask.refuse("Context compacted; continuing in a fresh session.");
                    Ok(None)
                }
                _ => {
                    let handed = reply.handed(ask).await;
                    // A call the session's loss ended ends the turn with it. A report of its context the agent wrote
                    // before it exited and not yet read is not told, here or by a later turn: the process's end can be
                    // known before all it wrote is routed, and a new process is a new session. The meter keeps the
                    // last reading told.
                    if session.gone().is_cancelled() {
                        return Ok(Some(Ended::Gone));
                    }
                    handed.map(|()| None)
                }
            }
        }
        _ => Ok(None),
    }
}

async fn drive_turn_loop(reply: &mut Reply<'_>, state: &mut TurnLoopState<'_>) -> Ended {
    // What the agent sent on its own before a prompt's turn began is shown first, as rows of its own: it is no part of
    // the answer to the prompt.
    let mut backlog = !state.replying && !state.queued.is_empty();
    loop {
        while let Ok(row) = state.launched_rows.try_recv() {
            if !handle_launched_row(reply, state.session, row).await {
                return Ended::Surface;
            }
        }
        if reply.is_quiet()
            && let Some(MidTurnCompact::Trigger { due, effective_window }) = reply.mid_turn_compact
        {
            reply.mid_turn_compact = Some(MidTurnCompact::Cancelling { due, effective_window });
            state.session.tell("session/cancel", json!({ "sessionId": state.session.session_id }));
        }
        if backlog && state.queued.is_empty() {
            backlog = false;
            if reply.end_reasoning().await.is_err() || reply.end_text(state.surface.as_ref()).await.is_err() {
                return Ended::Surface;
            }
        }
        let incoming = match await_next_event(reply, state).await {
            NextEvent::Incoming(incoming) => incoming,
            NextEvent::Continue => continue,
            NextEvent::End(ended) => return ended,
        };
        match dispatch_incoming(reply, state.session, state.context, state.prompt, backlog, incoming).await {
            Ok(Some(ended)) => return ended,
            Ok(None) => {}
            Err(_) => return Ended::Surface,
        }
    }
}

struct TurnSettleContext<'a> {
    session: &'a Arc<AgentSession>,
    surface: &'a Arc<dyn TurnSurface>,
    context: &'a TurnContext,
    prompt: Option<u64>,
    started_at_ms: i64,
    answered_at: i64,
    reported: Option<ContextUse>,
    tool_calls: u64,
    stop: &'a CancellationToken,
    release: &'a CancellationToken,
}

async fn settle_agent_completion(
    reply: &mut Reply<'_>,
    ctx: &TurnSettleContext<'_>,
    stream: mpsc::UnboundedReceiver<Incoming>,
    launched_rows: &mut mpsc::UnboundedReceiver<LaunchedResult>,
    answer: Option<Result<Value, RpcError>>,
) -> TurnEnd {
    let answer = answer.and_then(Result::ok);
    // Finalize the chunk-safe notice buffer: detects failure/quota notices even when split across
    // multiple stream chunks, before broken text ever reaches the user surface.
    let quirks = &ctx.session.preset.quirks;
    let has_usage = answer.as_ref().is_some_and(|answer| answer.get("usage").is_some());
    let (notice, _notice_is_quota, trailing) = reply.notice_buf.finish(quirks, has_usage);
    if !trailing.is_empty() {
        let _ = reply.text(&trailing).await;
    }
    let stop_reason = answer.as_ref().and_then(|answer| answer.get("stopReason").and_then(Value::as_str)).map(str::to_owned);
    let short = cut_short(stop_reason.as_deref());
    reply.report_tool_exclusions().await;
    let refuses = |said: &str| {
        let said = said.to_lowercase();
        quirks.account_refusals.iter().any(|refusal| said.contains(&refusal.to_lowercase()))
    };
    let refused_by_text = notice.is_none() && ctx.tool_calls == 0 && refuses(&reply.said);
    let synthetic_tool =
        (notice.is_none() && short.is_none() && !refused_by_text).then(|| crate::guards::detect_synthetic_tool_call(&reply.said, ctx.tool_calls)).flatten();
    // A call still open when the agent closes its turn normally is work it keeps running in its own process;
    // on a refusal, token/request limit, synthetic tool hallucination, or failure notice, open calls are closed.
    let (background, close_err) = if let Some(why) = short {
        reply.launches_ended(ctx.surface.as_ref(), ctx.stop, launched_rows).await;
        let text = format!("{} stopped before this call ended ({why}).", ctx.session.preset.label);
        // The "stopped early" notice follows the reply below, so this reply is committed unmarked.
        let close_err = reply.close(ctx.surface.as_ref(), (&text, true), TextClose::Plain).await.err();
        (Vec::new(), close_err)
    } else if notice.is_some() || synthetic_tool.is_some() {
        ctx.session.clear_announcements();
        reply.launches_ended(ctx.surface.as_ref(), ctx.stop, launched_rows).await;
        let _ = reply.close(ctx.surface.as_ref(), ("The agent's turn failed before this call ended.", true), TextClose::Plain).await;
        (Vec::new(), None)
    } else {
        reply.launches_ended(ctx.surface.as_ref(), ctx.release, launched_rows).await;
        let mode = if refused_by_text { TextClose::Plain } else { TextClose::FinalOrDefer };
        if refused_by_text {
            ctx.session.clear_announcements();
        }
        match reply.close(ctx.surface.as_ref(), ("Still running in the agent's background.", false), mode).await {
            Ok(background) => (background, None),
            Err(err) => (Vec::new(), Some(err)),
        }
    };
    ctx.session.detach(stream, background).await;
    let answer = answer.unwrap_or(Value::Null);
    let timing = timing_of(ctx.started_at_ms, reply.model_time.worked_ms(ctx.answered_at), (ctx.context.now_ms)());
    if let Some(usage) = usage_of(&answer, ctx.reported, reply.cost, ctx.context, timing, ctx.tool_calls) {
        let _ = ctx.surface.usage(usage).await;
    }
    if let Some(synthetic) = synthetic_tool {
        return TurnEnd::Failed {
            message: format!("Rejected turn: model printed synthetic tool call/result text ({}) without invoking any tool.", synthetic.kind),
            code: None,
            reported: false,
        };
    }
    // A reply, or a notice, that is the agent's word that the account may not use it is no answer to the
    // prompt: the turn is refused, in the agent's own words. A notice of another failure fails the turn.
    match (notice, close_err) {
        (Some(notice), _) if refuses(&notice) => TurnEnd::Refused { message: notice },
        (Some(notice), _) => failure(quirks, notice, None, None),
        (None, Some(RunError::Cancelled)) => TurnEnd::Interrupted,
        (None, Some(err)) => TurnEnd::Failed { message: format!("The turn's final reply could not be saved: {err:?}"), code: None, reported: false },
        (None, None) if refused_by_text => TurnEnd::Refused { message: reply.said.trim().to_owned() },
        (None, None) => {
            if let Some(why) = short {
                let _ = ctx.surface.notice(format!("{} stopped early: {why}.", ctx.session.preset.label), true).await;
            }
            TurnEnd::Completed { text: std::mem::take(&mut reply.last_text), stop_reason, tool_calls: ctx.tool_calls }
        }
    }
}

async fn settle_turn_end(
    reply: &mut Reply<'_>,
    ctx: &TurnSettleContext<'_>,
    stream: mpsc::UnboundedReceiver<Incoming>,
    launched_rows: &mut mpsc::UnboundedReceiver<LaunchedResult>,
    ended: Ended,
) -> TurnEnd {
    let cancelled_by_agent = matches!(&ended, Ended::Agent(Some(Ok(answer))) if answer.get("stopReason").and_then(Value::as_str) == Some("cancelled"));
    match ended {
        Ended::Agent(Some(Err(error))) => {
            ctx.session.clear_announcements();
            reply.launches_ended(ctx.surface.as_ref(), ctx.stop, launched_rows).await;
            reply.report_tool_exclusions().await;
            let _ = reply.show_held().await;
            let _ = reply.close(ctx.surface.as_ref(), ("The agent's turn failed before this call ended.", true), TextClose::Plain).await;
            ctx.session.detach(stream, Vec::new()).await;
            let timing = timing_of(ctx.started_at_ms, reply.model_time.worked_ms(ctx.answered_at), (ctx.context.now_ms)());
            if let Some(usage) = usage_of(&Value::Null, ctx.reported, reply.cost, ctx.context, timing, ctx.tool_calls) {
                let _ = ctx.surface.usage(usage).await;
            }
            let detail = error.data_text();
            failure(&ctx.session.preset.quirks, error.message, detail, Some(error.code))
        }
        Ended::Agent(answer) if !cancelled_by_agent => settle_agent_completion(reply, ctx, stream, launched_rows, answer).await,
        Ended::Compact(due, effective_window, answer) => {
            reply.launches_ended(ctx.surface.as_ref(), ctx.stop, launched_rows).await;
            let _ = reply.show_held().await;
            let _ = reply.close(ctx.surface.as_ref(), ("Cancelled", true), TextClose::Plain).await;
            ctx.session.detach(stream, Vec::new()).await;
            let timing = timing_of(ctx.started_at_ms, reply.model_time.worked_ms(ctx.answered_at), (ctx.context.now_ms)());
            if let Some(usage) = usage_of(&answer, ctx.reported, reply.cost, ctx.context, timing, ctx.tool_calls) {
                let _ = ctx.surface.usage(usage).await;
            }
            TurnEnd::CompactNeeded {
                due,
                effective_window,
                tool_calls: ctx.tool_calls,
                withheld_tool_results: std::mem::take(&mut reply.withheld_tool_results),
            }
        }
        Ended::Hung => {
            ctx.session.cancel(ctx.prompt);
            ctx.session.end();
            reply.launches_ended(ctx.surface.as_ref(), ctx.stop, launched_rows).await;
            let _ = reply.show_held().await;
            let _ = reply.close(ctx.surface.as_ref(), ("The agent process stopped responding before this call ended.", true), TextClose::Plain).await;
            ctx.session.detach(stream, Vec::new()).await;
            TurnEnd::Failed { message: "The agent process stopped responding (hung).".to_owned(), code: Some(HUNG_PROCESS_CODE), reported: false }
        }
        Ended::Gone => {
            reply.launches_ended(ctx.surface.as_ref(), ctx.stop, launched_rows).await;
            let _ = reply.show_held().await;
            let _ = reply.close(ctx.surface.as_ref(), ("The agent's process ended before this call did.", true), TextClose::Plain).await;
            ctx.session.detach(stream, Vec::new()).await;
            TurnEnd::Failed { message: ctx.session.closed().to_string(), code: None, reported: false }
        }
        // The agent cancelled the prompt itself: keep any usage it reported with the cancel answer.
        Ended::Agent(answer) => {
            let answer = answer.and_then(Result::ok).unwrap_or(Value::Null);
            let closing = ctx.surface.closing();
            reply.launches_ended(closing.as_ref(), ctx.stop, launched_rows).await;
            let _ = reply.close(closing.as_ref(), ("Cancelled", true), TextClose::Plain).await;
            ctx.session.detach(stream, Vec::new()).await;
            let timing = timing_of(ctx.started_at_ms, reply.model_time.worked_ms(ctx.answered_at), (ctx.context.now_ms)());
            if let Some(usage) = usage_of(&answer, ctx.reported, reply.cost, ctx.context, timing, ctx.tool_calls) {
                let _ = closing.usage(usage).await;
            }
            TurnEnd::Interrupted
        }
        // The user stopped the turn, or the session is gone from under the turn: the agent is told to stop, and what
        // the turn showed is closed on a surface whose waits outlive the turn's token.
        Ended::Stopped | Ended::Surface => {
            ctx.session.cancel(ctx.prompt);
            let closing = ctx.surface.closing();
            reply.launches_ended(closing.as_ref(), ctx.stop, launched_rows).await;
            let _ = reply.close(closing.as_ref(), ("Cancelled", true), TextClose::Plain).await;
            ctx.session.detach(stream, Vec::new()).await;
            let timing = timing_of(ctx.started_at_ms, reply.model_time.worked_ms(ctx.answered_at), (ctx.context.now_ms)());
            if let Some(usage) = usage_of(&Value::Null, ctx.reported, reply.cost, ctx.context, timing, ctx.tool_calls) {
                let _ = closing.usage(usage).await;
            }
            TurnEnd::Interrupted
        }
    }
}

async fn run_inner(
    session: &Arc<AgentSession>,
    surface: Arc<dyn TurnSurface>,
    ask: Ask,
    mut context: TurnContext,
    hung_timeout: Option<std::time::Duration>,
) -> TurnEnd {
    let record = context.record.take();
    let started_at_ms = (context.now_ms)();
    let (waiting, mut stream, owed) = session.attach_reported(matches!(ask, Ask::Prompt(_)));
    let mut queued: VecDeque<Incoming> = waiting.into();
    let (launched, mut launched_rows) = mpsc::unbounded_channel();
    let stop = CancellationToken::new();
    let release = CancellationToken::new();
    let mut progress_rx = context.progress.as_ref().map(watch::Sender::subscribe);
    context.mark(|progress, now| progress.ask_start(now));
    let replying = matches!(ask, Ask::Reply);
    let mut reply = Reply {
        session,
        surface: surface.clone(),
        context: &context,
        replying,
        cwd: session.cwd.as_path().to_string_lossy().into_owned(),
        epoch: surface.call_epoch(),
        text: None,
        blank: String::new(),
        reasoning: None,
        calls: HashMap::new(),
        order: Vec::new(),
        late: 0,
        last_text: String::new(),
        marked: None,
        model_time: ModelTime::starting(started_at_ms),
        plans: 0,
        handed: 0,
        running: 0,
        planning: 0,
        launches: Vec::new(),
        launched,
        stop: stop.clone(),
        release: release.clone(),
        pictures: 0,
        shown: HashSet::new(),
        reports: HashSet::new(),
        listed: None,
        tools_digest: session.served_tools_digest(),
        said: String::new(),
        differ: LineDiffer::new(),
        seen_context: None,
        window: None,
        occupancy: None,
        appended: 0,
        step_context: crate::guards::StepContextTracker::default(),
        mid_turn_compact: None,
        saw_live_usage: false,
        mid_turn_disabled: false,
        withheld_tool_results: Vec::new(),
        cost: None,
        notice_buf: crate::fallback::QuotaNoticeBuffer::default(),
        draft: Draft::default(),
    };
    let Some(prompt) = send_turn_prompt(session, &surface, &context, ask, record).await else {
        session.end();
        session.detach(stream, Vec::new()).await;
        context.mark(|progress, now| progress.settle("done", now, false));
        return TurnEnd::Interrupted;
    };
    // Deliver, in the order the agent made them, its reports of its context that no turn told and the queue does not hold (those
    // dropped with what a cancel or an unread end let go). One the queue holds is told in its place there, and one made since the
    // attach is in the stream, behind what the agent sent before it. Those a stop leaves untold stay owed.
    for report in owed {
        if context.cancel.is_cancelled() {
            break;
        }
        if reply.context_reported(&Value::Null, Some(report), false).await.is_err() {
            reply.acknowledge();
            session.cancel(prompt);
            let closing = surface.closing();
            reply.launches_ended(closing.as_ref(), &stop, &mut launched_rows).await;
            let _ = reply.close(closing.as_ref(), ("Cancelled", true), TextClose::Plain).await;
            session.detach(stream, Vec::new()).await;
            context.mark(|progress, now| progress.settle("done", now, false));
            return TurnEnd::Interrupted;
        }
    }
    let mut loop_state = TurnLoopState {
        session,
        surface: &surface,
        context: &context,
        prompt,
        replying,
        hung_timeout,
        queued: &mut queued,
        stream: &mut stream,
        launched_rows: &mut launched_rows,
        progress_rx: &mut progress_rx,
    };
    let ended = drive_turn_loop(&mut reply, &mut loop_state).await;
    // The agent's time ends as its answer to the prompt arrives, or the turn stops: what the turn settles after it is not
    // the agent's.
    let answered_at = (context.now_ms)();
    let refuse_reason = if matches!(ended, Ended::Compact(..)) { "Context compacted; continuing in a fresh session." } else { "Cancelled" };
    let left_behind = matches!(reply.mid_turn_compact, Some(MidTurnCompact::Cancelling { .. })) && !matches!(ended, Ended::Compact(..));
    if left_behind && let Some(compaction) = &context.mid_turn_compaction {
        compaction.left_behind.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    for leftover in queued.drain(..) {
        match leftover {
            Incoming::Request { id, .. } => {
                session.refuse(id);
            }
            Incoming::Tool(ask) => {
                ask.refuse(refuse_reason);
            }
            _ => {}
        }
    }
    let tool_calls = reply.order.len() as u64 + reply.late + reply.handed;
    // Report only context updates actually observed and surfaced by this turn (including late updates from between turns).
    let reported = reply.seen_context.map(|(_, context)| context);
    reply.acknowledge();
    let settle_ctx = TurnSettleContext {
        session,
        surface: &surface,
        context: &context,
        prompt,
        started_at_ms,
        answered_at,
        reported,
        tool_calls,
        stop: &stop,
        release: &release,
    };
    let end = settle_turn_end(&mut reply, &settle_ctx, stream, &mut launched_rows, ended).await;
    if !matches!(end, TurnEnd::CompactNeeded { .. }) {
        context.settle_progress(&end);
    }
    end
}

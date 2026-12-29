//! One search turn: the prompt, the streamed updates, permission answers and teardown.

use std::collections::VecDeque;
use std::sync::Arc;

use easyhub_tools::web::AcpSearchRequest;
use easyhub_tools::web::NativeSource;
use easyhub_tools::web::SearchCall;
use serde_json::Value;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::connection::Incoming;
use crate::preset::Quirks;
use crate::session::AgentSession;
use crate::session::not_offered;
use crate::surface::TurnUsage;
use crate::turn::TurnEnd;

use super::extract::extract_calls_and_citations;
use super::now_ms;
use super::outcome::classify_reported_failure;
use super::outcome::fault_code;
use super::outcome::rpc_error_to_turn_end;
use super::outcome::usage_of;
use super::permission::SearchTurnState;
use super::permission::decide_search_permission;
use super::preset::search_prompt;

pub(super) struct SearchTurnOutcome {
    pub(super) end: TurnEnd,
    pub(super) calls: Vec<SearchCall>,
    pub(super) citations: Vec<NativeSource>,
    pub(super) usage: Option<TurnUsage>,
    pub(super) cancelled_prompt: Option<u64>,
}

/// What the agent asked the search that no turn reads any more is answered: a permission request is cancelled, any other
/// request refused as one not offered, and a call of a EasyHub tool refused.
pub(super) fn refuse_incoming_item(session: &AgentSession, item: Incoming) {
    match item {
        Incoming::Request { id, method, .. } if method == "session/request_permission" => session.refuse(id),
        Incoming::Request { id, method, .. } => {
            session.answer(id, Err(not_offered(&method)));
        }
        Incoming::Tool(ask) => {
            ask.refuse("EasyHub tools are unavailable in web-search-only sessions.");
        }
        _ => {}
    }
}

async fn drain_search_rpcs_and_detach(
    session: &Arc<AgentSession>,
    queue: VecDeque<Incoming>,
    mut stream: Option<tokio::sync::mpsc::UnboundedReceiver<Incoming>>,
    cancel_prompt: Option<u64>,
) {
    for item in queue {
        refuse_incoming_item(session, item);
    }
    // Keep `routing.turn` active while answering every message already in the stream, so `RegisteredSearchSession::drop`
    // cannot call `session.end()` early.
    if let Some(rx) = stream.as_mut() {
        while let Ok(item) = rx.try_recv() {
            refuse_incoming_item(session, item);
        }
    }
    let ended = match stream {
        Some(stream) => session.detach_quiet(stream).await,
        None => false,
    };
    if !ended && let Some(prompt_id) = cancel_prompt {
        session.cancel(Some(prompt_id));
    }
}

pub(super) struct SearchTurnTeardownState {
    pub(super) stream: Option<tokio::sync::mpsc::UnboundedReceiver<Incoming>>,
    pub(super) queue: VecDeque<Incoming>,
    pub(super) prompt_id: Option<u64>,
}

/// Unified RAII owner for a running search turn's stream and queued messages. Both explicit [`Self::teardown`] and [`Drop`]
/// launch the same single non-cancellable cleanup task so dropping during `teardown().await` or mid-turn never loses
/// queued refusals, detach, or deferred `session.end()`.
pub(super) struct SearchTurnGuard {
    session: Arc<AgentSession>,
    state: Option<SearchTurnTeardownState>,
    teardown_done: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl SearchTurnGuard {
    pub(super) fn new(session: Arc<AgentSession>, waiting: Vec<Incoming>, stream: tokio::sync::mpsc::UnboundedReceiver<Incoming>) -> Self {
        Self { session, state: Some(SearchTurnTeardownState { stream: Some(stream), queue: waiting.into(), prompt_id: None }), teardown_done: None }
    }

    pub(super) fn state_mut(&mut self) -> &mut SearchTurnTeardownState {
        self.state.as_mut().expect("search turn state held until teardown")
    }

    fn start_teardown(&mut self, cancel_prompt_on_drop: bool) {
        let Some(mut state) = self.state.take() else { return };
        let session = self.session.clone();
        let queue = std::mem::take(&mut state.queue);
        let stream = state.stream.take();
        let cancel_prompt = if cancel_prompt_on_drop { state.prompt_id.take() } else { None };
        if tokio::runtime::Handle::try_current().is_ok() {
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            drop(easyhub_rt::spawn("acp.search.turn_teardown", easyhub_rt::TaskClass::Work, async move {
                drain_search_rpcs_and_detach(&session, queue, stream, cancel_prompt).await;
                let _ = done_tx.send(());
            }));
            self.teardown_done = Some(done_rx);
        } else {
            session.end();
        }
    }

    pub(super) async fn teardown(&mut self) {
        self.start_teardown(false);
        if let Some(done_rx) = self.teardown_done.take() {
            let _ = done_rx.await;
        }
    }
}

impl Drop for SearchTurnGuard {
    fn drop(&mut self) {
        self.start_teardown(true);
    }
}

pub(super) async fn run_search_turn(session: &Arc<AgentSession>, quirks: &Quirks, request: &AcpSearchRequest, cancel: &CancellationToken) -> SearchTurnOutcome {
    let started_at_ms = now_ms();
    let (waiting, stream) = session.attach(true);
    let mut guard = SearchTurnGuard::new(session.clone(), waiting, stream);
    let prompt_text = search_prompt(request, session.take_unsent_prompt());
    let prompt_blocks = vec![json!({ "type": "text", "text": prompt_text })];

    let prompt_id = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            guard.teardown().await;
            return SearchTurnOutcome { end: TurnEnd::Interrupted, calls: Vec::new(), citations: Vec::new(), usage: None, cancelled_prompt: None };
        }
        () = session.gone().cancelled() => {
            let fault = session.closed();
            guard.teardown().await;
            return SearchTurnOutcome {
                end: TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false },
                calls: Vec::new(),
                citations: Vec::new(),
                usage: None,
                cancelled_prompt: None,
            };
        }
        sent = session.prompt(prompt_blocks) => match sent {
            Ok(id) => id,
            Err(fault) => {
                guard.teardown().await;
                return SearchTurnOutcome {
                    end: TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false },
                    calls: Vec::new(),
                    citations: Vec::new(),
                    usage: None,
                    cancelled_prompt: None,
                };
            }
        },
    };
    guard.state_mut().prompt_id = Some(prompt_id);

    let mut state = SearchTurnState::default();
    let mut cancelled_prompt = None;

    let ended: Result<Value, TurnEnd> = loop {
        let next = if let Some(item) = guard.state_mut().queue.pop_front() {
            Some(item)
        } else {
            let stream = guard.state_mut().stream.as_mut().expect("search turn stream held until teardown");
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    cancelled_prompt = Some(prompt_id);
                    break Err(TurnEnd::Interrupted);
                }
                () = session.gone().cancelled() => {
                    let fault = session.closed();
                    break Err(TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false });
                }
                item = stream.recv() => item,
            }
        };
        let Some(incoming) = next else {
            let fault = session.closed();
            break Err(TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false });
        };

        match incoming {
            Incoming::Notification { method, params, report } if method == "session/update" => {
                let update = &params["update"];
                state.handle_update(quirks, update, report);
            }
            Incoming::Request { id, method, params } if method == "session/request_permission" => {
                let (answer, _) = decide_search_permission(&params, &mut state);
                if cancel.is_cancelled() {
                    guard.state_mut().queue.push_front(Incoming::Request { id, method, params });
                    cancelled_prompt = Some(prompt_id);
                    break Err(TurnEnd::Interrupted);
                }
                if session.gone().is_cancelled() {
                    guard.state_mut().queue.push_front(Incoming::Request { id, method, params });
                    let fault = session.closed();
                    break Err(TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false });
                }
                // Granted or refused, the answer goes in behind what was written to the agent before it, cancelled where
                // it still waits there when the search is stopped; an input that takes nothing any more fails the search.
                if !session.answer_permission(id, answer, cancel) {
                    let fault = session.closed();
                    break Err(TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false });
                }
            }
            Incoming::Request { id, method, .. } => {
                if !session.answer(id, Err(not_offered(&method))) {
                    let fault = session.closed();
                    break Err(TurnEnd::Failed { message: fault.to_string(), code: fault_code(&fault), reported: false });
                }
            }
            Incoming::Tool(ask) => {
                ask.refuse("EasyHub tools are unavailable in web-search-only sessions.");
            }
            Incoming::Response { id, result } if id == prompt_id => {
                guard.state_mut().prompt_id = None;
                match result {
                    Ok(answer) => break Ok(answer),
                    Err(error) => break Err(rpc_error_to_turn_end(quirks, error)),
                }
            }
            Incoming::Notification { .. } | Incoming::Response { .. } => {}
        }
    };

    guard.teardown().await;
    if let Some((count, context)) = state.seen_context {
        session.mark_context_reported(count);
        let _ = context;
    }

    let (calls, citations) = extract_calls_and_citations(&state, &request.query);
    let end_ms = now_ms();
    let run_ms = (end_ms - started_at_ms).max(0) as u64;

    match ended {
        Ok(answer) => {
            let usage = usage_of(&answer, state.seen_context.map(|(_, ctx)| ctx), state.cost, &request.model, started_at_ms, run_ms, calls.len() as u64);
            // Finalize chunk-safe notice buffer so quota-exhaustion notices split across chunks or
            // arriving during search tool calls are caught before surfacing broken output.
            let (notice, is_quota, trailing) = state.notice_buf.finish(quirks, usage.is_some());
            if let Some(said) = notice {
                let code = is_quota.then_some(429);
                let end = classify_reported_failure(quirks, said, None, code);
                return SearchTurnOutcome { end, calls, citations, usage, cancelled_prompt };
            }
            if !trailing.is_empty() {
                state.answer.push_str(&trailing);
            }
            // Detect quota-exhaustion notices inside failed search tool outputs when no successful call ran.
            if calls.is_empty()
                && let Some(tool_quota) = state.tools.values().find_map(|tool| {
                    let result = tool.result_text();
                    crate::fallback::is_quota_exhaustion_text(&result).then_some(result)
                })
            {
                let end = classify_reported_failure(quirks, tool_quota, None, Some(429));
                return SearchTurnOutcome { end, calls, citations, usage, cancelled_prompt };
            }
            let final_text = state.answer.trim().to_owned();
            if calls.is_empty() && usage.is_none() && !final_text.is_empty() && crate::fallback::is_quota_exhaustion_text(&final_text) {
                let end = classify_reported_failure(quirks, final_text, None, Some(429));
                return SearchTurnOutcome { end, calls, citations, usage, cancelled_prompt };
            }
            if calls.is_empty() && !final_text.is_empty() && quirks.account_refusals.iter().any(|marker| final_text.contains(marker.as_str())) {
                return SearchTurnOutcome { end: TurnEnd::Refused { message: final_text }, calls, citations, usage, cancelled_prompt };
            }
            let stop_reason = answer.get("stopReason").and_then(Value::as_str).map(str::to_owned);
            // Re-extract citations now that any held answer chunk has been appended.
            let (calls, citations) = extract_calls_and_citations(&state, &request.query);
            SearchTurnOutcome {
                end: TurnEnd::Completed { text: final_text, stop_reason, tool_calls: calls.len() as u64 },
                calls,
                citations,
                usage,
                cancelled_prompt,
            }
        }
        Err(end) => {
            let usage = if state.seen_context.is_some() || state.cost.is_some() {
                Some(TurnUsage {
                    context: state.seen_context.map(|(_, ctx)| ctx),
                    cost: state.cost,
                    model: request.model.clone(),
                    tool_calls: calls.len() as u64,
                    started_at_ms,
                    request_ms: run_ms,
                    run_ms,
                    ..TurnUsage::default()
                })
            } else {
                None
            };
            SearchTurnOutcome { end, calls, citations, usage, cancelled_prompt }
        }
    }
}

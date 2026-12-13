//! One turn's drive: setup, the loop run and its outcome.

use super::*;

pub(super) async fn flush_buffered_switches(switch_bus: Option<&Arc<RouteSwitchBus>>, port: &RunPort) {
    if let Some(bus) = switch_bus {
        let closing = port.closing();
        for event in bus.drain_buffered() {
            let _ = closing.stage("route_switch".to_owned(), Some(event.to_value())).await;
        }
    }
}

/// What a stop that lands before the model loop needs of the run: the loop closes a stop that lands inside it
/// ([`close_cancelled`]); this closes one that ends the run's setup.
pub(super) struct BeforeLoop {
    pub(super) port: RunPort,
    pub(super) input_item: ItemId,
    pub(super) input_body: Value,
    pub(super) cancel: tokio_util::sync::CancellationToken,
    pub(super) signal: easyhub_agent::cancel::Cancel,
    /// Set once the run reaches its model loop.
    pub(super) asked: Arc<std::sync::atomic::AtomicBool>,
}

impl BeforeLoop {
    pub(super) async fn settle(self, outcome: RunOutcome) -> RunOutcome {
        let reported_failure = matches!(outcome, RunOutcome::Failed(_));
        let reason = self.signal.is_aborted().then(|| self.signal.reason());
        match setup_end(reported_failure, self.asked.load(Ordering::SeqCst), self.cancel.is_cancelled(), reason.as_deref()) {
            SetupEnd::AsReported => outcome,
            SetupEnd::Stalled => failed(reason.unwrap_or_default(), Value::Null),
            SetupEnd::Stopped => {
                // The run's token has fired: what closes the stopped turn is saved on a port whose waits outlive it.
                close_stopped_prompt(&self.port.closing(), &self.input_item, &self.input_body, self.signal.close_reason()).await;
                RunOutcome::Interrupted
            }
        }
    }
}

/// Closes a turn stopped before anything of it reached the conversation, for the stop's reason, on `port`: a user's stop
/// hands the prompt back (the rewind record at its row), and a stop that keeps it writes the interruption line after it.
pub(super) async fn close_stopped_prompt(port: &RunPort, input_item: &ItemId, input_body: &Value, reason: easyhub_agent::interrupt::AbortReason) {
    let Ok(input) = message_of(input_body) else { return };
    let (rewound, following) = stopped_prompt(&input, reason);
    if rewound {
        // A row the thread shows under another id is taken by the actor when the turn closes (`apply_reclaim`).
        if let Err(error) = port.prompt_rewound(input_item.clone()).await {
            tracing::warn!("[session] rewound prompt save failed: {error:?}");
        }
    }
    for message in &following {
        let item = ItemCommit { iid: new_item_id(), role: Some("user".to_owned()), model: true, visible: false, body: row_of(message), prompt: None };
        if let Err(error) = port.commit_item(item).await {
            tracing::warn!("[session] interrupted turn row save failed: {error:?}");
        }
    }
}

/// Where the skills a prompt loaded are stamped: the thread's row of that prompt.
pub(super) struct AppliedSkills {
    pub(super) parts: Arc<dyn RunParts>,
    pub(super) thread: ThreadId,
    /// The turn's input row, which the actor committed, and the message id it carries.
    pub(super) input: (Option<String>, ItemId),
}

/// What `beginTurn` (`tui/session/turn.mjs`) gave the turn, as its assistant rows and its completion take it.
pub(super) struct TurnStamp {
    /// `attemptId` and the route fields of the input row's `meta.transcript`
    /// (`persistedAssistantTranscriptMetadata`: the attempt and `transcriptRouteMetadataFields`).
    pub(super) carried: serde_json::Map<String, Value>,
    /// `rawTranscriptMeta.at`, else the ask's start.
    pub(super) started_at: i64,
    /// The turn's change-record key, which its completion names.
    pub(super) checkpoint_id: Option<String>,
    /// `pickDoneVerb(stats.turns)`.
    pub(super) verb: &'static str,
}

impl TurnStamp {
    pub(super) fn of(input_body: &Value, verb: &'static str, asked_at: i64) -> Option<Self> {
        let transcript = input_body.pointer("/meta/transcript")?.as_object()?;
        let text = |key: &str| transcript.get(key).and_then(Value::as_str).filter(|value| !value.is_empty());
        let carried = ["attemptId", "modelId", "model", "provider", "agent"]
            .into_iter()
            .filter_map(|key| text(key).map(|value| (key.to_owned(), json!(value))))
            .collect();
        Some(Self {
            carried,
            started_at: transcript.get("at").and_then(Value::as_i64).filter(|at| *at != 0).unwrap_or(asked_at),
            checkpoint_id: text("checkpointId").map(str::to_owned),
            verb,
        })
    }
}

/// A task that carries a turn's events to its session (the run's shown events, its commits): a replay's settled signal counts
/// it with the turn (easyhub-ai `replay_bytes::in_run`), so the turn is not settled while an event it sent is still on the way.
pub(super) fn turn_task<F: std::future::Future>(task: F) -> impl std::future::Future<Output = F::Output> {
    #[cfg(feature = "replay-bytes")]
    return easyhub_ai::transport::replay_bytes::in_run(task);
    #[cfg(not(feature = "replay-bytes"))]
    task
}

/// A [`turn_task`]'s wait for the turn's next event: a wait on the turn, parked for a replay's settled signal.
pub(super) fn turn_input<F: std::future::Future>(wait: F) -> impl std::future::Future<Output = F::Output> {
    #[cfg(feature = "replay-bytes")]
    return easyhub_ai::transport::replay_bytes::parked(wait);
    #[cfg(not(feature = "replay-bytes"))]
    wait
}

/// Whether a provider error is one of the runtime's own timeout or stall errors (`armTurnTimeoutOnProviderError`,
/// `turn-reap.mjs`): a code of `PROVIDER_TIMEOUT_CODES`, or Node's `streamStalled` flag. The flag is not a field
/// here; its producers are a stream watchdog's expiry (`timeout_phase`) and a stream cut after it showed text (a
/// truncated stream whose text was emitted).
pub(super) fn provider_timeout_or_stall(error: &easyhub_core_api::domain::provider::ProviderError) -> bool {
    use easyhub_core_api::domain::provider::TransportFault;
    matches!(error.code.as_deref(), Some("ESTREAMSTALL" | "EPROVIDERTIMEOUT" | "EGEMINITIMEOUT"))
        || error.timeout_phase.is_some()
        || (matches!(error.transport, Some(TransportFault::TruncatedStream)) && error.exposure.text_emitted)
}

/// What the progress watchdog of an unattended turn judges by.
pub(super) struct Watched<'a> {
    pub(super) parts: &'a Arc<dyn RunParts>,
    pub(super) thread: &'a ThreadId,
    /// The header the turn runs on: its agent's deadlines.
    pub(super) header: &'a easyhub_store::schema::record::Header,
    pub(super) hidden_agent: bool,
    /// The routed model's first-response budget; none for a turn no provider of EasyHub's answers.
    pub(super) budget: Option<easyhub_core_api::domain::provider::FirstResponseBudget>,
    pub(super) signal: &'a easyhub_agent::cancel::Cancel,
    pub(super) clock: &'a Arc<dyn Clock>,
    pub(super) failures: Option<Arc<dyn easyhub_agent::env::ToolFailureLog>>,
    /// When the ask started: the shells started from then on are the turn's.
    pub(super) asked_at: i64,
}

/// Arms the progress watchdog of an unattended turn, whoever answers it, over `snapshot`, the turn's progress as whoever does
/// its work marks it: a stall stops the turn with its shells reaped and the stop recorded.
pub(super) async fn arm_watchdog(watched: Watched<'_>, snapshot: impl Fn(i64) -> Option<Snapshot> + Send + 'static) -> Option<Watchdog> {
    let Watched { parts, thread, header, hidden_agent, budget, signal, clock, failures, asked_at } = watched;
    let agent = header.get("agent").and_then(Value::as_str).filter(|name| !name.is_empty());
    // `agentWatchdogOverrides`: the agent definition's first-response deadline and the routed
    // model's first-response budget.
    let overrides = Overrides {
        first_transport_timeout_ms: match agent {
            Some(name) => parts.first_response_timeout_ms(name).await,
            None => None,
        },
        provider_first_byte_timeout_ms: budget.map(|b| b.transport_ms),
        provider_first_output_timeout_ms: budget.map(|b| b.semantic_ms),
        ..Overrides::default()
    };
    let kind = AgentKind { name: agent, hidden: hidden_agent, stall_cap_idle_seconds: parts.stall_cap_idle_seconds(agent) };
    let policy = resolve_policy(kind, overrides, &|name: &str| std::env::var(name).ok());
    let (reaper, reaped_thread) = (parts.clone(), thread.clone());
    // The worker-turn registry's stop (`abortOnTimeout`, `agent-watchdog-registry.mjs:30-33`): the reap is armed, then the stop is
    // recorded with what the sweep judged, then the abort.
    let (stall_agent, site) = (agent.map(str::to_owned), StallSite::Registry { registration_id: registration_id() });
    let anchor_ts = clock.now_ms();
    Watchdog::arm(true, policy, signal.clone(), clock.clone(), snapshot, move |snapshot: &Snapshot, message: &str, now: i64| {
        reaper.reap_turn_shells(&reaped_thread, asked_at);
        if let Some(log) = failures {
            log.stall_abort(stall_abort_ctx(crate::run_host::watchdog::StallAbortInput {
                session_id: reaped_thread.as_str(),
                agent: stall_agent.as_deref(),
                site: &site,
                policy: &policy,
                anchor_ts,
                snapshot,
                message,
                now,
            }));
        }
    })
}

pub(super) async fn drive_turn(
    parts: Arc<dyn RunParts>,
    liveness: Arc<easyhub_services::task_reports::runtime_state::RuntimeLiveness>,
    search_usage: Arc<easyhub_tools::web::NativeSearchUsageSinks>,
    run: RunStart,
    asked: Arc<std::sync::atomic::AtomicBool>,
) -> RunOutcome {
    // A turn that begins on an outside agent's route and ends before it is that agent's (its start failed or was
    // stopped) leaves what the agent queued for it unanswered: the agent is told the turn was not run.
    // The route is the agent's where the turn starts on it, and where the turn's own start (a pick held for it, a
    // setting that moved) brings the session onto it.
    let agents = parts.outside_agents();
    let thread = run.thread.clone();
    let handover = Arc::new(AgentReach {
        begun: std::sync::atomic::AtomicBool::new(agents.as_ref().is_some_and(|agents| agents.serves(&run.header))),
        reached: std::sync::atomic::AtomicBool::new(false),
    });
    let outcome = drive_boxed(parts, liveness, search_usage, run, asked, handover.clone()).await;
    if let Some(agents) = agents
        && handover.begun.load(Ordering::SeqCst)
        && !handover.reached.load(Ordering::SeqCst)
    {
        let why = match &outcome {
            RunOutcome::Failed(error) => error.message.clone(),
            _ => "the turn was stopped before it started".to_owned(),
        };
        agents.unrun(&thread, &why).await;
    }
    outcome
}

const LEAVE_FAILED: &str = "the agent's session could not be removed from the session";

fn apply_header_change(header: &mut easyhub_store::schema::record::Header, change: easyhub_store::schema::record::HeaderChange) {
    for key in change.unset {
        header.shift_remove(&key);
    }
    header.extend(change.set);
}

/// A turn of the loop begins on `header`: the agent is told, and the session leaves it once its header no longer names
/// the agent's own session (one that stayed would be resumed later without the turns the loop ran meanwhile). A change
/// the store could not write is held by the session and written ahead of every record this turn stores; `Err(())` only
/// for a turn that is no longer the session's.
pub(super) async fn leave_agent(
    agents: &dyn OutsideAgents,
    thread: &ThreadId,
    header: &easyhub_store::schema::record::Header,
    port: &RunPort,
    handover: &AgentReach,
) -> Result<Option<easyhub_store::schema::record::HeaderChange>, ()> {
    let change = agents.loop_turn(thread, header);
    if let Some(change) = &change
        && port.save_header(change.clone()).await.is_err()
    {
        return Err(());
    }
    handover.reached.store(true, Ordering::SeqCst);
    Ok(change)
}

/// How far a turn got towards an outside agent.
pub(super) struct AgentReach {
    /// The turn was on an agent's route at some point of its start.
    pub(super) begun: std::sync::atomic::AtomicBool,
    /// The turn was handed to the agent, or the agent was told a turn of the loop began.
    pub(super) reached: std::sync::atomic::AtomicBool,
}

/// What a run of the loop left of its turn, for the agent a route hop hands the turn to.
struct LeftTurn {
    /// The rows the model context holds ahead of the turn's input.
    ahead: Vec<(ItemId, Value)>,
    /// The turn's input as it was sent.
    input: Value,
    /// The whole model context, the input in its place, when the run added to it; empty when it added nothing.
    taken_over: Vec<(ItemId, Value)>,
    /// Hidden rows already committed after the input before the loop ran (e.g. preloaded skill rows from an earlier ACP hop).
    committed_after_input: Vec<(ItemId, Value)>,
    /// The loop already produced work in this turn (committed at least one row after the turn's input).
    produced: bool,
}

/// The model context as the run left it, read as [`close_cancelled`] reads it: the context its last rewrite left ([`Base`])
/// and the turn's messages after it, each as the body it is stored as.
fn left_turn(sink: &PortSink, rows: &StoredRows, input_item: &ItemId, preloaded_after_input: &[(ItemId, Value)]) -> LeftTurn {
    use easyhub_agent::compact::execution_tail::MessageRows as _;
    let stored = |message: &AgentMessage| match rows.row(message) {
        Value::Null => row_of(message),
        body => body,
    };
    let base = lock(&sink.base);
    let turn = lock(&sink.turn);
    let mut context: Vec<(ItemId, Value)> = base.rows.iter().map(|(iid, row)| (iid.clone(), Base::body(row))).collect();
    let input = stored(&turn[0]);
    let input_msg_id = turn[0].message_id.as_deref();
    // The input is the turn's first message: a rewrite during the run (a replay strip on an earlier hop, or a
    // compaction) holds it among the rows it left.
    let at = if base.held == 0 {
        Some(context.len())
    } else {
        context.iter().rposition(|(iid, row)| {
            iid == input_item
                || input_msg_id.is_some_and(|id| message_of(row).ok().and_then(|m| m.message_id).as_deref() == Some(id))
                || (input_msg_id.is_none() && row == &input)
        })
    };
    let produced = turn.len() > 1;
    for (index, message) in turn.iter().enumerate().skip(base.held) {
        context.push((if index == 0 { input_item.clone() } else { sink.iid_of(message) }, stored(message)));
        if index == 0 && produced {
            context.extend(preloaded_after_input.iter().cloned());
        }
    }
    let len = context.len();
    match at {
        Some(at) if !produced && at + 1 == len => {
            context.truncate(at);
            let carried = if base.held == 0 { preloaded_after_input.to_vec() } else { Vec::new() };
            LeftTurn { ahead: context, input, taken_over: Vec::new(), committed_after_input: carried, produced: false }
        }
        Some(at)
            if !produced
                && !preloaded_after_input.is_empty()
                && context[at + 1..].len() == preloaded_after_input.len()
                && context[at + 1..].iter().zip(preloaded_after_input.iter()).all(|((iid, row), (piid, prow))| iid == piid || row == prow) =>
        {
            let carried = context[at + 1..].to_vec();
            context.truncate(at);
            LeftTurn { ahead: context, input, taken_over: Vec::new(), committed_after_input: carried, produced: false }
        }
        Some(at) => {
            LeftTurn { ahead: context[..at].to_vec(), input, taken_over: context, committed_after_input: Vec::new(), produced: produced || at + 1 < len }
        }
        None => LeftTurn { ahead: context.clone(), input, taken_over: context, committed_after_input: Vec::new(), produced },
    }
}

#[inline(never)]
fn drive_boxed(
    parts: Arc<dyn RunParts>,
    liveness: Arc<easyhub_services::task_reports::runtime_state::RuntimeLiveness>,
    search_usage: Arc<easyhub_tools::web::NativeSearchUsageSinks>,
    run: RunStart,
    asked: Arc<std::sync::atomic::AtomicBool>,
    handover: Arc<AgentReach>,
) -> Pin<Box<dyn Future<Output = RunOutcome> + Send>> {
    Box::pin(drive(parts, liveness, search_usage, run, asked, handover))
}

#[inline(never)]
fn drive_outside_boxed(outside: Outside) -> Pin<Box<dyn Future<Output = super::outside::OutsideOutcome> + Send>> {
    Box::pin(drive_outside(outside))
}

#[inline(never)]
fn run_agent_boxed(run: Run) -> Pin<Box<dyn Future<Output = Result<easyhub_agent::run::RunOutput, easyhub_agent::run::RunFailure>> + Send>> {
    Box::pin(run.run())
}

/// Invariant turn-wide handles shared across preflight, outside-agent hops, and model-loop phases.
struct DriveContext {
    parts: Arc<dyn RunParts>,
    liveness: Arc<easyhub_services::task_reports::runtime_state::RuntimeLiveness>,
    search_usage: Arc<easyhub_tools::web::NativeSearchUsageSinks>,
    prefix_guard: Arc<easyhub_core_session::session::PrefixGuardSlot>,
    thread: ThreadId,
    turn: TurnId,
    port: RunPort,
    context: easyhub_core_session::session::run::ModelContext,
    surface: tokio::sync::watch::Receiver<Arc<SessionSurface>>,
    progress: tokio::sync::watch::Sender<easyhub_core_run::run_host::progress::RunProgress>,
    tool_progress: Arc<RunToolProgress>,
    turn_messages: tokio::sync::watch::Sender<Arc<Vec<easyhub_core_session::session::transcript::LiveRow>>>,
    cancel: tokio_util::sync::CancellationToken,
    signal: easyhub_agent::cancel::Cancel,
    review: easyhub_core_session::session::turn_snapshot::TurnSnapshot,
    slot: Option<Arc<dyn easyhub_agent::env::Yielder>>,
    skill_selection: Option<String>,
    on_tool_result: Option<Arc<ToolResultCallback>>,
    notify: Option<easyhub_core_api::domain::tool::ToolNotify>,
    unattended: bool,
    verb: &'static str,
    input_item: ItemId,
    asked: Arc<std::sync::atomic::AtomicBool>,
    handover: Arc<AgentReach>,
    generation: u64,
    request: String,
    injected: bool,
    turn_transcript: Option<easyhub_core_session::session::transcript_writer::TurnTranscript>,
    turn_context: String,
    outside: Option<Arc<dyn OutsideAgents>>,
}

/// Per-turn mutable state produced by preparation and handed into preflight route selection.
struct PreparedTurn {
    header: easyhub_store::schema::record::Header,
    input_body: Value,
    stored_ids: Vec<ItemId>,
    prior: Vec<Value>,
    goal_reminder: Option<easyhub_core_session::session::goal_reminder::GoalReminder>,
    carried_notice: easyhub_core_session::session::prompt_notice::CarriedNotice,
    hints: ToolHints,
    rebound: bool,
    rebind_owed: bool,
}

/// State carried into a model-loop turn, either directly from preflight or after an outside hop.
struct LoopState {
    header: easyhub_store::schema::record::Header,
    input_body: Value,
    stored_ids: Vec<ItemId>,
    prior: Vec<Value>,
    goal_reminder: Option<easyhub_core_session::session::goal_reminder::GoalReminder>,
    carried_notice: easyhub_core_session::session::prompt_notice::CarriedNotice,
    hints: ToolHints,
    rebound: bool,
    rebind_owed: bool,
    preflight_loop: Option<super::PreflightLoop>,
    agent_refusal: Option<String>,
    already_carried: bool,
    committed_after_input: Vec<(ItemId, Value)>,
    carried_guards: Option<Arc<dyn TurnGuards>>,
    switch_notice: Option<String>,
}

/// Varying fields required when constructing an [`Outside`] run from a [`DriveContext`].
struct OutsideHandoff {
    hints: ToolHints,
    input_body: Value,
    stored_ids: Vec<ItemId>,
    prior: Vec<Value>,
    goal_reminder: Option<easyhub_core_session::session::goal_reminder::GoalReminder>,
    notice: easyhub_core_session::session::prompt_notice::CarriedNotice,
    rebound: bool,
    rebind_owed: bool,
    taken_over: Option<Vec<(ItemId, Value)>>,
    loop_produced: bool,
    guards: Option<Arc<dyn TurnGuards>>,
    committed_after_input: Vec<(ItemId, Value)>,
    already_carried: bool,
}

enum NextPhase {
    Outside(Box<Outside>),
    Loop(Box<LoopState>),
}

/// Result of hydrating stored prior rows, input row, and any preloaded post-input rows into
/// the model message list and sink history.
struct HydratedMessages {
    messages: Vec<AgentMessage>,
    input_text: String,
    preloaded_after_input: Vec<(ItemId, Value)>,
}

/// Runtime plumbing spun up around a single model-loop invocation and torn down once it settles.
struct LoopRuntime {
    sink: Arc<PortSink>,
    closing: Arc<PortObserver>,
    progress_pub: Arc<ProgressPublisher>,
    asked_at: i64,
    watchdog: Option<Watchdog>,
    quiet_watch: Option<QuietWatch>,
    forwarder: tokio::task::JoinHandle<()>,
    hears_search: easyhub_tools::web::Release,
    _reaction_scope: Option<super::super::reactions::ReactionScope>,
    guard_state: Arc<dyn TurnGuards>,
    observed: Arc<Mutex<Observed>>,
    rows: Arc<StoredRows>,
    preloaded_after_input: Vec<(ItemId, Value)>,
    input_text: String,
}

async fn stage_switch_events(port: &RunPort, events: Vec<easyhub_core_run::run_host::route_fallback::RouteSwitchEvent>) {
    if events.is_empty() {
        return;
    }
    let closing = port.closing();
    for event in events {
        let _ = closing.stage("route_switch".to_owned(), Some(event.to_value())).await;
    }
}

async fn stopped_outcome(closing: &RunPort, input_item: &ItemId, input_body: &Value, signal: &easyhub_agent::cancel::Cancel) -> RunOutcome {
    if signal.is_aborted() && is_watchdog_abort(&signal.reason()) {
        return failed(signal.reason(), Value::Null);
    }
    close_stopped_prompt(closing, input_item, input_body, signal.close_reason()).await;
    RunOutcome::Interrupted
}

impl DriveContext {
    fn publish_agent_route(&self, header: &easyhub_store::schema::record::Header) {
        if header.get("owner").and_then(Value::as_str) == Some("agent") {
            let route = ["provider", "model", "effort", "fast"].into_iter().filter_map(|key| Some((key.to_owned(), header.get(key)?.clone()))).collect();
            self.liveness.publish_request_route(self.thread.as_str(), route);
        }
    }

    fn build_outside(&self, agents: Arc<dyn OutsideAgents>, header: easyhub_store::schema::record::Header, handoff: OutsideHandoff) -> Box<Outside> {
        self.publish_agent_route(&header);
        Box::new(Outside {
            parts: self.parts.clone(),
            agents,
            thread: self.thread.clone(),
            turn: self.turn.clone(),
            header,
            port: self.port.clone(),
            context: self.context.clone(),
            surface: self.surface.clone(),
            progress: self.progress.clone(),
            tool_progress: self.tool_progress.clone(),
            hints: handoff.hints,
            cancel: self.cancel.clone(),
            signal: self.signal.clone(),
            review: self.review.clone(),
            input_body: handoff.input_body,
            input_item: self.input_item.clone(),
            stored_ids: handoff.stored_ids,
            prior: handoff.prior,
            injected: self.injected,
            goal_reminder: handoff.goal_reminder,
            notice: handoff.notice,
            transcript: self.turn_transcript.clone(),
            turn_context: self.turn_context.clone(),
            unattended: self.unattended,
            generation: self.generation,
            request: self.request.clone(),
            asked: self.asked.clone(),
            handover: self.handover.clone(),
            rebound: handoff.rebound,
            rebind_owed: handoff.rebind_owed,
            slot: self.slot.clone(),
            notify: self.notify.clone(),
            on_tool_result: self.on_tool_result.clone(),
            taken_over: handoff.taken_over,
            loop_produced: handoff.loop_produced,
            guards: handoff.guards,
            skill_selection: self.skill_selection.clone(),
            committed_after_input: handoff.committed_after_input,
            already_carried: handoff.already_carried,
        })
    }

    /// Single-pass pre-flight route selection: awaits cold ACP readiness, checks primary recovery
    /// across HTTP↔ACP, and selects the initial [`NextPhase`] (Outside or Loop).
    async fn select_initial_phase(&self, prepared: PreparedTurn) -> Result<NextPhase, RunOutcome> {
        let PreparedTurn { header, input_body, stored_ids, prior, goal_reminder, carried_notice, hints, rebound, rebind_owed } = prepared;
        match self.parts.preflight_turn(&self.thread, &self.turn, &header, &self.cancel).await {
            Ok(super::PreflightTurn::Cancelled { switch_events }) => {
                stage_switch_events(&self.port, switch_events).await;
                Err(RunOutcome::Interrupted)
            }
            Ok(super::PreflightTurn::Outside { header: mut next_header, notice, switch_events, leave_old_agent }) => {
                stage_switch_events(&self.port, switch_events).await;
                let Some(agents) = self.outside.clone() else {
                    return Err(failed("the selected route requires an outside agent host", Value::Null));
                };
                if leave_old_agent {
                    let closing = self.port.closing();
                    match leave_agent(agents.as_ref(), &self.thread, &header, &closing, &self.handover).await {
                        Ok(Some(change)) => apply_header_change(&mut next_header, change),
                        Ok(None) => {}
                        Err(()) => return Err(failed(LEAVE_FAILED, Value::Null)),
                    }
                    if self.cancel.is_cancelled() || self.signal.is_aborted() {
                        return Err(stopped_outcome(&closing, &self.input_item, &input_body, &self.signal).await);
                    }
                }
                if let Some(notice) = notice {
                    let _ = self.port.notice(notice, easyhub_agent::env::Tone::Info).await;
                }
                Ok(NextPhase::Outside(self.build_outside(
                    agents,
                    next_header,
                    OutsideHandoff {
                        hints,
                        input_body,
                        stored_ids,
                        prior,
                        goal_reminder,
                        notice: carried_notice,
                        rebound,
                        rebind_owed,
                        taken_over: None,
                        loop_produced: false,
                        guards: None,
                        committed_after_input: Vec::new(),
                        already_carried: false,
                    },
                )))
            }
            Ok(super::PreflightTurn::Loop(landed)) => Ok(NextPhase::Loop(Box::new(LoopState {
                header,
                input_body,
                stored_ids,
                prior,
                goal_reminder,
                carried_notice,
                hints,
                rebound,
                rebind_owed,
                preflight_loop: Some(*landed),
                agent_refusal: None,
                already_carried: false,
                committed_after_input: Vec::new(),
                carried_guards: None,
                switch_notice: None,
            }))),
            Ok(super::PreflightTurn::Continue) => {
                let mut agent_refusal = None;
                if let Some(agents) = self.outside.clone()
                    && agents.serves(&header)
                {
                    agent_refusal = agents.refusal(&header);
                    if agent_refusal.is_none() {
                        return Ok(NextPhase::Outside(self.build_outside(
                            agents,
                            header,
                            OutsideHandoff {
                                hints,
                                input_body,
                                stored_ids,
                                prior,
                                goal_reminder,
                                notice: carried_notice,
                                rebound,
                                rebind_owed,
                                taken_over: None,
                                loop_produced: false,
                                guards: None,
                                committed_after_input: Vec::new(),
                                already_carried: false,
                            },
                        )));
                    }
                }
                Ok(NextPhase::Loop(Box::new(LoopState {
                    header,
                    input_body,
                    stored_ids,
                    prior,
                    goal_reminder,
                    carried_notice,
                    hints,
                    rebound,
                    rebind_owed,
                    preflight_loop: None,
                    agent_refusal,
                    already_carried: false,
                    committed_after_input: Vec::new(),
                    carried_guards: None,
                    switch_notice: None,
                })))
            }
            Err(error) => Err(RunOutcome::Failed(error)),
        }
    }

    /// Drives outside-agent execution across any number of outside-to-outside route hops until
    /// either the turn finishes (`Err(RunOutcome)`) or switches into the model loop (`Ok(LoopState)`).
    async fn drive_outside_until_loop(&self, mut outside_run: Box<Outside>) -> Result<LoopState, RunOutcome> {
        loop {
            match drive_outside_boxed(*outside_run).await {
                super::outside::OutsideOutcome::Done(outcome) => return Err(outcome),
                super::outside::OutsideOutcome::SwitchOutside { header: mut next_header, notice, switch_bus, state } => {
                    let closing = self.port.closing();
                    let Some(agents) = self.outside.clone() else {
                        flush_buffered_switches(switch_bus.as_ref(), &closing).await;
                        return Err(failed("the selected route requires an outside agent host", Value::Null));
                    };
                    match leave_agent(agents.as_ref(), &self.thread, &state.old_header, &closing, &self.handover).await {
                        Ok(Some(change)) => apply_header_change(&mut next_header, change),
                        Ok(None) => {}
                        Err(()) => {
                            flush_buffered_switches(switch_bus.as_ref(), &closing).await;
                            return Err(failed(LEAVE_FAILED, Value::Null));
                        }
                    }
                    flush_buffered_switches(switch_bus.as_ref(), &closing).await;
                    if self.cancel.is_cancelled() || self.signal.is_aborted() {
                        return Err(stopped_outcome(&closing, &self.input_item, &state.input_body, &self.signal).await);
                    }
                    if let Some(notice) = notice {
                        let _ = self.port.notice(notice, easyhub_agent::env::Tone::Info).await;
                    }
                    outside_run = self.build_outside(
                        agents,
                        next_header,
                        OutsideHandoff {
                            hints: ToolHints::start(self.progress.subscribe(), self.port.clone()),
                            input_body: state.input_body,
                            stored_ids: state.stored_ids,
                            prior: state.prior,
                            goal_reminder: state.goal_reminder,
                            notice: state.notice,
                            rebound: false,
                            rebind_owed: false,
                            taken_over: None,
                            loop_produced: false,
                            guards: Some(state.guards),
                            committed_after_input: state.committed_after_input,
                            already_carried: true,
                        },
                    );
                }
                super::outside::OutsideOutcome::SwitchLoop { preflight, notice, state } => {
                    if self.cancel.is_cancelled() || self.signal.is_aborted() {
                        let closing = self.port.closing();
                        if let Some(agents) = &self.outside
                            && preflight.leave_old_agent
                        {
                            let _ = leave_agent(agents.as_ref(), &self.thread, &state.old_header, &closing, &self.handover).await;
                        }
                        flush_buffered_switches(Some(&preflight.switch_bus), &closing).await;
                        return Err(stopped_outcome(&closing, &self.input_item, &state.input_body, &self.signal).await);
                    }
                    return Ok(LoopState {
                        header: state.old_header,
                        input_body: state.input_body,
                        stored_ids: state.stored_ids,
                        prior: state.prior,
                        goal_reminder: state.goal_reminder,
                        carried_notice: state.notice,
                        hints: ToolHints::start(self.progress.subscribe(), self.port.clone()),
                        rebound: false,
                        rebind_owed: false,
                        preflight_loop: Some(*preflight),
                        agent_refusal: None,
                        already_carried: true,
                        committed_after_input: state.committed_after_input,
                        carried_guards: Some(state.guards),
                        switch_notice: notice,
                    });
                }
            }
        }
    }

    /// Runs one model-loop turn from route assembly through execution and settlement, returning
    /// `Ok(NextPhase::Outside(..))` only if a mid-turn route hop hands execution to an outside agent.
    async fn drive_loop_turn(&self, state: LoopState) -> Result<NextPhase, RunOutcome> {
        let LoopState {
            mut header,
            input_body,
            stored_ids,
            prior,
            goal_reminder,
            carried_notice,
            hints,
            rebound,
            rebind_owed,
            preflight_loop,
            agent_refusal,
            already_carried,
            committed_after_input,
            carried_guards,
            mut switch_notice,
        } = state;
        let quiet_changes = self.progress.subscribe();
        let watched = self.progress.subscribe();
        let switch_bus = preflight_loop.as_ref().map(|p| p.switch_bus.clone());
        let assembled = self
            .assemble_loop_route(
                &mut header,
                AssembleRouteInput { input_body: &input_body, prior: &prior, preflight_loop, agent_refusal, carried_guards, switch_bus: switch_bus.as_ref() },
            )
            .await?;
        if let Some(notice) = switch_notice.take() {
            let _ = self.port.notice(notice, easyhub_agent::env::Tone::Info).await;
        }
        // From here the turn is on the header it was assembled on: a preflight fallback landed it on another route.
        let (run, runtime) = self
            .prepare_loop_run(
                assembled,
                LoopPrepInput {
                    input_body,
                    stored_ids,
                    prior,
                    goal_reminder: goal_reminder.as_ref(),
                    carried_notice: &carried_notice,
                    rebound,
                    rebind_owed,
                    already_carried,
                    committed_after_input,
                    quiet_changes,
                    watched,
                    switch_bus: switch_bus.as_ref(),
                },
            )
            .await?;

        // The loop closes a stop from here on (`close_cancelled`); one that ended the setup above is `BeforeLoop`'s.
        self.asked.store(true, Ordering::SeqCst);
        // Node's `_api_call_with_interrupt` spans `agentLoop`: an abort inside reads "during call".
        runtime.progress_pub.model_loop(true);
        let result = run_agent_boxed(run).await;
        runtime.progress_pub.model_loop(false);
        let LoopRuntime {
            sink,
            closing,
            progress_pub,
            asked_at,
            watchdog,
            quiet_watch,
            forwarder,
            hears_search,
            _reaction_scope,
            guard_state,
            observed,
            rows,
            preloaded_after_input,
            input_text,
        } = runtime;
        // `releaseWebSearchUsage?.()` after `askSession`.
        drop(hears_search);
        // The model work is over: the watchdog, which judges only that, stops here.
        drop(watchdog);
        closing.end_reasoning();
        // No hint is published once the run's outcome is on its way: the run owns the runtime section.
        hints.finish().await;
        if let Some(quiet_watch) = quiet_watch {
            quiet_watch.finish().await;
        }
        let end_port = self.port.closing();
        let saved = self.persist_run_carry(&end_port, &guard_state, &result).await;
        match result {
            Ok(output) => Err(self
                .settle_completed_loop(
                    output,
                    CompletedLoopContext {
                        end_port: &end_port,
                        sink: &sink,
                        closing: &closing,
                        forwarder,
                        switch_bus: switch_bus.as_ref(),
                        progress_pub: &progress_pub,
                        asked_at,
                    },
                )
                .await),
            Err(failure) => {
                self.settle_failed_loop(
                    failure,
                    FailedLoopContext {
                        end_port: &end_port,
                        sink: &sink,
                        closing: &closing,
                        forwarder,
                        switch_bus: switch_bus.as_ref(),
                        progress_pub: &progress_pub,
                        asked_at,
                        rows: &rows,
                        observed: &observed,
                        input_text: &input_text,
                        preloaded_after_input: &preloaded_after_input,
                        saved,
                        goal_reminder,
                        carried_notice,
                        guard_state,
                    },
                )
                .await
            }
        }
    }

    async fn assemble_loop_route(&self, header: &mut easyhub_store::schema::record::Header, input: AssembleRouteInput<'_>) -> Result<Assembled, RunOutcome> {
        let AssembleRouteInput { input_body, prior, preflight_loop, agent_refusal, carried_guards, switch_bus } = input;
        // A route that hops off an agent leaves it once the hop is made: with no fallback the turn fails, and the session
        // keeps the agent's own session for the turn the agent can run.
        let leave_after_assemble = preflight_loop.as_ref().map_or_else(|| agent_refusal.is_some(), |p| p.leave_old_agent);
        if let Some(agents) = &self.outside
            && !leave_after_assemble
        {
            match leave_agent(agents.as_ref(), &self.thread, header, &self.port, &self.handover).await {
                Ok(Some(change)) => apply_header_change(header, change),
                Ok(None) => {}
                Err(()) => {
                    flush_buffered_switches(switch_bus, &self.port).await;
                    return Err(failed(LEAVE_FAILED, Value::Null));
                }
            }
        }
        let surface_now = self.surface.borrow().clone();
        let assemble_input = AssembleInput {
            thread: &self.thread,
            turn: &self.turn,
            header,
            surface: surface_now,
            port: &self.port,
            surface_rx: self.surface.clone(),
            slot: self.slot.clone(),
            skill_selection: self.skill_selection.clone(),
            prior,
            generation: self.generation,
            request: &self.request,
            injected: self.injected,
            cancel: &self.cancel,
            unattended: self.unattended,
            notify: self.notify.clone(),
            progress: self.tool_progress.clone(),
            agent_refusal: agent_refusal.as_deref(),
            guards: carried_guards,
        };
        let landed_leave = preflight_loop.as_ref().is_some_and(|p| p.landed && p.leave_old_agent);
        let assembled = match preflight_loop {
            Some(preflight) => self.parts.assemble_preflight(assemble_input, preflight).await,
            None => self.parts.assemble(assemble_input).await,
        };
        let mut assembled = match assembled {
            Ok(assembled) => assembled,
            Err(error) => {
                let closing = self.port.closing();
                if let Some(agents) = &self.outside
                    && landed_leave
                {
                    let _ = leave_agent(agents.as_ref(), &self.thread, header, &closing, &self.handover).await;
                }
                flush_buffered_switches(switch_bus, &closing).await;
                return Err(RunOutcome::Failed(error));
            }
        };
        if let Some(agents) = &self.outside
            && leave_after_assemble
        {
            let closing = self.port.closing();
            match leave_agent(agents.as_ref(), &self.thread, header, &closing, &self.handover).await {
                Ok(Some(change)) => apply_header_change(&mut assembled.header, change),
                Ok(None) => {}
                Err(()) => {
                    flush_buffered_switches(switch_bus, &closing).await;
                    return Err(failed(LEAVE_FAILED, Value::Null));
                }
            }
            if self.cancel.is_cancelled() || self.signal.is_aborted() {
                flush_buffered_switches(switch_bus, &closing).await;
                return Err(stopped_outcome(&closing, &self.input_item, input_body, &self.signal).await);
            }
        }
        Ok(assembled)
    }

    async fn prepare_loop_run(&self, assembled: Assembled, prep: LoopPrepInput<'_>) -> Result<(Run, LoopRuntime), RunOutcome> {
        let Assembled {
            header,
            provider,
            tools,
            mut tool_env,
            gate,
            worktree,
            mut config,
            clock,
            decider,
            guards,
            compactor,
            route,
            skills,
            hooks,
            reuse,
            reactions,
            reaction_scope,
            rows,
            tail,
            side,
            step_judge,
            artifacts,
            images,
            failures,
            blobs,
            mut carry,
        } = assembled;
        // The actor incarnation's guard: the request its last completed turn settled on, on this lineage (a route switch or a
        // rewrite names a new one); a replacement actor holds none.
        carry.prefix_guard = self.prefix_guard.for_header(&header);
        let failures =
            failures.map(|inner| Arc::new(SensitiveFailures { inner, context: self.context.clone() }) as Arc<dyn easyhub_agent::env::ToolFailureLog>);
        // The turn's tools publish each edit's card diff to the same review (`registerEditToolUiDiff`).
        tool_env.review = Some(self.review.api());
        // The turn's workspace is final: take the baseline in the background; no tool runs before it.
        self.review.start(&worktree);
        let (input_body, retried) = if prep.already_carried {
            let mut input_body = prep.input_body;
            stamp_outgoing_effort(&mut input_body, &config);
            (input_body, false)
        } else {
            let carried = carry_turn(Carry {
                parts: &self.parts,
                thread: &self.thread,
                header: &header,
                port: &self.port,
                stored_ids: &prep.stored_ids,
                prior: &prep.prior,
                input_item: &self.input_item,
                input_body: prep.input_body,
                injected: self.injected,
                turn_context: &self.turn_context,
                goal_reminder: prep.goal_reminder,
                notice: prep.carried_notice,
                hidden_agent: config.hidden_agent,
                config: Some(&config),
                clock: &clock,
                blobs: &blobs,
                guards: &guards,
                rebound: prep.rebound,
                rebind_owed: prep.rebind_owed,
            })
            .await;
            match carried {
                Ok(carried) => carried,
                Err(outcome) => {
                    flush_buffered_switches(prep.switch_bus, &self.port).await;
                    return Err(outcome);
                }
            }
        };
        let input = match message_of(&input_body) {
            Ok(input) => input,
            Err(error) => {
                flush_buffered_switches(prep.switch_bus, &self.port).await;
                return Err(failed(format!("the turn's input row is not a model message: {error}"), input_body));
            }
        };
        let live = LiveTurnPublisher::new(self.turn_messages.clone());
        let streaming = Arc::new(Mutex::new(Segments::default()));
        let stamp = TurnStamp::of(&input_body, self.verb, clock.now_ms());
        let observed = Arc::new(Mutex::new(Observed::default()));
        let applied = AppliedSkills { parts: self.parts.clone(), thread: self.thread.clone(), input: (input.message_id.clone(), self.input_item.clone()) };
        let (shown_tx, shown_rx) = mpsc::unbounded_channel::<Shown>();
        let sink = PortSink::spawn(
            self.port.clone(),
            rows.clone(),
            live.clone(),
            (streaming.clone(), observed.clone()),
            (clock.clone(), blobs),
            (self.on_tool_result.clone(), shown_tx.clone()),
            (stamp, applied),
        );
        let hydrated = self
            .hydrate_loop_messages(HydrateMessagesInput {
                header: &header,
                sink: &sink,
                rows: &rows,
                stored_ids: prep.stored_ids,
                prior: prep.prior,
                input,
                input_body,
                committed_after_input: prep.committed_after_input,
                switch_bus: prep.switch_bus,
            })
            .await?;

        let progress_pub = Arc::new(ProgressPublisher::new(self.progress.clone(), clock.clone()));
        progress_pub.ask_start();
        let asked_at = clock.now_ms();
        // The progress watchdog judges the model work from the ask on, and only a run no person is
        // attached to (Node arms it per worker turn once the ask has started).
        let watchdog = if self.unattended {
            // The assembled route's model and parameters: the provider is the one the assembly chose, which a preflight fallback
            // moved off the header this turn started from.
            let budget = provider.first_response_budget(&config.model, config.options.model_parameters.as_ref().filter(|parameters| parameters.is_object()));
            let watched_turn = Watched {
                parts: &self.parts,
                thread: &self.thread,
                header: &header,
                hidden_agent: config.hidden_agent,
                budget,
                signal: &self.signal,
                clock: &clock,
                failures: failures.clone(),
                asked_at,
            };
            let watched_rx = prep.watched;
            arm_watchdog(watched_turn, move |now| watched_rx.borrow().snapshot(now)).await
        } else {
            None
        };
        // The quiet-time cue of a turn a person watches (`startQuietWatch` in the lead turn, `turn.mjs:781`), against the lead's warn point.
        let quiet_watch = (!self.unattended).then(|| {
            let warn_ms = easyhub_agent::agent_tool::watchdog::stall_warn_ms(AgentKind { name: Some("lead"), ..AgentKind::default() }, &|name: &str| {
                std::env::var(name).ok()
            });
            QuietWatch::start(prep.quiet_changes, self.port.clone(), clock.clone(), Arc::new(TimerWait), warn_ms as f64)
        });
        flush_buffered_switches(prep.switch_bus, &self.port).await;
        if let Some(bus) = prep.switch_bus {
            bus.attach(shown_tx.clone());
        }
        let forwarder = spawn_forwarder(self.port.clone(), shown_rx, self.cancel.clone());
        // `registerNativeWebSearchUsageSink(session.id, options.onNativeWebSearchUsage)` (`turn-run.mjs`): from the first send to the
        // ask's end the newest entry of this thread's session hears every search the turn runs, in the order the other reports reach the port.
        let search_tx = shown_tx.clone();
        let hears_search = self.search_usage.register(
            self.thread.as_str(),
            Arc::new(move |delta| {
                let _ = search_tx.send(Shown::SearchUsage(delta));
            }),
        );
        let agent_route = (header.get("owner").and_then(Value::as_str) == Some("agent")).then(|| (self.liveness.clone(), self.thread.clone()));
        let observer = Arc::new(PortObserver {
            observed: observed.clone(),
            progress: progress_pub.clone(),
            out: shown_tx,
            streaming,
            reasoning: Mutex::new(None),
            last_send_tools: Mutex::new(Default::default()),
            chunked: Default::default(),
            live: live.clone(),
            rows: rows.clone(),
            cancel: self.cancel.clone(),
            requests: std::sync::atomic::AtomicU32::new(0),
            streamed_calls: Mutex::new(Vec::new()),
            held_early: Mutex::new(None),
            task_waits: Mutex::default(),
            context: self.context.clone(),
            sink: sink.clone(),
            transcript: self.turn_transcript.clone(),
            agent_route,
        });
        let closing = observer.clone();

        config.thread_id = self.thread.clone();
        config.turn_id = self.turn.clone();
        config.signal = Some(self.signal.clone());
        config.first_request_after = Some(Ticket(0));
        config.select_input_skills = !self.injected && !retried && !prep.already_carried;
        // Only the gate's refusal (a stale request) reloads the history: a run without one has nothing to reload for.
        config.history =
            config.options.tail_gate.clone().map(|gate| {
                Arc::new(ReloadedHistory { sink: sink.clone(), context: self.context.clone(), gate }) as Arc<dyn easyhub_agent::env::StoredHistory>
            });
        let gate: Arc<dyn ToolGate> = Arc::new(ReviewGate::new(
            self.review.clone(),
            gate(GateContext { observer: observer.clone(), cancel: self.cancel.clone(), guards: guards.clone(), approvals: Arc::new(self.port.clone()) }),
        ));
        let skills = skills.map(|build| build(SkillContext { gate: gate.clone(), env: tool_env.clone(), cancel: self.cancel.clone() }));
        let guard_state = guards.clone();
        let env = RunEnv {
            clock,
            jitter: Arc::new(RandomJitter),
            waiter: Arc::new(TimerWait),
            decider,
            steer: Arc::new(SteerQueue::new(self.port.clone())),
            observer,
            sink: sink.clone(),
            gate,
            guards,
            compactor: compactor
                .map(|inner| Arc::new(super::super::goal_reminder_compactor::GoalReminderCompactor::new(inner, self.port.clone())) as Arc<dyn Compactor>),
            route,
            skills,
            hooks,
            reuse,
            reactions,
            tail,
            mcp: Some(Arc::new(ThreadMcp { parts: self.parts.clone(), thread: self.thread.clone(), surface: self.surface.clone() })),
            side,
            step_judge,
            artifacts,
            images,
            failures,
        };
        let run =
            Run::new(easyhub_agent::RunInputs { env, cancel: self.cancel.clone(), provider, tools, tool_env, config, messages: hydrated.messages, carry });
        let runtime = LoopRuntime {
            sink,
            closing,
            progress_pub,
            asked_at,
            watchdog,
            quiet_watch,
            forwarder,
            hears_search,
            _reaction_scope: reaction_scope,
            guard_state,
            observed,
            rows,
            preloaded_after_input: hydrated.preloaded_after_input,
            input_text: hydrated.input_text,
        };
        Ok((run, runtime))
    }

    async fn hydrate_loop_messages(&self, hydrate: HydrateMessagesInput<'_>) -> Result<HydratedMessages, RunOutcome> {
        let HydrateMessagesInput { header, sink, rows, stored_ids, prior, input, input_body, committed_after_input, switch_bus } = hydrate;
        // The system messages are the header's prompt fields, in Node's order and tiers (WP-PROMPT).
        let mut messages = system_messages(header);
        // The context before the input row with the item each message is, for the rewrite a cancelled turn ends with: each
        // message as its stored row (shared with the message), read back into the message only if the turn is cancelled, so
        // the turn holds no second copy of the conversation. The sink keeps it, and a rewrite of the context replaces it.
        let mut history: Vec<(ItemId, HistoryRow)> = Vec::new();
        let mut leading = true;
        for (iid, body) in stored_ids.into_iter().zip(prior) {
            // A stored row the codec cannot read fails the turn: dropping it would change the context. The row becomes the
            // message's own `stored` and the turn's registered body at once (one copy, shared).
            let message = match easyhub_agent::message_row::message_of_owned(body) {
                Ok(message) => message,
                Err((error, body)) => {
                    flush_buffered_switches(switch_bus, &self.port).await;
                    return Err(failed(format!("the model context holds a row this build cannot read: {error}"), body));
                }
            };
            if leading && is_stale_system_row(&message) {
                continue;
            }
            leading = false;
            if let Some(id) = &message.message_id {
                lock(&sink.iids).insert(id.clone(), iid.clone());
            }
            history.push((iid, HistoryRow::held(&message)));
            rows.record_stored(&message);
            messages.push(message);
        }
        sink.restart(history);
        let input_text = input.text();
        if let Some(id) = &input.message_id {
            lock(&sink.iids).insert(id.clone(), self.input_item.clone());
        }
        rows.record(&input, input_body);
        sink.seed(&input);
        messages.push(input);
        let preloaded_after_input = committed_after_input.clone();
        for (iid, body) in committed_after_input {
            let message = match easyhub_agent::message_row::message_of_owned(body) {
                Ok(message) => message,
                Err((error, body)) => {
                    flush_buffered_switches(switch_bus, &self.port).await;
                    return Err(failed(format!("the model context holds a row this build cannot read: {error}"), body));
                }
            };
            if let Some(id) = &message.message_id {
                lock(&sink.iids).insert(id.clone(), iid);
            }
            rows.record_stored(&message);
            messages.push(message);
        }
        Ok(HydratedMessages { messages, input_text, preloaded_after_input })
    }

    async fn persist_run_carry(
        &self,
        end_port: &RunPort,
        guard_state: &Arc<dyn TurnGuards>,
        result: &Result<easyhub_agent::run::RunOutput, easyhub_agent::run::RunFailure>,
    ) -> easyhub_store::schema::record::HeaderChange {
        // The guard state that outlives one ask lives on the session record (`session.todoCheck`, `session._repeat*`).
        // The run is over: what it leaves is saved whenever its token fires, before or after now (Node saves after the abort,
        // `finalizeCancelledTurn`, and settles a finished ask whatever a later stop does).
        let carry = match result {
            Ok(output) => &output.carry,
            Err(failure) => &failure.carry,
        };
        let mut set = carry.to_saved();
        if let Some(check) = guard_state.saved() {
            set.insert("todoCheck".into(), check);
        }
        // The turn's result as its owner gets it, whether or not its last reply has text: what the stored readers return.
        // A turn that did not finish leaves none, so they fall back to its rows.
        let mut unset = carry.cleared_saved_keys();
        match result {
            Ok(output) => {
                let report = output.response.report_content.as_deref().unwrap_or(&output.response.content);
                set.insert("lastHandoff".into(), Value::String(self.context.redact_text(report)));
                set.insert("lastHandoffTurn".into(), Value::String(self.turn.as_str().to_owned()));
            }
            Err(_) => unset.extend(["lastHandoff".to_owned(), "lastHandoffTurn".to_owned()]),
        }
        let saved = easyhub_store::schema::record::HeaderChange { set, unset, patch: Default::default() };
        let _ = end_port.save_header(saved.clone()).await;
        let kept = match result {
            Ok(output) => output.carry.prefix_guard.clone(),
            Err(_) => None,
        };
        self.prefix_guard.keep(kept);
        saved
    }

    async fn settle_completed_loop(&self, output: easyhub_agent::run::RunOutput, ctx: CompletedLoopContext<'_>) -> RunOutcome {
        let CompletedLoopContext { end_port, sink, closing, forwarder, switch_bus, progress_pub, asked_at } = ctx;
        // The loop ends on the terminal answer without committing it (Node's turn commit does):
        // history keeps only the terminal segment.
        let mut terminal = output.response.clone();
        if let Some(segment) = &output.response.history_content {
            terminal.content.clone_from(segment);
        }
        let mut transcript = output.transcript.clone();
        if let Some(mut message) = easyhub_agent::response::intermediate_message(&terminal) {
            message.message_id = Some(sink.message_id());
            message.turn_reminder.clone_from(&output.last_reminder);
            *lock(&sink.terminal) = Some((output.iterations, output.tool_calls_total));
            if let Err(error) = sink.commit(&message).await {
                sink.flush().await;
                // The turn ends once what it produced is forwarded, its media preparations done ([`Preparation`]).
                let _ = closing.barrier().await;
                if self.cancel.is_cancelled() {
                    let _ = forwarder.await;
                }
                flush_buffered_switches(switch_bus, &self.port).await;
                sink.live.clear();
                progress_pub.error();
                return failed(error.to_string(), Value::Null);
            }
            transcript.push(message);
        }
        sink.flush().await;
        // `settleAskTurn`: the ask's usage and transcript reach the header once every call's report
        // has (the port's lane keeps their order). Every media preparation of the turn is done by then ([`Preparation`]).
        let _ = closing.barrier().await;
        if self.cancel.is_cancelled() {
            let _ = forwarder.await;
        }
        flush_buffered_switches(switch_bus, &self.port).await;
        let settled = easyhub_core_session::session::run::Settled {
            transcript,
            usage: output.usage.clone(),
            last_turn_usage: output.last_turn_usage.clone(),
            tool_calls_total: output.tool_calls_total,
            send_tools: lock(&closing.last_send_tools).clone(),
            response_model: output.response.model.clone(),
            asked_at_ms: asked_at,
            input_excludes_cache: output.input_excludes_cache,
        };
        let _ = end_port.settled(settled).await;
        // `transcript.appendFinalAssistant(result)` (`turn-settle.mjs:44`): `historyContent ?? content`.
        if let Some(turn_transcript) = &self.turn_transcript {
            turn_transcript.final_text(output.response.history_content.as_deref().unwrap_or(&output.response.content));
        }
        // The `Stop` hook is not asked here: the agent loop asks it when the model ends its turn, so a block can
        // continue the turn (owner-approved difference from Node's `completeTurn`).
        sink.live.clear();
        progress_pub.done(output.response.content.trim().is_empty());
        if let Some(state) = output.provider_state.clone() {
            let _ = end_port.save_provider_state(Some(state)).await;
        }
        RunOutcome::Completed(Box::new(easyhub_agent::agent_tool::flow::seams::TurnResult {
            content: output.response.content.clone(),
            report_content: output.response.report_content.clone(),
            termination: output.termination,
            iterations: output.iterations,
            tool_calls_total: output.tool_calls_total,
            stop_reason: output.response.stop.as_ref().map(super::super::message_row::stop_name),
            receipts: output.receipts,
            recorded_commands: output.recorded_commands,
        }))
    }

    async fn settle_failed_loop(&self, failure: easyhub_agent::run::RunFailure, ctx: FailedLoopContext<'_>) -> Result<NextPhase, RunOutcome> {
        ctx.sink.flush().await;
        // The turn ends once what it produced is forwarded, its media preparations done ([`Preparation`]); a cancelled run's
        // forwarder is gone already, and this answers at once.
        let _ = ctx.closing.barrier().await;
        if self.cancel.is_cancelled() {
            let _ = ctx.forwarder.await;
        }
        flush_buffered_switches(ctx.switch_bus, &self.port).await;
        ctx.sink.live.clear();
        // The watchdog's abort is a stalled failure, not a user's interrupt: its sentence is
        // the error, and the partial output the sink just flushed goes to the owner.
        if self.signal.is_aborted() && is_watchdog_abort(&self.signal.reason()) {
            // The turn has unwound: sweep what it registered while stopping (`reapTurnShellJobs`).
            self.parts.reap_turn_shells(&self.thread, ctx.asked_at);
            close_stalled(ctx.end_port, ctx.sink, ctx.rows, ctx.observed).await;
            ctx.progress_pub.error();
            return Err(failed(self.signal.reason(), Value::Null));
        }
        if matches!(failure.error, AgentError::Aborted) || self.cancel.is_cancelled() {
            ctx.progress_pub.cancelling();
            close_cancelled(ctx.end_port, ctx.sink, ctx.rows, (&self.input_item, ctx.input_text), ctx.observed, self.signal.close_reason()).await;
            return Err(RunOutcome::Interrupted);
        }
        // A route hop moved the session onto an outside agent's route: the turn goes on on that agent, from what the run
        // left of it, as a provider's fallback goes on from it.
        if let AgentError::Outside(moved) = &failure.error
            && let Some(agents) = self.outside.clone().filter(|agents| agents.serves(&moved.header))
        {
            let mut header = moved.header.clone();
            apply_header_change(&mut header, ctx.saved);
            let left = left_turn(ctx.sink, ctx.rows, &self.input_item, ctx.preloaded_after_input);
            let (stored_ids, prior) = left.ahead.into_iter().unzip();
            return Ok(NextPhase::Outside(self.build_outside(
                agents,
                header,
                OutsideHandoff {
                    hints: ToolHints::start(self.progress.subscribe(), self.port.clone()),
                    input_body: left.input,
                    stored_ids,
                    prior,
                    goal_reminder: ctx.goal_reminder,
                    notice: ctx.carried_notice,
                    rebound: false,
                    rebind_owed: false,
                    taken_over: Some(left.taken_over),
                    loop_produced: left.produced,
                    guards: Some(ctx.guard_state),
                    committed_after_input: left.committed_after_input,
                    already_carried: true,
                },
            )));
        }
        // The turn's terminal error: a provider timeout or stall that ended it (a retry the turn recovered from never
        // reaches here) stops its shell work, while nothing else stopped the turn first
        // (`armTurnTimeoutOnProviderError` then `reapTurnShellJobs`, `ask-session.mjs`).
        if !self.signal.is_aborted() && matches!(&failure.error, AgentError::Provider(error) if provider_timeout_or_stall(error)) {
            self.parts.reap_turn_shells(&self.thread, ctx.asked_at);
        }
        ctx.progress_pub.error();
        let failure = failure.into_inner();
        let data = if failure.carried_report.is_empty() { Value::Null } else { json!({ "carriedReport": failure.carried_report }) };
        let data = easyhub_core_session::session::failure_record::with_skipped_fallbacks(data, failure.skipped_fallbacks);
        // A provider's refusal keeps what `turnFailureRecord` reads off it: kind, status, code, retry advice and
        // reset (`provider_turn_error`), named for the provider the run ended on; any other failure is its message.
        if let AgentError::Provider(error) = &failure.error {
            return Err(RunOutcome::Failed(provider_turn_error(error, &failure.provider, data)));
        }
        // The guard's refusal reads as `Session state changed unexpectedly.` (`err-text.mjs:274`, by its code).
        if matches!(failure.error, AgentError::PrefixMutation(_)) {
            return Err(failed("Session state changed unexpectedly.".to_owned(), data));
        }
        if matches!(failure.error, AgentError::CompactFailed(_)) {
            let mut fields = match data {
                Value::Object(fields) => fields,
                _ => serde_json::Map::new(),
            };
            fields.insert("failureReason".into(), Value::String(easyhub_agent::agent_tool::flow::worker_turns::COMPACT_FAILED_FAILURE.into()));
            return Err(failed(failure.error.to_string(), Value::Object(fields)));
        }
        Err(failed(failure.error.to_string(), data))
    }
}

struct AssembleRouteInput<'a> {
    input_body: &'a Value,
    prior: &'a [Value],
    preflight_loop: Option<super::PreflightLoop>,
    agent_refusal: Option<String>,
    carried_guards: Option<Arc<dyn TurnGuards>>,
    switch_bus: Option<&'a Arc<RouteSwitchBus>>,
}

struct HydrateMessagesInput<'a> {
    header: &'a easyhub_store::schema::record::Header,
    sink: &'a PortSink,
    rows: &'a StoredRows,
    stored_ids: Vec<ItemId>,
    prior: Vec<Value>,
    input: AgentMessage,
    input_body: Value,
    committed_after_input: Vec<(ItemId, Value)>,
    switch_bus: Option<&'a Arc<RouteSwitchBus>>,
}

struct CompletedLoopContext<'a> {
    end_port: &'a RunPort,
    sink: &'a PortSink,
    closing: &'a PortObserver,
    forwarder: tokio::task::JoinHandle<()>,
    switch_bus: Option<&'a Arc<RouteSwitchBus>>,
    progress_pub: &'a ProgressPublisher,
    asked_at: i64,
}

struct LoopPrepInput<'a> {
    input_body: Value,
    stored_ids: Vec<ItemId>,
    prior: Vec<Value>,
    goal_reminder: Option<&'a easyhub_core_session::session::goal_reminder::GoalReminder>,
    carried_notice: &'a easyhub_core_session::session::prompt_notice::CarriedNotice,
    rebound: bool,
    rebind_owed: bool,
    already_carried: bool,
    committed_after_input: Vec<(ItemId, Value)>,
    quiet_changes: tokio::sync::watch::Receiver<easyhub_core_run::run_host::progress::RunProgress>,
    watched: tokio::sync::watch::Receiver<easyhub_core_run::run_host::progress::RunProgress>,
    switch_bus: Option<&'a Arc<RouteSwitchBus>>,
}

struct FailedLoopContext<'a> {
    end_port: &'a RunPort,
    sink: &'a PortSink,
    closing: &'a PortObserver,
    forwarder: tokio::task::JoinHandle<()>,
    switch_bus: Option<&'a Arc<RouteSwitchBus>>,
    progress_pub: &'a ProgressPublisher,
    asked_at: i64,
    rows: &'a StoredRows,
    observed: &'a Mutex<Observed>,
    input_text: &'a str,
    preloaded_after_input: &'a [(ItemId, Value)],
    saved: easyhub_store::schema::record::HeaderChange,
    goal_reminder: Option<easyhub_core_session::session::goal_reminder::GoalReminder>,
    carried_notice: easyhub_core_session::session::prompt_notice::CarriedNotice,
    guard_state: Arc<dyn TurnGuards>,
}

async fn prepare_turn(
    parts: Arc<dyn RunParts>,
    liveness: Arc<easyhub_services::task_reports::runtime_state::RuntimeLiveness>,
    search_usage: Arc<easyhub_tools::web::NativeSearchUsageSinks>,
    run: RunStart,
    asked: Arc<std::sync::atomic::AtomicBool>,
    handover: Arc<AgentReach>,
) -> Result<(DriveContext, PreparedTurn), RunOutcome> {
    let RunStart {
        prefix_guard,
        cache_tail,
        thread,
        turn,
        input_body,
        header,
        port,
        context,
        surface,
        progress,
        turn_messages,
        cancel,
        signal,
        review,
        agent_turn,
        unattended,
        verb,
        skill_selection: routine_selection,
        input: submitted,
        input_item,
        goal_reminder,
        notice: carried_notice,
        transcripts,
        lifecycle,
    } = run;
    // The turn's own context (`options.context`: an agent spawn's or send's `context` argument).
    // A queued follow-up carries it in its submission options (`drain.mjs` `turnOptionsForBatch`).
    let own_context = agent_turn
        .as_ref()
        .and_then(|turn| turn.context.as_ref())
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| submitted.options.as_ref().and_then(|options| options.context.clone()));
    let (slot, skill_selection, on_tool_result, notify) = match agent_turn {
        Some(turn) => {
            let hook = turn.hooks.notify;
            let notify = easyhub_core_api::domain::tool::ToolNotify(Arc::new(move |text, meta| hook(text, meta)));
            (turn.slot, turn.skill_selection, Some(turn.hooks.on_tool_result), Some(notify))
        }
        None => (None, routine_selection, None, None),
    };
    parts.reset_turn_shells(&thread);
    let hints = ToolHints::start(progress.subscribe(), port.clone());
    let tool_progress = RunToolProgress::new(progress.clone());
    // The generation of the history the rows are, read as one load with them: a rewrite commits its rows and moves the
    // generation in one step of the session, and none can start while this turn runs.
    let generation = cache_tail.generation(thread.as_str(), header.get("cacheTailBook"));
    let mut stored = match context.read().await {
        Ok(stored) => stored,
        Err(error) => return Err(failed(format!("model context unreadable: {error:?}"), Value::Null)),
    };
    let request = prompt_text(&input_body);
    // A failed-turn retry starts without the stale copy of its prompt (`prepareAskTurn`). The
    // context is restarted durably (the chained provider state re-baselines with it), at the rows
    // that remain and this run's input, so the next turn reads the prompt once.
    let stale = match failed_turn_rewind::rewound(&mut stored, submitted.options.as_ref(), &request) {
        Ok(stale) => stale,
        Err(text) => return Err(failed(text, Value::Null)),
    };
    if !stale.is_empty() {
        let mut restart = stored.clone();
        restart.push((input_item.clone(), input_body.clone()));
        if port.context_rewound(restart).await.is_err() {
            return Err(failed("the failed prompt could not be removed from the model context", Value::Null));
        }
    }
    // The rows' bodies are read where they are, not copied: the context since the last compaction can be tens of MB, and a
    // copy held for the whole run was one of the turn's several (Codex keeps one shared history). The ids are rejoined only
    // for the rare rewrites below.
    let (mut stored_ids, mut prior): (Vec<ItemId>, Vec<Value>) = stored.into_iter().unzip();
    let injected = is_injected(&input_body);
    // Node's `await reconcileTurnSettings()` of the turn preparation: a gate that moved since the last turn
    // reaches this one through the header, before the request is assembled.
    let mut header = match parts.reconcile_turn(&thread, header, easyhub_core_session::session::thread_settings::has_conversation_messages(&prior)).await {
        Ok(header) => header,
        Err(error) => return Err(RunOutcome::Failed(error)),
    };
    let outside = parts.outside_agents();
    if outside.as_ref().is_some_and(|agents| agents.serves(&header)) {
        handover.begun.store(true, Ordering::SeqCst);
    }
    // A prefix that moved under the stored conversation (a rebuilt prompt) leaves the thinking it stored bound to the old
    // one (`markToolSurfaceMigrated` with the transcript). The fold records that owed in the header, in the write that moves
    // the prefix; the rows are rebound and written with this turn's input below, and only then is the debt cleared, so a turn
    // that fails first (or a restart) leaves it to the next turn.
    let rebind_owed = header.get("thinkingRebindPending") == Some(&Value::Bool(true));
    let mut rebound = false;
    if rebind_owed {
        let (rows, changed, closing) = super::super::thinking_binding::rebind_to_changed_prefix_at(&prior);
        if changed {
            if let Some(at) = closing {
                stored_ids.insert(at, ItemId::from(uuid::Uuid::now_v7().to_string()));
            }
            prior = rows;
            rebound = true;
        }
    }
    // `refreshSessionBp3Environment` (`ask-turn-execute.mjs`): the first turn of a session whose prompt has not
    // taken its `# Session` block yet adds it, and the session records that it did.
    if header.get("sessionStartMetaInjected") != Some(&Value::Bool(true)) && !easyhub_core_session::session::route_session::has_user_conversation(&prior) {
        let patch = super::super::prompt_session::refresh_environment(&header, &easyhub_core_prompt::prompt::blocks::SystemBlocks::from_header(&header));
        apply_header_change(&mut header, patch.change.clone());
        if port.save_header(patch.change).await.is_err() {
            return Err(failed("the session's prompt could not be saved", Value::Null));
        }
    }
    // `ensureSessionTranscriptWriter(); transcript.appendUser(prompt)` (`turn-prepare.mjs:162-163`): the prompt as submitted,
    // before the turn's reminders ride it.
    // The session's record names the folder its transcript is written in before the writer opens, so a delete finds the file.
    if let Some(recorded) = transcripts.as_ref().and_then(|files| files.cwds_to_record(&header)) {
        let key = easyhub_core_session::session::transcript_writer::TRANSCRIPT_CWDS;
        let mut set = serde_json::Map::new();
        set.insert(key.to_owned(), Value::from(recorded.clone()));
        if port.save_header(easyhub_store::schema::record::HeaderChange { set, unset: Vec::new(), patch: Default::default() }).await.is_err() {
            return Err(failed("the session's transcript folder could not be saved", Value::Null));
        }
        header.insert(key.to_owned(), Value::from(recorded));
    }
    let turn_transcript = transcripts.as_ref().and_then(|files| files.turn(thread.as_str(), &header, &prior));
    if let Some(transcript) = &turn_transcript {
        transcript.user(input_body.get("content").unwrap_or(&Value::Null));
    }
    // `dispatchPromptSubmit` (`turn-prepare.mjs:185-208`), after the prompt row and before the model is asked: a handler's
    // block refuses the turn (`prompt blocked by hook: <reason>`), a hook failure decides nothing, and the context the
    // handlers add joins the turn's own as the context this turn carries. The wait ends with the turn (`turn.awaitTurn`):
    // a turn stopped meanwhile ends as stopped: in the loop, or by `BeforeLoop` when a later setup wait ends with the fired token.
    let submitted_prompt = input_body.get("content").cloned().unwrap_or(Value::Null);
    let verdict = tokio::select! {
        verdict = lifecycle.prompt_submit(&thread, &header, &submitted_prompt) => verdict,
        () = cancel.cancelled() => Default::default(),
    };
    if verdict.blocked {
        // The refusal throws before `askSession` (`turn-run.mjs` `runTurn`): `session.messages` never takes the prompt and
        // keeps a retry's stale copy, so the model context restarts at the rows it held before this turn.
        let mut stored = rejoined(&stored_ids, &prior);
        stored.extend(stale);
        if let Err(error) = port.context_restored(stored).await {
            tracing::warn!("[session] the refused prompt could not be removed from the model context: {error:?}");
        }
        return Err(failed(format!("prompt blocked by hook: {}", verdict.reason.as_deref().unwrap_or_default()), Value::Null));
    }
    let turn_context = super::super::lifecycle_hooks::turn_context(own_context.as_deref(), &verdict.context);
    let ctx = DriveContext {
        parts,
        liveness,
        search_usage,
        prefix_guard,
        thread,
        turn,
        port,
        context,
        surface,
        progress,
        tool_progress,
        turn_messages,
        cancel,
        signal,
        review,
        slot,
        skill_selection,
        on_tool_result,
        notify,
        unattended,
        verb,
        input_item,
        asked,
        handover,
        generation,
        request,
        injected,
        turn_transcript,
        turn_context,
        outside,
    };
    let prepared = PreparedTurn { header, input_body, stored_ids, prior, goal_reminder, carried_notice, hints, rebound, rebind_owed };
    Ok((ctx, prepared))
}

async fn drive(
    parts: Arc<dyn RunParts>,
    liveness: Arc<easyhub_services::task_reports::runtime_state::RuntimeLiveness>,
    search_usage: Arc<easyhub_tools::web::NativeSearchUsageSinks>,
    run: RunStart,
    asked: Arc<std::sync::atomic::AtomicBool>,
    handover: Arc<AgentReach>,
) -> RunOutcome {
    // whileTurnDispatched and the runtime entry (`runtime-state.mjs`): the run is live from here to the end of the drive.
    let _live = super::super::turn_liveness::TurnLiveness::begin(&liveness, &run.thread, &run.header, run.progress.subscribe(), run.cancel.clone());
    let (ctx, prepared) = match prepare_turn(parts, liveness, search_usage, run, asked, handover).await {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let mut phase = match ctx.select_initial_phase(prepared).await {
        Ok(phase) => phase,
        Err(outcome) => return outcome,
    };
    loop {
        let loop_state = match phase {
            NextPhase::Outside(outside_run) => match ctx.drive_outside_until_loop(outside_run).await {
                Ok(state) => state,
                Err(outcome) => return outcome,
            },
            NextPhase::Loop(state) => *state,
        };
        match ctx.drive_loop_turn(loop_state).await {
            Ok(next) => phase = next,
            Err(outcome) => return outcome,
        }
    }
}

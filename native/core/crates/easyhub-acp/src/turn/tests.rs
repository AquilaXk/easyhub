use std::time::Duration;

use easyhub_core_api::domain::approval::ApprovalAsk;
use easyhub_core_api::domain::provider::UsdTicks;
use easyhub_core_session::session::run::new_item_id;
use easyhub_protocol::ThreadItem;

use super::launch::{Due, LaunchedAnswer, answer_due, coordinate_space_for, hold_due, is_user_input_tool, rejection};
use super::*;
use crate::mcp::ToolAsk;
use crate::rows;
use crate::surface::CallMark;

/// The turn's output speed as the session's readout shows it: its output tokens over the model time `request_ms` the
/// turn reports, `None` where the readout folds no speed.
fn speed(request_ms: u64, output_tokens: u64) -> Option<f64> {
    let delta = serde_json::json!({ "deltaOutput": output_tokens, "requestMs": request_ms });
    let readout = easyhub_agent::compact::pressure::fold_usage_readout(None, &delta, delta.get("requestMs"));
    let (tokens, ms) = (readout["requestOutputTokens"].as_f64()?, readout["requestMs"].as_f64()?);
    (ms > 0.0).then(|| tokens / (ms / 1000.0))
}

/// A surface on the test's `clock`: each row it commits and each claim of steers takes `step_ms` of it. It records the
/// turn's usages, and hands out `steers` until they are claimed.
#[derive(Clone)]
struct TimedSurface {
    clock: Arc<std::sync::atomic::AtomicI64>,
    step_ms: i64,
    steers: Arc<std::sync::Mutex<Vec<crate::surface::SteerDelivery>>>,
    usages: Arc<std::sync::Mutex<Vec<TurnUsage>>>,
}

impl TimedSurface {
    fn new(clock: &Arc<std::sync::atomic::AtomicI64>, step_ms: i64, steers: Vec<crate::surface::SteerDelivery>) -> Self {
        Self { clock: clock.clone(), step_ms, steers: Arc::new(std::sync::Mutex::new(steers)), usages: Arc::default() }
    }

    fn step(&self) {
        self.clock.fetch_add(self.step_ms, std::sync::atomic::Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl TurnSurface for TimedSurface {
    async fn item_started(&self, _: ThreadItem) -> Result<(), RunError> {
        Ok(())
    }
    async fn delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn text_settled(&self, _: ItemId) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_completed(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn commit(&self, _: easyhub_core_session::session::ItemCommit) -> Result<(), RunError> {
        self.step();
        Ok(())
    }
    async fn notice(&self, _: String, _: bool) -> Result<(), RunError> {
        Ok(())
    }
    async fn usage(&self, usage: TurnUsage) -> Result<(), RunError> {
        self.usages.lock().unwrap().push(usage);
        Ok(())
    }
    async fn draft(&self, _: Value) -> Result<(), RunError> {
        Ok(())
    }
    async fn save_header(&self, _: HeaderChange) -> Result<(), RunError> {
        Ok(())
    }
    async fn approve(&self, _: ApprovalAsk) -> ApprovalResolution {
        ApprovalResolution::Unavailable { at: 0 }
    }
    async fn stage(&self, _: &str) -> Result<(), RunError> {
        Ok(())
    }
    async fn compact_event(&self, _: crate::surface::CompactEvent) -> Result<(), RunError> {
        Ok(())
    }
    async fn call_mark(&self, _: CallMark) -> Result<(), RunError> {
        Ok(())
    }
    fn call_epoch(&self) -> u64 {
        0
    }
    async fn peek_steers(&self) -> Result<Vec<crate::surface::SteerDelivery>, RunError> {
        Ok(self.steers.lock().unwrap().clone())
    }
    async fn commit_steers(
        &self,
        _queued_ids: Vec<easyhub_core_api::ids::QueuedId>,
        _now_ms: i64,
        _cancel: CancellationToken,
    ) -> Result<Vec<crate::surface::SteerDelivery>, RunError> {
        self.step();
        Ok(std::mem::take(&mut *self.steers.lock().unwrap()))
    }
    fn closing(&self) -> Arc<dyn TurnSurface> {
        Arc::new(self.clone())
    }
}

/// A turn's context whose clock is `clock`.
fn timed_context(clock: &Arc<std::sync::atomic::AtomicI64>) -> TurnContext {
    let clock = clock.clone();
    TurnContext { now_ms: Arc::new(move || clock.load(std::sync::atomic::Ordering::SeqCst)), ..test_context(CancellationToken::new()) }
}

/// Turn 1 of the recorded session: 172 output tokens over a turn whose answer to its prompt arrived 5711 ms after its
/// start, with no call. The agent had the whole of that, the wait for its first chunk included, as a provider's request
/// time includes its wait for the first token, and none of what the turn settles once the answer is in (its reply's
/// row, written here in 1 s): the readout reads the turn's 30 tok/s over the agent's time, the ledger the whole run.
#[tokio::test]
async fn a_turns_model_time_runs_from_its_start_to_its_prompts_answer_and_leaves_out_what_the_turn_settles_after_it() {
    let gated = gated_session().await;
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let surface = TimedSurface::new(&clock, 1_000, Vec::new());
    let (session, drain_gate, answered) = (gated.session.clone(), gated.drain_gate.clone(), clock.clone());
    let write_started = gated.write_started.clone().notified_owned();
    let feeder = tokio::spawn(async move {
        write_started.await;
        answered.store(5_711, std::sync::atomic::Ordering::SeqCst);
        session.take(agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "done" } })));
        session.take(Incoming::Response { id: 1, result: Ok(json!({ "stopReason": "end_turn", "usage": { "inputTokens": 10, "outputTokens": 172 } })) });
        drain_gate.notify_one();
    });

    let end = run(&gated.session, Arc::new(surface.clone()), hi(), timed_context(&clock)).await;
    feeder.await.expect("feeder");
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");
    let usages = surface.usages.lock().unwrap().clone();
    let [usage] = usages.as_slice() else { panic!("one usage of the turn: {usages:?}") };
    assert_eq!((usage.request_ms, usage.run_ms), (5_711, 6_711), "the agent's time ends at the answer, the run at the turn's end");
    let speed = speed(usage.request_ms, usage.output_tokens).expect("a speed");
    assert!((speed - 30.1).abs() < 0.1, "{speed}");
}

/// A call of a EasyHub tool between two steps of the agent's that stream nothing: the call's run, the commit of its
/// result's row and the claim of the steer its answer carries are in no span, and the step after it is the agent's
/// from the moment its answer is sent, to its next call. Each step counts its whole wait, though it streamed no text.
#[tokio::test]
async fn a_calls_answer_gives_the_agent_the_turn_back_as_it_is_sent_and_a_step_that_streams_nothing_counts_its_wait() {
    let _ = easyhub_rt::testing::tokens();
    let gated = gated_session().await;
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let steer = crate::surface::SteerDelivery {
        queued_ids: vec![easyhub_core_api::ids::QueuedId::from("q-1")],
        content: easyhub_core_api::domain::provider::Content::Text("and the tests too".into()),
        task_notification: false,
    };
    let surface = TimedSurface::new(&clock, 1_000, vec![steer]);
    let context = timed_context(&clock);
    let (launched, _launched_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reply = Reply {
        session: &gated.session,
        surface: Arc::new(surface),
        context: &context,
        replying: false,
        cwd: String::new(),
        epoch: 0,
        text: None,
        blank: String::new(),
        reasoning: None,
        calls: HashMap::new(),
        order: Vec::new(),
        late: 0,
        last_text: String::new(),
        marked: None,
        model_time: ModelTime::starting(0),
        plans: 0,
        handed: 0,
        running: 0,
        planning: 0,
        launches: Vec::new(),
        launched,
        stop: CancellationToken::new(),
        release: CancellationToken::new(),
        pictures: 0,
        shown: HashSet::new(),
        reports: HashSet::new(),
        listed: None,
        tools_digest: None,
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
    // The agent's call is launched 1 s into the turn, as `handed` launches one, and runs for 4 s.
    clock.store(1_000, std::sync::atomic::Ordering::SeqCst);
    reply.running += 1;
    reply.mark(CallMark::ToolCall).await;
    clock.store(5_000, std::sync::atomic::Ordering::SeqCst);
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    let ask = ToolAsk { name: "read".into(), arguments: json!({}), received: tokio::time::Instant::now(), answer: answer_tx };
    let finished = LaunchedResult {
        row: rows::tool_result(new_item_id(), "call-1", "read ran".to_owned(), false, None),
        skill_bodies: Vec::new(),
        committed: None,
        reply: Some(LaunchedAnswer { ask, answer: crate::mcp::result_text("read ran".into(), false), due: Due::default(), handed_off: false, aborted: false }),
    };
    assert!(reply.launch_ended(finished).await.expect("the call's end").is_none());
    let sent = answer_rx.await.expect("the call's answer").to_string();
    assert!(sent.contains("read ran") && sent.contains("and the tests too"), "the answer carries the steer: {sent}");
    assert_eq!(clock.load(std::sync::atomic::Ordering::SeqCst), 7_000, "the row's commit and the steer's claim took 1 s each");
    // The agent's next call, 1 s after the answer reached it.
    clock.store(8_000, std::sync::atomic::Ordering::SeqCst);
    reply.running += 1;
    reply.mark(CallMark::ToolCall).await;
    assert_eq!(reply.model_time.worked_ms(9_000), 2_000, "the step to the first call and the one from the answer's send to the next");
    assert_eq!(speed(reply.model_time.worked_ms(9_000), 200), Some(100.0));
}

/// A call of an agent that gives a call up after a deadline is answered a tenth of that deadline before it, and a
/// tool's own hold of the answer ends a fifth before it, ahead of that; one of an agent that waits until the call ends
/// is answered when it ends, its tool holding as long as it holds.
#[test]
fn a_call_is_answered_a_tenth_of_the_agents_deadline_before_it() {
    let received = tokio::time::Instant::from_std(std::time::Instant::now());
    assert_eq!(answer_due(Some(Duration::from_secs(180)), received), Some(received + Duration::from_secs(162)));
    assert_eq!(hold_due(Some(Duration::from_secs(180)), received), Some((received + Duration::from_secs(144)).into_std()));
    assert_eq!((answer_due(None, received), hold_due(None, received)), (None, None));
}

struct OpenEvents(tokio::sync::Notify);

#[async_trait::async_trait]
impl easyhub_core_api::domain::common::EventSource<easyhub_core_api::domain::process::ProcessEvent> for OpenEvents {
    async fn next(&mut self) -> Option<easyhub_core_api::domain::process::ProcessEvent> {
        self.0.notified().await;
        None
    }
}

struct ActiveGuard(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

struct GatedStdinProcesses {
    active_writes: Arc<std::sync::atomic::AtomicUsize>,
    total_writes: Arc<std::sync::atomic::AtomicUsize>,
    write_started: Arc<tokio::sync::Notify>,
    drain_gate: Arc<tokio::sync::Notify>,
    delivered: Arc<std::sync::Mutex<Vec<String>>>,
    killed: Arc<std::sync::atomic::AtomicBool>,
    kill_notify: Arc<tokio::sync::Notify>,
    block_all: bool,
    pass_immediately: bool,
}

#[async_trait::async_trait]
impl easyhub_core_api::domain::process::ProcessManager for GatedStdinProcesses {
    async fn spawn(
        &self,
        request: easyhub_core_api::domain::process::SpawnRequest,
    ) -> Result<easyhub_core_api::domain::process::SpawnedProcess, easyhub_core_api::domain::process::ProcessError> {
        Ok(easyhub_core_api::domain::process::SpawnedProcess { handle: request.handle, pid: 1 })
    }

    fn subscribe(
        &self,
        _handle: &easyhub_protocol::ProcessHandle,
        _from_seq: Option<u64>,
    ) -> Result<
        Box<dyn easyhub_core_api::domain::common::EventSource<easyhub_core_api::domain::process::ProcessEvent>>,
        easyhub_core_api::domain::process::ProcessError,
    > {
        Ok(Box::new(OpenEvents(tokio::sync::Notify::new())))
    }

    fn subscribe_holding(
        &self,
        handle: &easyhub_protocol::ProcessHandle,
        from_seq: Option<u64>,
    ) -> Result<
        Box<dyn easyhub_core_api::domain::common::EventSource<easyhub_core_api::domain::process::ProcessEvent>>,
        easyhub_core_api::domain::process::ProcessError,
    > {
        self.subscribe(handle, from_seq)
    }

    async fn write_stdin(&self, _handle: &easyhub_protocol::ProcessHandle, bytes: Vec<u8>) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        if self.killed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(easyhub_core_api::domain::process::ProcessError::StdinClosed);
        }
        let line = String::from_utf8_lossy(&bytes).into_owned();
        // Ignore session/cancel notifications spawned by session.cancel so assertions track permission writes cleanly.
        if line.contains("\"session/cancel\"") {
            return Ok(());
        }
        self.total_writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.pass_immediately {
            self.delivered.lock().unwrap().push(line);
            self.write_started.notify_waiters();
            return Ok(());
        }
        self.active_writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let guard = ActiveGuard(self.active_writes.clone());
        self.write_started.notify_waiters();
        // Faithfully model LocalProcessManager::queue_input_whole post-admission semantics:
        // once admitted, dropping this future does NOT un-admit the queued bytes — they will still
        // be delivered when `drain_gate` opens UNLESS `kill()` aborts the process and its input queue.
        let delivered = self.delivered.clone();
        let drain_gate = self.drain_gate.clone();
        let killed = self.killed.clone();
        let kill_notify = self.kill_notify.clone();
        let block_all = self.block_all;
        let delivery = tokio::spawn(async move {
            let _guard = guard;
            if killed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(easyhub_core_api::domain::process::ProcessError::StdinClosed);
            }
            if block_all {
                kill_notify.notified().await;
                return Err(easyhub_core_api::domain::process::ProcessError::StdinClosed);
            }
            tokio::select! {
                biased;
                () = kill_notify.notified() => Err(easyhub_core_api::domain::process::ProcessError::StdinClosed),
                () = drain_gate.notified() => {
                    if killed.load(std::sync::atomic::Ordering::SeqCst) {
                        Err(easyhub_core_api::domain::process::ProcessError::StdinClosed)
                    } else {
                        delivered.lock().unwrap().push(line);
                        Ok(())
                    }
                }
            }
        });
        delivery.await.unwrap_or(Err(easyhub_core_api::domain::process::ProcessError::StdinClosed))
    }

    fn close_stdin(&self, _handle: &easyhub_protocol::ProcessHandle) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        Ok(())
    }

    fn resize_pty(
        &self,
        _handle: &easyhub_protocol::ProcessHandle,
        _size: easyhub_core_api::domain::process::PtySize,
    ) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        Ok(())
    }

    fn kill(&self, _handle: &easyhub_protocol::ProcessHandle) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        self.killed.store(true, std::sync::atomic::Ordering::SeqCst);
        self.kill_notify.notify_waiters();
        Ok(())
    }

    fn list(&self) -> Vec<easyhub_core_api::domain::process::ProcessInfo> {
        Vec::new()
    }
}

#[derive(Clone)]
struct TestApproveSurface {
    on_approve: Arc<dyn Fn() -> ApprovalResolution + Send + Sync>,
    commit_delay: Duration,
}

impl TestApproveSurface {
    fn new(on_approve: impl Fn() -> ApprovalResolution + Send + Sync + 'static) -> Self {
        Self { on_approve: Arc::new(on_approve), commit_delay: Duration::ZERO }
    }
}

#[async_trait::async_trait]
impl TurnSurface for TestApproveSurface {
    async fn item_started(&self, _: ThreadItem) -> Result<(), RunError> {
        Ok(())
    }
    async fn delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn text_settled(&self, _: ItemId) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_completed(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn commit(&self, _: easyhub_core_session::session::ItemCommit) -> Result<(), RunError> {
        if !self.commit_delay.is_zero() {
            easyhub_rt::time::sleep(self.commit_delay).await;
        }
        Ok(())
    }
    async fn notice(&self, _: String, _: bool) -> Result<(), RunError> {
        Ok(())
    }
    async fn usage(&self, _: TurnUsage) -> Result<(), RunError> {
        Ok(())
    }
    async fn draft(&self, _: Value) -> Result<(), RunError> {
        Ok(())
    }
    async fn save_header(&self, _: HeaderChange) -> Result<(), RunError> {
        Ok(())
    }
    async fn approve(&self, _: ApprovalAsk) -> ApprovalResolution {
        (self.on_approve)()
    }
    async fn stage(&self, _: &str) -> Result<(), RunError> {
        Ok(())
    }
    async fn compact_event(&self, _: crate::surface::CompactEvent) -> Result<(), RunError> {
        Ok(())
    }
    async fn call_mark(&self, _: CallMark) -> Result<(), RunError> {
        Ok(())
    }
    fn call_epoch(&self) -> u64 {
        0
    }
    fn closing(&self) -> Arc<dyn TurnSurface> {
        Arc::new(self.clone())
    }
}

fn permission_request(id: u64, call_id: &str) -> Incoming {
    Incoming::Request {
        id: json!(id),
        method: "session/request_permission".into(),
        params: json!({
            "toolCall": { "toolCallId": call_id, "title": "Run command", "kind": "execute", "status": "pending" },
            "options": [
                { "optionId": "once", "name": "Allow", "kind": "allow_once" },
                { "optionId": "no", "name": "Reject", "kind": "reject_once" }
            ]
        }),
    }
}

fn test_context(cancel: CancellationToken) -> TurnContext {
    TurnContext {
        turn: TurnId::from("t-1"),
        model: "default".into(),
        effort: None,
        now_ms: Arc::new(|| 1_000),
        cancel,
        progress: None,
        calls: None,
        on_tool_result: None,
        record: None,
        selected_window: None,
        attachments: None,
        pictures: None,
        transcript: None,
        output_produced: None,
        mid_turn_compaction: None,
        defer_final: None,
        fit: crate::mcp::in_process_fit(),
    }
}

/// An agent's input that takes each write at once, or, while `full`, none: the manager's non-blocking write to an input
/// queue with no room, told on `refused`. A write that waits for room goes in once `full` is let go. What goes in is
/// sent on `delivered`, in order.
struct FullInput {
    full: tokio::sync::watch::Sender<bool>,
    refused: tokio::sync::Notify,
    delivered: tokio::sync::mpsc::UnboundedSender<String>,
    killed: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl easyhub_core_api::domain::process::ProcessManager for FullInput {
    async fn spawn(
        &self,
        request: easyhub_core_api::domain::process::SpawnRequest,
    ) -> Result<easyhub_core_api::domain::process::SpawnedProcess, easyhub_core_api::domain::process::ProcessError> {
        Ok(easyhub_core_api::domain::process::SpawnedProcess { handle: request.handle, pid: 1 })
    }

    fn subscribe(
        &self,
        _handle: &easyhub_protocol::ProcessHandle,
        _from_seq: Option<u64>,
    ) -> Result<
        Box<dyn easyhub_core_api::domain::common::EventSource<easyhub_core_api::domain::process::ProcessEvent>>,
        easyhub_core_api::domain::process::ProcessError,
    > {
        Ok(Box::new(OpenEvents(tokio::sync::Notify::new())))
    }

    fn subscribe_holding(
        &self,
        handle: &easyhub_protocol::ProcessHandle,
        from_seq: Option<u64>,
    ) -> Result<
        Box<dyn easyhub_core_api::domain::common::EventSource<easyhub_core_api::domain::process::ProcessEvent>>,
        easyhub_core_api::domain::process::ProcessError,
    > {
        self.subscribe(handle, from_seq)
    }

    async fn write_stdin(&self, _handle: &easyhub_protocol::ProcessHandle, bytes: Vec<u8>) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        if *self.full.borrow() {
            self.refused.notify_one();
            return Err(easyhub_core_api::domain::process::ProcessError::Overloaded { queue: easyhub_core_api::domain::process::ProcessQueue::Input });
        }
        let _ = self.delivered.send(String::from_utf8_lossy(&bytes).into_owned());
        Ok(())
    }

    async fn write_stdin_whole(
        &self,
        _handle: &easyhub_protocol::ProcessHandle,
        bytes: Vec<u8>,
    ) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        let _ = self.full.subscribe().wait_for(|full| !*full).await;
        let _ = self.delivered.send(String::from_utf8_lossy(&bytes).into_owned());
        Ok(())
    }

    fn close_stdin(&self, _handle: &easyhub_protocol::ProcessHandle) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        Ok(())
    }

    fn resize_pty(
        &self,
        _handle: &easyhub_protocol::ProcessHandle,
        _size: easyhub_core_api::domain::process::PtySize,
    ) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        Ok(())
    }

    fn kill(&self, _handle: &easyhub_protocol::ProcessHandle) -> Result<(), easyhub_core_api::domain::process::ProcessError> {
        self.killed.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn list(&self) -> Vec<easyhub_core_api::domain::process::ProcessInfo> {
        Vec::new()
    }
}

/// A session of its own over a [`FullInput`] that takes writes, that input, what goes in it, and the connection's
/// stream.
async fn session_over_full_input()
-> (Arc<AgentSession>, Arc<FullInput>, tokio::sync::mpsc::UnboundedReceiver<String>, tokio::sync::mpsc::UnboundedReceiver<Incoming>) {
    let _ = easyhub_rt::testing::tokens();
    let (delivered, written) = tokio::sync::mpsc::unbounded_channel();
    let input = Arc::new(FullInput {
        full: tokio::sync::watch::Sender::new(false),
        refused: tokio::sync::Notify::new(),
        delivered,
        killed: std::sync::atomic::AtomicBool::new(false),
    });
    let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
    let (connection, incoming) = crate::connection::Connection::start(
        input.clone(),
        crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
    )
    .await
    .expect("connection");
    (AgentSession::test_session_for(connection), input, written, incoming)
}

fn approved() -> ApprovalResolution {
    serde_json::from_value(json!({ "kind": "decided", "decision": { "approved": true }, "device": "PC", "connectionKind": "desktop", "at": 0 }))
        .expect("approved resolution")
}

/// A grant the agent's input has no room for when the turn writes it goes in once the input has room: the turn goes
/// on, and nothing gives the session up or ends its process.
#[tokio::test]
async fn a_grant_the_agents_input_has_no_room_for_yet_goes_in_once_it_has_room() {
    let (session, input, mut written, _incoming) = session_over_full_input().await;
    session.take(permission_request(42, "p-grant"));
    let filling = input.clone();
    let surface: Arc<dyn TurnSurface> = Arc::new(TestApproveSurface::new(move || {
        filling.full.send_replace(true);
        approved()
    }));
    let cancel = CancellationToken::new();
    let agent = async {
        input.refused.notified().await;
        input.full.send_replace(false);
        let grant = loop {
            let line = written.recv().await.expect("the grant");
            if line.contains("\"id\":42") {
                break line;
            }
        };
        cancel.cancel();
        grant
    };
    let (end, grant) = tokio::join!(run(&session, surface, Ask::Reply, test_context(cancel.clone())), agent);
    assert!(grant.contains("\"once\""), "the grant goes in as given: {grant}");
    assert!(!matches!(end, TurnEnd::Failed { .. }), "{end:?}");
    assert!(!input.killed.load(std::sync::atomic::Ordering::SeqCst), "the session's own process goes on");
    assert!(matches!(session.closed(), crate::connection::Fault::Rpc(_)), "nothing gave the session up: {:?}", session.closed());
}

/// Stop while the turn's grant still waits behind what the agent's input has not taken: the turn ends at once, and once
/// the input has room the grant goes in cancelled, in its turn, after what was ahead of it; nothing gives the session
/// up or ends its process.
#[tokio::test]
async fn a_stop_has_a_grant_still_waiting_behind_the_agents_input_go_in_cancelled() {
    let (session, input, mut written, _incoming) = session_over_full_input().await;
    session.take(permission_request(1, "p-granted"));
    input.full.send_replace(true);
    session.tell("$/ahead", json!({}));
    let cancel = CancellationToken::new();
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let (session_for_approve, cancel_for_approve) = (session.clone(), cancel.clone());
    let surface: Arc<dyn TurnSurface> = Arc::new(TestApproveSurface::new(move || {
        if asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            session_for_approve.take(permission_request(2, "p-stopped"));
        } else {
            cancel_for_approve.cancel();
        }
        approved()
    }));

    assert_eq!(run(&session, surface, Ask::Reply, test_context(cancel)).await, TurnEnd::Interrupted);
    session.tell("$/after", json!({}));
    input.full.send_replace(false);
    let mut lines = Vec::new();
    while lines.last().is_none_or(|line: &String| !line.contains("$/after")) {
        lines.push(written.recv().await.expect("a line"));
    }
    assert!(lines[0].contains("$/ahead"), "{lines:?}");
    assert!(lines.iter().all(|line| !line.contains("\"once\"")), "no grant goes in after the stop: {lines:?}");
    let answer = |id: &str| lines.iter().position(|line| line.contains(&format!("\"id\":{id}")) && line.contains("\"cancelled\""));
    assert!(answer("1").is_some() && answer("2").is_some(), "both questions are answered cancelled: {lines:?}");
    assert!(!input.killed.load(std::sync::atomic::Ordering::SeqCst), "the session's own process goes on");
    assert!(matches!(session.closed(), crate::connection::Fault::Rpc(_)), "nothing gave the session up: {:?}", session.closed());
}

/// When Stop fires while an active permission request is being approved on a healthy stdin pipe,
/// the active popped request receives a `"cancelled"` refusal and the healthy connection stays alive.
#[tokio::test]
async fn stop_before_permission_write_sends_refusal_for_active_request_on_healthy_connection() {
    let _ = easyhub_rt::testing::tokens();
    let delivered = Arc::new(std::sync::Mutex::new(Vec::new()));
    let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let processes: Arc<dyn easyhub_core_api::domain::process::ProcessManager> = Arc::new(GatedStdinProcesses {
        active_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        total_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        write_started: Arc::new(tokio::sync::Notify::new()),
        drain_gate: Arc::new(tokio::sync::Notify::new()),
        delivered: delivered.clone(),
        killed: killed.clone(),
        kill_notify: Arc::new(tokio::sync::Notify::new()),
        block_all: false,
        pass_immediately: true,
    });
    let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
    let (connection, _incoming) = crate::connection::Connection::start(
        processes,
        crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
    )
    .await
    .expect("connection");
    let session = AgentSession::test_session_for(connection);
    session.take(permission_request(77, "p-refuse-active"));

    let cancel = CancellationToken::new();
    let cancel_on_approve = cancel.clone();
    let approve_once: ApprovalResolution =
        serde_json::from_value(json!({ "kind": "decided", "decision": { "approved": true }, "device": "PC", "connectionKind": "desktop", "at": 0 }))
            .expect("approved resolution");
    let surface: Arc<dyn TurnSurface> = Arc::new(TestApproveSurface::new(move || {
        cancel_on_approve.cancel();
        approve_once.clone()
    }));

    let end = run(&session, surface, Ask::Reply, test_context(cancel)).await;
    assert_eq!(end, TurnEnd::Interrupted);
    assert!(!killed.load(std::sync::atomic::Ordering::SeqCst), "healthy connection must stay alive after clean refusal");
    let sent = delivered.lock().unwrap().clone();
    assert!(
        sent.iter().any(|line| line.contains("\"id\":77") && line.contains("\"cancelled\"")),
        "active popped permission request must receive a cancelled refusal, got: {sent:?}"
    );
    assert!(sent.iter().all(|line| !line.contains("\"once\"")), "grant must never be written after Stop: {sent:?}");
}

#[derive(Clone)]
struct SteerCommitTestSurface {
    steers: Arc<std::sync::Mutex<Vec<crate::surface::SteerDelivery>>>,
    on_commit: Arc<
        dyn Fn(CancellationToken) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<crate::surface::SteerDelivery>, RunError>> + Send>>
            + Send
            + Sync,
    >,
}

#[async_trait::async_trait]
impl TurnSurface for SteerCommitTestSurface {
    async fn item_started(&self, _: ThreadItem) -> Result<(), RunError> {
        Ok(())
    }
    async fn delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn text_settled(&self, _: ItemId) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_completed(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn commit(&self, _: easyhub_core_session::session::ItemCommit) -> Result<(), RunError> {
        Ok(())
    }
    async fn notice(&self, _: String, _: bool) -> Result<(), RunError> {
        Ok(())
    }
    async fn usage(&self, _: TurnUsage) -> Result<(), RunError> {
        Ok(())
    }
    async fn draft(&self, _: Value) -> Result<(), RunError> {
        Ok(())
    }
    async fn save_header(&self, _: HeaderChange) -> Result<(), RunError> {
        Ok(())
    }
    async fn approve(&self, _: ApprovalAsk) -> ApprovalResolution {
        ApprovalResolution::Unavailable { at: 0 }
    }
    async fn stage(&self, _: &str) -> Result<(), RunError> {
        Ok(())
    }
    async fn compact_event(&self, _: crate::surface::CompactEvent) -> Result<(), RunError> {
        Ok(())
    }
    async fn call_mark(&self, _: CallMark) -> Result<(), RunError> {
        Ok(())
    }
    fn call_epoch(&self) -> u64 {
        0
    }
    async fn peek_steers(&self) -> Result<Vec<crate::surface::SteerDelivery>, RunError> {
        Ok(self.steers.lock().unwrap().clone())
    }
    async fn commit_steers(
        &self,
        _queued_ids: Vec<easyhub_core_api::ids::QueuedId>,
        _now_ms: i64,
        cancel: CancellationToken,
    ) -> Result<Vec<crate::surface::SteerDelivery>, RunError> {
        (self.on_commit)(cancel).await
    }
    fn closing(&self) -> Arc<dyn TurnSurface> {
        Arc::new(self.clone())
    }
}

/// `deliver_answer` never drops already-committed steers when Stop races after `commit_steers`,
/// and bounds pre-dequeue `commit_steers` waiting by `due.answer`, leaving steers queued.
#[tokio::test]
async fn deliver_answer_preserves_committed_steers_on_stop_and_bounds_pre_dequeue_commit_by_deadline() {
    let _ = easyhub_rt::testing::tokens();
    let processes: Arc<dyn easyhub_core_api::domain::process::ProcessManager> = Arc::new(GatedStdinProcesses {
        active_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        total_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        write_started: Arc::new(tokio::sync::Notify::new()),
        drain_gate: Arc::new(tokio::sync::Notify::new()),
        delivered: Arc::new(std::sync::Mutex::new(Vec::new())),
        killed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        kill_notify: Arc::new(tokio::sync::Notify::new()),
        block_all: false,
        pass_immediately: true,
    });
    let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
    let (connection, _incoming) = crate::connection::Connection::start(
        processes,
        crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
    )
    .await
    .expect("connection");
    let session = AgentSession::test_session_for(connection);

    // Stop fires after `commit_steers` commits the steer -> committed steer must be delivered.
    let cancel = CancellationToken::new();
    let steer = crate::surface::SteerDelivery {
        queued_ids: vec![easyhub_core_api::ids::QueuedId::from("q-post-commit")],
        content: easyhub_core_api::domain::provider::Content::Text("committed steer survives stop".into()),
        task_notification: false,
    };
    let steers = Arc::new(std::sync::Mutex::new(vec![steer.clone()]));
    let cancel_after_commit = cancel.clone();
    let committed_steer = steer.clone();
    let surface: Arc<dyn TurnSurface> = Arc::new(SteerCommitTestSurface {
        steers: steers.clone(),
        on_commit: Arc::new(move |_commit_cancel| {
            let cancel_after_commit = cancel_after_commit.clone();
            let committed_steer = committed_steer.clone();
            Box::pin(async move {
                cancel_after_commit.cancel();
                Ok(vec![committed_steer])
            })
        }),
    });
    let context = test_context(cancel);
    let (launched, _launched_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reply = Reply {
        session: &session,
        surface,
        context: &context,
        replying: false,
        cwd: String::new(),
        epoch: 0,
        text: None,
        blank: String::new(),
        reasoning: None,
        calls: HashMap::new(),
        order: Vec::new(),
        late: 0,
        last_text: String::new(),
        marked: None,
        model_time: ModelTime::starting(0),
        plans: 0,
        handed: 0,
        running: 0,
        planning: 0,
        launches: Vec::new(),
        launched,
        stop: CancellationToken::new(),
        release: CancellationToken::new(),
        pictures: 0,
        shown: HashSet::new(),
        reports: HashSet::new(),
        listed: None,
        tools_digest: None,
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
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    let ask = ToolAsk { name: "read".into(), arguments: json!({}), received: tokio::time::Instant::now(), answer: answer_tx };
    reply.deliver_answer(ask, crate::mcp::result_text("base output".into(), false), Due::default(), false).await.expect("deliver");
    let delivered = answer_rx.await.expect("tool answer");
    let rendered = delivered.to_string();
    assert!(rendered.contains("base output"), "base output missing: {rendered}");
    assert!(rendered.contains("committed steer survives stop"), "already-committed steer must not be discarded on Stop: {rendered}");

    // `commit_steers` stalls before dequeue -> cancelled when `due.answer` expires, base sent on time.
    let queued = Arc::new(std::sync::Mutex::new(vec![crate::surface::SteerDelivery {
        queued_ids: vec![easyhub_core_api::ids::QueuedId::from("q-deadline")],
        content: easyhub_core_api::domain::provider::Content::Text("stalled steer stays queued".into()),
        task_notification: false,
    }]));
    let queued_for_commit = queued.clone();
    let surface2: Arc<dyn TurnSurface> = Arc::new(SteerCommitTestSurface {
        steers: queued.clone(),
        on_commit: Arc::new(move |commit_cancel| {
            let queued_for_commit = queued_for_commit.clone();
            Box::pin(async move {
                commit_cancel.cancelled().await;
                // Cancelled prior to mutation: leave `queued_for_commit` untouched.
                assert_eq!(queued_for_commit.lock().unwrap().len(), 1);
                Err(RunError::Cancelled)
            })
        }),
    });
    let context2 = test_context(CancellationToken::new());
    let mut reply2 = Reply { surface: surface2, context: &context2, ..reply };
    let (answer_tx2, answer_rx2) = tokio::sync::oneshot::channel();
    let ask2 = ToolAsk { name: "read".into(), arguments: json!({}), received: tokio::time::Instant::now(), answer: answer_tx2 };
    let started = tokio::time::Instant::now();
    let due = Due { answer: Some(started + Duration::from_millis(60)), hold: None };
    reply2.deliver_answer(ask2, crate::mcp::result_text("timely base".into(), false), due, false).await.expect("deliver timely");
    assert!(started.elapsed() < Duration::from_millis(300), "commit_steers stall must be bounded by due.answer");
    let delivered2 = answer_rx2.await.expect("timely answer").to_string();
    assert!(delivered2.contains("timely base"), "{delivered2}");
    assert!(!delivered2.contains("stalled steer stays queued"), "{delivered2}");
    assert_eq!(queued.lock().unwrap().len(), 1, "deadline-aborted steer must stay queued");
}

/// Finding 1 (ACP route) regression: while a sibling EasyHub tool call is still running (`running > planning`),
/// `deliver_answer` attaches ready task notifications immediately so any wait ended by a notification delivers
/// it with this step's tool results, while still holding non-notification user steers for the last sibling.
#[tokio::test]
async fn deliver_answer_attaches_task_notifications_with_sibling_running_and_holds_user_steers() {
    let _ = easyhub_rt::testing::tokens();
    let processes: Arc<dyn easyhub_core_api::domain::process::ProcessManager> = Arc::new(GatedStdinProcesses {
        active_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        total_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        write_started: Arc::new(tokio::sync::Notify::new()),
        drain_gate: Arc::new(tokio::sync::Notify::new()),
        delivered: Arc::new(std::sync::Mutex::new(Vec::new())),
        killed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        kill_notify: Arc::new(tokio::sync::Notify::new()),
        block_all: false,
        pass_immediately: true,
    });
    let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
    let (connection, _incoming) = crate::connection::Connection::start(
        processes,
        crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
    )
    .await
    .expect("connection");
    let session = AgentSession::test_session_for(connection);
    let context = test_context(CancellationToken::new());
    let (launched, _launched_rx) = tokio::sync::mpsc::unbounded_channel();

    let make_surface = |items: Vec<crate::surface::SteerDelivery>| -> (Arc<std::sync::Mutex<Vec<crate::surface::SteerDelivery>>>, Arc<dyn TurnSurface>) {
        let queue = Arc::new(std::sync::Mutex::new(items));
        let q = queue.clone();
        let surface: Arc<dyn TurnSurface> = Arc::new(SteerCommitTestSurface {
            steers: queue.clone(),
            on_commit: Arc::new(move |_| {
                let q = q.clone();
                Box::pin(async move { Ok(std::mem::take(&mut *q.lock().unwrap())) })
            }),
        });
        (queue, surface)
    };

    let make_reply = |surface: Arc<dyn TurnSurface>, running: usize| Reply {
        session: &session,
        surface,
        context: &context,
        replying: false,
        cwd: String::new(),
        epoch: 0,
        text: None,
        blank: String::new(),
        reasoning: None,
        calls: HashMap::new(),
        order: Vec::new(),
        late: 0,
        last_text: String::new(),
        marked: None,
        model_time: ModelTime::starting(0),
        plans: 0,
        handed: 0,
        running,
        planning: 0,
        launches: Vec::new(),
        launched: launched.clone(),
        stop: CancellationToken::new(),
        release: CancellationToken::new(),
        pictures: 0,
        shown: HashSet::new(),
        reports: HashSet::new(),
        listed: None,
        tools_digest: None,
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

    // Case 1: Only task notifications queued while a sibling call is running (`running = 1 > planning = 0`) -> delivered now.
    let (notif_q, notif_surface) = make_surface(vec![crate::surface::SteerDelivery {
        queued_ids: vec![easyhub_core_api::ids::QueuedId::from("q-notif-1")],
        content: easyhub_core_api::domain::provider::Content::Text("background job done".into()),
        task_notification: true,
    }]);
    let mut reply_notif = make_reply(notif_surface, 1);
    let (tx1, rx1) = tokio::sync::oneshot::channel();
    let ask1 = ToolAsk { name: "task".into(), arguments: json!({}), received: tokio::time::Instant::now(), answer: tx1 };
    reply_notif.deliver_answer(ask1, crate::mcp::result_text("wait ended".into(), false), Due::default(), false).await.expect("deliver notif");
    let rendered1 = rx1.await.expect("notif answer").to_string();
    assert!(rendered1.contains("wait ended"), "{rendered1}");
    assert!(rendered1.contains("background job done"), "notification must be delivered even with sibling running: {rendered1}");
    assert!(notif_q.lock().unwrap().is_empty(), "notification must be committed");

    // Case 2: Non-notification user steer while a sibling call is running -> held until the last sibling answers.
    let (user_q, user_surface) = make_surface(vec![crate::surface::SteerDelivery {
        queued_ids: vec![easyhub_core_api::ids::QueuedId::from("q-user-1")],
        content: easyhub_core_api::domain::provider::Content::Text("follow-up user prompt".into()),
        task_notification: false,
    }]);
    let mut reply_user = make_reply(user_surface, 1);
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    let ask2 = ToolAsk { name: "read".into(), arguments: json!({}), received: tokio::time::Instant::now(), answer: tx2 };
    reply_user.deliver_answer(ask2, crate::mcp::result_text("read output".into(), false), Due::default(), false).await.expect("deliver user held");
    let rendered2 = rx2.await.expect("held answer").to_string();
    assert!(rendered2.contains("read output"), "{rendered2}");
    assert!(!rendered2.contains("follow-up user prompt"), "user steer must wait for last sibling: {rendered2}");
    assert_eq!(user_q.lock().unwrap().len(), 1, "user steer stays queued");

    // Case 3: Last sibling finishes (`running = 0 == planning = 0`) -> queued user steer is delivered.
    reply_user.running = 0;
    let (tx3, rx3) = tokio::sync::oneshot::channel();
    let ask3 = ToolAsk { name: "read".into(), arguments: json!({}), received: tokio::time::Instant::now(), answer: tx3 };
    reply_user.deliver_answer(ask3, crate::mcp::result_text("last output".into(), false), Due::default(), false).await.expect("deliver user final");
    let rendered3 = rx3.await.expect("final answer").to_string();
    assert!(rendered3.contains("last output"), "{rendered3}");
    assert!(rendered3.contains("follow-up user prompt"), "last sibling must deliver queued user steer: {rendered3}");
    assert!(user_q.lock().unwrap().is_empty(), "user steer committed");
}

/// Wall time elapsed while closing open tool cards (`reply.close`) between an active permission refusal and the
/// refusals of the turn's detach gives no session up: both refusals reach a healthy input, and its process runs on.
/// The runtime's clock is paused: the close's time passes on it alone, and the writes take none.
#[tokio::test(start_paused = true)]
async fn a_slow_tool_card_close_between_refusals_gives_no_session_up_on_a_healthy_input() {
    let _ = easyhub_rt::testing::tokens();
    let delivered = Arc::new(std::sync::Mutex::new(Vec::new()));
    let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let processes: Arc<dyn easyhub_core_api::domain::process::ProcessManager> = Arc::new(GatedStdinProcesses {
        active_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        total_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        write_started: Arc::new(tokio::sync::Notify::new()),
        drain_gate: Arc::new(tokio::sync::Notify::new()),
        delivered: delivered.clone(),
        killed: killed.clone(),
        kill_notify: Arc::new(tokio::sync::Notify::new()),
        block_all: false,
        pass_immediately: true,
    });
    let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
    let (connection, _incoming) = crate::connection::Connection::start(
        processes,
        crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
    )
    .await
    .expect("connection");
    let session = AgentSession::test_session_for(connection);
    // Queue an open tool call so `reply.close` invokes `surface.commit`, which sleeps.
    session
        .take(agent_says(json!({ "sessionUpdate": "tool_call", "toolCallId": "tc-slow", "title": "Slow close", "kind": "execute", "status": "in_progress" })));
    session.take(permission_request(10, "p-first"));

    let cancel = CancellationToken::new();
    let session_for_approve = session.clone();
    let cancel_for_approve = cancel.clone();
    let approve_once: ApprovalResolution =
        serde_json::from_value(json!({ "kind": "decided", "decision": { "approved": true }, "device": "PC", "connectionKind": "desktop", "at": 0 }))
            .expect("approved resolution");
    let surface: Arc<dyn TurnSurface> = Arc::new(TestApproveSurface {
        on_approve: Arc::new(move || {
            // Buffer a second permission request, refused by the turn's detach after `reply.close`.
            session_for_approve.take(permission_request(11, "p-second"));
            cancel_for_approve.cancel();
            approve_once.clone()
        }),
        commit_delay: Duration::from_millis(260),
    });

    let end = run(&session, surface, Ask::Reply, test_context(cancel)).await;
    assert_eq!(end, TurnEnd::Interrupted);
    assert!(!killed.load(std::sync::atomic::Ordering::SeqCst), "wall time closing tool cards gives no session up and ends no process");
    let sent = delivered.lock().unwrap().clone();
    assert!(sent.iter().any(|line| line.contains("\"id\":10") && line.contains("\"cancelled\"")), "first refusal missing: {sent:?}");
    assert!(
        sent.iter().any(|line| line.contains("\"id\":11") && line.contains("\"cancelled\"")),
        "second refusal after slow tool-card close missing: {sent:?}"
    );
}

#[test]
fn chosen_option_and_rejection_fall_back_to_reject_always() {
    let options = vec![("allow".to_owned(), "allow_once".to_owned()), ("deny_forever".to_owned(), "reject_always".to_owned())];
    assert_eq!(rejection(&options).as_deref(), Some("deny_forever"));
    assert_eq!(chosen_option(&ApprovalResolution::Unavailable { at: 0 }, &options, false).as_deref(), Some("deny_forever"));
    let refused = ApprovalResolution::Decided {
        decision: easyhub_protocol::ToolApprovalDecision {
            approved: false,
            reason: None,
            answers: None,
            reply: None,
            response: None,
            edited_args: None,
            remember: None,
            scope: None,
        },
        device: "desk".into(),
        connection_kind: easyhub_protocol::ConnectionKind::Desktop,
        at: 0,
    };
    assert_eq!(chosen_option(&refused, &options, false).as_deref(), Some("deny_forever"));
}

/// A surface that records the text deltas, call marks and turn usages it is told, and answers each context report with
/// `on_context_update`.
#[derive(Clone)]
struct RecordingSurface {
    deltas: Arc<std::sync::Mutex<Vec<String>>>,
    marks: Arc<std::sync::Mutex<Vec<CallMark>>>,
    usages: Arc<std::sync::Mutex<Vec<TurnUsage>>>,
    on_context_update: Arc<dyn Fn(&TurnUsage) -> Result<(), RunError> + Send + Sync>,
}

#[async_trait::async_trait]
impl TurnSurface for RecordingSurface {
    async fn item_started(&self, _: ThreadItem) -> Result<(), RunError> {
        Ok(())
    }
    async fn delta(&self, _: ItemId, chunk: String) -> Result<(), RunError> {
        self.deltas.lock().unwrap().push(chunk);
        Ok(())
    }
    async fn text_settled(&self, _: ItemId) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_completed(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn commit(&self, _: easyhub_core_session::session::ItemCommit) -> Result<(), RunError> {
        Ok(())
    }
    async fn notice(&self, _: String, _: bool) -> Result<(), RunError> {
        Ok(())
    }
    async fn usage(&self, usage: TurnUsage) -> Result<(), RunError> {
        self.usages.lock().unwrap().push(usage);
        Ok(())
    }
    async fn context_update(&self, usage: TurnUsage) -> Result<(), RunError> {
        (self.on_context_update)(&usage)
    }
    async fn draft(&self, _: Value) -> Result<(), RunError> {
        Ok(())
    }
    async fn save_header(&self, _: HeaderChange) -> Result<(), RunError> {
        Ok(())
    }
    async fn approve(&self, _: ApprovalAsk) -> ApprovalResolution {
        ApprovalResolution::Unavailable { at: 0 }
    }
    async fn stage(&self, _: &str) -> Result<(), RunError> {
        Ok(())
    }
    async fn compact_event(&self, _: crate::surface::CompactEvent) -> Result<(), RunError> {
        Ok(())
    }
    async fn call_mark(&self, mark: CallMark) -> Result<(), RunError> {
        self.marks.lock().unwrap().push(mark);
        Ok(())
    }
    fn call_epoch(&self) -> u64 {
        0
    }
    fn closing(&self) -> Arc<dyn TurnSurface> {
        Arc::new(self.clone())
    }
}

/// A session over [`GatedStdinProcesses`] whose writes each wait for one notification of `drain_gate`.
struct Gated {
    session: Arc<AgentSession>,
    write_started: Arc<tokio::sync::Notify>,
    drain_gate: Arc<tokio::sync::Notify>,
    _incoming: tokio::sync::mpsc::UnboundedReceiver<Incoming>,
}

async fn gated_session() -> Gated {
    let _ = easyhub_rt::testing::tokens();
    let write_started = Arc::new(tokio::sync::Notify::new());
    let drain_gate = Arc::new(tokio::sync::Notify::new());
    let processes: Arc<dyn easyhub_core_api::domain::process::ProcessManager> = Arc::new(GatedStdinProcesses {
        active_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        total_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        write_started: write_started.clone(),
        drain_gate: drain_gate.clone(),
        delivered: Arc::new(std::sync::Mutex::new(Vec::new())),
        killed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        kill_notify: Arc::new(tokio::sync::Notify::new()),
        block_all: false,
        pass_immediately: false,
    });
    let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
    let (connection, incoming) = crate::connection::Connection::start(
        processes,
        crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
    )
    .await
    .expect("connection");
    Gated { session: AgentSession::test_session_for(connection), write_started, drain_gate, _incoming: incoming }
}

impl Gated {
    /// Routes `reply` to the session once the next prompt's write has begun, then lets that write end.
    fn reply_to_next_prompt(&self, reply: Vec<Incoming>) -> tokio::task::JoinHandle<()> {
        let (session, drain_gate) = (self.session.clone(), self.drain_gate.clone());
        let write_started = self.write_started.clone().notified_owned();
        tokio::spawn(async move {
            write_started.await;
            for incoming in reply {
                session.take(incoming);
            }
            drain_gate.notify_one();
        })
    }
}

fn agent_says(update: Value) -> Incoming {
    Incoming::Notification { method: "session/update".into(), params: json!({ "update": update }), report: None }
}

fn context_report(used: u64) -> Incoming {
    agent_says(json!({ "sessionUpdate": "usage_update", "used": used, "size": 1000 }))
}

fn prompt_ends(id: u64, stop_reason: &str) -> Incoming {
    Incoming::Response { id, result: Ok(json!({ "stopReason": stop_reason })) }
}

fn hi() -> Ask {
    Ask::Prompt(vec![json!({ "type": "text", "text": "hi" })])
}

/// A [`RecordingSurface`] that answers each context report with `then` and records, at each it takes, how many deltas it was
/// told before it and the tokens it says the context holds.
fn telling_surface(then: impl Fn() -> Result<(), RunError> + Send + Sync + 'static) -> (Arc<dyn TurnSurface>, Arc<std::sync::Mutex<Vec<(usize, u64)>>>) {
    let deltas = Arc::new(std::sync::Mutex::new(Vec::new()));
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let on_context_update: Arc<dyn Fn(&TurnUsage) -> Result<(), RunError> + Send + Sync> = {
        let (deltas, told) = (deltas.clone(), told.clone());
        Arc::new(move |usage: &TurnUsage| {
            then()?;
            told.lock().unwrap().push((deltas.lock().unwrap().len(), usage.context.map_or(0, |context| context.used)));
            Ok(())
        })
    };
    (Arc::new(RecordingSurface { deltas, marks: Arc::default(), usages: Arc::default(), on_context_update }), told)
}

/// The surface of a turn that takes every context report.
fn taking() -> Result<(), RunError> {
    Ok(())
}

/// The surface of a turn that the user stops through `cancel` as it takes its first context report.
fn stopping(cancel: &CancellationToken) -> impl Fn() -> Result<(), RunError> + Send + Sync + 'static {
    let stop = cancel.clone();
    move || {
        stop.cancel();
        Ok(())
    }
}

/// The surface of a turn that takes `taken` context reports and fails at the next.
fn failing_after(taken: usize) -> impl Fn() -> Result<(), RunError> + Send + Sync + 'static {
    let calls = std::sync::atomic::AtomicUsize::new(0);
    move || if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < taken { Ok(()) } else { Err(RunError::Cancelled) }
}

/// The agent's whole reply, its report of its context last, is routed to the turn while the prompt is still being written:
/// the turn tells the report behind the text the agent sent before it, not as a report made before the turn.
#[tokio::test]
async fn a_context_report_routed_while_the_prompt_is_written_is_told_behind_the_text_sent_before_it() {
    let gated = gated_session().await;
    let hello = agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "hello" } }));
    let feeder = gated.reply_to_next_prompt(vec![hello, context_report(100), prompt_ends(1, "end_turn")]);
    let (surface, told) = telling_surface(taking);

    let end = run(&gated.session, surface, hi(), test_context(CancellationToken::new())).await;
    feeder.await.expect("feeder");
    assert!(matches!(end, TurnEnd::Completed { .. }), "expected normal completion, got {end:?}");
    assert_eq!(*told.lock().unwrap(), [(1, 100)], "the deltas told when the context report was, and its tokens");
}

/// What the agent sent while no turn ran, its reports of its context among it, is the next turn's queue: the meter is told each
/// changed reading in its place behind the text sent before it, and nothing of the queue ahead of it.
#[tokio::test]
async fn readings_reported_between_turns_reach_the_meter_in_their_place_in_the_queue_and_not_ahead_of_it() {
    let gated = gated_session().await;
    gated.session.take(agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "meanwhile" } })));
    gated.session.take(context_report(10));
    gated.session.take(context_report(20));
    let feeder = gated.reply_to_next_prompt(vec![prompt_ends(1, "end_turn")]);
    let (surface, told) = telling_surface(taking);

    let end = run(&gated.session, surface, hi(), test_context(CancellationToken::new())).await;
    feeder.await.expect("feeder");
    assert!(matches!(end, TurnEnd::Completed { .. }), "expected normal completion, got {end:?}");
    assert_eq!(*told.lock().unwrap(), [(1, 10), (1, 20)], "the readings told, each behind the deltas before it, and their tokens");
}

/// Runs a turn on `gated`, stopped through `cancel`, whose surface answers each context report with `then` ([`telling_surface`]),
/// the agent's `reply` reaching it before it reads any: how it ended, and the readings its surface took.
async fn turn_told(
    gated: &Gated,
    reply: Vec<Incoming>,
    cancel: CancellationToken,
    then: impl Fn() -> Result<(), RunError> + Send + Sync + 'static,
) -> (TurnEnd, Vec<(usize, u64)>) {
    let feeder = gated.reply_to_next_prompt(reply);
    let (surface, told) = telling_surface(then);
    let end = run(&gated.session, surface, hi(), test_context(cancel)).await;
    feeder.await.expect("feeder");
    let told = told.lock().unwrap().clone();
    (end, told)
}

/// Runs a turn on `gated` that the user stops as it tells its first reading, `reports` reaching it before it reads any: the
/// readings its surface took.
async fn stopped_at_the_first_of(gated: &Gated, reports: Vec<Incoming>) -> Vec<(usize, u64)> {
    let cancel = CancellationToken::new();
    let (end, told) = turn_told(gated, reports, cancel.clone(), stopping(&cancel)).await;
    assert_eq!(end, TurnEnd::Interrupted);
    told
}

/// Runs the next turn on `gated`, which the agent ends as prompt `id` at once: the readings its surface took.
async fn next_turn_told(gated: &Gated, id: u64) -> Vec<(usize, u64)> {
    let (end, told) = turn_told(gated, vec![prompt_ends(id, "end_turn")], CancellationToken::new(), taking).await;
    assert!(matches!(end, TurnEnd::Completed { .. }), "expected normal completion, got {end:?}");
    told
}

/// The user stops a turn as it tells a report, with later ones routed to it unread and one more made while its cancelled prompt
/// is still open: the turn marks told only the report it read, and the next turn tells every one it left, in the order the agent
/// made them, though the cancel dropped them with the prompt.
#[tokio::test]
async fn reports_a_stopped_turn_left_unread_are_told_in_order_by_the_next_turn() {
    let gated = gated_session().await;
    let told = stopped_at_the_first_of(&gated, vec![context_report(10), context_report(20), context_report(30)]).await;
    assert_eq!(told, [(0, 10)], "the stopped turn told the reading it read and no other");
    gated.session.take(context_report(40));
    // The agent closes the cancelled prompt.
    gated.session.take(prompt_ends(1, "cancelled"));

    assert_eq!(next_turn_told(&gated, 2).await, [(0, 20), (0, 30), (0, 40)], "the readings the stopped turn left, in order");
}

/// The user stops a turn as it tells the first of the readings it owes, a later one waiting in its queue: it tells that one
/// alone, and the next turn tells the one it owed after it and the queued one, in the order the agent made them.
#[tokio::test]
async fn a_turn_stopped_among_the_readings_it_owes_leaves_the_rest_and_its_queues_to_the_next_turn() {
    let gated = gated_session().await;
    let told = stopped_at_the_first_of(&gated, vec![context_report(10), context_report(20), context_report(30)]).await;
    assert_eq!(told, [(0, 10)], "the first stopped turn told the reading it read and no other");
    gated.session.take(prompt_ends(1, "cancelled"));
    gated.session.take(context_report(40));

    assert_eq!(stopped_at_the_first_of(&gated, Vec::new()).await, [(0, 20)], "the second stopped turn told the first reading it owed");
    gated.session.take(prompt_ends(2, "cancelled"));
    assert_eq!(next_turn_told(&gated, 3).await, [(0, 30), (0, 40)], "the readings the second stopped turn left, in order");
}

/// The surface fails to take one of the readings a turn owes: the turn ends there, the readings it took before it are not told
/// again, and the next turn tells the one it failed at.
#[tokio::test]
async fn a_reading_the_surface_fails_to_take_among_those_owed_is_the_next_turns_and_those_before_it_are_not() {
    let gated = gated_session().await;
    stopped_at_the_first_of(&gated, vec![context_report(10), context_report(20), context_report(30)]).await;
    gated.session.take(prompt_ends(1, "cancelled"));

    let (end, told) = turn_told(&gated, Vec::new(), CancellationToken::new(), failing_after(1)).await;
    assert_eq!((end, told), (TurnEnd::Interrupted, vec![(0, 20)]), "the turn ends at the reading its surface failed to take");
    gated.session.take(prompt_ends(2, "cancelled"));
    assert_eq!(next_turn_told(&gated, 3).await, [(0, 30)], "the reading the surface failed to take, and not the one before it");
}

/// The surface fails to take a reading as it reaches the turn: the turn ends there with it unacknowledged, and the next turn
/// tells it.
#[tokio::test]
async fn a_reading_the_surface_fails_to_take_as_it_arrives_is_the_next_turns() {
    let gated = gated_session().await;
    let (end, told) = turn_told(&gated, vec![context_report(100), context_report(200)], CancellationToken::new(), failing_after(1)).await;
    assert_eq!((end, told), (TurnEnd::Interrupted, vec![(0, 100)]), "the turn ends at the reading its surface failed to take");
    gated.session.take(prompt_ends(1, "cancelled"));
    assert_eq!(next_turn_told(&gated, 2).await, [(0, 200)], "the reading the surface failed to take");
}

/// The user stops a turn as it tells the first of the reports its queue holds; the next one, which carries a cost, it reads
/// after the stop: its usage holds that cost, and the next turn tells that report's reading.
#[tokio::test]
async fn the_cost_of_a_report_a_stopped_turn_reads_after_the_stop_is_its_and_the_reading_the_next_turns() {
    let gated = gated_session().await;
    gated.session.take(context_report(10));
    gated.session.take(agent_says(json!({ "sessionUpdate": "usage_update", "used": 20, "size": 1000, "cost": { "amount": 0.5, "currency": "USD" } })));
    let feeder = gated.reply_to_next_prompt(Vec::new());
    let cancel = CancellationToken::new();
    let stop = stopping(&cancel);
    let usages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let surface = Arc::new(RecordingSurface {
        deltas: Arc::default(),
        marks: Arc::default(),
        usages: usages.clone(),
        on_context_update: Arc::new(move |_: &TurnUsage| stop()),
    });
    let end = run(&gated.session, surface, hi(), test_context(cancel)).await;
    feeder.await.expect("feeder");
    assert_eq!(end, TurnEnd::Interrupted);
    let usage = usages.lock().unwrap().last().cloned().expect("the stopped turn's usage");
    assert_eq!((usage.context, usage.cost), (Some(ContextUse { used: 10, size: 1000 }), UsdTicks::from_usd(0.5)), "the reading it told, and the cost it read");
    gated.session.take(prompt_ends(1, "cancelled"));

    assert_eq!(next_turn_told(&gated, 2).await, [(0, 20)], "the reading the stopped turn read after the stop");
}

/// An update of another kind the agent sends between turns, though it carries a report's fields, is no report: it neither
/// stands for a report the next turn owes nor reaches the meter.
#[tokio::test]
async fn an_update_shaped_like_a_report_neither_stands_for_an_owed_report_nor_reaches_the_meter() {
    let gated = gated_session().await;
    assert_eq!(stopped_at_the_first_of(&gated, vec![context_report(100), context_report(200)]).await, [(0, 100)]);
    gated.session.take(prompt_ends(1, "cancelled"));
    gated.session.take(agent_says(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": { "type": "text", "text": "meanwhile" },
        "used": 999,
        "size": 1000,
        "easyhubReportSequence": 2,
    })));

    assert_eq!(next_turn_told(&gated, 2).await, [(0, 200)], "the reading the stopped turn left, and not the update's");
}

#[tokio::test]
async fn leading_blank_whitespace_does_not_mark_output_or_stream_delta_until_visible_text() {
    let _ = easyhub_rt::testing::tokens();

    let make_session = || async {
        let write_started = Arc::new(tokio::sync::Notify::new());
        let processes: Arc<dyn easyhub_core_api::domain::process::ProcessManager> = Arc::new(GatedStdinProcesses {
            active_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            total_writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            write_started: write_started.clone(),
            drain_gate: Arc::new(tokio::sync::Notify::new()),
            delivered: Arc::new(std::sync::Mutex::new(Vec::new())),
            killed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            kill_notify: Arc::new(tokio::sync::Notify::new()),
            block_all: false,
            pass_immediately: true,
        });
        let cwd = easyhub_core_api::domain::common::AbsPath::new(std::env::current_dir().expect("cwd")).expect("abs cwd");
        let (connection, _incoming) = crate::connection::Connection::start(
            processes,
            crate::connection::Launch { program: "fake".into(), args: Vec::new(), env: Vec::new(), env_remove: Vec::new(), cwd, no_child_processes: false },
        )
        .await
        .expect("connection");
        (AgentSession::test_session_for(connection), write_started)
    };

    let blank_chunk = |text: &str| agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }));

    // (a) Blank-only chunk followed by an eligible refusal must not mark visible output or text stream delta.
    {
        let (session, write_started) = make_session().await;
        let feed_session = session.clone();
        let feed_wait = write_started.notified_owned();
        let feeder = tokio::spawn(async move {
            feed_wait.await;
            feed_session.take(blank_chunk("  \n\t "));
            feed_session.take(Incoming::Response { id: 1, result: Err(RpcError { code: -32000, message: "usage limit reached".into(), data: Value::Null }) });
        });
        let deltas = Arc::new(std::sync::Mutex::new(Vec::new()));
        let marks = Arc::new(std::sync::Mutex::new(Vec::new()));
        let surface: Arc<dyn TurnSurface> = Arc::new(RecordingSurface {
            deltas: deltas.clone(),
            marks: marks.clone(),
            usages: Arc::default(),
            on_context_update: Arc::new(|_: &TurnUsage| taking()),
        });
        let mut prog = RunProgress::default();
        prog.ask_start(1_000);
        let (progress_tx, progress_rx) = watch::channel(prog);
        let output_produced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut ctx = test_context(CancellationToken::new());
        ctx.progress = Some(progress_tx);
        ctx.output_produced = Some(output_produced.clone());

        let end = run(&session, surface, Ask::Prompt(vec![json!({ "type": "text", "text": "hi" })]), ctx).await;
        feeder.await.expect("feeder");
        assert!(matches!(end, TurnEnd::Failed { .. } | TurnEnd::Refused { .. }), "expected refusal/failure, got {end:?}");
        assert!(!output_produced.load(std::sync::atomic::Ordering::SeqCst), "blank-only chunk must not mark output_produced");
        let snap = progress_rx.borrow().snapshot(2_000).expect("progress snapshot");
        assert_eq!(snap.last_visible_text_at, 0, "blank-only chunk must not stamp last_visible_text_at");
        assert!(!snap.has_first_semantic, "blank-only chunk must not set has_first_semantic");
        assert!(!marks.lock().unwrap().contains(&CallMark::Streaming), "blank-only chunk must not emit CallMark::Streaming");
        assert!(deltas.lock().unwrap().is_empty());
    }

    // (b) Blank-only chunk followed by Stop must also leave output_produced and text stream delta unset.
    {
        let (session, write_started) = make_session().await;
        let feed_session = session.clone();
        let feed_wait = write_started.notified_owned();
        let feeder = tokio::spawn(async move {
            feed_wait.await;
            feed_session.take(blank_chunk("\n   "));
            feed_session.take(agent_says(json!({ "sessionUpdate": "usage_update", "used": 100, "size": 100000 })));
        });
        let cancel = CancellationToken::new();
        let cancel_on_usage = cancel.clone();
        let deltas = Arc::new(std::sync::Mutex::new(Vec::new()));
        let marks = Arc::new(std::sync::Mutex::new(Vec::new()));
        let surface: Arc<dyn TurnSurface> = Arc::new(RecordingSurface {
            deltas: deltas.clone(),
            marks: marks.clone(),
            usages: Arc::default(),
            on_context_update: Arc::new(move |_: &TurnUsage| {
                cancel_on_usage.cancel();
                Ok(())
            }),
        });
        let mut prog = RunProgress::default();
        prog.ask_start(1_000);
        let (progress_tx, progress_rx) = watch::channel(prog);
        let output_produced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut ctx = test_context(cancel);
        ctx.progress = Some(progress_tx);
        ctx.output_produced = Some(output_produced.clone());

        let end = run(&session, surface, Ask::Prompt(vec![json!({ "type": "text", "text": "hi" })]), ctx).await;
        feeder.await.expect("feeder");
        assert_eq!(end, TurnEnd::Interrupted);
        assert!(!output_produced.load(std::sync::atomic::Ordering::SeqCst), "blank-only chunk before Stop must not mark output_produced");
        let snap = progress_rx.borrow().snapshot(2_000).expect("progress snapshot");
        assert_eq!(snap.last_visible_text_at, 0, "blank-only chunk before Stop must not stamp last_visible_text_at");
        assert!(!snap.has_first_semantic, "blank-only chunk before Stop must not set has_first_semantic");
        assert!(!marks.lock().unwrap().contains(&CallMark::Streaming));
        assert!(deltas.lock().unwrap().is_empty());
    }

    // (c) Blank-only chunk followed by real visible text preserves leading whitespace and marks output.
    {
        let (session, write_started) = make_session().await;
        let feed_session = session.clone();
        let feed_wait = write_started.notified_owned();
        let feeder = tokio::spawn(async move {
            feed_wait.await;
            feed_session.take(blank_chunk("  \n"));
            feed_session.take(blank_chunk("hello"));
            feed_session.take(Incoming::Response { id: 1, result: Ok(json!({ "stopReason": "end_turn" })) });
        });
        let deltas = Arc::new(std::sync::Mutex::new(Vec::new()));
        let marks = Arc::new(std::sync::Mutex::new(Vec::new()));
        let surface: Arc<dyn TurnSurface> = Arc::new(RecordingSurface {
            deltas: deltas.clone(),
            marks: marks.clone(),
            usages: Arc::default(),
            on_context_update: Arc::new(|_: &TurnUsage| taking()),
        });
        let mut prog = RunProgress::default();
        prog.ask_start(1_000);
        let (progress_tx, progress_rx) = watch::channel(prog);
        let output_produced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut ctx = test_context(CancellationToken::new());
        ctx.progress = Some(progress_tx);
        ctx.output_produced = Some(output_produced.clone());

        let end = run(&session, surface, Ask::Prompt(vec![json!({ "type": "text", "text": "hi" })]), ctx).await;
        feeder.await.expect("feeder");
        assert!(matches!(end, TurnEnd::Completed { .. }), "expected normal completion, got {end:?}");
        assert!(output_produced.load(std::sync::atomic::Ordering::SeqCst), "real text after blank chunk must mark output_produced");
        let snap = progress_rx.borrow().snapshot(2_000).expect("progress snapshot");
        assert!(snap.last_visible_text_at > 0, "real text must stamp last_visible_text_at");
        assert!(snap.has_first_semantic, "real text must set has_first_semantic");
        assert!(marks.lock().unwrap().contains(&CallMark::Streaming));
        assert_eq!(*deltas.lock().unwrap(), vec!["  \nhello".to_owned()]);
    }
}

#[test]
fn computer_coordinate_space_follows_declared_session_model_route_and_preset() {
    use easyhub_core_api::domain::computer::CoordinateSpace;

    let gemini_only = crate::preset::ModelScope::OnlyPrefixes(vec!["gemini-".into()]);
    let non_gemini = crate::preset::ModelScope::ExceptPrefixes(vec!["gemini-".into()]);

    // Live reported current model wins over route and preset.
    assert_eq!(coordinate_space_for(Some("gemini-4-neon"), "default", &non_gemini), CoordinateSpace::Normalized1000);
    assert_eq!(coordinate_space_for(Some("claude-sonnet-4-6"), "gemini-4-neon", &gemini_only), CoordinateSpace::FramePixels);

    // Without a live current model, an explicit route model decides.
    assert_eq!(coordinate_space_for(None, "gemini-4-neon", &non_gemini), CoordinateSpace::Normalized1000);
    assert_eq!(coordinate_space_for(None, "claude-sonnet-4-6", &gemini_only), CoordinateSpace::FramePixels);

    // On the "default" route with no live model yet, a Gemini-only preset declares Normalized1000; others keep FramePixels.
    assert_eq!(coordinate_space_for(None, crate::agents::DEFAULT_MODEL, &gemini_only), CoordinateSpace::Normalized1000);
    assert_eq!(coordinate_space_for(None, crate::agents::DEFAULT_MODEL, &non_gemini), CoordinateSpace::FramePixels);
}

#[derive(Clone)]
struct CloseProbeSurface {
    events: Arc<std::sync::Mutex<Vec<String>>>,
    fail_reasoning: Option<RunError>,
    fail_commit: Option<RunError>,
    closing: bool,
}

impl CloseProbeSurface {
    fn new(fail_reasoning: Option<RunError>, fail_commit: Option<RunError>) -> Self {
        Self { events: Arc::default(), fail_reasoning, fail_commit, closing: false }
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl TurnSurface for CloseProbeSurface {
    async fn item_started(&self, _: ThreadItem) -> Result<(), RunError> {
        Ok(())
    }
    async fn delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn text_settled(&self, _: ItemId) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_delta(&self, _: ItemId, _: String) -> Result<(), RunError> {
        Ok(())
    }
    async fn reasoning_completed(&self, _: ItemId, _: String) -> Result<(), RunError> {
        if !self.closing
            && let Some(err) = self.fail_reasoning.clone()
        {
            return Err(err);
        }
        Ok(())
    }
    async fn commit(&self, item: easyhub_core_session::session::ItemCommit) -> Result<(), RunError> {
        if !self.closing
            && let Some(err) = self.fail_commit.clone()
        {
            return Err(err);
        }
        let text = item.body["content"].as_str().unwrap_or_default();
        let prefix = if self.closing { "closing_commit" } else { "commit" };
        self.events.lock().unwrap().push(format!("{prefix}:{text}"));
        Ok(())
    }
    async fn commit_final(&self, item: easyhub_core_session::session::ItemCommit) -> Result<(), RunError> {
        if !self.closing
            && let Some(err) = self.fail_commit.clone()
        {
            return Err(err);
        }
        let text = item.body["content"].as_str().unwrap_or_default();
        let prefix = if self.closing { "closing_commit_final" } else { "commit_final" };
        self.events.lock().unwrap().push(format!("{prefix}:{text}"));
        Ok(())
    }
    async fn notice(&self, text: String, _: bool) -> Result<(), RunError> {
        self.events.lock().unwrap().push(format!("notice:{text}"));
        Ok(())
    }
    async fn usage(&self, _: TurnUsage) -> Result<(), RunError> {
        Ok(())
    }
    async fn draft(&self, _: Value) -> Result<(), RunError> {
        Ok(())
    }
    async fn save_header(&self, _: HeaderChange) -> Result<(), RunError> {
        Ok(())
    }
    async fn approve(&self, _: ApprovalAsk) -> ApprovalResolution {
        ApprovalResolution::Unavailable { at: 0 }
    }
    async fn stage(&self, _: &str) -> Result<(), RunError> {
        Ok(())
    }
    async fn compact_event(&self, _: crate::surface::CompactEvent) -> Result<(), RunError> {
        Ok(())
    }
    async fn call_mark(&self, _: CallMark) -> Result<(), RunError> {
        Ok(())
    }
    fn call_epoch(&self) -> u64 {
        0
    }
    fn closing(&self) -> Arc<dyn TurnSurface> {
        Arc::new(Self { closing: true, ..self.clone() })
    }
}

#[tokio::test]
async fn close_error_commits_trailing_text_unmarked_instead_of_deferring() {
    let gated = gated_session().await;
    let text = agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "partial answer" } }));
    let thought = agent_says(json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "thinking" } }));
    let feeder = gated.reply_to_next_prompt(vec![text, thought, prompt_ends(1, "end_turn")]);
    let probe = CloseProbeSurface::new(Some(RunError::NotApplied), None);
    let slot = Arc::new(std::sync::Mutex::new(None));
    let mut ctx = test_context(CancellationToken::new());
    ctx.defer_final = Some(slot.clone());

    let end = run(&gated.session, Arc::new(probe.clone()), hi(), ctx).await;
    feeder.await.expect("feeder");
    assert!(matches!(end, TurnEnd::Failed { .. }), "expected close error failure, got {end:?}");
    assert!(slot.lock().unwrap().is_none(), "failed close must not leave trailing text stranded in defer_final");
    assert_eq!(probe.events(), vec!["commit:partial answer"]);
}

#[tokio::test]
async fn close_cancelled_persists_trailing_text_on_closing_and_ends_interrupted() {
    let gated = gated_session().await;
    let text = agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "saved on cancel" } }));
    let feeder = gated.reply_to_next_prompt(vec![text, prompt_ends(1, "end_turn")]);
    let probe = CloseProbeSurface::new(None, Some(RunError::Cancelled));

    let end = run(&gated.session, Arc::new(probe.clone()), hi(), test_context(CancellationToken::new())).await;
    feeder.await.expect("feeder");
    assert!(matches!(end, TurnEnd::Interrupted), "cancelled close must end Interrupted, got {end:?}");
    assert_eq!(probe.events(), vec!["closing_commit:saved on cancel"]);
}

#[tokio::test]
async fn max_tokens_commits_unmarked_before_stopped_early_notice() {
    let gated = gated_session().await;
    let text = agent_says(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "cut off text" } }));
    let feeder = gated.reply_to_next_prompt(vec![text, prompt_ends(1, "max_tokens")]);
    let probe = CloseProbeSurface::new(None, None);
    let slot = Arc::new(std::sync::Mutex::new(None));
    let mut ctx = test_context(CancellationToken::new());
    ctx.defer_final = Some(slot.clone());

    let end = run(&gated.session, Arc::new(probe.clone()), hi(), ctx).await;
    feeder.await.expect("feeder");
    assert!(matches!(end, TurnEnd::Completed { .. }), "expected completed cut-short turn, got {end:?}");
    assert!(slot.lock().unwrap().is_none(), "cut-short turn must not leave reply in defer_final");
    let events = probe.events();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0], "commit:cut off text", "cut-short reply must commit unmarked before the stopped-early notice");
    assert!(events[1].starts_with("notice:") && events[1].contains("stopped early"), "{events:?}");
}

#[tokio::test]
async fn next_request_due_waits_for_first_live_usage_after_rollover() {
    let gated = gated_session().await;
    let surface: Arc<dyn TurnSurface> = Arc::new(CloseProbeSurface::new(None, None));
    let (launched, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut ctx = test_context(CancellationToken::new());
    ctx.mid_turn_compaction =
        Some(MidTurnCompaction { trigger: Arc::new(Some), after_rollover: true, left_behind: Arc::new(std::sync::atomic::AtomicBool::new(false)) });

    let mut reply = Reply {
        session: &gated.session,
        surface,
        context: &ctx,
        replying: false,
        cwd: String::new(),
        epoch: 0,
        text: None,
        blank: String::new(),
        reasoning: None,
        calls: HashMap::new(),
        order: Vec::new(),
        late: 0,
        last_text: String::new(),
        marked: None,
        model_time: ModelTime::starting(0),
        plans: 0,
        handed: 0,
        running: 0,
        planning: 0,
        launches: Vec::new(),
        launched,
        stop: CancellationToken::new(),
        release: CancellationToken::new(),
        pictures: 0,
        shown: HashSet::new(),
        reports: HashSet::new(),
        listed: None,
        tools_digest: None,
        said: String::new(),
        differ: LineDiffer::new(),
        seen_context: Some((1, ContextUse { used: 255_999, size: 256_000 })),
        window: Some(256_000),
        occupancy: Some(255_999),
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

    // Pre-live (backlog/owed) occupancy after a rollover must NOT trigger mid-turn compaction before first live usage.
    reply.next_request_due(500);
    assert!(reply.mid_turn_compact.is_none(), "next_request_due must wait for saw_live_usage after rollover");

    // Once a live usage_update below the trigger arrives, a tool answer crossing the trigger (256,000) triggers compaction.
    reply.context_reported(&Value::Null, Some((2, ContextUse { used: 255_900, size: 256_000 })), true).await.expect("context_reported");
    assert!(reply.saw_live_usage && !reply.mid_turn_disabled);
    reply.next_request_due(500);
    assert!(
        matches!(reply.mid_turn_compact, Some(MidTurnCompact::Trigger { due, effective_window: 256_000 }) if due.trigger == 256_000 && due.used == 256_400)
    );
}

#[test]
fn user_input_tool_detection_covers_direct_and_bridged_calls() {
    assert!(is_user_input_tool("ask_user", &json!({})));
    assert!(is_user_input_tool("handoff_user", &json!({})));
    assert!(is_user_input_tool("call_tool", &json!({ "name": "ask_user", "arguments": {} })));
    assert!(is_user_input_tool("call_tool", &json!({ "name": "handoff_user", "arguments": {} })));
    assert!(is_user_input_tool("call_tool", &json!({ "name": "handoff_user ", "arguments": {} })));
    assert!(!is_user_input_tool("shell", &json!({})));
    assert!(!is_user_input_tool("call_tool", &json!({ "name": "browser", "arguments": {} })));
}

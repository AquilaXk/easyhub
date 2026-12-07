//! Deterministic multi-wave `depends_on` scheduling integration tests:
//! - multi-wave chains (`A -> B -> C`) with concurrency=1 proving zero admission deadlock,
//! - diamond fan-in (`A, B -> C`),
//! - cascading fail-closed propagation on upstream failure and cancellation (with owner notifications),
//! - cancelling a pending job directly by `tag` or `task_id` with zero leaked waiting tasks,
//! - already-completed upstream launching immediately vs already-failed/cancelled rejecting fail-closed,
//! - unknown, self, duplicate-pending, over-limit, and cross-scope dependency rejection fail-closed.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicI64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use easyhub_ai::service::admin_route::Obj;
use easyhub_protocol::ThreadId;
use easyhub_tools::exec::TaskNotifier;
use easyhub_tools::orch::agent::AgentReply;
use serde_json::Value;
use serde_json::json;
use tokio::sync::Notify;
use tokio::sync::Semaphore;
use tokio::sync::oneshot;

use easyhub_agent::agent_tool::board::JobBoard;
use easyhub_agent::agent_tool::dispatch::AgentDeps;
use easyhub_agent::agent_tool::dispatch::AgentRuntime;
use easyhub_agent::agent_tool::error_text::PlainErrorText;
use easyhub_agent::agent_tool::flow::early::EarlyNotice;
use easyhub_agent::agent_tool::flow::job_starter::JobStarter;
use easyhub_agent::agent_tool::flow::reconcile::JobHandle;
use easyhub_agent::agent_tool::flow::seams::Admission;
use easyhub_agent::agent_tool::flow::seams::AssistantText;
use easyhub_agent::agent_tool::flow::seams::Lease;
use easyhub_agent::agent_tool::flow::seams::OwnerNotify;
use easyhub_agent::agent_tool::flow::seams::ReviewHandle;
use easyhub_agent::agent_tool::flow::seams::SubagentEvents;
use easyhub_agent::agent_tool::flow::seams::TaskStarts;
use easyhub_agent::agent_tool::flow::seams::TurnError;
use easyhub_agent::agent_tool::flow::seams::TurnRequest;
use easyhub_agent::agent_tool::flow::seams::TurnResult;
use easyhub_agent::agent_tool::flow::seams::TurnReviews;
use easyhub_agent::agent_tool::flow::seams::TurnSessions;
use easyhub_agent::agent_tool::flow::seams::WorkerInbox;
use easyhub_agent::agent_tool::flow::send::SendFlowDeps;
use easyhub_agent::agent_tool::flow::send::SendFlowImpl;
use easyhub_agent::agent_tool::flow::spawn::SpawnFlowDeps;
use easyhub_agent::agent_tool::flow::spawn::SpawnFlowImpl;
use easyhub_agent::agent_tool::flow::turn::TurnRunner;
use easyhub_agent::agent_tool::flow::worker_turns::Claim;
use easyhub_agent::agent_tool::flow::worker_turns::TurnOwner;
use easyhub_agent::agent_tool::flow::world::Created;
use easyhub_agent::agent_tool::flow::world::Delegation;
use easyhub_agent::agent_tool::flow::world::SendWorld;
use easyhub_agent::agent_tool::flow::world::SpawnAdmission;
use easyhub_agent::agent_tool::flow::world::SpawnContext;
use easyhub_agent::agent_tool::flow::world::SpawnWorld;
use easyhub_agent::agent_tool::host::CallerScopes;
use easyhub_agent::agent_tool::host::CloseOptions;
use easyhub_agent::agent_tool::host::Environment;
use easyhub_agent::agent_tool::host::Registry;
use easyhub_agent::agent_tool::host::Released;
use easyhub_agent::agent_tool::host::ResolveOptions;
use easyhub_agent::agent_tool::host::Resumable;
use easyhub_agent::agent_tool::host::Sessions;
use easyhub_agent::agent_tool::host::TerminalTrace;
use easyhub_agent::agent_tool::host::TurnMark;
use easyhub_agent::agent_tool::scope::Caller;
use easyhub_agent::agent_tool::scope::Scope;
use easyhub_agent::agent_tool::scope::SessionFacts;
use easyhub_agent::agent_tool::scope::TagRecord;
use easyhub_agent::agent_tool::views::JobViews;
use easyhub_agent::agent_tool::views::WorkerFacts;
use easyhub_agent::agent_tool::views::WorkerLive;
use easyhub_agent::agent_tool::views::Workers;
use easyhub_agent::cancel::Cancel;
use easyhub_agent::env::Clock;
use easyhub_agent::env::Yielder;

use crate::flow_scenarios::backend;

struct SteppingClock(AtomicI64);
impl Clock for SteppingClock {
    fn now_ms(&self) -> i64 {
        self.0.fetch_add(10, Ordering::SeqCst)
    }
}

#[derive(Default)]
struct NoticeCollector {
    records: Mutex<Vec<(String, String, String, String)>>,
    hops: Mutex<Vec<(String, u32)>>,
    arrived: Notify,
}

#[async_trait]
impl TaskNotifier for NoticeCollector {
    async fn finished(&self, owner: &ThreadId, _surface: &str, task_id: &str, status: &str, notification: String) {
        self.records.lock().unwrap().push((owner.as_str().to_owned(), task_id.to_owned(), status.to_owned(), notification));
        self.arrived.notify_waiters();
    }

    async fn finished_at_hop(&self, owner: &ThreadId, surface: &str, task_id: &str, status: &str, notification: String, hop: u32) {
        self.hops.lock().unwrap().push((task_id.to_owned(), hop));
        self.finished(owner, surface, task_id, status, notification).await;
    }
}

impl NoticeCollector {
    async fn wait_count(&self, expected: usize) {
        let fut = async {
            loop {
                let n = self.arrived.notified();
                tokio::pin!(n);
                n.as_mut().enable();
                if self.records.lock().unwrap().len() >= expected {
                    break;
                }
                n.await;
            }
        };
        easyhub_rt::time::timeout(Duration::from_secs(5), fut).await.expect("expected notifications did not arrive");
    }

    fn snapshot(&self) -> Vec<(String, String, String, String)> {
        self.records.lock().unwrap().clone()
    }

    fn hop_of(&self, task_id: &str) -> Option<u32> {
        self.hops.lock().unwrap().iter().find(|(id, _)| id == task_id).map(|(_, hop)| *hop)
    }
}

struct Gate {
    started: Arc<Notify>,
    release: Mutex<Option<oneshot::Receiver<Result<String, String>>>>,
}

/// Deterministic per-tag execution controller with synchronization barriers (no sleep guessing).
struct DagWorld {
    gates: Mutex<HashMap<String, Arc<Gate>>>,
    started_order: Mutex<Vec<String>>,
    started_notify: Notify,
    sessions_by_tag: Mutex<HashMap<String, String>>,
    tags_by_session: Mutex<HashMap<String, String>>,
    revealed: Mutex<Vec<String>>,
    tag_seq: AtomicUsize,
    seq: AtomicUsize,
    active_waiters: AtomicUsize,
}

impl Default for DagWorld {
    fn default() -> Self {
        Self {
            gates: Mutex::default(),
            started_order: Mutex::default(),
            started_notify: Notify::new(),
            sessions_by_tag: Mutex::default(),
            tags_by_session: Mutex::default(),
            revealed: Mutex::default(),
            tag_seq: AtomicUsize::new(0),
            seq: AtomicUsize::new(0),
            active_waiters: AtomicUsize::new(0),
        }
    }
}

impl DagWorld {
    fn arm(&self, tag: &str) -> (Arc<Notify>, oneshot::Sender<Result<String, String>>) {
        let (tx, rx) = oneshot::channel();
        let started = Arc::new(Notify::new());
        self.gates.lock().unwrap().insert(tag.to_owned(), Arc::new(Gate { started: started.clone(), release: Mutex::new(Some(rx)) }));
        (started, tx)
    }

    fn started(&self) -> Vec<String> {
        self.started_order.lock().unwrap().clone()
    }

    async fn wait_started(&self, tag: &str) {
        let fut = async {
            loop {
                let n = self.started_notify.notified();
                tokio::pin!(n);
                n.as_mut().enable();
                if self.started_order.lock().unwrap().iter().any(|t| t == tag) {
                    break;
                }
                n.await;
            }
        };
        easyhub_rt::time::timeout(Duration::from_secs(5), fut).await.unwrap_or_else(|_| panic!("worker {tag} never started"));
    }
}

/// Bounded semaphore admission slot: proves pending jobs never hold an admission slot while waiting.
struct BoundedAdmission {
    sem: Arc<Semaphore>,
}

struct SemLease {
    _permit: tokio::sync::OwnedSemaphorePermit,
}

struct NoYield;
#[async_trait]
impl Yielder for NoYield {
    async fn run_yielded(&self, task: futures::future::BoxFuture<'_, bool>, _cancel: Option<&Cancel>) -> Result<(), String> {
        let _ = task.await;
        Ok(())
    }
}

#[async_trait]
impl Lease for SemLease {
    fn yielder(&self) -> Arc<dyn Yielder> {
        Arc::new(NoYield)
    }
    async fn release(self: Box<Self>) {}
}

#[async_trait]
impl Admission for BoundedAdmission {
    async fn acquire(&self, _: &str, _: Option<&str>, cancel: &Cancel) -> Result<Box<dyn Lease>, String> {
        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err("cancelled".to_owned()),
            p = self.sem.clone().acquire_owned() => p.map_err(|_| "closed".to_owned())?,
        };
        Ok(Box::new(SemLease { _permit: permit }))
    }
}

struct TestHost {
    world: Arc<DagWorld>,
}

#[async_trait]
impl SpawnWorld for TestHost {
    async fn load_config(&self) -> Result<Obj, String> {
        Ok(json!({
            "default": "main",
            "presets": [{ "id": "main", "name": "MAIN", "provider": "openai", "model": "gpt-5" }],
            "agents": { "worker": { "provider": "openai", "model": "gpt-5" } }
        })
        .as_object()
        .cloned()
        .unwrap())
    }
    fn loaded_config(&self) -> Option<Obj> {
        None
    }
    async fn agent_defined(&self, _: &str) -> Result<bool, String> {
        Ok(true)
    }
    fn agent_disabled(&self, _: &Obj, _: &str) -> bool {
        false
    }
    async fn agent_kind(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn is_contact_agent(&self, _: &str, _: Option<&str>) -> bool {
        false
    }
    async fn delegation(&self, _: &str) -> Delegation {
        Delegation::default()
    }
    async fn agent_permission(&self, _: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }
    async fn route_candidates(&self, _: &Obj, _: &str) -> Result<Vec<Value>, String> {
        Ok(vec![json!({ "provider": "openai", "model": "gpt-5" })])
    }
    fn next_tag(&self, agent: &str, _: &SpawnContext) -> String {
        let n = self.world.tag_seq.fetch_add(1, Ordering::SeqCst) + 1;
        format!("{agent}-{n}")
    }
    fn resolve_runtime_spec(&self, _: &Value, _: &str) -> Value {
        json!({})
    }
    fn route_window_meta(&self, _: &str, _: &str) -> Option<Value> {
        None
    }
    fn canonical_surface(&self) -> bool {
        true
    }
    fn can_create_child(&self) -> bool {
        true
    }
    fn prewarm_git_probes(&self, _: &str) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(async {})
    }
    async fn ensure_provider(&self, _: &Obj, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn create_child(&self, spec: &Obj, _: &str, tag: &str) -> Result<Created, String> {
        let id = format!("sess_{}_{}", tag, self.world.seq.fetch_add(1, Ordering::SeqCst) + 1);
        self.world.sessions_by_tag.lock().unwrap().insert(tag.to_owned(), id.clone());
        self.world.tags_by_session.lock().unwrap().insert(id.clone(), tag.to_owned());
        Ok(Created {
            session: json!({
                "id": id,
                "agent": spec.get("agent").cloned().unwrap_or_else(|| json!("worker")),
                "cwd": spec.get("cwd").cloned().unwrap_or_else(|| json!("/work")),
                "parentSessionId": spec.get("parentSessionId").cloned().unwrap_or(Value::Null),
                "ownerSessionId": spec.get("ownerSessionId").cloned().unwrap_or(Value::Null),
                "provider": "openai",
                "model": "gpt-5"
            }),
            effective_cwd: Some("/work".to_owned()),
        })
    }
    async fn prepare_session(&self, spec: &Obj) -> Result<Created, String> {
        self.create_child(spec, "", "auto").await
    }
    fn write_statusline_route(&self, _: &str, _: &Value) {}
    fn bind_tag(&self, tag: &str, session: &Value, _: &Obj) {
        if let Some(id) = session.get("id").and_then(Value::as_str) {
            self.world.sessions_by_tag.lock().unwrap().insert(tag.to_owned(), id.to_owned());
            self.world.tags_by_session.lock().unwrap().insert(id.to_owned(), tag.to_owned());
        }
    }
    fn prewarm_transport(&self, _: &str, _: &Value) {}
    fn upsert_worker_row(&self, _: &Value, _: &str, _: &Obj) {}
}

impl SpawnAdmission for TestHost {
    fn workspace_cwd_lock(&self, _: &[String]) -> Option<String> {
        None
    }
    fn enter_worker_spawn(&self, _: &[String]) -> Result<Box<dyn Send>, String> {
        Ok(Box::new(()))
    }
}

#[async_trait]
impl SendWorld for TestHost {
    async fn load_config(&self) -> Result<Option<Obj>, String> {
        Ok(Some(SpawnWorld::load_config(self).await?))
    }
    async fn route_candidates(&self, _: &Obj, _: &str) -> Result<Vec<Value>, String> {
        Ok(vec![json!({ "provider": "openai", "model": "gpt-5" })])
    }
    async fn session(&self, id: &str) -> Option<Value> {
        let tag = self.world.tags_by_session.lock().unwrap().get(id).cloned()?;
        Some(json!({ "id": id, "agent": "worker", "cwd": "/work", "agentTag": tag, "provider": "openai", "model": "gpt-5" }))
    }
    async fn is_busy(&self, _: &str) -> bool {
        false
    }
    async fn surface_runs(&self, _: &Value) -> bool {
        false
    }
    fn canonical_surface(&self) -> bool {
        true
    }
    fn can_set_route(&self) -> bool {
        false
    }
    async fn set_route(&self, _: &Value, _: &Value) -> Result<(), String> {
        Ok(())
    }
    fn update_session_route(&self, _: &str, _: &Value, _: &Value, _: bool) {}
    fn hold_session_route(&self, _: &str, _: Option<&Value>) {}
    async fn enqueue_turn(&self, _: &Value, _: &str, _: &[Value], _: Option<&Value>) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn enqueue_pending(&self, _: &str, _: &str, _: &[Value]) -> Option<u64> {
        None
    }
    async fn rebind_delegation(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Ok(())
    }
}

#[async_trait]
impl Registry for TestHost {
    async fn resolve_tombstone_owners(&self) {}
    async fn refresh_tags_from_sessions(&self, _: bool, _: &Scope) -> Result<(), String> {
        Ok(())
    }
    async fn resolve_tag(&self, tag: &str, _: &Scope, _: ResolveOptions) -> Result<Option<String>, String> {
        if let Some(id) = self.world.sessions_by_tag.lock().unwrap().get(tag).cloned() {
            return Ok(Some(id));
        }
        if self.world.tags_by_session.lock().unwrap().contains_key(tag) {
            return Ok(Some(tag.to_owned()));
        }
        Ok(None)
    }
    async fn live_session(&self, id: &str) -> Option<SessionFacts> {
        self.world.tags_by_session.lock().unwrap().get(id).map(|_| SessionFacts {
            id: id.to_owned(),
            agent: "worker".to_owned(),
            cwd: "/work".to_owned(),
            ..SessionFacts::default()
        })
    }
    fn tag_session(&self, tag: &str) -> Option<String> {
        self.world.sessions_by_tag.lock().unwrap().get(tag).cloned()
    }
    fn has_tag_agent(&self, tag: &str) -> bool {
        self.world.sessions_by_tag.lock().unwrap().contains_key(tag)
    }
    async fn tag_for_session(&self, id: &str) -> Option<String> {
        self.world.tags_by_session.lock().unwrap().get(id).cloned()
    }
    fn unbind_tag(&self, tag: &str) {
        self.world.sessions_by_tag.lock().unwrap().remove(tag);
    }
    async fn bind_tag(&self, tag: &str, session: &SessionFacts, _: &str) {
        self.world.sessions_by_tag.lock().unwrap().insert(tag.to_owned(), session.id.clone());
        self.world.tags_by_session.lock().unwrap().insert(session.id.clone(), tag.to_owned());
    }
    fn forget_terminal_session(&self, tag: Option<&str>, session_id: &str) {
        if let Some(tag) = tag {
            self.world.sessions_by_tag.lock().unwrap().remove(tag);
        }
        self.world.tags_by_session.lock().unwrap().remove(session_id);
    }
    fn remove_worker_row(&self, _: &str) {}
    fn mark_released(&self, _: &[String]) {}
    fn read_worker_rows(&self, _: &Scope) -> Result<Vec<TagRecord>, String> {
        Ok(Vec::new())
    }
    fn release_closed_at(&self, _: &Scope, tag: Option<&str>, root: &str, _: &[String], _: Option<&HashMap<String, Option<TurnMark>>>) -> Released {
        self.forget_terminal_session(tag, root);
        Released::default()
    }
    fn read_all_tag_tombstones(&self) -> Vec<TagRecord> {
        Vec::new()
    }
    fn tag_tombstone_for_tag(&self, _: &str, _: &Scope) -> Option<TagRecord> {
        None
    }
    fn consume_tag_tombstone(&self, _: &TagRecord) {}
    async fn last_tag_session(&self, _: &str, _: &Scope) -> Option<TagRecord> {
        None
    }
    async fn resumable_tag_session(&self, _: &str, _: &str, _: &Scope) -> Result<Option<Resumable>, String> {
        Ok(None)
    }
}

#[async_trait]
impl Sessions for TestHost {
    async fn rehydrate_agent_sessions(&self) -> bool {
        false
    }
    async fn read_session_handoff(&self, _: &str) -> Option<String> {
        None
    }
    async fn close_session(&self, _: &str, _: &str, _: CloseOptions) -> bool {
        true
    }
    async fn close_turn(&self, _: &str, _: &str, _: &str) -> bool {
        true
    }
    async fn descendant_session_ids(&self, _: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn clear_statusline_route(&self, _: &str) {}
    async fn hide_sessions(&self, _: &[easyhub_agent::agent_tool::host::Hide]) -> Vec<easyhub_tools::orch::agent::HideFailed> {
        Vec::new()
    }
    async fn reveal_session(&self, id: &str) {
        self.world.revealed.lock().unwrap().push(id.to_owned());
    }
    async fn is_hidden(&self, _: &str) -> bool {
        false
    }
}

#[async_trait]
impl TurnSessions for TestHost {
    async fn message_count(&self, _: &str) -> usize {
        0
    }
    async fn assistant_texts(&self, _: &str, _: usize) -> Vec<AssistantText> {
        Vec::new()
    }
    fn not_done_report(&self, _: &str) -> String {
        String::new()
    }
    async fn run_turn(&self, request: TurnRequest) -> Result<TurnResult, TurnError> {
        let tag = self.world.tags_by_session.lock().unwrap().get(&request.session_id).cloned().unwrap_or_else(|| request.session_id.clone());
        self.world.started_order.lock().unwrap().push(tag.clone());
        self.world.started_notify.notify_waiters();
        let gate = self.world.gates.lock().unwrap().get(&tag).cloned();
        let outcome = if let Some(gate) = gate {
            gate.started.notify_waiters();
            let rx = gate.release.lock().unwrap().take();
            if let Some(rx) = rx {
                self.world.active_waiters.fetch_add(1, Ordering::SeqCst);
                let res = match &request.cancel {
                    Some(cancel) => tokio::select! {
                        biased;
                        () = cancel.cancelled() => Err("cancelled".to_owned()),
                        r = rx => r.unwrap_or_else(|_| Err("gate dropped".to_owned())),
                    },
                    None => rx.await.unwrap_or_else(|_| Err("gate dropped".to_owned())),
                };
                self.world.active_waiters.fetch_sub(1, Ordering::SeqCst);
                res
            } else {
                Ok(format!("done:{tag}"))
            }
        } else {
            Ok(format!("done:{tag}"))
        };
        match outcome {
            Ok(content) => {
                let result = TurnResult { content, ..TurnResult::default() };
                if let Some(cb) = &request.hooks.on_terminal_result {
                    cb(&result);
                }
                Ok(result)
            }
            Err(message) => Err(TurnError::new(message)),
        }
    }
    fn unload_runtime(&self, _: &str, _: &str) {}
}

struct Noop;
#[async_trait]
impl TurnOwner for Noop {
    fn claim(&self, _: &str, _: Option<Arc<JobHandle>>) -> Claim {
        Claim::custom("sub-1".to_owned(), Box::new(|_| {}))
    }
    fn observe(&self, _: &str) -> bool {
        true
    }
}
struct NoReview;
impl ReviewHandle for NoReview {
    fn complete(&self, _: Vec<String>) {}
}
impl TurnReviews for Noop {
    fn begin(&self, _: &str, _: &str, _: &str, _: &str) -> Box<dyn ReviewHandle> {
        Box::new(NoReview)
    }
}
impl SubagentEvents for Noop {
    fn start(&self, _: &str, _: &str, _: &str) {}
    fn stop(&self, _: &str, _: &str, _: &str, _: &str) {}
}
impl WorkerInbox for Noop {
    fn enqueue_completion(&self, _: &str, _: &str, _: &Value) -> bool {
        false
    }
}
impl OwnerNotify for Noop {
    fn notify(&self, _: &str, _: &str, _: &Value) -> bool {
        true
    }
}
impl TaskStarts for Noop {
    fn record(&self, _: &str, _: &str) {}
}
#[async_trait]
impl TerminalTrace for Noop {
    async fn has_terminal_trace(&self, _: &str, _: &Scope) -> Result<bool, String> {
        Ok(false)
    }
    async fn reap_terminal_trace_for_tag(&self, _: &str, _: &Scope) {}
}
#[async_trait]
impl Environment for Noop {
    async fn is_directory(&self, _: &str) -> bool {
        true
    }
    async fn read_text(&self, _: &str) -> Result<String, String> {
        Ok(String::new())
    }
    fn current_dir(&self) -> String {
        "/work".to_owned()
    }
    fn now_iso(&self) -> String {
        "2026-12-07T00:00:00Z".to_owned()
    }
}
impl CallerScopes for Noop {
    fn scope_of(&self, thread: &ThreadId) -> Scope {
        Scope { caller_session_id: Some(thread.as_str().to_owned()), host_pid: None }
    }
}
#[async_trait]
impl Workers for Noop {
    async fn session(&self, _: &str) -> Option<WorkerFacts> {
        None
    }
    fn live(&self, _: &str) -> WorkerLive {
        WorkerLive::default()
    }
    async fn entries(&self, _: bool, _: &Scope) -> Vec<(String, WorkerFacts)> {
        Vec::new()
    }
}

struct DagHarness {
    world: Arc<DagWorld>,
    board: JobBoard,
    notices: Arc<NoticeCollector>,
    runtime: Arc<AgentRuntime>,
}

fn build_harness(concurrency: usize) -> DagHarness {
    backend();
    let clock: Arc<dyn Clock> = Arc::new(SteppingClock(AtomicI64::new(1_700_000_000_000)));
    let notices = Arc::new(NoticeCollector::default());
    let board = JobBoard::new(clock.clone(), Some(notices.clone()), None);
    let world = Arc::new(DagWorld::default());
    let host = Arc::new(TestHost { world: world.clone() });
    let noop = Arc::new(Noop);
    let early = Arc::new(EarlyNotice::new(noop.clone(), clock.clone()));
    let runner = Arc::new(TurnRunner::new(host.clone(), noop.clone(), noop.clone(), noop.clone(), noop.clone(), early));
    let admission: Arc<dyn Admission> = Arc::new(BoundedAdmission { sem: Arc::new(Semaphore::new(concurrency)) });
    let starter = Arc::new(JobStarter::new(board.clone(), host.clone(), host.clone(), admission, noop.clone(), Arc::new(|| {})));
    let views = Arc::new(JobViews::new(board.clone(), host.clone(), noop.clone(), clock.clone()));
    let spawn = Arc::new(SpawnFlowImpl::new(SpawnFlowDeps {
        world: host.clone(),
        admission: host.clone(),
        registry: host.clone(),
        sessions: host.clone(),
        env: noop.clone(),
        board: board.clone(),
        views: views.clone(),
        starter: starter.clone(),
        runner: runner.clone(),
        clock,
        status_changed: Arc::new(|| {}),
        default_cwd: "/work".to_owned(),
        mcp_scope_id: None,
    }));
    let send = Arc::new(SendFlowImpl::new(SendFlowDeps {
        world: host.clone(),
        registry: host.clone(),
        env: noop.clone(),
        views: views.clone(),
        starter,
        runner,
        turns: noop.clone(),
        default_cwd: "/work".to_owned(),
    }));
    let runtime = Arc::new(AgentRuntime::new(AgentDeps {
        registry: host.clone(),
        send_flow: Arc::new(send),
        spawn_flow: Arc::new(spawn),
        terminal_trace: noop.clone(),
        sessions: host,
        tasks: Arc::new(board.clone()),
        views,
        env: noop.clone(),
        catalog: None,
        default_cwd: "/work".to_owned(),
        scopes: noop,
        errors: Arc::new(PlainErrorText),
    }));
    DagHarness { world, board, notices, runtime }
}

fn caller(owner: &str) -> Caller {
    Caller { scope: Scope { caller_session_id: Some(owner.to_owned()), host_pid: None }, cwd: "/work".to_owned(), ..Caller::default() }
}

fn expect_task_id(reply: &AgentReply) -> String {
    match reply {
        AgentReply::Task { view, .. } => view.task_id.clone(),
        other => panic!("expected AgentReply::Task, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_wave_chain_a_b_c_executes_strictly_in_topological_order_without_admission_deadlock() {
    // Concurrency = 1 proves pending wave jobs do not hold admission slots while waiting.
    let h = build_harness(1);
    let lead = caller("lead");
    let (_, tx_a) = h.world.arm("wave-a");
    let (_, tx_b) = h.world.arm("wave-b");
    let (_, tx_c) = h.world.arm("wave-c");

    let ra = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "wave-a", "prompt": "step A" }), &lead).await;
    let rb = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "wave-b", "prompt": "step B", "depends_on": ["wave-a"] }), &lead).await;
    let rc = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "wave-c", "prompt": "step C", "depends_on": ["wave-b"] }), &lead).await;

    let (id_a, id_b, id_c) = (expect_task_id(&ra), expect_task_id(&rb), expect_task_id(&rc));
    assert!(matches!(&rb, AgentReply::Task { view, .. } if view.status.as_deref() == Some("pending") && view.depends_on == vec!["wave-a"]));
    assert!(matches!(&rc, AgentReply::Task { view, .. } if view.status.as_deref() == Some("pending") && view.depends_on == vec!["wave-b"]));

    // Wave A starts; B and C remain pending and inspectable via status.
    h.world.wait_started("wave-a").await;
    assert_eq!(h.world.started(), vec!["wave-a"]);
    let status_b = h.runtime.handle(&json!({ "type": "status", "tag": "wave-b" }), &lead).await;
    assert!(
        matches!(&status_b, AgentReply::Task { view, .. } if view.status.as_deref() == Some("pending") && view.worker_stage.as_deref() == Some("waiting-for-dependencies")),
        "{status_b:?}"
    );
    assert_eq!(h.board.running_count("lead"), 3);

    // Complete wave A -> wave B automatically launches while wave C stays pending.
    tx_a.send(Ok("A done".to_owned())).unwrap();
    h.world.wait_started("wave-b").await;
    assert_eq!(h.board.get(&id_a, &lead.scope).unwrap().status, "completed");
    assert_eq!(h.board.get(&id_b, &lead.scope).unwrap().status, "running");
    assert_eq!(h.board.get(&id_c, &lead.scope).unwrap().status, "pending");
    assert_eq!(h.world.started(), vec!["wave-a", "wave-b"]);

    // Complete wave B -> wave C automatically launches.
    tx_b.send(Ok("B done".to_owned())).unwrap();
    h.world.wait_started("wave-c").await;
    assert_eq!(h.board.get(&id_b, &lead.scope).unwrap().status, "completed");
    assert_eq!(h.board.get(&id_c, &lead.scope).unwrap().status, "running");

    // Complete wave C -> all 3 complete and deliver notifications.
    tx_c.send(Ok("C done".to_owned())).unwrap();
    let final_c = h.board.wait_terminal(&id_c).await.expect("C terminal");
    assert_eq!(final_c.status, "completed");
    h.notices.wait_count(3).await;
    assert_eq!(h.world.started(), vec!["wave-a", "wave-b", "wave-c"]);
    assert_eq!(h.board.running_count("lead"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diamond_dag_waits_for_all_upstreams_before_launching_join_node() {
    let h = build_harness(2);
    let lead = caller("lead");
    let (_, tx_a) = h.world.arm("left");
    let (_, tx_b) = h.world.arm("right");
    let (_, tx_c) = h.world.arm("join");

    let ra = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "left", "prompt": "L" }), &lead).await;
    let rb = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "right", "prompt": "R" }), &lead).await;
    let rc = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "join", "prompt": "J", "depends_on": ["left", "right"] }), &lead).await;
    let (id_a, id_b, id_c) = (expect_task_id(&ra), expect_task_id(&rb), expect_task_id(&rc));

    h.world.wait_started("left").await;
    h.world.wait_started("right").await;
    assert_eq!(h.board.get(&id_c, &lead.scope).unwrap().status, "pending");

    // Finish only left: join must stay pending until right also finishes.
    tx_a.send(Ok("L done".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_a).await.unwrap().status, "completed");
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(h.board.get(&id_c, &lead.scope).unwrap().status, "pending");
    assert!(!h.world.started().contains(&"join".to_owned()));

    // Finish right: join launches automatically.
    tx_b.send(Ok("R done".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_b).await.unwrap().status, "completed");
    h.world.wait_started("join").await;
    tx_c.send(Ok("J done".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_c).await.unwrap().status, "completed");
    h.notices.wait_count(3).await;
    let started = h.world.started();
    assert_eq!(started.len(), 3);
    assert_eq!(started[2], "join");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upstream_failure_cascades_fail_closed_to_transitive_dependents_and_notifies_owner() {
    let h = build_harness(2);
    let lead = caller("lead");
    let (_, tx_a) = h.world.arm("build");
    let (_, _tx_b) = h.world.arm("test");
    let (_, _tx_c) = h.world.arm("deploy");

    let ra = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "build", "prompt": "build" }), &lead).await;
    let rb = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "test", "prompt": "test", "depends_on": ["build"] }), &lead).await;
    let rc = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "deploy", "prompt": "deploy", "depends_on": ["test"] }), &lead).await;
    let (id_a, id_b, id_c) = (expect_task_id(&ra), expect_task_id(&rb), expect_task_id(&rc));

    h.world.wait_started("build").await;
    tx_a.send(Err("compiler error".to_owned())).unwrap();

    let fa = h.board.wait_terminal(&id_a).await.unwrap();
    let fb = h.board.wait_terminal(&id_b).await.unwrap();
    let fc = h.board.wait_terminal(&id_c).await.unwrap();
    assert_eq!((fa.status.as_str(), fb.status.as_str(), fc.status.as_str()), ("failed", "failed", "failed"));
    assert_eq!(fb.terminal_reason.as_deref(), Some("upstream-dependency-failed"));
    assert_eq!(fc.terminal_reason.as_deref(), Some("upstream-dependency-failed"));
    assert!(fb.error.as_deref().unwrap_or_default().contains("build"), "{:?}", fb.error);
    assert!(fc.error.as_deref().unwrap_or_default().contains("test"), "{:?}", fc.error);
    assert_eq!(h.world.started(), vec!["build"], "downstream workers must never launch after upstream failure");

    h.notices.wait_count(3).await;
    let notices = h.notices.snapshot();
    assert!(notices.iter().any(|(_, id, status, text)| id == &id_b && status == "failed" && text.contains("upstream dependency")), "{notices:?}");
    assert!(notices.iter().any(|(_, id, status, text)| id == &id_c && status == "failed" && text.contains("upstream dependency")), "{notices:?}");
    assert_eq!(h.board.running_count("lead"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_pending_by_tag_and_upstream_cancel_cascade_cleanly_without_leaks() {
    let h = build_harness(2);
    let lead = caller("lead");
    let (_, tx_a) = h.world.arm("stage-a");
    let (_, _tx_b) = h.world.arm("stage-b");
    let (_, _tx_c) = h.world.arm("stage-c");

    let ra = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "stage-a", "prompt": "A" }), &lead).await;
    let rb = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "stage-b", "prompt": "B", "depends_on": ["stage-a"] }), &lead).await;
    let rc = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "stage-c", "prompt": "C", "depends_on": ["stage-b"] }), &lead).await;
    let (id_a, id_b, id_c) = (expect_task_id(&ra), expect_task_id(&rb), expect_task_id(&rc));

    h.world.wait_started("stage-a").await;
    // Cancel pending stage-b directly by tag while stage-a is still running.
    let cancelled = h.runtime.handle(&json!({ "type": "cancel", "tag": "stage-b" }), &lead).await;
    assert!(matches!(&cancelled, AgentReply::Closed(view) if view.closed && view.tag.as_deref() == Some("stage-b")), "{cancelled:?}");

    let sb = h.board.wait_terminal(&id_b).await.unwrap();
    let sc = h.board.wait_terminal(&id_c).await.unwrap();
    assert_eq!(sb.status, "cancelled");
    assert_eq!(sc.status, "cancelled");
    assert_eq!(sc.terminal_reason.as_deref(), Some("upstream-dependency-cancelled"));
    // Cascaded stage-c notifies the owner even though stage-b was owner-closed directly.
    h.notices.wait_count(1).await;
    assert!(h.notices.snapshot().iter().any(|(_, id, status, _)| id == &id_c && status == "cancelled"));

    // Cleanup with force=true prunes finished/cancelled jobs while leaving active stage-a intact.
    let cleanup = h.runtime.handle(&json!({ "type": "cleanup", "force": true }), &lead).await;
    assert!(matches!(&cleanup, AgentReply::Json(v) if v["tasksRemoved"].as_u64() == Some(2)), "{cleanup:?}");
    assert_eq!(h.board.get(&id_a, &lead.scope).unwrap().status, "running");

    // stage-a still completes normally.
    tx_a.send(Ok("A ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_a).await.unwrap().status, "completed");

    // Now test cancelling a running upstream (`up-a`) cascading to pending (`up-b -> up-c`).
    let (_, _tx_ua) = h.world.arm("up-a");
    let (_, _tx_ub) = h.world.arm("up-b");
    let (_, _tx_uc) = h.world.arm("up-c");
    let rua = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "up-a", "prompt": "UA" }), &lead).await;
    let rub = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "up-b", "prompt": "UB", "depends_on": ["up-a"] }), &lead).await;
    let ruc = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "up-c", "prompt": "UC", "depends_on": ["up-b"] }), &lead).await;
    let (id_ua, id_ub, id_uc) = (expect_task_id(&rua), expect_task_id(&rub), expect_task_id(&ruc));
    h.world.wait_started("up-a").await;

    let cancel_up = h.runtime.handle(&json!({ "type": "cancel", "tag": "up-a" }), &lead).await;
    assert!(matches!(&cancel_up, AgentReply::Closed(view) if view.closed), "{cancel_up:?}");
    assert_eq!(h.board.wait_terminal(&id_ua).await.unwrap().status, "cancelled");
    assert_eq!(h.board.wait_terminal(&id_ub).await.unwrap().status, "cancelled");
    assert_eq!(h.board.wait_terminal(&id_uc).await.unwrap().status, "cancelled");
    assert_eq!(h.board.get(&id_ub, &lead.scope).unwrap().terminal_reason.as_deref(), Some("upstream-dependency-cancelled"));
    assert_eq!(h.board.get(&id_uc, &lead.scope).unwrap().terminal_reason.as_deref(), Some("upstream-dependency-cancelled"));
    // Both cascaded dependents notify owner (+1 from stage-c + 1 from stage-a completed = 4 total).
    h.notices.wait_count(4).await;
    let notices = h.notices.snapshot();
    assert!(notices.iter().any(|(_, id, status, _)| id == &id_ub && status == "cancelled"), "{notices:?}");
    assert!(notices.iter().any(|(_, id, status, _)| id == &id_uc && status == "cancelled"), "{notices:?}");
    assert_eq!(h.world.started(), vec!["stage-a", "up-a"]);
    assert_eq!(h.world.active_waiters.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn already_completed_upstream_runs_immediately_and_failed_or_cancelled_upstreams_reject_fail_closed() {
    let h = build_harness(2);
    let lead = caller("lead");
    let (_, tx_ok) = h.world.arm("done-ok");
    let (_, tx_fail) = h.world.arm("done-fail");
    let (_, _tx_cancel) = h.world.arm("done-cancel");

    // 1. Completed upstream -> downstream starts immediately as `running`, never `pending`.
    let r_ok = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "done-ok", "prompt": "ok" }), &lead).await;
    let id_ok = expect_task_id(&r_ok);
    h.world.wait_started("done-ok").await;
    tx_ok.send(Ok("ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_ok).await.unwrap().status, "completed");

    let (_, tx_after_ok) = h.world.arm("after-ok");
    let r_after = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "after-ok", "prompt": "next", "depends_on": ["done-ok"] }), &lead).await;
    assert!(matches!(&r_after, AgentReply::Task { view, .. } if view.status.as_deref() == Some("running")), "{r_after:?}");
    let id_after = expect_task_id(&r_after);
    h.world.wait_started("after-ok").await;
    tx_after_ok.send(Ok("next ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_after).await.unwrap().status, "completed");

    // 2. Failed upstream -> rejected fail-closed before registering a job.
    let r_fail = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "done-fail", "prompt": "fail" }), &lead).await;
    let id_fail = expect_task_id(&r_fail);
    h.world.wait_started("done-fail").await;
    tx_fail.send(Err("boom".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_fail).await.unwrap().status, "failed");

    let before_count = h.board.list_jobs(&lead.scope).len();
    let r_after_fail =
        h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "after-fail", "prompt": "nope", "depends_on": ["done-fail"] }), &lead).await;
    assert!(matches!(&r_after_fail, AgentReply::Text(t) if t.contains("already failed")), "{r_after_fail:?}");
    assert_eq!(h.board.list_jobs(&lead.scope).len(), before_count);

    // 3. Cancelled upstream -> rejected fail-closed before registering a job.
    let r_cancel = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "done-cancel", "prompt": "cancel" }), &lead).await;
    let id_cancel = expect_task_id(&r_cancel);
    h.world.wait_started("done-cancel").await;
    let cancel_reply = h.runtime.handle(&json!({ "type": "cancel", "task_id": id_cancel }), &lead).await;
    assert!(matches!(&cancel_reply, AgentReply::Closed(view) if view.closed), "{cancel_reply:?}");
    assert_eq!(h.board.wait_terminal(&id_cancel).await.unwrap().status, "cancelled");

    let before_count = h.board.list_jobs(&lead.scope).len();
    let r_after_cancel =
        h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "after-cancel", "prompt": "nope", "depends_on": ["done-cancel"] }), &lead).await;
    assert!(matches!(&r_after_cancel, AgentReply::Text(t) if t.contains("was cancelled")), "{r_after_cancel:?}");
    assert_eq!(h.board.list_jobs(&lead.scope).len(), before_count);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_unknown_self_duplicate_and_cross_scope_dependencies_fail_closed() {
    let h = build_harness(2);
    let lead1 = caller("lead-1");
    let lead2 = caller("lead-2");
    let (_, tx_a) = h.world.arm("lead1-a");

    // Unknown dependency fails closed.
    let unknown = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "w1", "prompt": "x", "depends_on": ["ghost"] }), &lead1).await;
    assert!(matches!(&unknown, AgentReply::Text(t) if t.contains("unknown dependency")), "{unknown:?}");

    // Self-dependency fails closed.
    let self_dep = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "loop", "prompt": "x", "depends_on": ["loop"] }), &lead1).await;
    assert!(matches!(&self_dep, AgentReply::Text(t) if t.contains("cannot depend on itself")), "{self_dep:?}");

    // Over-limit (> 32) depends_on fails closed.
    let too_many: Vec<String> = (0..33).map(|i| format!("d{i}")).collect();
    let over_cap = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "big", "prompt": "x", "depends_on": too_many }), &lead1).await;
    assert!(matches!(&over_cap, AgentReply::Text(t) if t.contains("exceeds maximum")), "{over_cap:?}");

    // Active upstream under lead-1.
    let ra = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "lead1-a", "prompt": "A" }), &lead1).await;
    let id_a = expect_task_id(&ra);
    h.world.wait_started("lead1-a").await;

    // Cross-owner scope isolation: lead-2 cannot depend on lead-1's task.
    let cross_scope =
        h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "lead2-b", "prompt": "B", "depends_on": ["lead1-a"] }), &lead2).await;
    assert!(matches!(&cross_scope, AgentReply::Text(t) if t.contains("unknown dependency")), "{cross_scope:?}");

    // Duplicate pending tag rejected fail-closed.
    let rb = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "pending-b", "prompt": "B1", "depends_on": ["lead1-a"] }), &lead1).await;
    let id_b = expect_task_id(&rb);
    let dup = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "pending-b", "prompt": "B2", "depends_on": ["lead1-a"] }), &lead1).await;
    assert!(matches!(&dup, AgentReply::Text(t) if t.contains("already has a pending spawn")), "{dup:?}");

    // Clean shutdown of test tasks.
    let _ = h.runtime.handle(&json!({ "type": "cancel", "task_id": id_b }), &lead1).await;
    tx_a.send(Ok("done".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_a).await.unwrap().status, "completed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reused_open_tag_waits_for_depends_on_and_rejects_invalid_deps_without_side_effects() {
    let h = build_harness(2);
    let lead = caller("lead");
    let (_, tx_reuse_1) = h.world.arm("reuse-w");
    let (_, tx_dep) = h.world.arm("upstream-w");

    // Wave 1: spawn open worker `reuse-w` and let it complete (session remains open).
    let r1 = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "reuse-w", "prompt": "turn 1" }), &lead).await;
    let id1 = expect_task_id(&r1);
    h.world.wait_started("reuse-w").await;
    tx_reuse_1.send(Ok("turn 1 ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id1).await.unwrap().status, "completed");
    let open_session = h.world.sessions_by_tag.lock().unwrap().get("reuse-w").cloned().expect("open session");

    // Invalid `depends_on` on reused open tag must fail closed BEFORE reveal_session / session mutation.
    h.world.revealed.lock().unwrap().clear();
    let bad = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "reuse-w", "prompt": "bad", "depends_on": ["missing-dep"] }), &lead).await;
    assert!(matches!(&bad, AgentReply::Text(t) if t.contains("unknown dependency")), "{bad:?}");
    assert!(h.world.revealed.lock().unwrap().is_empty(), "invalid depends_on must not reveal/mutate reused open session");

    // Start another running upstream (`upstream-w`) and reuse `reuse-w` depending on BOTH its tag and task_id.
    let r_up = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "upstream-w", "prompt": "up" }), &lead).await;
    let id_up = expect_task_id(&r_up);
    h.world.wait_started("upstream-w").await;

    let (_, tx_reuse_2) = h.world.arm("reuse-w");
    let r2 = h
        .runtime
        .handle(&json!({ "type": "spawn", "agent": "worker", "tag": "reuse-w", "prompt": "turn 2", "depends_on": ["upstream-w", id_up] }), &lead)
        .await;
    let id2 = expect_task_id(&r2);
    assert!(matches!(&r2, AgentReply::Task { view, .. } if view.status.as_deref() == Some("pending") && view.reused), "{r2:?}");
    assert_eq!(h.board.get(&id2, &lead.scope).unwrap().meta.session_id.as_deref(), Some(open_session.as_str()));

    // Complete upstream -> reused worker wakes up on the same session and completes turn 2.
    tx_dep.send(Ok("up ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_up).await.unwrap().status, "completed");
    tx_reuse_2.send(Ok("turn 2 ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id2).await.unwrap().status, "completed");
    assert_eq!(h.world.started().iter().filter(|t| t.as_str() == "reuse-w").count(), 2);

    // Unbind `reuse-w` from registry while a reused pending job holds `session_id` on the board,
    // and verify `agent(type="cancel", tag="reuse-w")` still cancels it cleanly.
    let (_, tx_up2) = h.world.arm("upstream-2");
    let r_up2 = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "upstream-2", "prompt": "up2" }), &lead).await;
    let id_up2 = expect_task_id(&r_up2);
    h.world.wait_started("upstream-2").await;
    let r3 = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "reuse-w", "prompt": "turn 3", "depends_on": ["upstream-2"] }), &lead).await;
    let id3 = expect_task_id(&r3);
    assert_eq!(h.board.get(&id3, &lead.scope).unwrap().status, "pending");
    h.world.sessions_by_tag.lock().unwrap().remove("reuse-w");

    let cancelled = h.runtime.handle(&json!({ "type": "cancel", "tag": "reuse-w" }), &lead).await;
    assert!(matches!(&cancelled, AgentReply::Closed(view) if view.closed), "{cancelled:?}");
    assert_eq!(h.board.wait_terminal(&id3).await.unwrap().status, "cancelled");
    tx_up2.send(Ok("up2 ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_up2).await.unwrap().status, "completed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unnamed_spawns_chain_by_task_id_and_cascaded_failure_preserves_caller_hop() {
    let h = build_harness(2);
    let mut lead = caller("lead");
    lead.hop = 2;
    let (_, tx_1) = h.world.arm("worker-1");
    let (_, tx_2) = h.world.arm("worker-2");

    // Spawn unnamed worker-1 (no `tag`), then unnamed worker-2 depending on worker-1's `task_id`.
    let r1 = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "prompt": "unnamed 1" }), &lead).await;
    let id1 = expect_task_id(&r1);
    let r2 = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "prompt": "unnamed 2", "depends_on": [id1] }), &lead).await;
    let id2 = expect_task_id(&r2);
    assert!(matches!(&r2, AgentReply::Task { view, .. } if view.status.as_deref() == Some("pending")), "{r2:?}");

    h.world.wait_started("worker-1").await;
    tx_1.send(Ok("u1 ok".to_owned())).unwrap();
    h.world.wait_started("worker-2").await;
    tx_2.send(Ok("u2 ok".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id2).await.unwrap().status, "completed");

    // Verify hop preservation on cascaded failure: fail upstream immediately while downstream is pending.
    let (_, tx_fail) = h.world.arm("hop-a");
    let ra = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "hop-a", "prompt": "fail me" }), &lead).await;
    let id_a = expect_task_id(&ra);
    let rb = h.runtime.handle(&json!({ "type": "spawn", "agent": "worker", "tag": "hop-b", "prompt": "cascade", "depends_on": ["hop-a"] }), &lead).await;
    let id_b = expect_task_id(&rb);
    h.world.wait_started("hop-a").await;
    tx_fail.send(Err("boom".to_owned())).unwrap();
    assert_eq!(h.board.wait_terminal(&id_a).await.unwrap().status, "failed");
    assert_eq!(h.board.wait_terminal(&id_b).await.unwrap().status, "failed");
    h.notices.wait_count(4).await;
    assert_eq!(h.notices.hop_of(&id_b), Some(2), "cascaded failure notification must preserve caller hop");
}

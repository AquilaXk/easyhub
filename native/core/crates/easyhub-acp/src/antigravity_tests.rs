//! End-to-end unit and fake-agent integration tests for EasyHub's Google Antigravity ACP
//! (`agy acp`) improvements: multi-account isolation and switching, pinned/manual caps, quota refill
//! unblocking, split-chunk quota fallback + warm-cache stickiness + unloaded worker preservation,
//! synthetic tool-call guard, oversized replay guard, reasoning effort verification, announcement
//! normalization/clearing, detached background tool host retention, 17-minute idle tree release,
//! `session/load` fallback restart notice, output-limit/refusal recovery, and probe session sweep.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use easyhub_core_api::domain::common::{AbsPath, EventSource};
use easyhub_core_api::domain::process::{
    CommandSpec, ExitStatus, OutputStream, ProcessError, ProcessEvent, ProcessExit, ProcessInfo, ProcessManager, PtySize, SpawnRequest, SpawnedProcess,
};
use easyhub_core_session::session::ItemCommit;
use easyhub_core_session::session::RunOutcome;
use easyhub_core_session::session::run::RunError;
use easyhub_protocol::{ApprovalResolution, ItemId, ProcessHandle, ThreadId, ThreadItem, TurnId};
use easyhub_store::schema::record::{Header, HeaderChange};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::accounts::{
    AccountPool, AccountProfile, AccountSelection, AccountStoragePaths, AccountUsage, FORCE_FILE_STORAGE_ENV, GEMINI_HOME_ENV, ModelBlock, QuotaBucketWindow,
    SwitchingPolicy,
};
use crate::agents::{Agents, AgentsParts, IDLE_TREE_RELEASE_AFTER, Readiness, Refusals, Windows, lock};
use crate::fallback::{ChunkScan, FALLBACK_SESSION_KEY, FallbackActivation, FallbackReason, FallbackRoute, QuotaNoticeBuffer, RouteDecision};
use crate::files::TextFiles;
use crate::guards::{RecoveryPolicy, StepContextTracker};
use crate::preset::{AgentPreset, Reopen, builtin};
use crate::runs::{AgentTurn, Attachments, Conversation, TurnRequest, drive, serve, serve_with_recovery};
use crate::session::{AgentModel, Models};
use crate::surface::{CallMark, CompactEvent, TurnSurface, TurnUsage};
use crate::turn::{TurnContext, TurnEnd};

#[derive(Default)]
struct NoRefusals;

#[async_trait]
impl Refusals for NoRefusals {
    async fn read(&self) -> HashMap<String, String> {
        HashMap::new()
    }
    async fn keep(&self, _: HashMap<String, String>) {}
    async fn read_windows(&self) -> Windows {
        HashMap::new()
    }
    async fn keep_windows(&self, _: Windows) {}
}

/// In-memory [`TextFiles`] implementation (never touches the real filesystem or `~/.easyhub`).
#[derive(Default)]
struct MemFiles {
    files: Mutex<HashMap<PathBuf, String>>,
    folders: Mutex<HashSet<PathBuf>>,
}

impl MemFiles {
    fn put_file(&self, path: PathBuf, content: impl Into<String>) {
        self.files.lock().unwrap().insert(path, content.into());
    }

    fn put_folder(&self, path: PathBuf) {
        self.folders.lock().unwrap().insert(path);
    }

    fn has_file(&self, path: &std::path::Path) -> bool {
        self.files.lock().unwrap().contains_key(path)
    }

    fn has_folder(&self, path: &std::path::Path) -> bool {
        self.folders.lock().unwrap().contains(path)
    }
}

#[async_trait]
impl TextFiles for MemFiles {
    async fn read(&self, path: AbsPath) -> Result<String, String> {
        self.files.lock().unwrap().get(path.as_path()).cloned().ok_or_else(|| "not found".to_owned())
    }

    async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
        Ok(path)
    }

    async fn create(&self, path: AbsPath, text: String) -> Result<(), String> {
        self.files.lock().unwrap().entry(path.as_path().to_path_buf()).or_insert(text);
        Ok(())
    }

    async fn make_folder(&self, path: AbsPath) -> Result<(), String> {
        self.folders.lock().unwrap().insert(path.as_path().to_path_buf());
        Ok(())
    }

    async fn remove_folder(&self, path: AbsPath) -> Result<(), String> {
        let target = path.as_path();
        self.folders.lock().unwrap().retain(|p| !p.starts_with(target));
        self.files.lock().unwrap().retain(|p, _| !p.starts_with(target));
        Ok(())
    }

    async fn folders(&self, path: AbsPath) -> Result<Vec<String>, String> {
        let base = path.as_path();
        let names = self
            .folders
            .lock()
            .unwrap()
            .iter()
            .filter_map(|p| p.strip_prefix(base).ok())
            .filter_map(|rel| rel.components().next())
            .filter_map(|c| c.as_os_str().to_str().map(str::to_owned))
            .collect();
        Ok(names)
    }

    async fn replace(&self, path: AbsPath, text: String) -> Result<(), String> {
        self.files.lock().unwrap().insert(path.as_path().to_path_buf(), text);
        Ok(())
    }

    async fn remove_file(&self, path: AbsPath) -> Result<(), String> {
        self.files.lock().unwrap().remove(path.as_path());
        Ok(())
    }

    async fn is_file(&self, path: AbsPath) -> bool {
        self.files.lock().unwrap().contains_key(path.as_path())
    }
}

#[derive(Default)]
struct NoAttachments;

#[async_trait]
impl Attachments for NoAttachments {
    async fn bytes(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
}

struct StubConversation {
    summary: Option<String>,
}

#[async_trait]
impl Conversation for StubConversation {
    async fn hand_over(&self) -> Result<Option<String>, String> {
        Ok(self.summary.clone())
    }
}

#[derive(Default)]
struct CaptureSurface {
    deltas: Mutex<Vec<String>>,
    notices: Mutex<Vec<(String, bool)>>,
    headers: Mutex<Vec<HeaderChange>>,
    commits: Mutex<Vec<ItemCommit>>,
}

impl CaptureSurface {
    fn emitted_text(&self) -> String {
        self.deltas.lock().unwrap().concat()
    }

    fn notices(&self) -> Vec<String> {
        self.notices.lock().unwrap().iter().map(|(t, _)| t.clone()).collect()
    }

    fn saved_headers(&self) -> Vec<HeaderChange> {
        self.headers.lock().unwrap().clone()
    }
}

#[async_trait]
impl TurnSurface for CaptureSurface {
    async fn item_started(&self, _: ThreadItem) -> Result<(), RunError> {
        Ok(())
    }
    async fn delta(&self, _: ItemId, text: String) -> Result<(), RunError> {
        self.deltas.lock().unwrap().push(text);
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
    async fn commit(&self, item: ItemCommit) -> Result<(), RunError> {
        self.commits.lock().unwrap().push(item);
        Ok(())
    }
    async fn notice(&self, text: String, warn: bool) -> Result<(), RunError> {
        self.notices.lock().unwrap().push((text, warn));
        Ok(())
    }
    async fn usage(&self, _: TurnUsage) -> Result<(), RunError> {
        Ok(())
    }
    async fn draft(&self, _: Value) -> Result<(), RunError> {
        Ok(())
    }
    async fn save_header(&self, change: HeaderChange) -> Result<(), RunError> {
        self.headers.lock().unwrap().push(change);
        Ok(())
    }
    async fn approve(&self, _: easyhub_core_api::domain::approval::ApprovalAsk) -> ApprovalResolution {
        ApprovalResolution::Unavailable { at: 0 }
    }
    async fn stage(&self, _: &str) -> Result<(), RunError> {
        Ok(())
    }
    async fn compact_event(&self, _: CompactEvent) -> Result<(), RunError> {
        Ok(())
    }
    async fn call_mark(&self, _: CallMark) -> Result<(), RunError> {
        Ok(())
    }
    fn call_epoch(&self) -> u64 {
        0
    }
    fn closing(&self) -> Arc<dyn TurnSurface> {
        Arc::new(Self::default())
    }
}

struct ChannelEvents(mpsc::UnboundedReceiver<ProcessEvent>);

#[async_trait]
impl EventSource<ProcessEvent> for ChannelEvents {
    async fn next(&mut self) -> Option<ProcessEvent> {
        self.0.recv().await
    }
}

#[derive(Clone, Debug)]
enum PromptBehavior {
    /// Streams text chunks and completes with `stop_reason`.
    Chunks { chunks: Vec<String>, stop_reason: String },
    /// Streams an announcement + available_commands_update + text, then finishes.
    WithAnnouncements { announcement: String, commands: Vec<String>, text: String },
    /// Simulates a hung `agy` process that never emits any updates or response to `session/prompt`.
    HangSilently,
}

/// Programmable in-process fake `agy acp` JSON-RPC agent process manager.
struct FakeAgyProcesses {
    next_session: AtomicU64,
    prompt_count: AtomicU64,
    events: Mutex<HashMap<String, mpsc::UnboundedReceiver<ProcessEvent>>>,
    senders: Mutex<HashMap<String, mpsc::UnboundedSender<ProcessEvent>>>,
    stdin_buf: Mutex<HashMap<String, String>>,
    killed: Mutex<Vec<String>>,
    /// Per-model scripted prompt behaviors (or `"*"` fallback).
    behaviors: Mutex<HashMap<String, Vec<PromptBehavior>>>,
    /// Active model tracked per process handle.
    active_model: Mutex<HashMap<String, String>>,
    /// Recorded prompts sent to `session/prompt`: `(model, prompt_text)`.
    received_prompts: Mutex<Vec<(String, String)>>,
    /// When set, `session/set_model` silently returns this downgraded model id.
    downgrade_model_to: Mutex<Option<String>>,
    /// When set, `session/load` fails with this RPC error message.
    fail_session_load_with: Mutex<Option<String>>,
    /// Recorded spawn env pairs for verification.
    spawn_envs: Mutex<Vec<Vec<(String, String)>>>,
}

impl Default for FakeAgyProcesses {
    fn default() -> Self {
        Self {
            next_session: AtomicU64::new(1),
            prompt_count: AtomicU64::new(0),
            events: Mutex::default(),
            senders: Mutex::default(),
            stdin_buf: Mutex::default(),
            killed: Mutex::default(),
            behaviors: Mutex::default(),
            active_model: Mutex::default(),
            received_prompts: Mutex::default(),
            downgrade_model_to: Mutex::default(),
            fail_session_load_with: Mutex::default(),
            spawn_envs: Mutex::default(),
        }
    }
}

impl FakeAgyProcesses {
    fn queue_behavior(&self, model_key: &str, behavior: PromptBehavior) {
        self.behaviors.lock().unwrap().entry(model_key.to_owned()).or_default().push(behavior);
    }

    fn take_behavior(&self, model: &str) -> PromptBehavior {
        let mut map = self.behaviors.lock().unwrap();
        if let Some(list) = map.get_mut(model)
            && !list.is_empty()
        {
            return list.remove(0);
        }
        if let Some(list) = map.get_mut("*")
            && !list.is_empty()
        {
            return list.remove(0);
        }
        PromptBehavior::Chunks { chunks: vec![format!("ok from {model}")], stop_reason: "end_turn".to_owned() }
    }

    fn send_json(tx: &mpsc::UnboundedSender<ProcessEvent>, value: Value) {
        let line = format!("{}\n", value);
        let _ = tx.send(ProcessEvent::Output { seq: 0, stream: OutputStream::Stdout, bytes: line.into_bytes() });
    }
}

#[async_trait]
impl ProcessManager for FakeAgyProcesses {
    async fn spawn(&self, request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
        let CommandSpec::Argv { args, .. } = request.command else { panic!("argv expected") };
        let (tx, rx) = mpsc::unbounded_channel();
        self.spawn_envs.lock().unwrap().push(request.env.set.clone());
        if args.iter().any(|arg| arg == "--version" || arg == "update") {
            let _ = tx.send(ProcessEvent::Output { seq: 0, stream: OutputStream::Stdout, bytes: b"1.5.16\n".to_vec() });
            let _ = tx.send(ProcessEvent::Exited { seq: 1, exit: ProcessExit { status: ExitStatus::Code(0), killed: None } });
        } else {
            self.senders.lock().unwrap().insert(request.handle.0.clone(), tx);
            self.active_model.lock().unwrap().insert(request.handle.0.clone(), "claude-sonnet-5-5-high".to_owned());
        }
        self.events.lock().unwrap().insert(request.handle.0.clone(), rx);
        Ok(SpawnedProcess { handle: request.handle, pid: 1 })
    }

    fn subscribe(&self, handle: &ProcessHandle, _from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        let rx = self.events.lock().unwrap().remove(&handle.0).ok_or(ProcessError::UnknownHandle)?;
        Ok(Box::new(ChannelEvents(rx)))
    }

    fn subscribe_holding(&self, handle: &ProcessHandle, from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
        self.subscribe(handle, from_seq)
    }

    async fn write_stdin(&self, handle: &ProcessHandle, bytes: Vec<u8>) -> Result<(), ProcessError> {
        let mut lines = Vec::new();
        {
            let mut bufs = self.stdin_buf.lock().unwrap();
            let buf = bufs.entry(handle.0.clone()).or_default();
            buf.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(pos) = buf.find('\n') {
                lines.push(buf.drain(..=pos).collect::<String>());
            }
        }
        let Some(tx) = self.senders.lock().unwrap().get(&handle.0).cloned() else {
            return Ok(());
        };
        for line in lines {
            let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { continue };
            let Some(id) = msg.get("id").cloned() else { continue };
            let method = msg.get("method").and_then(Value::as_str).unwrap_or_default();
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            match method {
                "initialize" => {
                    Self::send_json(
                        &tx,
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "protocolVersion": 1, "agentCapabilities": { "sessionCapabilities": { "close": {} } } }
                        }),
                    );
                }
                "session/new" => {
                    let n = self.next_session.fetch_add(1, Ordering::SeqCst);
                    let sid = format!("fake-sess-{n}");
                    Self::send_json(
                        &tx,
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "sessionId": sid,
                                "models": {
                                    "currentModelId": "claude-sonnet-5-5-high",
                                    "availableModels": [
                                        { "modelId": "claude-sonnet-5-5-low", "name": "Claude Sonnet 5.5 (Low)" },
                                        { "modelId": "claude-sonnet-5-5-high", "name": "Claude Sonnet 5.5 (High)" },
                                        { "modelId": "claude-opus-5-5-low", "name": "Claude Opus 5.5 (Low)" },
                                        { "modelId": "claude-opus-5-5-high", "name": "Claude Opus 5.5 (High)" },
                                        { "modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)" },
                                        { "modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)" }
                                    ]
                                }
                            }
                        }),
                    );
                }
                "session/load" => {
                    if let Some(err_msg) = self.fail_session_load_with.lock().unwrap().clone() {
                        Self::send_json(
                            &tx,
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": { "code": -32002, "message": err_msg }
                            }),
                        );
                    } else {
                        let sid = params.get("sessionId").and_then(Value::as_str).unwrap_or("reloaded");
                        Self::send_json(&tx, json!({ "jsonrpc": "2.0", "id": id, "result": { "sessionId": sid } }));
                    }
                }
                "session/set_model" => {
                    let req_model = params.get("modelId").and_then(Value::as_str).unwrap_or("gemini-4-neon-high").to_owned();
                    let reported = self.downgrade_model_to.lock().unwrap().clone().unwrap_or_else(|| req_model.clone());
                    self.active_model.lock().unwrap().insert(handle.0.clone(), reported.clone());
                    Self::send_json(&tx, json!({ "jsonrpc": "2.0", "id": id, "result": { "currentModelId": reported } }));
                }
                "session/prompt" => {
                    self.prompt_count.fetch_add(1, Ordering::SeqCst);
                    let sid = params.get("sessionId").and_then(Value::as_str).unwrap_or("fake-sess-1");
                    let model = self.active_model.lock().unwrap().get(&handle.0).cloned().unwrap_or_else(|| "gemini-4-neon-high".to_owned());
                    let text: String = params
                        .get("prompt")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|b| b.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    self.received_prompts.lock().unwrap().push((model.clone(), text));
                    match self.take_behavior(&model) {
                        PromptBehavior::Chunks { chunks, stop_reason } => {
                            for chunk in chunks {
                                Self::send_json(
                                    &tx,
                                    json!({
                                        "jsonrpc": "2.0",
                                        "method": "session/update",
                                        "params": {
                                            "sessionId": sid,
                                            "update": {
                                                "sessionUpdate": "agent_message_chunk",
                                                "content": { "type": "text", "text": chunk }
                                            }
                                        }
                                    }),
                                );
                            }
                            Self::send_json(&tx, json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": stop_reason } }));
                        }
                        PromptBehavior::WithAnnouncements { announcement, commands, text } => {
                            let cmd_entries: Vec<Value> = commands.into_iter().map(|name| json!({ "name": name })).collect();
                            Self::send_json(
                                &tx,
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "session/update",
                                    "params": {
                                        "sessionId": sid,
                                        "update": {
                                            "sessionUpdate": "available_commands_update",
                                            "availableCommands": cmd_entries
                                        }
                                    }
                                }),
                            );
                            Self::send_json(
                                &tx,
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "session/update",
                                    "params": {
                                        "sessionId": sid,
                                        "update": {
                                            "sessionUpdate": "announcement",
                                            "text": announcement,
                                            "metadata": { "source": "  \x1b[32macp-host\x1b[0m  ", "empty": null }
                                        }
                                    }
                                }),
                            );
                            Self::send_json(
                                &tx,
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "session/update",
                                    "params": {
                                        "sessionId": sid,
                                        "update": {
                                            "sessionUpdate": "agent_message_chunk",
                                            "content": { "type": "text", "text": text }
                                        }
                                    }
                                }),
                            );
                            Self::send_json(&tx, json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" } }));
                        }
                        PromptBehavior::HangSilently => {
                            // Intentionally send nothing to simulate a hung `agy` process.
                        }
                    }
                }
                _ => {
                    Self::send_json(&tx, json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
                }
            }
        }
        Ok(())
    }

    fn close_stdin(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        if let Some(tx) = self.senders.lock().unwrap().remove(&handle.0) {
            self.killed.lock().unwrap().push(handle.0.clone());
            let _ = tx.send(ProcessEvent::Exited { seq: 1, exit: ProcessExit { status: ExitStatus::Code(0), killed: None } });
        }
        Ok(())
    }

    fn resize_pty(&self, _: &ProcessHandle, _: PtySize) -> Result<(), ProcessError> {
        Ok(())
    }

    fn kill(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
        if let Some(tx) = self.senders.lock().unwrap().remove(&handle.0) {
            self.killed.lock().unwrap().push(handle.0.clone());
            let _ = tx.send(ProcessEvent::Exited { seq: 1, exit: ProcessExit { status: ExitStatus::Code(0), killed: None } });
        }
        Ok(())
    }

    fn list(&self) -> Vec<ProcessInfo> {
        Vec::new()
    }
}

fn cli_preset() -> AgentPreset {
    builtin().into_iter().find(|p| p.id == "antigravity-cli").expect("antigravity-cli preset")
}

fn make_agents(presets: Vec<AgentPreset>, processes: Arc<FakeAgyProcesses>, files: Arc<MemFiles>, data_dir: PathBuf) -> Arc<Agents> {
    let agents = Agents::new(AgentsParts {
        refusals: Arc::new(NoRefusals),
        presets: presets.clone(),
        processes,
        files,
        fit: crate::mcp::in_process_fit(),
        enabled: Arc::new(|| true),
        changed: Arc::new(|| {}),
        probe_cwd: data_dir.clone(),
        definitions: data_dir.clone(),
        data_dir,
        env: Arc::new(|_| None),
        mcp_bridge: None,
        registry: None,
    });
    for preset in presets {
        lock(&agents.slots).entry(preset.id.clone()).or_default().readiness = Some(Readiness::Ready {
            version: "1.5.16".into(),
            models: Models {
                available: vec![
                    AgentModel { id: "claude-sonnet-5-5-low".into(), name: "Claude Sonnet 5.5 (Low)".into() },
                    AgentModel { id: "claude-sonnet-5-5-high".into(), name: "Claude Sonnet 5.5 (High)".into() },
                    AgentModel { id: "claude-opus-5-5-low".into(), name: "Claude Opus 5.5 (Low)".into() },
                    AgentModel { id: "claude-opus-5-5-high".into(), name: "Claude Opus 5.5 (High)".into() },
                    AgentModel { id: "gemini-4-neon-low".into(), name: "Gemini 4 Neon (Low)".into() },
                    AgentModel { id: "gemini-4-neon-high".into(), name: "Gemini 4 Neon (High)".into() },
                ],
                current: Some("claude-sonnet-5-5-high".into()),
                config_option: None,
            },
        });
    }
    agents
}

fn temp_data_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("easyhub-acp-test-{tag}"))
}

fn base_turn_context(model: &str, effort: Option<&str>, now: i64) -> TurnContext {
    TurnContext {
        turn: TurnId::from("turn-1"),
        model: model.to_owned(),
        effort: effort.map(str::to_owned),
        now_ms: Arc::new(move || now),
        cancel: CancellationToken::new(),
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

#[tokio::test]
async fn multi_account_file_token_storage_switching_policies_and_7d_argon_bucket() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    assert!(
        preset.env.iter().any(|(k, v)| k == FORCE_FILE_STORAGE_ENV && v == "1"),
        "antigravity-cli preset must force file token storage to avoid macOS Keychain loops"
    );

    let data_dir = temp_data_dir("multi-acct");
    let files = Arc::new(MemFiles::default());
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes, files.clone(), data_dir.clone());

    let env_a = agents.account_env_for(&preset.id, "acct-alpha").expect("alpha env");
    let env_b = agents.account_env_for(&preset.id, "acct-beta").expect("beta env");
    assert!(env_a.iter().any(|(k, v)| k == FORCE_FILE_STORAGE_ENV && v == "1"));
    assert!(env_b.iter().any(|(k, v)| k == FORCE_FILE_STORAGE_ENV && v == "1"));
    let home_a = env_a.iter().find(|(k, _)| k == GEMINI_HOME_ENV).map(|(_, v)| v.clone()).unwrap();
    let home_b = env_b.iter().find(|(k, _)| k == GEMINI_HOME_ENV).map(|(_, v)| v.clone()).unwrap();
    assert_ne!(home_a, home_b, "accounts must use isolated config/token roots");
    assert!(AccountStoragePaths::for_account(&data_dir, &preset.id, "../escape").is_none());

    // Build pool with two accounts and feed specialized 7D Argon vs general 7D usage reports.
    let mut pool = AccountPool { policy: SwitchingPolicy::SwitchAtLimit, ..AccountPool::default() };
    pool.upsert_account(AccountProfile::new("acct-alpha", "alpha@example.com")).unwrap();
    pool.upsert_account(AccountProfile::new("acct-beta", "beta@example.com")).unwrap();
    agents.configure_account_pool(&preset.id, pool);

    let now = 1_700_000_000_000_i64;
    let raw_alpha_markdown = concat!(
        "### Quota Limits\n",
        "- **Gemini Models**\n",
        "  - **Five Hour Limit Remaining:** 40% remaining (resets Jan 01, 2030, 05:00 UTC)\n",
        "  - **Weekly Limit Remaining:** 70% remaining (resets Jan 07, 2030, 00:00 UTC)\n",
        "  - **Argon Weekly Limit Remaining:** 0% remaining (resets Jan 07, 2030, 00:00 UTC)\n",
    );
    let report_alpha = crate::quota::report_of(raw_alpha_markdown).expect("parsed usage");
    agents.record_account_usage_report(&preset, "acct-alpha", &report_alpha, now).expect("recorded alpha");

    let report_beta = json!({
        "groups": [
            {
                "name": "Gemini Models",
                "buckets": [
                    { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9, "reset_time": "2030-01-01T05:00:00Z" },
                    { "id": "gemini-wtu-weekly", "window": "7d", "remaining_fraction": 0.95, "reset_time": "2030-01-07T00:00:00Z" }
                ]
            },
            {
                "name": "Gemini Argon Models",
                "buckets": [
                    { "id": "gemini-argon-wtu-weekly", "name": "7D Argon", "window": "7d", "remaining_fraction": 0.85, "reset_time": "2030-01-07T00:00:00Z" }
                ]
            }
        ]
    });
    agents.record_account_usage_report(&preset, "acct-beta", &report_beta, now).expect("recorded beta");

    // 7D Argon exhaustion on acct-alpha switches Argon model to acct-beta, while general gemini-4-neon sticks to acct-alpha under SwitchAtLimit.
    assert!(matches!(
        agents.select_account_for_turn(&preset.id, "gemini-argon-pro", Some("acct-alpha"), now),
        AccountSelection::Selected { ref account_id, switched_from: Some(ref prev), .. } if account_id == "acct-beta" && prev == "acct-alpha"
    ));
    assert!(matches!(
        agents.select_account_for_turn(&preset.id, "gemini-4-neon", Some("acct-alpha"), now),
        AccountSelection::Selected { ref account_id, switched_from: None, .. } if account_id == "acct-alpha"
    ));

    // Under MostHeadroomFirst, general gemini-4-neon switches to acct-beta (90% headroom vs 40%).
    let mut headroom_pool = agents.account_pool(&preset.id).expect("pool");
    headroom_pool.policy = SwitchingPolicy::MostHeadroomFirst;
    headroom_pool.save_to_files(files.as_ref(), &data_dir, &preset.id).await.expect("save pool");
    let reloaded = AccountPool::load_from_files(files.as_ref(), &data_dir, &preset.id).await.expect("load pool");
    agents.configure_account_pool(&preset.id, reloaded);

    assert!(matches!(
        agents.select_account_for_turn(&preset.id, "gemini-4-neon", Some("acct-alpha"), now),
        AccountSelection::Selected { ref account_id, switched_from: Some(ref prev), .. } if account_id == "acct-beta" && prev == "acct-alpha"
    ));
}

#[tokio::test]
async fn pinned_and_manual_account_stop_at_cap_without_auto_switching() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("pinned-cap");
    let agents = make_agents(vec![preset.clone()], Arc::new(FakeAgyProcesses::default()), Arc::new(MemFiles::default()), data_dir);

    let now = 1_700_000_000_000_i64;
    let mut work = AccountProfile::new("work", "work@example.com");
    work.usage_cap_pct = Some(80.0);
    work.usage = Some(AccountUsage {
        checked_at_ms: now,
        windows: vec![QuotaBucketWindow {
            label: "5H Gemini".into(),
            used_pct: 85.0, // 85% used >= 80% cap
            reset_at_ms: Some(now + 3_600_000),
            models: Some(vec!["gemini".into()]),
            except: None,
            bucket_id: Some("gemini-5h".into()),
        }],
    });
    let mut personal = AccountProfile::new("personal", "personal@example.com");
    personal.usage = Some(AccountUsage {
        checked_at_ms: now,
        windows: vec![QuotaBucketWindow {
            label: "5H Gemini".into(),
            used_pct: 5.0, // plenty of headroom
            reset_at_ms: Some(now + 3_600_000),
            models: Some(vec!["gemini".into()]),
            except: None,
            bucket_id: Some("gemini-5h".into()),
        }],
    });

    // 1. Pinned model under MostHeadroomFirst must stop at cap without switching to personal.
    let mut pool = AccountPool { policy: SwitchingPolicy::MostHeadroomFirst, ..AccountPool::default() };
    pool.upsert_account(work.clone()).unwrap();
    pool.upsert_account(personal.clone()).unwrap();
    pool.pin_model("gemini-4-neon", Some("work".into())).unwrap();
    agents.configure_account_pool(&preset.id, pool);

    assert!(matches!(
        agents.select_account_for_turn(&preset.id, "gemini-4-neon", None, now),
        AccountSelection::StoppedAtCap { ref account_id, .. } if account_id == "work"
    ));

    // 2. Manual selection must also stop at cap without silently switching to personal.
    let mut manual_pool = AccountPool { policy: SwitchingPolicy::Manual, selected_account_id: Some("work".into()), ..AccountPool::default() };
    manual_pool.upsert_account(work).unwrap();
    manual_pool.upsert_account(personal).unwrap();
    agents.configure_account_pool(&preset.id, manual_pool);

    assert!(matches!(
        agents.select_account_for_turn(&preset.id, "gemini-4-neon", Some("work"), now),
        AccountSelection::StoppedAtCap { ref account_id, .. } if account_id == "work"
    ));
}

#[tokio::test]
async fn quota_refill_unblocking_clears_stale_multiday_block_immediately() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("refill-unblock");
    let agents = make_agents(vec![preset.clone()], Arc::new(FakeAgyProcesses::default()), Arc::new(MemFiles::default()), data_dir);

    let now = 1_700_000_000_000_i64;
    let stale_5d_reset = now + 5 * 24 * 60 * 60 * 1000;
    let mut pool = AccountPool { policy: SwitchingPolicy::SwitchAtLimit, ..AccountPool::default() };
    pool.upsert_account(AccountProfile::new("acct-1", "one@example.com")).unwrap();
    agents.configure_account_pool(&preset.id, pool);

    // Block general Gemini AND Argon with stale 5-day reset timestamps, plus activate fallback routing.
    assert!(agents.record_account_block(
        &preset.id,
        "acct-1",
        ModelBlock::quota(Some("gemini-4-neon".into()), Some("5H".into()), now, stale_5d_reset, "Quota exceeded")
    ));
    assert!(agents.record_account_block(
        &preset.id,
        "acct-1",
        ModelBlock::quota(Some("gemini-argon-pro".into()), Some("7D Argon".into()), now, stale_5d_reset, "Argon 7D exhausted")
    ));
    let fb = FallbackRoute { provider: preset.provider.clone(), model: "claude-sonnet-5-5".into(), effort: Some("high".into()) };
    agents.activate_quota_fallback(FallbackActivation {
        thread: None,
        primary_provider: &preset.provider,
        primary_model: "gemini-4-neon",
        fallback: fb.clone(),
        reset_at_ms: Some(stale_5d_reset),
        now_ms: now,
        cache_ttl_ms: None,
    });
    assert!(matches!(agents.select_account_for_turn(&preset.id, "gemini-4-neon", None, now + 10_000), AccountSelection::AllExhausted { .. }));
    assert_eq!(
        agents.effective_route_for_session(None, &preset.provider, "gemini-4-neon", None, now + 10_000),
        RouteDecision::UseFallback { route: fb, reason: FallbackReason::PrimaryBlocked }
    );

    // Live usage shows gemini-5h refilled to 60% inside its cycle, while 7D Argon is still 0%.
    let live = json!({
        "groups": [
            { "name": "Gemini Models", "buckets": [
                { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.60, "reset_time": "2030-01-01T05:00:00Z" },
                { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.80, "reset_time": "2030-01-07T00:00:00Z" },
                { "id": "gemini-argon-wtu-weekly", "name": "7D Argon", "window": "weekly", "remaining_fraction": 0.0, "reset_time": "2030-01-07T00:00:00Z" }
            ] }
        ]
    });
    let res = agents.record_account_usage_report(&preset, "acct-1", &live, now + 60_000).expect("refill applied");
    assert_eq!(res.cleared_blocks.len(), 1);
    assert_eq!(res.cleared_blocks[0].model.as_deref(), Some("gemini-4-neon"));

    // General Gemini is immediately unblocked for both account selection and new fallback routing; Argon stays blocked!
    assert!(matches!(
        agents.select_account_for_turn(&preset.id, "gemini-4-neon", None, now + 60_000),
        AccountSelection::Selected { ref account_id, .. } if account_id == "acct-1"
    ));
    assert_eq!(agents.effective_route_for_session(None, &preset.provider, "gemini-4-neon", None, now + 60_000), RouteDecision::UsePrimary);
    assert!(matches!(agents.select_account_for_turn(&preset.id, "gemini-argon-pro", None, now + 60_000), AccountSelection::AllExhausted { .. }));
}

#[tokio::test]
async fn split_chunk_quota_fallback_hands_over_turn_and_keeps_warm_cache_and_unloaded_resume() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("quota-fallback");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    let fb = FallbackRoute { provider: preset.provider.clone(), model: "claude-opus-5-5".into(), effort: Some("high".into()) };
    agents.configure_fallback_route(&preset.provider, "claude-sonnet-5-5", fb.clone());

    // Primary streams a split-chunk quota notice; fallback completes cleanly.
    processes.queue_behavior(
        "claude-sonnet-5-5-high",
        PromptBehavior::Chunks {
            chunks: vec!["Checking files...".into(), "\n".into(), "⚠".into(), " Quota exceeded".into(), " for claude-sonnet-5-5 (code 429)\n".into()],
            stop_reason: "end_turn".into(),
        },
    );
    processes
        .queue_behavior("claude-opus-5-5-high", PromptBehavior::Chunks { chunks: vec!["Completed on fallback model.".into()], stop_reason: "end_turn".into() });

    let now = 1_700_000_000_000_i64;
    let thread = ThreadId::from("thread-fb-1");
    let surface = Arc::new(CaptureSurface::default());
    let mut header = Header::new();
    header.insert("cwd".into(), json!(data_dir.to_string_lossy()));
    header.insert("model".into(), json!("claude-sonnet-5-5"));
    header.insert("effort".into(), json!("high"));

    let outcome = drive(
        &agents,
        &preset,
        Arc::new(move || now),
        AgentTurn {
            thread: thread.clone(),
            turn: TurnId::from("turn-fb-1"),
            header: header.clone(),
            input: json!({ "role": "user", "content": "Fix parser bug" }),
            rules: None,
            surface: surface.clone(),
            cancel: CancellationToken::new(),
            progress: None,
            transcript: None,
            calls: None,
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            on_tool_result: None,
            output_produced: None,
            defer_final: None,
        },
    )
    .await;

    match outcome {
        RunOutcome::Completed(result) => {
            assert!(result.content.contains("Completed on fallback model."), "{result:?}");
        }
        other => panic!("expected fallback handover to complete turn, got {other:?}"),
    }
    // Verify broken quota notice NEVER leaked to user deltas!
    let emitted = surface.emitted_text();
    assert!(!emitted.contains("Quota exceeded"), "broken quota notice leaked into user output: {emitted:?}");
    assert!(!emitted.contains("⚠"), "broken failure mark leaked into user output: {emitted:?}");
    // Verify fallback received handoff prompt referencing primary model + original user request.
    let prompts = processes.received_prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 2, "expected primary attempt + fallback handoff: {prompts:?}");
    assert_eq!(prompts[1].0, "claude-opus-5-5-high");
    assert!(prompts[1].1.contains("claude-sonnet-5-5") && prompts[1].1.contains("Fix parser bug"), "{:?}", prompts[1]);

    // Verify FALLBACK_SESSION_KEY was persisted on the header for unloaded worker resume.
    let persisted_fb = surface
        .saved_headers()
        .into_iter()
        .find_map(|change| change.set.get(FALLBACK_SESSION_KEY).cloned())
        .and_then(|v| crate::fallback::SessionFallbackState::from_json(&v))
        .expect("FALLBACK_SESSION_KEY saved in header");

    // Brand-new session starts on fallback while primary is blocked.
    let new_thread = ThreadId::from("thread-fb-new");
    assert_eq!(
        agents.effective_route_for_session(Some(&new_thread), &preset.provider, "claude-sonnet-5-5", None, now + 60_000),
        RouteDecision::UseFallback { route: fb.clone(), reason: FallbackReason::PrimaryBlocked }
    );

    // Refresh cache at now + 14 min, then advance past default 15-min primary reset -> existing thread stays sticky while cache is warm!
    agents.record_fallback_cache_warm(&thread, now + 14 * 60_000);
    assert_eq!(
        agents.effective_route_for_session(Some(&thread), &preset.provider, "claude-sonnet-5-5", None, now + 16 * 60_000),
        RouteDecision::UseFallback { route: fb.clone(), reason: FallbackReason::WarmCacheSticky }
    );
    // Unloaded worker resume preserves active fallback even in a fresh Agents instance hydrated from header.
    agents.unloaded(&thread);
    let fresh_agents = make_agents(vec![preset.clone()], Arc::new(FakeAgyProcesses::default()), Arc::new(MemFiles::default()), data_dir);
    assert_eq!(
        fresh_agents.effective_route_for_session(Some(&thread), &preset.provider, "claude-sonnet-5-5", Some(&persisted_fb), now + 20 * 60_000),
        RouteDecision::UseFallback { route: fb, reason: FallbackReason::UnloadedWorkerPreserved }
    );
}

#[test]
fn quota_exhaustion_during_search_and_image_tool_calls_detected_cleanly() {
    let quirks = cli_preset().quirks;
    let mut buf = QuotaNoticeBuffer::default();
    let mut emitted = String::new();
    for chunk in ["Searching web...", "\n⚠", " RESOURCE_EXHAUSTED: quota limit reached\n"] {
        match buf.push(&quirks, chunk) {
            ChunkScan::Emit(t) => emitted.push_str(&t),
            ChunkScan::CapturedNotice { emit_before, is_quota, .. } => {
                emitted.push_str(&emit_before);
                assert!(is_quota);
            }
        }
    }
    assert_eq!(emitted, "Searching web...");
    let (notice, is_quota, trailing) = buf.finish(&quirks, false);
    assert!(is_quota);
    assert!(notice.is_some());
    assert!(trailing.is_empty());
    assert!(crate::fallback::is_quota_exhaustion_text("Image tool failed: HTTP 429 too many requests"));
    assert!(crate::fallback::is_quota_exhaustion_text("google_web_search failed: RESOURCE_EXHAUSTED"));
}

#[tokio::test]
async fn synthetic_hallucinated_tool_call_guard_rejects_plain_text_fake_calls() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("synthetic-guard");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    processes.queue_behavior(
        "claude-sonnet-5-5-high",
        PromptBehavior::Chunks {
            chunks: vec![
                "Let me inspect that file.\n<tool_call>{\"name\":\"read\",\"arguments\":{\"path\":\"lib.rs\"}}</tool_call>\n<tool_result>fn main() {}</tool_result>\nDone."
                    .into(),
            ],
            stop_reason: "end_turn".into(),
        },
    );

    let surface = Arc::new(CaptureSurface::default());
    let req = TurnRequest {
        thread: ThreadId::from("thread-synth"),
        cwd: AbsPath::new(data_dir).unwrap(),
        stored: None,
        rules: None,
        input: json!({ "role": "user", "content": "Read lib.rs" }),
        conversation: Arc::new(StubConversation { summary: None }),
        attachments: Arc::new(NoAttachments),
        last_context_tokens: None,
        context_window: None,
    };
    let end = serve(&agents, &preset, req, surface, base_turn_context("claude-sonnet-5-5", Some("high"), 1_000)).await;
    match end {
        TurnEnd::Failed { message, .. } => {
            assert!(message.contains("synthetic tool call"), "unexpected failure message: {message}");
        }
        other => panic!("expected synthetic tool call rejection, got {other:?}"),
    }
}

#[tokio::test]
async fn oversized_history_replay_guard_rejects_pre_send_using_post_switch_model_limit() {
    let _ = easyhub_rt::testing::tokens();
    let mut preset = cli_preset();
    preset.quirks.context_window_caps = vec![("claude-opus-5-5".into(), 1_000_000), ("claude-sonnet-5-5".into(), 150)];
    let data_dir = temp_data_dir("replay-guard");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    // First turn opens a session on the large-window model (claude-opus-5-5, 1M window).
    let thread = ThreadId::from("thread-replay");
    let surface1 = Arc::new(CaptureSurface::default());
    let end1 = serve(
        &agents,
        &preset,
        TurnRequest {
            thread: thread.clone(),
            cwd: AbsPath::new(data_dir.clone()).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "hello" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: Some(1_000_000),
        },
        surface1,
        base_turn_context("claude-opus-5-5", Some("high"), 1_000),
    )
    .await;
    assert!(matches!(end1, TurnEnd::Completed { .. }), "{end1:?}");
    let prompts_before = processes.prompt_count.load(Ordering::SeqCst);

    // Now switch to claude-sonnet-5-5 (150 token limit) with a fresh compacted summary (~400 tokens)
    // while header still reports the prior model's 1_000_000 context window. Must reject PRE-SEND!
    let big_summary = "compacted history entry ".repeat(120);
    let surface2 = Arc::new(CaptureSurface::default());
    let end2 = serve(
        &agents,
        &preset,
        TurnRequest {
            thread,
            cwd: AbsPath::new(data_dir).unwrap(),
            stored: None, // forces fresh session + handover summary
            rules: None,
            input: json!({ "role": "user", "content": "continue" }),
            conversation: Arc::new(StubConversation { summary: Some(big_summary) }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: Some(1_000_000), // stale prior model window must NOT override post-switch cap
        },
        surface2,
        base_turn_context("claude-sonnet-5-5", Some("high"), 2_000),
    )
    .await;

    match end2 {
        TurnEnd::Failed { message, .. } => {
            assert!(message.contains("claude-sonnet-5-5") && message.contains("150 token limit"), "unexpected error: {message}");
        }
        other => panic!("expected pre-send replay guard rejection, got {other:?}"),
    }
    assert_eq!(
        processes.prompt_count.load(Ordering::SeqCst),
        prompts_before,
        "oversized history replay must be rejected pre-send without sending session/prompt"
    );
}

#[tokio::test]
async fn reasoning_effort_verification_rejects_silent_downgrade_and_defaults_antigravity_to_high() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let models = Models {
        available: vec![
            AgentModel { id: "gemini-4-neon-low".into(), name: "Gemini 4 Neon (Low)".into() },
            AgentModel { id: "gemini-4-neon-high".into(), name: "Gemini 4 Neon (High)".into() },
        ],
        current: None,
        config_option: None,
    };
    let rows = crate::tiers::listed(&models, &preset.quirks.effort_tiers);
    assert_eq!(rows[0].default_effort.as_deref(), Some("high"), "unselected Antigravity models must default to high effort");
    assert_eq!(crate::tiers::agent_model(&models, &preset.quirks.effort_tiers, "gemini-4-neon", None), "gemini-4-neon-high");

    // Fake agent silently downgrades requested `claude-opus-5-5-high` to `claude-opus-5-5-low`.
    let data_dir = temp_data_dir("effort-verify");
    let processes = Arc::new(FakeAgyProcesses::default());
    *processes.downgrade_model_to.lock().unwrap() = Some("claude-opus-5-5-low".into());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    let surface = Arc::new(CaptureSurface::default());
    let end = serve(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-effort"),
            cwd: AbsPath::new(data_dir).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "reason deeply" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        surface,
        base_turn_context("claude-opus-5-5", Some("high"), 1_000),
    )
    .await;

    match end {
        TurnEnd::Failed { message, .. } => {
            assert!(message.contains("high") && message.contains("low"), "must surface effort verification mismatch: {message}");
        }
        other => panic!("expected effort verification failure, got {other:?}"),
    }
    assert_eq!(processes.prompt_count.load(Ordering::SeqCst), 0, "prompt must not be sent after failed effort verification");
}

#[tokio::test]
async fn announcement_normalization_and_clearing_on_model_switch() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("announcements");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    processes.queue_behavior(
        "claude-sonnet-5-5-high",
        PromptBehavior::WithAnnouncements {
            announcement: "<announcement>\x1b[31mHeads up\x1b[0m\n\n\nReady</announcement>".into(),
            commands: vec!["/usage".into(), "usage".into(), " /status ".into(), "bad\ncmd".into()],
            text: "All set.".into(),
        },
    );

    let thread = ThreadId::from("thread-ann");
    let surface = Arc::new(CaptureSurface::default());
    let end = serve(
        &agents,
        &preset,
        TurnRequest {
            thread: thread.clone(),
            cwd: AbsPath::new(data_dir).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "hi" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        surface,
        base_turn_context("claude-sonnet-5-5", Some("high"), 1_000),
    )
    .await;
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");

    let session = agents.running(&thread).expect("running session");
    let anns = session.announcements();
    assert_eq!(anns.len(), 1);
    assert_eq!(anns[0].text, "Heads up\n\nReady");
    assert_eq!(anns[0].metadata.get("source").and_then(Value::as_str), Some("acp-host"));
    assert!(!anns[0].metadata.contains_key("empty"));
    assert_eq!(session.listed_commands(), Some(vec!["usage".to_owned(), "status".to_owned()]));

    // Switching models clears stale announcements.
    session.select_model_with_effort("claude-opus-5-5-high", Some("high")).await.expect("model switch");
    assert!(session.announcements().is_empty(), "model switch must clear stale announcements");
}

#[tokio::test(start_paused = true)]
async fn detached_background_tool_retains_host_and_idle_tree_releases_after_17_minutes() {
    let _ = easyhub_rt::testing::tokens();
    assert_eq!(IDLE_TREE_RELEASE_AFTER, Duration::from_secs(17 * 60));

    let preset = cli_preset();
    let data_dir = temp_data_dir("idle-release");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    let thread = ThreadId::from("thread-idle");
    let (session, use_guard) = agents.open_session(&thread, &preset, AbsPath::new(data_dir).unwrap(), None, None).await.expect("open session");
    drop(use_guard);

    // Start a detached background tool: ACP host MUST remain alive even past 17 minutes of inactivity!
    session.track_detached_tool("bg-task-1".to_owned());
    assert!(session.has_running_detached_tools());
    assert!(!session.is_idle());
    tokio::time::advance(IDLE_TREE_RELEASE_AFTER + Duration::from_secs(30)).await;
    let released_while_detached = agents.release_idle_trees(tokio::time::Instant::now());
    assert!(released_while_detached.is_empty(), "must NOT release host while detached tool is running");
    assert!(agents.running(&thread).is_some());

    // Finish detached tool and record an active fallback so we can confirm state survives idle release.
    let fb = FallbackRoute { provider: preset.provider.clone(), model: "claude-sonnet-5-5".into(), effort: Some("high".into()) };
    agents.activate_quota_fallback(FallbackActivation {
        thread: Some(&thread),
        primary_provider: &preset.provider,
        primary_model: "gemini-4-neon",
        fallback: fb.clone(),
        reset_at_ms: Some(2_000_000_000_000),
        now_ms: 1_700_000_000_000,
        cache_ttl_ms: None,
    });
    session.finish_detached_tool("bg-task-1");
    assert!(session.is_idle());

    // Before 17 minutes elapse after finishing the detached tool, session stays open.
    tokio::time::advance(Duration::from_secs(16 * 60)).await;
    assert!(agents.release_idle_trees(tokio::time::Instant::now()).is_empty());
    assert!(agents.running(&thread).is_some());

    // After 17 minutes idle, the server process tree is released cleanly while fallback state is preserved!
    tokio::time::advance(Duration::from_secs(2 * 60)).await;
    let released = agents.release_idle_trees(tokio::time::Instant::now());
    assert_eq!(released, vec![thread.clone()]);
    assert!(agents.running(&thread).is_none(), "idle session process must be released");
    assert!(agents.session_fallback_state(&thread).is_some_and(|s| s.unloaded && s.fallback == fb));
}

#[tokio::test]
async fn session_load_fallback_restart_notice_and_output_refusal_recovery_and_step_context() {
    let _ = easyhub_rt::testing::tokens();
    let mut preset = cli_preset();
    preset.quirks.reopen = Reopen::Load;
    let data_dir = temp_data_dir("load-recovery");
    let processes = Arc::new(FakeAgyProcesses::default());
    *processes.fail_session_load_with.lock().unwrap() = Some("session expired on host".into());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    // 1. session/load fails -> falls back to session/new with clear restart notice.
    let surface = Arc::new(CaptureSurface::default());
    let end = serve(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-load-fb"),
            cwd: AbsPath::new(data_dir.clone()).unwrap(),
            stored: Some(crate::runs::Stored { session_id: "old-sess-99".into(), prompt: None }),
            rules: None,
            input: json!({ "role": "user", "content": "continue" }),
            conversation: Arc::new(StubConversation { summary: Some("Earlier work summary".into()) }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        surface.clone(),
        base_turn_context("claude-sonnet-5-5", Some("high"), 1_000),
    )
    .await;
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");
    let notices = surface.notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("session/load") && notices[0].contains("session expired on host"), "{notices:?}");

    // 2. Output-limit auto-continuation seamlessly stitches truncated output.
    processes.queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec!["Part 1 ".into()], stop_reason: "max_tokens".into() });
    processes.queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec!["Part 2.".into()], stop_reason: "end_turn".into() });
    let end_cont = serve_with_recovery(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-cont"),
            cwd: AbsPath::new(data_dir.clone()).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "write long answer" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        Arc::new(CaptureSurface::default()),
        base_turn_context("claude-sonnet-5-5", Some("high"), 2_000),
        RecoveryPolicy::default(),
    )
    .await;
    match end_cont {
        TurnEnd::Completed { text, stop_reason, .. } => {
            assert!(text.contains("Part 1") && text.contains("Part 2."), "{text:?}");
            assert_eq!(stop_reason.as_deref(), Some("end_turn"));
        }
        other => panic!("expected auto-continued completion, got {other:?}"),
    }

    // 3. Refusal retried ONCE: succeeds when retry succeeds; stops after 1 retry if refused again.
    processes.queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec!["Nope".into()], stop_reason: "refusal".into() });
    processes
        .queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec!["Here is the safe info.".into()], stop_reason: "end_turn".into() });
    let end_refusal_ok = serve_with_recovery(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-refusal-ok"),
            cwd: AbsPath::new(data_dir.clone()).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "explain security headers" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        Arc::new(CaptureSurface::default()),
        base_turn_context("claude-sonnet-5-5", Some("high"), 3_000),
        RecoveryPolicy::default(),
    )
    .await;
    match end_refusal_ok {
        TurnEnd::Completed { text, stop_reason, .. } => {
            assert_eq!(text, "Here is the safe info.");
            assert_eq!(stop_reason.as_deref(), Some("end_turn"));
        }
        other => panic!("expected refusal retry to succeed, got {other:?}"),
    }

    let before_double = processes.prompt_count.load(Ordering::SeqCst);
    processes.queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec!["Refused 1".into()], stop_reason: "refusal".into() });
    processes.queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec!["Refused 2".into()], stop_reason: "refusal".into() });
    let end_refusal_stop = serve_with_recovery(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-refusal-stop"),
            cwd: AbsPath::new(data_dir).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "still refused" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        Arc::new(CaptureSurface::default()),
        base_turn_context("claude-sonnet-5-5", Some("high"), 4_000),
        RecoveryPolicy::default(),
    )
    .await;
    assert!(matches!(end_refusal_stop, TurnEnd::Completed { stop_reason: Some(ref s), .. } if s == "refusal"), "{end_refusal_stop:?}");
    assert_eq!(processes.prompt_count.load(Ordering::SeqCst) - before_double, 2, "refusal must be retried exactly once");

    // 4. Per-step context tracker accurately tracks unmetered tool steps and resets on metered update.
    let mut step = StepContextTracker::default();
    step.record_metered(50_000, 200_000);
    step.record_unmetered_tokens(12_000);
    step.record_unmetered_tokens(8_000);
    assert_eq!(step.estimated_used(), Some(70_000));
    step.record_metered(72_500, 200_000);
    assert_eq!(step.unmetered_tokens(), 0);
    assert_eq!(step.estimated_used(), Some(72_500));
}

#[tokio::test]
async fn leaked_probe_session_file_sweep_cleans_probes_and_protects_signin_files() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("probe-sweep");
    let files = Arc::new(MemFiles::default());
    let agents1 = make_agents(vec![preset.clone()], Arc::new(FakeAgyProcesses::default()), files.clone(), data_dir.clone());

    let home = data_dir.join("homes").join(&preset.id);
    let brain_dir = home.join("antigravity-acp").join("brain").join("probe-sess-42");
    let brain_file = brain_dir.join("notes.md");
    let sess_json = home.join("antigravity-acp").join("sessions").join("probe-sess-42.json");
    let conv_pb = home.join("antigravity-acp").join("conversations").join("probe-sess-42.pb");
    let settings = home.join("antigravity-acp").join("settings.json");
    let token = home.join("antigravity-acp").join("acp_token.json");

    files.put_folder(brain_dir.clone());
    files.put_file(brain_file.clone(), "temp");
    files.put_file(sess_json.clone(), "{}");
    files.put_file(conv_pb.clone(), "bin");
    files.put_file(settings.clone(), "{\"signedIn\":true}");
    files.put_file(token.clone(), "{\"token\":\"keep\"}");

    // Record leaked probe session + attempt malicious traversal id (must be ignored fail-closed).
    agents1.record_probe_session(&preset, "probe-sess-42").await;
    agents1.record_probe_session(&preset, "../settings.json").await;

    // Simulate daemon restart: fresh Agents instance reads persisted probe-sessions.json and sweeps leftovers.
    let agents2 = make_agents(vec![preset.clone()], Arc::new(FakeAgyProcesses::default()), files.clone(), data_dir.clone());
    agents2.sweep_probe_session_files().await;

    assert!(!files.has_folder(&brain_dir), "leaked probe brain dir must be removed");
    assert!(!files.has_file(&brain_file), "leaked probe brain file must be removed");
    assert!(!files.has_file(&sess_json), "leaked probe session json must be removed");
    assert!(!files.has_file(&conv_pb), "leaked probe conversation pb must be removed");
    assert!(!files.has_file(&data_dir.join("probe-sessions.json")), "persisted probe list must be cleared once empty");

    // Sign-in credential files MUST stay intact.
    assert!(files.has_file(&settings), "settings.json must be protected");
    assert!(files.has_file(&token), "acp_token.json must be protected");
}

#[tokio::test]
async fn prose_discussing_quota_or_429_is_never_truncated_or_misclassified_as_fallback() {
    let _ = easyhub_rt::testing::tokens();
    let quirks = cli_preset().quirks;

    // 1. Mid-reply prose mentioning RESOURCE_EXHAUSTED / quota exceeded / HTTP 429 must emit in full
    //    and finish cleanly even when `has_usage` is true or false.
    for has_usage in [false, true] {
        let mut buf = QuotaNoticeBuffer::default();
        let mut emitted = String::new();
        for chunk in ["When gRPC returns ", "RESOURCE_EXHAUSTED\n", "or a client sees quota exceeded (HTTP 429), ", "retry with exponential backoff."] {
            match buf.push(&quirks, chunk) {
                ChunkScan::Emit(text) => emitted.push_str(&text),
                ChunkScan::CapturedNotice { emit_before, .. } => {
                    emitted.push_str(&emit_before);
                    panic!("normal prose mentioning RESOURCE_EXHAUSTED must not capture as quota notice");
                }
            }
        }
        let (notice, is_quota, trailing) = buf.finish(&quirks, has_usage);
        emitted.push_str(&trailing);
        assert!(notice.is_none() && !is_quota, "has_usage={has_usage}: {notice:?}");
        assert_eq!(emitted, "When gRPC returns RESOURCE_EXHAUSTED\nor a client sees quota exceeded (HTTP 429), retry with exponential backoff.");
    }

    // 2. An unprefixed line starting with `RESOURCE_EXHAUSTED` that is followed by further explanation
    //    must flush as normal text instead of swallowing the rest of the reply.
    let mut buf = QuotaNoticeBuffer::default();
    let mut emitted = String::new();
    for chunk in ["RESOURCE_EXHAUSTED: explanation\n", "This status code indicates rate limiting."] {
        match buf.push(&quirks, chunk) {
            ChunkScan::Emit(text) => emitted.push_str(&text),
            ChunkScan::CapturedNotice { emit_before, .. } => emitted.push_str(&emit_before),
        }
    }
    let (notice, is_quota, trailing) = buf.finish(&quirks, false);
    emitted.push_str(&trailing);
    assert!(notice.is_none() && !is_quota);
    assert_eq!(emitted, "RESOURCE_EXHAUSTED: explanation\nThis status code indicates rate limiting.");

    // 3. An unprefixed single-line quota error with `has_usage == true` (billed reply) must NOT fail
    //    on either marked (`antigravity-cli`) or unmarked (`antigravity`) presets, while an unbilled
    //    whole-reply raw error (`has_usage == false`, unmarked) IS caught cleanly.
    let unmarked_quirks = builtin().into_iter().find(|p| p.id == "antigravity").expect("antigravity preset").quirks;
    for q in [&quirks, &unmarked_quirks] {
        let mut billed = QuotaNoticeBuffer::default();
        let mut emitted = String::new();
        match billed.push(q, "RESOURCE_EXHAUSTED: quota exceeded\n") {
            ChunkScan::Emit(t) => emitted.push_str(&t),
            ChunkScan::CapturedNotice { emit_before, .. } => emitted.push_str(&emit_before),
        }
        let (notice, is_quota, trailing) = billed.finish(q, true);
        emitted.push_str(&trailing);
        assert!(notice.is_none() && !is_quota && emitted.contains("RESOURCE_EXHAUSTED"), "{emitted:?}");
    }
    let mut unbilled = QuotaNoticeBuffer::default();
    let scan = unbilled.push(&unmarked_quirks, "RESOURCE_EXHAUSTED: quota exceeded\n");
    assert!(matches!(scan, ChunkScan::CapturedNotice { ref emit_before, is_quota: true, .. } if emit_before.is_empty()));
    let (notice, is_quota, trailing) = unbilled.finish(&unmarked_quirks, false);
    assert!(is_quota && notice.as_deref().is_some_and(|n| n.contains("RESOURCE_EXHAUSTED")) && trailing.is_empty());

    // 4. End-to-end `drive`: normal answer discussing `RESOURCE_EXHAUSTED` must NOT trigger fallback or block primary.
    let preset = cli_preset();
    let data_dir = temp_data_dir("prose-429-safe");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());
    let fb = FallbackRoute { provider: preset.provider.clone(), model: "claude-opus-5-5".into(), effort: Some("high".into()) };
    agents.configure_fallback_route(&preset.provider, "claude-sonnet-5-5", fb);
    processes.queue_behavior(
        "claude-sonnet-5-5-high",
        PromptBehavior::Chunks {
            chunks: vec!["Here is how fallback.rs handles ".into(), "RESOURCE_EXHAUSTED\n".into(), "and HTTP 429 too many requests safely.".into()],
            stop_reason: "end_turn".into(),
        },
    );
    let surface = Arc::new(CaptureSurface::default());
    let mut header = Header::new();
    header.insert("cwd".into(), json!(data_dir.to_string_lossy()));
    header.insert("model".into(), json!("claude-sonnet-5-5"));
    header.insert("effort".into(), json!("high"));
    let now = 1_700_000_000_000_i64;
    let outcome = drive(
        &agents,
        &preset,
        Arc::new(move || now),
        AgentTurn {
            thread: ThreadId::from("thread-prose-429"),
            turn: TurnId::from("turn-prose-429"),
            header,
            input: json!({ "role": "user", "content": "Explain RESOURCE_EXHAUSTED handling" }),
            rules: None,
            surface: surface.clone(),
            cancel: CancellationToken::new(),
            progress: None,
            transcript: None,
            calls: None,
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            on_tool_result: None,
            output_produced: None,
            defer_final: None,
        },
    )
    .await;
    match outcome {
        RunOutcome::Completed(result) => {
            assert!(result.content.contains("RESOURCE_EXHAUSTED") && result.content.contains("safely."), "{result:?}");
        }
        other => panic!("normal prose discussing RESOURCE_EXHAUSTED must complete cleanly, got {other:?}"),
    }
    assert_eq!(agents.effective_route_for_session(None, &preset.provider, "claude-sonnet-5-5", None, now + 1_000), RouteDecision::UsePrimary);
}

#[tokio::test]
async fn synthetic_tool_call_guard_allows_fenced_code_examples_and_inline_code_prose() {
    let _ = easyhub_rt::testing::tokens();
    let fenced_xml = "Here is an example:\n```xml\n<tool_call>{\"name\":\"read\"}</tool_call>\n<tool_result>ok</tool_result>\n```\nUse `<tool_call>` with `<tool_result>` in protocol docs.";
    assert!(crate::guards::detect_synthetic_tool_call(fenced_xml, 0).is_none(), "fenced xml + inline backticks must not false-positive");
    assert!(
        crate::guards::detect_synthetic_tool_call("Avoid bare <tool_call> and <tool_result> mentions in docs.", 0).is_none(),
        "bare unclosed prose tags must not false-positive"
    );
    // Synthetic tool_call/tool_output fences MUST still be detected!
    let fake_fenced = "```tool_call\nread(a.rs)\n```\n```tool_output\nfn main(){}\n```";
    assert!(crate::guards::detect_synthetic_tool_call(fake_fenced, 0).is_some());

    // End-to-end `serve`: reply containing a Markdown ```xml example with 0 real tool calls completes cleanly.
    let preset = cli_preset();
    let data_dir = temp_data_dir("synth-fenced-ok");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());
    processes.queue_behavior("claude-sonnet-5-5-high", PromptBehavior::Chunks { chunks: vec![fenced_xml.to_owned()], stop_reason: "end_turn".into() });
    let end = serve(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-fenced-ok"),
            cwd: AbsPath::new(data_dir).unwrap(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "Show XML tool call format" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        Arc::new(CaptureSurface::default()),
        base_turn_context("claude-sonnet-5-5", Some("high"), 1_000),
    )
    .await;
    assert!(matches!(end, TurnEnd::Completed { .. }), "Markdown code example must complete cleanly: {end:?}");
}

#[tokio::test]
async fn account_pool_file_io_rejects_preset_traversal_and_most_headroom_handles_unmeasured_accounts() {
    let _ = easyhub_rt::testing::tokens();
    let files = MemFiles::default();
    let data_dir = temp_data_dir("acct-traversal");
    let pool = AccountPool::default();

    for bad_preset in ["../easyhub-config", "a/b", "UPPER", "", ".."] {
        assert!(pool.save_to_files(&files, &data_dir, bad_preset).await.is_err(), "save must reject {bad_preset:?}");
        assert!(AccountPool::load_from_files(&files, &data_dir, bad_preset).await.is_err(), "load must reject {bad_preset:?}");
    }

    // MostHeadroomFirst must still prefer the highest measured headroom when a sibling account is unmeasured.
    let now = 1_700_000_000_000_i64;
    let mut headroom_pool = AccountPool { policy: SwitchingPolicy::MostHeadroomFirst, ..AccountPool::default() };
    let unmeasured = AccountProfile::new("acct-unmeasured", "Unmeasured");
    let mut measured = AccountProfile::new("acct-measured", "Measured");
    measured.usage = Some(AccountUsage {
        checked_at_ms: now,
        windows: vec![QuotaBucketWindow {
            label: "5H".into(),
            used_pct: 10.0,
            reset_at_ms: Some(now + 3_600_000),
            models: Some(vec!["gemini".into()]),
            except: None,
            bucket_id: Some("gemini-5h".into()),
        }],
    });
    headroom_pool.upsert_account(unmeasured).unwrap();
    headroom_pool.upsert_account(measured).unwrap();
    assert!(matches!(
        headroom_pool.select("gemini-4-neon", None, now),
        AccountSelection::Selected { ref account_id, .. } if account_id == "acct-measured"
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn per_account_token_dirs_and_files_enforce_0700_and_0600_permissions_on_unix() {
    use easyhub_rt::LaneToken;
    use std::os::unix::fs::PermissionsExt;

    let tokens = easyhub_rt::testing::tokens();
    let files = crate::files::ServiceFiles {
        files: Arc::new(easyhub_workspace::localfs::LocalFileService::new()),
        lane: tokens.interactive_io,
        write_lane: tokens.durability_io,
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let paths = AccountStoragePaths::for_account(&root, "antigravity-cli", "work").expect("valid paths");
    paths.write_token_file(&files, "{\"token\":\"secret\"}".to_owned()).await.expect("write private token");

    let mut pool = AccountPool::default();
    pool.upsert_account(AccountProfile::new("work", "Work")).unwrap();
    pool.save_to_files(&files, &root, "antigravity-cli").await.expect("save private pool");

    let check_paths =
        (paths.home_dir.clone(), paths.config_dir.clone(), paths.token_file.clone(), root.join("accounts"), root.join("accounts").join("antigravity-cli.json"));
    let (home_mode, cfg_mode, tok_mode, acct_dir_mode, pool_file_mode) = tokens
        .interactive_io
        .submit(&CancellationToken::new(), move |lane| {
            let mode = |p: &std::path::Path| easyhub_fsio::metadata(lane, p).map(|m| m.permissions().mode() & 0o777);
            Ok::<_, std::io::Error>((mode(&check_paths.0)?, mode(&check_paths.1)?, mode(&check_paths.2)?, mode(&check_paths.3)?, mode(&check_paths.4)?))
        })
        .expect("submit")
        .await
        .expect("join")
        .expect("stat");

    assert_eq!(home_mode, 0o700, "account home dir must be 0700");
    assert_eq!(cfg_mode, 0o700, "account config dir must be 0700");
    assert_eq!(tok_mode, 0o600, "account token file must be 0600");
    assert_eq!(acct_dir_mode, 0o700, "accounts dir must be 0700");
    assert_eq!(pool_file_mode, 0o600, "account pool file must be 0600");
}

#[tokio::test]
async fn returning_to_primary_clears_stale_acp_fallback_header_so_future_unload_stays_on_primary() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    let data_dir = temp_data_dir("clear-stale-fb");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());

    let now = 1_700_000_000_000_i64;
    let fb = FallbackRoute { provider: preset.provider.clone(), model: "claude-opus-5-5".into(), effort: Some("high".into()) };
    let thread = ThreadId::from("thread-clear-fb");
    // Activate fallback with a short reset + cache TTL (both already expired by `after_cool`).
    let persisted = agents.activate_quota_fallback(FallbackActivation {
        thread: Some(&thread),
        primary_provider: &preset.provider,
        primary_model: "claude-sonnet-5-5",
        fallback: fb,
        reset_at_ms: Some(now + 10_000),
        now_ms: now,
        cache_ttl_ms: Some(10_000),
    });

    // After both primary reset and cache TTL expire, drive() returns to primary AND unsets `acpFallback`.
    let after_cool = now + 60_000;
    let surface = Arc::new(CaptureSurface::default());
    let mut header = Header::new();
    header.insert("cwd".into(), json!(data_dir.to_string_lossy()));
    header.insert("model".into(), json!("claude-sonnet-5-5"));
    header.insert("effort".into(), json!("high"));
    header.insert(FALLBACK_SESSION_KEY.into(), persisted.to_json());

    let outcome = drive(
        &agents,
        &preset,
        Arc::new(move || after_cool),
        AgentTurn {
            thread: thread.clone(),
            turn: TurnId::from("turn-return-primary"),
            header,
            input: json!({ "role": "user", "content": "back on primary" }),
            rules: None,
            surface: surface.clone(),
            cancel: CancellationToken::new(),
            progress: None,
            transcript: None,
            calls: None,
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            on_tool_result: None,
            output_produced: None,
            defer_final: None,
        },
    )
    .await;
    assert!(matches!(outcome, RunOutcome::Completed(_)), "{outcome:?}");
    let unset_fb = surface.saved_headers().iter().any(|change| change.unset.iter().any(|k| k == FALLBACK_SESSION_KEY));
    assert!(unset_fb, "drive() must unset stale acpFallback header on return to primary: {:?}", surface.saved_headers());
    let prompts = processes.received_prompts.lock().unwrap().clone();
    assert_eq!(prompts.last().map(|(m, _)| m.as_str()), Some("claude-sonnet-5-5-high"));
}

#[tokio::test]
async fn agy_cli_inlines_up_to_10_kib_replaces_hung_process_and_fails_fast_on_non_retryable_google_rejection() {
    let _ = easyhub_rt::testing::tokens();
    let preset = cli_preset();
    assert_eq!(preset.quirks.max_inline_text_bytes, Some(crate::preset::AGY_CLI_MAX_INLINE_TEXT_BYTES));
    assert_eq!(crate::preset::AGY_CLI_MAX_INLINE_TEXT_BYTES, 10 * 1024);

    // 1. Verify patient default steering/cancel close grace (>= 15s) and clean hung-process replacement so the turn continues!
    let data_dir = temp_data_dir("hung-replace");
    let processes = Arc::new(FakeAgyProcesses::default());
    let agents = make_agents(vec![preset.clone()], processes.clone(), Arc::new(MemFiles::default()), data_dir.clone());
    assert!(agents.cancel_close_grace_duration() >= Duration::from_secs(15), "must wait patiently for slow agy steering responses");

    // Configure a short hung-process timeout for deterministic testing: first process hangs silently,
    // replacement process answers normally and completes the turn!
    agents.set_hung_process_timeout(Some(Duration::from_millis(80)));
    processes.queue_behavior("*", PromptBehavior::HangSilently);
    processes.queue_behavior("*", PromptBehavior::Chunks { chunks: vec!["Recovered after hung agy replacement.".into()], stop_reason: "end_turn".into() });

    let surface = Arc::new(CaptureSurface::default());
    let cwd = AbsPath::new(data_dir.clone()).unwrap();
    let end = serve_with_recovery(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-hung-agy"),
            cwd: cwd.clone(),
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "complete the task" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        surface.clone(),
        base_turn_context("claude-sonnet-5-5", Some("high"), 1_700_000_000_000),
        RecoveryPolicy::default(),
    )
    .await;

    assert!(matches!(end, TurnEnd::Completed { .. }), "turn must continue and complete after replacing hung agy process: {end:?}");
    assert_eq!(surface.emitted_text(), "Recovered after hung agy replacement.");
    assert_eq!(processes.prompt_count.load(Ordering::SeqCst), 2, "hung process replaced once and prompt re-sent");
    assert!(!processes.killed.lock().unwrap().is_empty(), "hung agy process must be cleanly terminated");
    assert!(surface.notices().iter().any(|n| n.contains("stopped responding")), "replacement notice emitted: {:?}", surface.notices());

    // 2. Non-retryable Google rejection fails fast on attempt 0 without quota fallback.
    let fb = FallbackRoute { provider: preset.provider.clone(), model: "claude-opus-5-5".into(), effort: Some("high".into()) };
    agents.configure_fallback_route(&preset.provider, "claude-sonnet-5-5", fb);
    processes.queue_behavior(
        "*",
        PromptBehavior::Chunks { chunks: vec!["\n⚠ RESOURCE_EXHAUSTED: Quota exceeded (limit: 0) on this account\n".into()], stop_reason: "end_turn".into() },
    );
    let surface2 = Arc::new(CaptureSurface::default());
    let before = processes.prompt_count.load(Ordering::SeqCst);
    let end2 = serve_with_recovery(
        &agents,
        &preset,
        TurnRequest {
            thread: ThreadId::from("thread-fail-fast"),
            cwd,
            stored: None,
            rules: None,
            input: json!({ "role": "user", "content": "hello" }),
            conversation: Arc::new(StubConversation { summary: None }),
            attachments: Arc::new(NoAttachments),
            last_context_tokens: None,
            context_window: None,
        },
        surface2,
        base_turn_context("claude-sonnet-5-5", Some("high"), 1_700_000_000_000),
        RecoveryPolicy::default(),
    )
    .await;
    assert!(matches!(end2, TurnEnd::Failed { .. }), "non-retryable Google rejection must fail fast: {end2:?}");
    assert_eq!(processes.prompt_count.load(Ordering::SeqCst) - before, 1, "must fail fast on attempt 0 without retrying or falling back");

    // 3. Unified RefusalJudgment rests rate-limited accounts per-model instead of globally.
    let mut pool = AccountPool::default();
    pool.upsert_account(AccountProfile::new("acct-1", "One")).unwrap();
    pool.upsert_account(AccountProfile::new("acct-2", "Two")).unwrap();
    let now_time = std::time::SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_000);
    let rl = easyhub_ai::retry::classify_refusal(
        &easyhub_ai::retry::classify::Facts {
            status: Some(429),
            code: Some("rate_limit_exceeded"),
            retry_after: Some(Duration::from_secs(30)),
            ..Default::default()
        },
        None,
        now_time,
    );
    assert!(pool.record_refusal_judgment("acct-1", "gemini-4-neon-high", rl, 1_700_000_000_000, 60_000, "429"));
    assert!(matches!(
        pool.select("gemini-4-neon-high", Some("acct-1"), 1_700_000_005_000),
        AccountSelection::Selected { ref account_id, .. } if account_id == "acct-2"
    ));
    assert!(matches!(
        pool.select("claude-sonnet-5-5-high", Some("acct-1"), 1_700_000_005_000),
        AccountSelection::Selected { ref account_id, .. } if account_id == "acct-1"
    ));
}

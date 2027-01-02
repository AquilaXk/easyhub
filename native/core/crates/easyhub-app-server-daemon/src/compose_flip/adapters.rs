use std::sync::Arc;

/// Tells the session notification producer a desktop host that shows notifications claimed the daemon (the toasts that waited for one are shown),
/// after the claim's resources are recorded.
pub(super) struct HostClaimNotify {
    pub(super) resources: crate::compose_connections::ResourceClaimHook,
    pub(super) input: Arc<std::sync::OnceLock<crate::domain_seams::notify_producer::NotifierInput>>,
}

impl easyhub_app_server::ClaimHook for HostClaimNotify {
    fn claimed(
        &self,
        serves: &[easyhub_core_api::host::HostCapability],
        resources: Option<&easyhub_app_protocol::v2::connections::HostClaimResources>,
    ) -> Option<Box<dyn std::any::Any + Send>> {
        let guard = self.resources.claimed(serves, resources);
        if serves.contains(&easyhub_core_api::host::HostCapability::Notifications)
            && let Some(input) = self.input.get()
        {
            input.host_attached();
        }
        guard
    }
}

/// The `agentPool` section's publisher with the producer listening: every publication of the pool's rows reaches it too (a stub, which carries no
/// rows, is read from the pool).
pub(super) struct PoolTap {
    pub(super) inner: Arc<dyn easyhub_core_api::state::StatePublisher>,
    pub(super) pool: Arc<easyhub_core_agents::agents::AgentPool>,
    pub(super) input: Arc<std::sync::OnceLock<crate::domain_seams::notify_producer::NotifierInput>>,
}

impl easyhub_core_api::state::StatePublisher for PoolTap {
    fn publish(&self, section: easyhub_protocol::SectionName, key: Option<String>, change: easyhub_core_api::state::SectionChange) {
        if section == easyhub_protocol::SectionName::AgentPool
            && let Some(input) = self.input.get().cloned()
        {
            match &change {
                easyhub_core_api::state::SectionChange::Set(bytes) => {
                    if let Ok(rows) = serde_json::from_slice::<Vec<serde_json::Value>>(bytes) {
                        input.agent_pool(rows);
                    }
                }
                easyhub_core_api::state::SectionChange::Stub { .. } => {
                    let pool = self.pool.clone();
                    drop(easyhub_rt::spawn("notify-agent-pool", easyhub_rt::TaskClass::Work, async move {
                        if let Ok(rows) = pool.list().await {
                            input.agent_pool(rows);
                        }
                    }));
                }
                easyhub_core_api::state::SectionChange::Removed => {}
            }
        }
        self.inner.publish(section, key, change);
    }
}

/// `builtinSkillNamesFor` (`turn-tool-cards.mjs:39-55`): the built-in skills' names, trimmed and lower-cased, from the skill catalog's current list. The read is sync (a live
/// turn asks while it commits a batch), so it takes the catalog's cached list; a cold or stale list is `None` ("the status could not be read"), as the trait says.
pub struct CatalogBuiltinSkills(pub Arc<easyhub_mcp::skill_catalog::SkillCatalog>);

impl easyhub_core_session::session::BuiltinSkills for CatalogBuiltinSkills {
    fn names(&self) -> Option<std::collections::HashSet<String>> {
        self.0.cached().map(|skills| {
            skills.iter().filter(|skill| skill.source == easyhub_mcp::skills::SkillSource::Builtin).map(|skill| skill.name.trim().to_lowercase()).collect()
        })
    }
}

/// The connection table as the terminal reveal's audience on the app feed.
pub(super) struct OutgoingAudience(pub(super) Arc<easyhub_app_server::Outgoing>);

impl easyhub_core_session::session::terminal_host::AppFeedAudience for OutgoingAudience {
    fn audience(&self) -> Vec<easyhub_core_session::session::terminal_host::Audience> {
        self.0.app_feed_audience().into_iter().map(|(id, relay, window)| easyhub_core_session::session::terminal_host::Audience { id, relay, window }).collect()
    }
}

/// The connection table as the setup requests' view of the Desktop windows.
pub(super) struct OutgoingWindows(pub(super) Arc<easyhub_app_server::Outgoing>);

fn setup_host_request(request_id: &str) -> serde_json::Value {
    let params = easyhub_app_protocol::v2::thread::SetupHostRequestParams { id: request_id.to_owned() };
    serde_json::to_value(params).expect("setup request params serialize")
}

const SETUP_HOST_REQUEST: easyhub_core_api::ids::Method = easyhub_core_api::ids::Method("setup/hostRequest");

impl easyhub_core_session::session::setup_ui::DesktopWindows for OutgoingWindows {
    fn tell(&self, request_id: &str) -> Vec<easyhub_core_api::ids::ConnectionId> {
        self.0.notify_desktop_windows(SETUP_HOST_REQUEST, &setup_host_request(request_id))
    }
    fn tell_one(&self, window: easyhub_core_api::ids::ConnectionId, request_id: &str) -> bool {
        easyhub_core_api::ConnectionNotifier::notify(&*self.0, window, SETUP_HOST_REQUEST, setup_host_request(request_id)).is_ok()
    }
    fn holders(&self, thread: &easyhub_protocol::ThreadId) -> Vec<easyhub_core_api::ids::ConnectionId> {
        self.0.desktop_windows_on(thread)
    }
}

/// The setup requests told of each desktop window that joins the app feed's audience.
pub(super) struct SetupWindowHook(pub(super) Arc<easyhub_core_agents::setup::SetupRequests>);

impl easyhub_app_server::WindowHook for SetupWindowHook {
    fn window_live(&self, connection: easyhub_core_api::ids::ConnectionId) {
        self.0.window_opened(connection);
    }
}

/// The host's catalog for the grants and downloads a paired phone holds: whether a session is still in it (`SqliteStore::summary`: a
/// deleted session, or one whose log has no readable frame, has no row), the row of one, and the file the media store has for an asset.
pub(super) struct CatalogSessions {
    pub(super) sessions: Arc<easyhub_store::sqlite::SqliteStore>,
    pub(super) media: Arc<easyhub_services::media::MediaStore>,
}

#[async_trait::async_trait]
impl easyhub_workspace::grants::SessionCatalog for CatalogSessions {
    async fn has(&self, session_id: &str) -> easyhub_workspace::error::WsResult<bool> {
        self.sessions
            .summary(session_id)
            .await
            .map(|row| row.is_some())
            .map_err(|error| easyhub_workspace::error::WsError::new(easyhub_workspace::error::Reason::Io, error.to_string()))
    }

    /// Node's `listSessions()` entry of the conversation: its classification, project and folder as its list row states them.
    async fn row(&self, session_id: &str) -> easyhub_workspace::error::WsResult<Option<easyhub_workspace::grants::SessionRow>> {
        let io = |error: String| easyhub_workspace::error::WsError::new(easyhub_workspace::error::Reason::Io, error);
        let Some(summary) = self.sessions.summary(session_id).await.map_err(|error| io(error.to_string()))? else { return Ok(None) };
        // Only the three fields a download needs: the stored row is a JSON object, whose other fields are not this seam's to interpret.
        let row: serde_json::Value = serde_json::from_str(&summary).map_err(|error| io(error.to_string()))?;
        let text = |key: &str| row.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
        // Node's list row (`_desktopSessionSummary`) states the classification and the project under `desktopSession`.
        let desktop = row.get("desktopSession");
        let in_desktop = |key: &str| desktop.and_then(|d| d.get(key)).and_then(serde_json::Value::as_str).map(str::to_owned);
        Ok(Some(easyhub_workspace::grants::SessionRow {
            project: in_desktop("classification").as_deref() == Some("project"),
            project_path: in_desktop("projectPath"),
            cwd: text("cwd").unwrap_or_default(),
        }))
    }

    /// The media store's file for an asset (`resolveMediaFile`, original rendition): none for an asset it does not know or whose bytes are
    /// gone. A file that is not a regular one is handed over all the same: the download refuses it without opening it.
    async fn media(&self, asset_id: &str) -> easyhub_workspace::error::WsResult<Option<easyhub_workspace::grants::MediaEntry>> {
        let id = asset_id.to_owned();
        let located = self
            .media
            .run(move |store| store.locate_file(&id))
            .await
            .and_then(|found| found)
            .map_err(|error| easyhub_workspace::error::WsError::new(easyhub_workspace::error::Reason::Io, error.to_string()))?;
        Ok(located.and_then(|found| {
            let (easyhub_services::media::store::Located::Readable(entry) | easyhub_services::media::store::Located::Special(entry)) = found;
            let path = entry.get("path")?.as_str()?.to_owned();
            Some(easyhub_workspace::grants::MediaEntry { path, mime: entry.get("mime").and_then(serde_json::Value::as_str).map(str::to_owned) })
        }))
    }
}

/// The sessions' server-request sink with the producer listening: an approval or a question a session publishes is a wait it tells (its card is in the
/// request frame's `params.card`), and the wait ends when its request is resolved.
pub(super) struct WaitTap {
    inner: Arc<dyn easyhub_core_api::ServerRequestSink>,
    input: Arc<std::sync::OnceLock<crate::domain_seams::notify_producer::NotifierInput>>,
    /// The cards each session shows, oldest first, by request: the one shown is the newest still open.
    open: std::sync::Mutex<std::collections::HashMap<String, Vec<(easyhub_core_api::ids::ServerRequestId, serde_json::Value)>>>,
    browser_marks: BrowserApprovalMarks,
}

struct BrowserApprovalMarks {
    state: Arc<dyn easyhub_core_api::state::StatePublisher>,
    open: std::sync::Mutex<std::collections::HashMap<easyhub_core_api::ids::ServerRequestId, [easyhub_core_api::ids::ThreadId; 2]>>,
}

impl BrowserApprovalMarks {
    fn change(&self, id: &easyhub_core_api::ids::ServerRequestId, threads: Option<[easyhub_core_api::ids::ThreadId; 2]>) {
        let mut open = self.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(threads) = threads {
            open.insert(id.clone(), threads);
        } else if open.remove(id).is_none() {
            return;
        }
        let sessions: std::collections::BTreeSet<&str> = open.values().flatten().map(|thread| thread.as_str()).collect();
        // Publish under the same lock so an older set cannot overtake a clear from another thread.
        self.state.publish(
            easyhub_protocol::SectionName::HostState,
            Some("browserApprovalSessions".to_owned()),
            easyhub_core_base::state::change_of(&serde_json::json!(sessions)),
        );
    }
}

impl WaitTap {
    pub(super) fn new(
        inner: Arc<dyn easyhub_core_api::ServerRequestSink>,
        input: Arc<std::sync::OnceLock<crate::domain_seams::notify_producer::NotifierInput>>,
        state: Arc<dyn easyhub_core_api::state::StatePublisher>,
    ) -> Self {
        Self { inner, input, open: std::sync::Mutex::default(), browser_marks: BrowserApprovalMarks { state, open: std::sync::Mutex::default() } }
    }

    fn tell(&self, session: &str, approval: Option<serde_json::Value>) {
        if let Some(input) = self.input.get() {
            input.approval_state(session, approval, false);
        }
    }
}

impl easyhub_core_api::ServerRequestSink for WaitTap {
    fn publish(&self, req: easyhub_core_api::server_request::PendingServerRequest) {
        if req.method == easyhub_core_api::domain::approval::ApprovalKind::Browser.method() {
            self.browser_marks.change(&req.id, Some([req.thread.clone(), req.surface.clone()]));
        }
        let card = crate::domain_seams::notify_producer::notification_card(&req);
        if let Some(card) = card {
            self.open
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(req.thread.as_str().to_owned())
                .or_default()
                .push((req.id.clone(), card.clone()));
            self.tell(req.thread.as_str(), Some(card));
        }
        self.inner.publish(req);
    }

    fn resolved(&self, id: &easyhub_core_api::ids::ServerRequestId, frame: bytes::Bytes) {
        self.browser_marks.change(id, None);
        let ended = {
            let mut open = self.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let session = open.iter().find(|(_, cards)| cards.iter().any(|(open_id, _)| open_id == id)).map(|(session, _)| session.clone());
            session.map(|session| {
                let cards = open.get_mut(&session).expect("found above");
                cards.retain(|(open_id, _)| open_id != id);
                let shown = cards.last().map(|(_, card)| card.clone());
                if cards.is_empty() {
                    open.remove(&session);
                }
                (session, shown)
            })
        };
        if let Some((session, shown)) = ended {
            self.tell(&session, shown);
        }
        self.inner.resolved(id, frame);
    }

    fn response_rejected(&self, to: easyhub_core_api::ids::ConnectionId, error: easyhub_core_api::CoreError) {
        self.inner.response_rejected(to, error);
    }
}

/// The session delete's `purgeAgentDefinition` over the agent definitions: a deleted bot's archived home chat deleted again takes the bot for good.
pub(super) struct RetiredAgentPurge(pub(super) Arc<easyhub_core_agents::agents::AgentDefinitions>);

#[async_trait::async_trait]
impl easyhub_core_session::session::purge::RetiredAgents for RetiredAgentPurge {
    async fn purge(&self, agent_id: &str) -> Result<(), String> {
        self.0.purge(agent_id).await.map(drop).map_err(|error| error.to_string())
    }
}

/// The sessions' runtime hooks with the saved-login turn count started first and stopped last: a runtime's fills are admitted from
/// its start, which the actor reports before it takes any work.
pub(super) struct SavedLoginRuntimeHooks {
    pub(super) inner: Arc<dyn easyhub_core_session::session::runtime_hooks::RuntimeHooks>,
    pub(super) clock: Arc<easyhub_core_session::session::secret_input::SavedLoginTurnClock>,
}

impl easyhub_core_session::session::runtime_hooks::RuntimeHooks for SavedLoginRuntimeHooks {
    fn started(&self, thread: &easyhub_core_api::ids::ThreadId, runtime: u64) {
        self.clock.runtime_started(thread, runtime);
        self.inner.started(thread, runtime);
    }

    fn stopped(&self, thread: &easyhub_core_api::ids::ThreadId, runtime: u64) {
        self.inner.stopped(thread, runtime);
        self.clock.runtime_stopped(thread, runtime);
    }
}

/// Reads session header and recent transcript items for per-request Whisper vocabulary hints.
pub(super) struct DirectoryVoicePromptSource(pub(super) Arc<easyhub_core::run_host::compose_parts::LateDirectory>);

#[async_trait::async_trait]
impl easyhub_services::voice::SessionPromptSource for DirectoryVoicePromptSource {
    async fn prompt_context(&self, thread: &easyhub_core_api::ids::ThreadId) -> easyhub_services::voice::PromptContext {
        let Some(directory) = self.0.directory() else {
            return easyhub_services::voice::PromptContext::default();
        };
        let header = match directory.loaded_fields(thread, &["cwd", "title"]) {
            Some(fields) => Some(fields),
            None => directory.stored_fields(thread, &["cwd", "title"]).await,
        };
        let mut context = easyhub_services::voice::PromptContext {
            project_path: header.as_ref().and_then(|h| h.get("cwd")).and_then(serde_json::Value::as_str).map(str::to_owned),
            session_title: header.as_ref().and_then(|h| h.get("title")).and_then(serde_json::Value::as_str).map(str::to_owned),
            recent_files: Vec::new(),
            recent_texts: Vec::new(),
            custom_vocabulary: Vec::new(),
        };
        if let Ok(items) = directory.transcript_tail_items(thread, 32).await {
            for item in items.iter().rev() {
                match item {
                    easyhub_protocol::ThreadItem::UserMessage { display_text, .. } if context.recent_texts.len() < 10 => {
                        if !display_text.trim().is_empty() {
                            context.recent_texts.push(display_text.clone());
                        }
                    }
                    easyhub_protocol::ThreadItem::AgentMessage { text: easyhub_protocol::MaybeBlob::Inline(text), .. } if context.recent_texts.len() < 10 => {
                        if !text.trim().is_empty() {
                            context.recent_texts.push(text.clone());
                        }
                    }
                    easyhub_protocol::ThreadItem::ToolCall { input, .. } if context.recent_files.len() < 24 => {
                        collect_tool_input_paths(input, &mut context.recent_files);
                    }
                    _ => {}
                }
            }
        }
        context
    }
}

fn collect_tool_input_paths(input: &serde_json::Value, out: &mut Vec<String>) {
    let Some(map) = input.as_object() else { return };
    for key in ["file_path", "filePath", "path", "target_file", "files", "paths"] {
        match map.get(key) {
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => out.push(s.clone()),
            Some(serde_json::Value::Array(arr)) => {
                for entry in arr {
                    if let Some(s) = entry.as_str().filter(|s| !s.trim().is_empty()) {
                        out.push(s.to_owned());
                    } else if let Some(s) = entry.get("file_path").or_else(|| entry.get("path")).and_then(serde_json::Value::as_str) {
                        out.push(s.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
}

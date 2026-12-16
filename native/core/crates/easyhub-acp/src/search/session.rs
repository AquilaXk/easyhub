//! Search-only ACP session lifecycle and the [`AcpSearchBackend`] implementation.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::ids::ThreadId;
use easyhub_tools::web::AcpSearchBackend;
use easyhub_tools::web::AcpSearchError;
use easyhub_tools::web::AcpSearchReply;
use easyhub_tools::web::AcpSearchRequest;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::agents::AUTH_REQUIRED;
use crate::agents::Agents;
use crate::agents::DEFAULT_MODEL;
use crate::agents::QuotaCheck;
use crate::agents::Readiness;
use crate::agents::lock;
use crate::files::TextFiles;
use crate::preset::AgentPreset;
use crate::preset::ProcessScope;
use crate::session::AgentSession;
use crate::session::Open;
use crate::session::OwnedSession;
use crate::surface::input_excludes_cache;
use crate::surface::provider_usage;
use crate::turn::TurnEnd;

use super::map_turn_outcome;
use super::now_ms;
use super::outcome::fault_to_error;
use super::outcome::is_capacity_failure;
use super::outcome::refusal_to_error;
use super::preset::SEARCH_ONLY_RULES;
use super::sandbox::SEARCH_SANDBOX_DIR;
use super::sandbox::SearchSandbox;
use super::search_only_preset;
use super::turn::run_search_turn;

const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// [`TextFiles`] wrapper for web-search-only sessions that blocks every local file read and
/// exposes no readable roots while still allowing sandbox folder and agent-file lifecycle ops.
pub(super) struct SearchNoReadFiles(pub(super) Arc<dyn TextFiles>);

#[async_trait]
impl TextFiles for SearchNoReadFiles {
    async fn read(&self, _path: AbsPath) -> Result<String, String> {
        Err("file reads are disabled in web-search-only sessions".to_owned())
    }

    async fn read_bytes(&self, _path: AbsPath, _offset: u64, _len: u64) -> Result<Vec<u8>, String> {
        Err("file reads are disabled in web-search-only sessions".to_owned())
    }

    fn readable_roots(&self) -> Vec<AbsPath> {
        Vec::new()
    }

    async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
        self.0.resolved(path).await
    }

    async fn create(&self, path: AbsPath, text: String) -> Result<(), String> {
        self.0.create(path, text).await
    }

    async fn create_bytes(&self, path: AbsPath, bytes: Vec<u8>) -> Result<(), String> {
        self.0.create_bytes(path, bytes).await
    }

    async fn make_folder(&self, path: AbsPath) -> Result<(), String> {
        self.0.make_folder(path).await
    }

    async fn remove_folder(&self, path: AbsPath) -> Result<(), String> {
        self.0.remove_folder(path).await
    }

    async fn folders(&self, path: AbsPath) -> Result<Vec<String>, String> {
        self.0.folders(path).await
    }

    async fn replace(&self, path: AbsPath, text: String) -> Result<(), String> {
        self.0.replace(path, text).await
    }

    async fn rename(&self, from: AbsPath, to: AbsPath) -> Result<(), String> {
        self.0.rename(from, to).await
    }

    async fn remove_file(&self, path: AbsPath) -> Result<(), String> {
        self.0.remove_file(path).await
    }
}

/// Holds a running search session's registration in `Agents::sessions` so ACP disable
/// (`release_all`) and CLI updater drain checks always see active search runs, and removes the
/// entry and sandbox automatically if the future is dropped early.
pub(super) struct RegisteredSearchSession {
    agents: Arc<Agents>,
    thread_id: ThreadId,
    session: Arc<AgentSession>,
    use_guard: Option<crate::shared::SessionUse>,
    sandbox: SearchSandbox,
    registered: bool,
}

impl RegisteredSearchSession {
    pub(super) fn register(
        agents: Arc<Agents>,
        thread_id: ThreadId,
        opening: &crate::agents::Opening<'_>,
        owned: OwnedSession,
        sandbox: SearchSandbox,
    ) -> Result<Self, (AcpSearchError, SearchSandbox)> {
        let (session, use_guard) = {
            let mut sessions = lock(&agents.sessions);
            if agents.stopping.load(Ordering::SeqCst) || agents.stop_token.is_cancelled() {
                drop(sessions);
                drop(owned);
                return Err((AcpSearchError::cancelled("This operation was aborted"), sandbox));
            }
            if !agents.enabled() || !opening.current() {
                drop(sessions);
                drop(owned);
                return Err((AcpSearchError::not_installed("ACP agents are turned off in Settings."), sandbox));
            }
            let (session, use_guard) = owned.into_parts();
            sessions.insert(thread_id.clone(), session.clone());
            (session, use_guard)
        };
        Ok(Self { agents, thread_id, session, use_guard, sandbox, registered: true })
    }

    fn unregister(&mut self) {
        if self.registered {
            self.registered = false;
            lock(&self.agents.sessions).remove(&self.thread_id);
        }
    }
}

impl Drop for RegisteredSearchSession {
    fn drop(&mut self) {
        self.use_guard.take();
        if self.registered {
            self.unregister();
            if !self.session.end_after_turn() {
                self.session.end();
            }
        }
    }
}

/// Concrete [`AcpSearchBackend`] backed by [`Agents`].
pub struct AgentWebSearch {
    agents: Arc<Agents>,
}

impl AgentWebSearch {
    pub fn new(agents: Arc<Agents>) -> Arc<Self> {
        Arc::new(Self { agents })
    }

    pub(super) async fn create_sandbox(&self) -> Result<SearchSandbox, AcpSearchError> {
        let dir = self.agents.parts.data_dir.join(SEARCH_SANDBOX_DIR).join(format!("pid-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        let path = AbsPath::new(dir).ok_or_else(|| AcpSearchError::failed("could not create an isolated sandbox directory for ACP web search"))?;
        SearchSandbox::create(path, self.agents.parts.files.clone()).await
    }

    async fn open_search_session(
        &self,
        preset: &AgentPreset,
        search_preset: &AgentPreset,
        cancel: &CancellationToken,
    ) -> Result<RegisteredSearchSession, AcpSearchError> {
        if cancel.is_cancelled() {
            return Err(AcpSearchError::cancelled("This operation was aborted"));
        }
        let thread_id = ThreadId::from(format!("acp-search:{}", uuid::Uuid::new_v4().simple()));
        let opening = self.agents.begin_opening(thread_id.clone());
        let (program, _starting) = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AcpSearchError::cancelled("This operation was aborted")),
            ready = self.agents.ready_program(preset) => ready.map_err(|refusal| refusal_to_error(preset, &refusal))?,
        };
        if !self.agents.enabled() || !opening.current() {
            return Err(AcpSearchError::not_installed("ACP agents are turned off in Settings."));
        }
        let mut sandbox = self.create_sandbox().await?;
        let cwd = sandbox.path().clone();
        let wake: crate::session::Wake = Arc::new(|| {});
        let no_read_files: Arc<dyn TextFiles> = Arc::new(SearchNoReadFiles(self.agents.parts.files.clone()));
        let open_session = async {
            match preset.scope {
                ProcessScope::PerSession => {
                    let open = Open {
                        preset: search_preset,
                        program: &program,
                        cwd,
                        definitions: &self.agents.parts.definitions,
                        stored: None,
                        rules: Some(SEARCH_ONLY_RULES.to_owned()),
                        held: None,
                        grants: Arc::default(),
                        handed: None,
                        temp: None,
                    };
                    AgentSession::open(self.agents.parts.processes.clone(), no_read_files, open, wake, Box::new(|| {})).await.map(OwnedSession::new)
                }
                ProcessScope::PerSessionServer => {
                    self.agents.await_ephemeral_stops(&preset.id).await;
                    let open = Open {
                        preset: search_preset,
                        program: &program,
                        cwd,
                        definitions: &self.agents.parts.definitions,
                        stored: None,
                        rules: Some(SEARCH_ONLY_RULES.to_owned()),
                        held: None,
                        grants: Arc::default(),
                        handed: None,
                        temp: None,
                    };
                    self.agents
                        .open_own_server(
                            crate::host::OwnServerSpec { preset, program: &program, files: no_read_files, wake },
                            crate::host::OwnHostOwner::Ephemeral(Some(thread_id.clone())),
                            Some(opening.token()),
                            open,
                            Box::new(|| {}),
                        )
                        .await
                }
                // An open that fails says why, and leaves the server as it is: only the server's exit ends it.
                ProcessScope::Shared => match self.agents.shared_server(preset, &program).await {
                    Ok((lease, _)) => {
                        let open = Open {
                            preset: search_preset,
                            program: &program,
                            cwd,
                            definitions: &self.agents.parts.definitions,
                            stored: None,
                            rules: Some(SEARCH_ONLY_RULES.to_owned()),
                            held: None,
                            grants: Arc::default(),
                            handed: None,
                            temp: None,
                        };
                        AgentSession::open_on_shared_owned(lease, open, wake, Box::new(|| {})).await
                    }
                    Err(fault) => Err(fault),
                },
            }
        };
        let opened = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                sandbox.cleanup().await;
                return Err(AcpSearchError::cancelled("This operation was aborted"));
            }
            opened = open_session => opened,
        };
        let owned = match opened {
            Ok(owned) => owned,
            Err(fault) => {
                sandbox.cleanup().await;
                self.agents.open_failed(preset, &fault).await;
                return Err(fault_to_error(preset, &fault));
            }
        };
        if let Some(Readiness::Ready { models, .. }) = lock(&self.agents.slots).get(&preset.id).and_then(|slot| slot.readiness.as_ref()) {
            owned.session().adopt_models(models);
        }
        let registered = match RegisteredSearchSession::register(self.agents.clone(), thread_id, &opening, owned, sandbox) {
            Ok(registered) => registered,
            Err((err, mut sandbox)) => {
                sandbox.cleanup().await;
                return Err(err);
            }
        };
        if registered.session.gone().is_cancelled() {
            let fault = registered.session.closed();
            self.cleanup_session(preset, registered, None).await;
            return Err(fault_to_error(preset, &fault));
        }
        Ok(registered)
    }

    async fn cleanup_session(&self, preset: &AgentPreset, mut registered: RegisteredSearchSession, cancelled_prompt: Option<u64>) {
        let session = registered.session.clone();
        // Before its use ends: a server that retires then reopens the sessions still registered.
        registered.unregister();
        if let Some(prompt_id) = cancelled_prompt {
            session.cancel(Some(prompt_id));
            if preset.scope == ProcessScope::Shared {
                self.agents.abandon_shared(preset, &session.session_id);
            }
        } else if session.closes && !session.gone().is_cancelled() && !self.agents.stop_token.is_cancelled() {
            let _ = easyhub_rt::time::timeout(CLOSE_TIMEOUT, session.close()).await;
        }
        registered.use_guard.take();
        session.end();
        registered.sandbox.cleanup().await;
    }
}

#[async_trait]
impl AcpSearchBackend for AgentWebSearch {
    async fn search(&self, request: AcpSearchRequest, cancel: &CancellationToken) -> Result<AcpSearchReply, AcpSearchError> {
        if cancel.is_cancelled() {
            return Err(AcpSearchError::cancelled("This operation was aborted"));
        }
        let Some(preset) = self.agents.preset_of_route(&request.provider) else {
            return Err(AcpSearchError::unavailable(format!("no ACP preset is configured for provider \"{}\"", request.provider)));
        };
        if !self.agents.enabled() {
            return Err(AcpSearchError::not_installed("ACP agents are turned off in Settings."));
        }
        let search_preset = search_only_preset(preset)?;
        if let Some(message) = self.agents.refuses_model(preset, &request.model) {
            return Err(AcpSearchError::refusal(message));
        }

        let registered = self.open_search_session(preset, &search_preset, cancel).await?;
        let session = registered.session.clone();

        if request.model != DEFAULT_MODEL {
            let model = crate::tiers::agent_model(&session.models(), &preset.quirks.effort_tiers, &request.model, request.effort.as_deref());
            let selected = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    self.cleanup_session(preset, registered, None).await;
                    return Err(AcpSearchError::cancelled("This operation was aborted"));
                }
                () = session.gone().cancelled() => {
                    let fault = session.closed();
                    self.cleanup_session(preset, registered, None).await;
                    return Err(fault_to_error(preset, &fault));
                }
                selected = session.select_model(&model) => selected,
            };
            if let Err(fault) = selected {
                self.agents.open_failed(preset, &fault).await;
                self.cleanup_session(preset, registered, None).await;
                return Err(fault_to_error(preset, &fault));
            }
        }

        let current_model = session.models().current;
        let outcome = run_search_turn(&session, &search_preset.quirks, &request, cancel).await;
        self.cleanup_session(preset, registered, outcome.cancelled_prompt).await;

        let served_model = current_model.clone().or_else(|| (request.model != DEFAULT_MODEL).then(|| request.model.clone()));
        let (usage, excludes_cache) = outcome.usage.as_ref().map(|u| (Some(provider_usage(u)), input_excludes_cache(u))).unwrap_or((None, false));

        match outcome.end {
            TurnEnd::Completed { text, stop_reason, tool_calls } => {
                let mapped = map_turn_outcome(
                    TurnEnd::Completed { text, stop_reason, tool_calls },
                    &request.provider,
                    served_model,
                    outcome.citations,
                    outcome.calls,
                    usage,
                    excludes_cache,
                );
                if mapped.is_ok() {
                    self.agents.answered(preset).await;
                }
                mapped
            }
            TurnEnd::Interrupted => Err(AcpSearchError::cancelled("This operation was aborted").with_usage(usage, excludes_cache)),
            TurnEnd::CompactNeeded { .. } => {
                Err(AcpSearchError::failed("ACP web search unexpectedly requested mid-turn compaction").with_usage(usage, excludes_cache))
            }
            TurnEnd::Refused { message } => {
                self.agents.refused(preset, &message).await;
                Err(AcpSearchError::refusal(message).with_usage(usage, excludes_cache))
            }
            TurnEnd::Failed { message, code, reported } => {
                if code == Some(AUTH_REQUIRED) {
                    self.agents.signed_out(preset, message.clone()).await;
                    return Err(AcpSearchError::sign_in(message).with_usage(usage, excludes_cache));
                }
                if reported {
                    let check = QuotaCheck { model: &request.model, current: current_model.as_deref(), now_ms: now_ms(), stop: cancel };
                    let turn_error = self.agents.failure(preset, message.clone(), code, Value::Null, Some(check)).await;
                    let is_quota = turn_error.provider_error.as_ref().is_some_and(|detail| detail.kind == "quota_exhausted");
                    if is_quota || is_capacity_failure(&message, code) {
                        return Err(AcpSearchError::capacity(message).with_usage(usage, excludes_cache));
                    }
                }
                map_turn_outcome(
                    TurnEnd::Failed { message, code, reported },
                    &request.provider,
                    served_model,
                    outcome.citations,
                    outcome.calls,
                    usage,
                    excludes_cache,
                )
            }
        }
    }
}

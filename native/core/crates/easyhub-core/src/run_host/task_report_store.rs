use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use easyhub_agent::agent_tool::board::JobBoard;
use easyhub_agent::agent_tool::flow::seams::OwnerNotify;
use easyhub_agent::agent_tool::scope::Scope;
use easyhub_core_agents::agents::AgentPool;
use easyhub_core_api::ids::ThreadId;
use easyhub_core_session::session::SessionDirectory;
use easyhub_core_session::session::agent_registry::AgentRegistry as Workers;
use easyhub_core_session::session::agent_registry::flow::SessionCompletions;
use easyhub_core_session::session::pending_read::PendingQueue;
use easyhub_rt::DurabilityIo;
use easyhub_services::task_reports::chain::{AgentTask, Owed};
use easyhub_services::task_reports::follow::RuntimeView;
use easyhub_services::task_reports::host::{AgentRegistry, InFlight, SessionStore, TurnArtifacts};
use serde_json::Value;

use super::room_files::turn_files;

/// [`SessionStore`] over the session directory.
pub struct DirectoryReportSessions {
    pub directory: Arc<SessionDirectory>,
    pub queue: Arc<PendingQueue>,
    pub completions: Arc<SessionCompletions>,
    pub lane: DurabilityIo,
    pub data_dir: PathBuf,
    /// `sensitive_scopes(&[home, easyhub home, data dir])`: files under them are never reported.
    pub scopes: Vec<Vec<String>>,
}

#[async_trait]
impl SessionStore for DirectoryReportSessions {
    async fn load_messages(&self, session_id: &str) -> Option<Vec<Value>> {
        self.directory.session_messages(&ThreadId::from(session_id)).await.ok().flatten()
    }

    async fn materialize(&self, session_id: &str) -> Result<Option<Arc<dyn RuntimeView>>, String> {
        // `materializeSession` of a session that does not exist throws `session <id> is not available`
        // (`session-loads.mjs:118`), the text a send's tool result carries.
        self.directory.report_runtime(&ThreadId::from(session_id)).await.map(Some).map_err(|error| match error {
            easyhub_core_api::CoreError::ThreadNotFound { .. } => format!("session {session_id} is not available"),
            other => format!("{other:?}"),
        })
    }

    async fn queued_submission_ids(&self, session_id: &str) -> Vec<String> {
        self.queue.queued_submission_ids(session_id).await
    }

    async fn notify_completion(&self, session_id: &str, text: &str, meta: &Value) -> bool {
        self.completions.notify(session_id, text, meta)
    }

    async fn turn_artifacts(&self, session_id: &str, run_id: &str, _runtime: Option<&Arc<dyn RuntimeView>>) -> Result<TurnArtifacts, String> {
        let found = turn_files(&self.directory, self.lane, &self.data_dir, &self.scopes, session_id, run_id).await?;
        Ok(TurnArtifacts {
            files: found.get("files").and_then(Value::as_array).cloned().unwrap_or_default(),
            omitted: found.get("omitted").and_then(Value::as_f64).unwrap_or(0.0),
        })
    }
}

/// [`AgentRegistry`] over this daemon's agent state.
pub struct DaemonReportAgents {
    pub directory: Arc<SessionDirectory>,
    pub queue: Arc<PendingQueue>,
    pub board: JobBoard,
    pub pool: Arc<AgentPool>,
    pub workers: Arc<Workers>,
    pub now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

#[async_trait]
impl AgentRegistry for DaemonReportAgents {
    async fn owed_results(&self, session_id: &str) -> Vec<Owed> {
        self.queue.owed_results(session_id).await
    }

    fn in_flight(&self) -> InFlight {
        let (working, agent_working) = self.directory.in_flight();
        InFlight { working: working.into_iter().map(|id| id.as_str().to_owned()).collect(), agent_working: agent_working.into_iter().collect() }
    }

    fn agent_task_owners(&self) -> HashSet<String> {
        self.board.running_owners()
    }

    fn agent_tasks(&self) -> Vec<AgentTask> {
        self.board
            .list_jobs(&Scope::default())
            .into_iter()
            .map(|job| {
                let running = !job.is_terminal();
                AgentTask { task_id: job.task_id, session_id: job.meta.session_id.filter(|id| !id.is_empty()), running }
            })
            .collect()
    }

    async fn stored_workers(&self, _running: &HashSet<String>) -> Vec<Value> {
        self.pool.list().await.unwrap_or_default()
    }

    async fn settle_restart_failures(&self) -> Result<(), String> {
        let stamp = easyhub_agent::agent_tool::stamp::iso_from_ms((self.now_ms)());
        easyhub_core_session::session::agent_registry::restart::notify_restart_failures(&self.workers, &*self.directory, &self.board, &stamp)
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

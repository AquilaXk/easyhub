use std::sync::Arc;

use easyhub_core_config::config::Config;

use crate::compose::Models;

/// What `compose()` has built before the real core starts.
pub struct Built {
    /// `ComposeConfig::rebuild`: reported into by the catalog index open.
    pub rebuild: Arc<easyhub_store::sqlite::RebuildProgress>,
    pub(crate) cutover: Option<crate::compose::Cutover>,
    /// What `real_core` registers a release for as it acquires it; `compose` runs them if `real_core` fails.
    pub acquired: Arc<crate::acquired::Acquired>,
    pub tokens: easyhub_rt::LaneTokens,
    pub data_dir: std::path::PathBuf,
    pub user_data_dir: std::path::PathBuf,
    /// `ComposeConfig::runtime_root`.
    pub runtime_root: std::path::PathBuf,
    pub package_root: std::path::PathBuf,
    pub js_runtime: crate::compose::JsRuntime,
    /// `ComposeConfig::agent_presets`.
    pub agent_presets: Vec<easyhub_acp::preset::AgentPreset>,
    /// `ComposeConfig::acp_data_dir`.
    pub acp_data_dir: Option<std::path::PathBuf>,
    #[cfg(test)]
    pub pg_install: Option<easyhub_services::memory::boot::PgInstall>,
    pub env: easyhub_core::run_host::run_seams::EnvReader,
    pub app_feed: Arc<easyhub_core_base::feed::CoreFeed>,
    pub scoped_feeds: Arc<dyn easyhub_core_api::feed::ScopedFeeds>,
    pub host: Arc<dyn easyhub_core_api::HostChannel>,
    /// The connection table itself (`Outgoing`): which connection the browser engine lane is served by.
    pub outgoing: Arc<easyhub_app_server::Outgoing>,
    /// The same desktop channel with the claim query the secret fill asks (Outgoing is both): the fill's channel.
    pub claimed_host: Arc<dyn easyhub_core_api::ClaimedHostChannel>,
    /// The connection table's desktop presence (`Outgoing` again): the terminal tool's `ui/openRequested` feed.
    pub presence: Arc<dyn easyhub_core_api::DesktopPresence>,
    /// The same connection table as the approval presence (Outgoing again): LateApprovalSurfaces asks it who is attached to a thread.
    pub approval_presence: Arc<dyn easyhub_core_api::ApprovalPresence>,
    /// The connection table once more (`Outgoing`): the model-proxy client generation `HostProxyProviders` waits on.
    pub client_epoch: Arc<dyn easyhub_core_api::ClientEpoch>,
    /// The connection table again (`Outgoing`): `ModelProxyService` sends `modelProxy/run/event` to the asking connection through it.
    pub notifier: Arc<dyn easyhub_core_api::ConnectionNotifier>,
    /// The core's wire limits, constructed once by the composition: the blob service's page and chunk bounds and the upload chunk
    /// the workspace states are read from it.
    pub limits: easyhub_app_protocol::limits::Limits,
    /// The host media router: the live view binds its streams' targets here.
    pub host_media: Arc<easyhub_app_server::HostMedia>,
    pub server_requests: Arc<dyn easyhub_core_api::ServerRequestSink>,
    pub ext_host: Arc<easyhub_exthost::ExtHostPool>,
    pub process_manager: Arc<dyn easyhub_core_api::domain::process::ProcessManager>,
    /// The concrete manager `process_manager` wraps (`LocalProcessManager` is `Clone`): `ProcessFeeds`, `ProcessService` and `TerminalService` take it by value.
    pub local_processes: easyhub_spawn::LocalProcessManager,
    pub tidy_processes: easyhub_services::tidy::process::Processes,
    pub models: Models,
    pub catalog: Arc<easyhub_ai::catalog::CatalogService>,
    /// The catalog warm-up loop: the busy probe is bound here and the sessions' busy-state changes wake it.
    pub catalog_warmup: Arc<crate::catalog::CatalogWarmup>,
    pub exec: Arc<easyhub_tools::exec::ExecRuntime>,
    pub shell_control: Arc<easyhub_tools::exec::ShellControl>,
    pub files: Arc<dyn easyhub_core_api::domain::fs::FileService>,
    pub gates: Vec<(&'static str, easyhub_core_base::ops::OpGate)>,
    pub cancel: tokio_util::sync::CancellationToken,
    /// The one daemon log `serve()` built at startup (run-host-24): the resume timer and every other writer share it.
    pub log: crate::daemon_log::DaemonLog,
    /// The exec runtime's own wake hub and shell setting (`Exec.wakes`, `Exec.configured_shell`, built once in `build_exec`).
    pub wakes: Arc<easyhub_tools::exec::WakeHub>,
    pub configured_shell: Arc<crate::domain_seams::settings_effects::ConfiguredShell>,
    /// `state/core.sqlite` as `compose()` opened it: the approval-id counter reserves its blocks in it.
    pub core_state: easyhub_store::state::CoreState,
    /// The data-dir lock (`Started.ownership`): every log writer revalidates it before it writes.
    pub ownership: Arc<dyn easyhub_core_api::domain::ownership::Ownership>,
    /// The late `ThreadOpGates` cell (wp-session-28): `compose()` builds it first and gives it to `CoreOpIndex::new(gates, thread_gates)`; the
    /// op-scope source takes the same one; bound once to `directory.thread_ops()` below.
    pub thread_gates: Arc<crate::late_seams::LateThreadGates>,
    /// `ComposedCore::sections()`: the app feed's one section state (run-host-27); `serving::start` takes the same.
    pub sections: Arc<easyhub_core_base::state::SectionFeedState>,
}

/// The memory stack's session-search copy of a rewritten session: confirmed gone (no cluster, or its rows deleted), then the
/// session indexed again from its rewritten log, as the once-a-run backfill may have passed it already.
pub(super) struct MemorySearchCopy {
    pub(super) memory: Arc<easyhub_services::memory::boot::MemoryStack>,
    pub(super) stored: Arc<dyn easyhub_services::memory::session_search::ingest::StoredSessions>,
}

impl easyhub_core_session::session::store::SearchCopy for MemorySearchCopy {
    fn invalidate(&self, session: &str) -> futures::future::BoxFuture<'static, Result<bool, String>> {
        let (memory, session) = (self.memory.clone(), session.to_owned());
        Box::pin(async move { memory.invalidate_search_copy(&session).await })
    }

    fn reindex(&self, session: &str) -> futures::future::BoxFuture<'static, Result<bool, String>> {
        let (memory, stored, session) = (self.memory.clone(), self.stored.clone(), session.to_owned());
        Box::pin(async move { memory.search().reindex_session_owned(stored, &session).await.map_err(|error| error.to_string()) })
    }
}

/// The owed sensitive rewrites (`MarkRewrites::run`) and the discharge of the search-copy debts they leave, as tasks of the
/// core: started before the core serves, never awaited by the start; ended by the stop (or by a failed composition's release),
/// the rewrites after the session in hand.
#[derive(Clone)]
pub struct MarkRewritesRun {
    stop: tokio_util::sync::CancellationToken,
    tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl MarkRewritesRun {
    pub(super) fn start(owed: easyhub_core_session::session::store::MarkRewrites, stop: tokio_util::sync::CancellationToken) -> Self {
        let task = easyhub_rt::spawn("sensitive-mark-rewrites", easyhub_rt::TaskClass::Work, {
            let stop = stop.clone();
            async move {
                let count = owed.owed();
                if let Err(error) = owed.run(&stop).await {
                    tracing::error!("[easyhub-session] the owed sensitive rewrites of {count} session(s) did not all finish: {error:?}");
                }
            }
        });
        Self { stop, tasks: Arc::new(std::sync::Mutex::new(vec![task])) }
    }

    /// Discharges the search-copy debts through `copy` until the stop.
    pub(super) fn discharge(&self, threads: Arc<easyhub_core_session::session::StoreThreads>, copy: Arc<dyn easyhub_core_session::session::store::SearchCopy>) {
        let task = easyhub_rt::spawn("sensitive-search-debts", easyhub_rt::TaskClass::Work, threads.discharge_search_debt(copy, self.stop.clone()));
        self.tasks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(task);
    }

    /// Ends them; resolves once the rewrite in hand is done (at once when they have ended or another stop took them).
    pub(super) fn stop(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let (stop, tasks) = (self.stop.clone(), self.tasks.clone());
        async move {
            stop.cancel();
            let tasks = std::mem::take(&mut *tasks.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
            for task in tasks {
                let _ = task.await;
            }
        }
    }
}

/// The pieces `ComposedCore` keeps from the real core.
///
/// `compose()` registers `core.on_stop("session directory shutdown", real.session_shutdown_step(core.stop_reason()))` first among the stop steps: Node's
/// `sessionService.stop` (daemon.mjs, right after the heartbeat) closes every runtime, and each close begins with `setCloseRequested(true)`.
pub struct Real {
    /// The producer of this PC's own session notifications; dropping it stops it.
    pub session_notifier: crate::domain_seams::notify_producer::SessionNotifier,
    /// How this start's desktop defaults separation ended; the server's `initialize` reply carries it to the desktop.
    pub defaults_separation: easyhub_app_protocol::v1::DefaultsSeparation,
    /// The control route's follow of the config (`RouteService::follow_config`), kept for the core's life: dropping it ends the follow.
    pub control_route_sync: easyhub_core_config::config::AdoptionGuard,
    /// The cell `compose()` puts into `ComposedCore` as its `lifecycle` (flip-caller-1): `serving::start` binds the built `Lifecycle` into it.
    pub late_lifecycle: Arc<crate::late_lifecycle::LateLifecycle>,
    /// The five owners of per-connection state, bound by `real_core` and read by `CoreHandle::connection_closed` through `ComposedCore::connection_owners()`.
    pub connection_owners: crate::connection_close::ConnectionOwnersCell,
    /// The dialer for a phone served by this core: `serving::start` binds it once the connection hub exists (it is verified there, before the listener accepts).
    pub local_dialer: Arc<crate::domain_seams::remote::LateDialer>,
    /// The remote access runtime and the one device registry: `serving::attach` opens the relay with them, and `CoreHandle::connection_opened` records local clients in the registry.
    pub remote: crate::domain_seams::remote::BuiltRemote,
    /// Ends the idle-time maintenance schedule (cancelled by the first stop step; awaiting `maintenance_loop` is the end of the schedule).
    pub maintenance_stop: tokio_util::sync::CancellationToken,
    /// Taken once by the stop step: awaiting it is the end of the schedule (it admits no further task after the cancel and ends the in-flight tick within its grace).
    pub maintenance_loop: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The sensitive rewrites an earlier process left owed, running behind the serving core: the first stop step ends them.
    pub mark_rewrites: MarkRewritesRun,
    /// The `worktree-cleanup` registration, kept for the schedule's life.
    pub worktree_task: easyhub_core_base::maintenance::TaskRegistration,
    /// Cancelled by the first stop step, BEFORE the directory shuts down: the worktree maintenance (startup reconcile, hourly cleanup) reads the directory.
    pub worktree_stop: tokio_util::sync::CancellationToken,
    /// The quota resume timer: `start()` at the boot step, `stop()` on the session-service stop path.
    pub resume_timer: Arc<easyhub_core_session::session::quota_resume_scheduler::QuotaResumeScheduler>,
    /// Goal recovery's source, for the boot coordinator (`recoverActiveGoals`, `daemon.mjs:1131`).
    pub goal_recovery: Arc<easyhub_core_session::session::goal_recovery_host::SessionGoalRecovery>,
    /// Node's `closeRequested`: cancelled when the directory's shutdown step starts (see `session_shutdown_step`).
    pub close_requested: tokio_util::sync::CancellationToken,
    pub directory: Arc<easyhub_core_session::session::SessionDirectory>,
    /// The `cycle1-agent` / hidden-role dispatch and its provider host: aborted, then closed, by the first stop step.
    pub agent_dispatch: Arc<easyhub_core::run_host::agent_dispatch::InlineAgentDispatch>,
    pub agent_host: Arc<easyhub_core::run_host::agent_world::AgentHost>,
    /// The code graph helper's host: the first stop step closes it after the directory shut down (the helper drains and exits,
    /// or is killed at the release budget).
    pub code_graph_host: Arc<easyhub_graph_host::GraphHost>,
    /// The shell registry; the first stop step removes its shell snapshots after the directory shut down.
    pub exec: Arc<easyhub_tools::exec::ExecRuntime>,
    pub maintenance_io: easyhub_rt::MaintenanceIo,
    pub domains: Arc<easyhub_core_domains::domains::Domains>,
    pub config: Config,
    /// The runtimes `runtime_stop_steps` stops, in the order of Node's shutdown (daemon.mjs:272).
    pub ledgers: Arc<easyhub_core::run_host::ledger_source::LedgerSource>,
    pub computer: Option<Arc<easyhub_core::run_host::native_tools::ComputerSessionPool>>,
    pub terminal: Arc<easyhub_spawn::service::TerminalService>,
    /// The core's entry in the room host registry; ending it detaches the room host (`unregisterAgentRoomHost`).
    pub room_host: easyhub_core_rooms::rooms::room_hosts::Registration,
    pub channels: Arc<easyhub_services::channels::runtime::ChannelRuntime>,
    /// The channel admin: the upgrade's `legacyRoutines` step asks it to start the automation the carried rows enable.
    pub channel_admin: Arc<easyhub_services::channels::ChannelAdmin>,
    /// The `channel/call` dispatch: it holds the remote-control binding the boot restores.
    pub channel_calls: Arc<easyhub_services::channels::CallDispatch>,
    /// The channels' config hot reload, for the core's life.
    pub channel_config_follow: easyhub_core_config::config::ChannelConfigFollow,
    /// The config file's external-edit watch (Node's `ensureConfigWatcher`), for the core's life: dropping it ends the watch, and
    /// an edit another process makes to `easyhub-config.json` would then never reach the document.
    pub config_watch: easyhub_core_config::config::ConfigWatcher,
    pub memory: Arc<easyhub_services::memory::boot::MemoryStack>,
    pub log: crate::daemon_log::DaemonLog,
    /// What the exec event consumers publish into (`exec_events::consume`).
    pub publisher: Arc<dyn easyhub_core_api::state::StatePublisher>,
    /// `gatewaySessionRoutesSettled`'s store, drained by `runtime_stop_steps`.
    pub gateway_routes: easyhub_core_session::session::gateway_routes::GatewaySessionRoutes,
    /// The model proxy's PC end: `close_step` aborts its relayed calls first of all.
    pub model_proxy: Arc<easyhub_core_domains::domains::ai_admin::model_proxy_service::ModelProxyService>,
    /// The connections service (`connections/*`, `remoteHosts/*`): its stop step closes the links to the servers.
    pub connections: crate::compose_connections::Connections,
    /// The webhook event pipeline: `serve` runs it once startup has finished (`EventPipeline::run` takes the proof).
    pub event_pipeline: Arc<crate::event_pipeline::EventPipeline>,
    /// The session index the idle sweep lists (CatalogSweepRows) and the heartbeat's catalog reads.
    pub catalog_index: Arc<easyhub_store::sqlite::SqliteStore>,
    /// `state/core.sqlite`, closed with the index by [`Real::close_data_files`].
    pub core_state: easyhub_store::state::CoreState,
    /// `EASYHUB_DAEMON_SKIP_MEMORY=1` (daemon.mjs `registerMemoryRuntimeLazy`): no memory runtime in this process, so nothing starts PostgreSQL.
    pub skip_memory: bool,
    /// Mixy's heartbeat, built here; start_heartbeat puts it on its timers once startup has finished.
    pub heartbeat: Arc<easyhub_services::bots::beat::Heartbeat>,
    /// The running timers, set by start_heartbeat; the stop steps read it (Node's stopHeartbeat?.() is null-safe: a stop before the start stops nothing).
    pub heartbeat_run: Arc<std::sync::OnceLock<easyhub_services::bots::beat::RunningHeartbeat>>,
    /// The sub-agent retention cycle, set by `start_sub_agent_retention`; the stop step takes and ends it.
    pub sub_agent_retention: Arc<std::sync::Mutex<Option<crate::session_retention::Running>>>,
    /// The core's one archive stamp counter (`ThreadSettingsParts::archive_stamps`): the retention cycle's automatic archive takes its stamps too.
    pub archive_stamps: Arc<easyhub_core_session::session::thread_settings::ArchiveStamps>,
    /// The archive of a session with its sub-agent sessions, shared by `thread/archive` and the session auto-retention.
    pub archive_trees: Arc<easyhub_core_session::session::archive_trees::ArchiveTrees>,
    /// This PC's idle time as the desktop host reports it: the session auto-retention runs its passes only while it is idle.
    pub system_idle: Arc<dyn easyhub_core_session::session::auto_retention::SystemIdle>,
    /// The writer of `<data>/gateway-usage.local.jsonl`, the sessions' too.
    pub gateway_usage: easyhub_core_session::session::gateway_usage::GatewayUsage,
    /// The agent index's writer: `workers_step` drains it at the stop.
    pub workers: Arc<easyhub_core_session::session::agent_registry::StoreWorkers>,
    /// The phone's whole-PC screen control: its sessions release their input at the stop.
    pub screens: crate::compose_screen::Screens,
    /// Replay-only: the write-behind writers `replay/storesSettled` drains besides the session store.
    #[cfg(feature = "replay-controls")]
    pub(crate) replay_writers: crate::replay_stores_settled::WriteBehind,
    /// The core's turn review and the tool pool its sessions run, as composed (the review is what the tools in the pool are wired to). Kept for
    /// the tests that read them off the composition; a release core does not carry them.
    #[cfg(test)]
    pub turn_review: Arc<easyhub_core_review::turn_review::TurnReview>,
    #[cfg(test)]
    pub tool_pool: Vec<Arc<dyn easyhub_core_api::domain::tool::Tool>>,
    /// The session tools the ACP agents are handed, as composed. Kept for the tests that read a session's handed surface off
    /// the composition; a release core does not carry them.
    #[cfg(test)]
    pub handed_tools: Arc<crate::acp_tools::AgentSessionTools>,
    /// The ACP agents: `runtime_stop_steps` closes their shared servers.
    pub acp_agents: Arc<easyhub_acp::agents::Agents>,
    /// The agent registry, as composed: a test reads the worker rows through it, as the pool and the status do.
    #[cfg(test)]
    pub agent_registry: Arc<easyhub_core_session::session::agent_registry::AgentRegistry>,
}

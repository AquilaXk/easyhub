{
    // ---- 6. the config-side domains -----------------------------------------------------------
    let domain_inputs = DomainInputs {
        secrets: secret_changes.clone(),
        voice_manifest,
        tokens: b.tokens,
        paths: DomainPaths {
            data_dir: b.data_dir.clone(),
            user_data_dir: b.user_data_dir.clone(),
            package_root: b.package_root.clone(),
            packaged_desktop: b.js_runtime.electron,
        },
        env: b.env.clone(),
        app_feed: b.app_feed.clone(),
        state: state.clone(),
        config: config.clone(),
        scoped_feeds: b.scoped_feeds.clone(),
        host: b.host.clone(),
        ext_host: b.ext_host.clone(),
        processes: b.tidy_processes.clone(),
        catalog: b.catalog.clone(),
        models: Models { tick: b.models.tick.clone(), embeddings: b.models.embeddings.clone(), effort_judge: b.models.effort_judge.clone() },
        scopes: OpScopeSource::new(b.gates.clone(), b.thread_gates.clone()),
        limits: b.limits.clone(),
        cancel: b.cancel.clone(),
        local_provider: local_provider.clone(),
        seams,
    };
    // Stage one needs nothing of the directory; stage two runs after `TurnPath::new` (below).
    // The `agents` status reader reads the route positions of the live threads through a late cell bound after `TurnPath::new` (`SessionRoutePositions` takes the directory).
    let route_positions = Arc::new(crate::late_route_positions::LateRoutePositions::default());
    let route_setup_actions = crate::late_setup_actions::LateSetupActions::new(&easyhub_core_domains::domains::ai_admin::route_actions::ACTIONS);
    // `read_agent_settings`, `set_agent_permission`, the connector switches: bound where the connector catalog and the project connectors exist.
    let agent_settings_actions = crate::late_setup_actions::LateSetupActions::new(easyhub_core_agents::setup::AGENT_SETTINGS_ACTIONS);
    boot.boot_mark("before-compose-domains-pre");
    let pre = compose_domains_pre(&domain_inputs).await.map_err(ComposeError::ComposeDomains)?;
    let media_service = pre.media_service.clone(); // for the relay media lane's gallery source, after `pre` is consumed
    let route_setup_calls = Arc::new(crate::late_setup_actions::DomainCoreCalls(pre.late.clone()));
    // `thread/setWorkflow`, `thread/setOutputStyle` and the other settings of a thread read the same workflow config and output styles as the config service.
    let workflow_config = pre.workflow_config.clone();
    let pre_late = pre.late.clone(); // the late domain table, for the terminal client's snapshot reads after `pre` is given to the post stage
    let output_styles = pre.output_styles.clone();

    // The one quota auto-resume switch (config key `quotaAutoResume`, on unless `false`). It is built here, ahead of the goals
    // that `SessionQuota::over_config` needs, because the providers status reader (step 7) reads it too: `SessionQuota { goals, auto_resume }`
    // below takes this same closure, as does the resume timer, so every reader sees one switch (wp-session-22 `auto_resume_enabled`).
    let auto_resume: Arc<dyn Fn() -> bool + Send + Sync> = {
        let config = config.clone();
        Arc::new(move || easyhub_core_session::session::quota_lane::auto_resume_enabled(&config))
    };
    let _quota_switch = crate::compose_mcp::QuotaSwitch(auto_resume.clone()); // -> `ProvidersStatus::new(provider_setup, provider_admin, Arc::new(quota_switch))` (wp-ai-admin-5, a status reader below)

    // ---- 7. MCP / skills / agents / setup -----------------------------------------------------
    // The core's one FolderWatcher (`FolderWatcher::new(sink)` takes ONE `ChangeSink`): the sink fans out to every watch owner, each of which keeps only
    // its own watch ids (`bridge_files` keeps `mcp.bridge`; the skills watch, the transcript watcher and `git/watch` likewise).
    let skills_watch = Arc::new(easyhub_mcp::skills_watch::SkillsWatch::new());
    let transcript_sink = easyhub_services::memory::transcript::watcher::TranscriptSink::default();
    let git_watch_sink = Arc::new(easyhub_scm::service::GitWatchSink::default()); // bound to the SCM service once it exists (step 11)
    let core_watcher = Arc::new(
        easyhub_workspace::watcher::FolderWatcher::new(Arc::new(crate::compose_mcp::FanOutSink(vec![
            bridge_files.sink(),
            skills_watch.sink(),
            transcript_sink.change_sink(),
            git_watch_sink.clone(),
        ])))
        .map_err(|e| ComposeError::Watcher(e.to_string()))?,
    );
    skills_watch.attach(core_watcher.clone()); // the skill and plugin roots are registered on it by the skill catalog's collections
    boot.boot_mark("before-bridge-files");
    bridge_files.start(core_watcher.clone()).await; // wp-mcp-4: nothing is up until the watcher exists    // The change marker of stored secrets (`easyhub-secrets-changed.json` beside the config); read as the baseline, announced on `Config::changes`.
    // flip-ce-misc + flip-gaps-agent: the ONE channel runtime and admin (`AgentEffects`' `ServiceChannels`, the doctor, `SetupSeams.automation`). Nothing here needs the directory
    // except `LateRoutineSessions`, bound after `TurnPath::new`.
    let channel_work = easyhub_services::channels::RunningWork::default();
    let channel_clock: Arc<dyn easyhub_services::scheduler::Clock> = Arc::new(easyhub_services::scheduler::SystemClock);
    let routine_sessions = Arc::new(easyhub_core::run_host::late_routine_sessions::LateRoutineSessions::default());
    let routine_agents: Arc<dyn easyhub_core::run_host::routine_host::RoutineAgents> =
        Arc::new(easyhub_core::run_host::routine_host::DefinitionAgents::new(agents.clone()));
    let routine_host = easyhub_core::run_host::routine_host::SessionRoutineHost::new(routine_agents.clone(), routine_sessions.clone(), heartbeats.clone());
    let routine_records: Arc<dyn easyhub_services::bots::runtime::RoutineRecords> =
        Arc::new(easyhub_services::bots::runtime::StoreRoutineRecords::new(schedules.clone(), webhooks.clone()));
    let local_tz: easyhub_js::time::Tz = easyhub_js::time::local_zone(); // the process zone Node's `Date` local fields use (`TZ`, else the OS zone)
    let routines = easyhub_services::bots::runtime::RoutineRuntime::new(routine_host, routine_records.clone(), channel_clock.clone(), local_tz);
    let scheduler = easyhub_services::scheduler::Scheduler::new(
        schedule_store.clone(),
        Arc::new(easyhub_services::bots::runner::HomeScheduleRunner::new(routines.clone())),
        channel_clock.clone(),
        channel_work.clone(),
        local_tz,
        Vec::new(),
    );
    scheduler.set_prompts_dir(b.data_dir.join("prompts"), b.tokens.durability_io); // schedule.prompt (or `<name>.md` when empty) names a file under <DATA_DIR>/prompts, or an absolute path
    let channel_config = crate::domain_seams::channel_stack::ConfigChannelSettings::new(config.clone()).with_env(b.env.clone());
    let relay_url_env = (b.env)("EASYHUB_RELAY_URL");
    let public_base: Arc<dyn easyhub_services::channels::PublicBase> =
        Arc::new(crate::domain_seams::channel_stack::HookIdentityBase::new(b.tokens.durability_io, b.data_dir.clone(), relay_url_env.clone()));
    let channel_agent_runtime: Arc<dyn easyhub_services::channels::AgentRuntime> =
        Arc::new(crate::domain_seams::channel_stack::RegistryAgentRuntime::new(readiness.clone()));
    // The webhook event rules (`channels.events`): the queue under `<data>/events`, the pipeline, and the sink that hands a fired event to the Lead as a `webhook` channel notification.
    // The Lead `webhook` channel injection (flip-channel-router-1): `injectAndRecord` + the daemon's channel router over the late directory. A webhook has no target session, as in Node's
    // daemon (`getSessionId: () => null`), so the sink is not pinned.
    let event_sink: Arc<dyn crate::event_pipeline::EventSink> = crate::channel_router::ChannelEventSink::over_directory(late.clone());
    let event_pipeline = channel_config.event_pipeline(
        crate::event_pipeline::QueueFiles {
            fs: b.files.clone(),
            read: b.tokens.interactive_io,
            write: b.tokens.durability_io,
            root: easyhub_core_api::domain::common::AbsPath::new(b.data_dir.join("events")).expect("the data dir is absolute"),
        },
        event_sink,
        webhook_store.clone(),
        now_ms.clone(),
    );
    let channel_settings: Arc<dyn easyhub_services::channels::ChannelSettings> = Arc::new(channel_config);
    let webhook_events: Option<Arc<dyn easyhub_services::bots::runner::WebhookEvents>> = Some(event_pipeline.clone());
    let webhook_service = Arc::new(easyhub_services::webhooks::handler::WebhookService::new(
        webhook_store.clone(),
        Arc::new(easyhub_services::bots::runner::HomeWebhookDispatch::new(routines.clone(), webhooks.clone(), webhook_events, channel_work.clone())),
        channel_settings.webhook_config().await.map_err(ComposeError::Channels)?,
        channel_work.clone(),
        now_ms.clone(),
    ));
    let tunnels: Arc<dyn easyhub_services::webhooks::lifecycle::TunnelStarter> =
        Arc::new(easyhub_services::webhooks::relay::RelayTunnelStarter::new(b.tokens.durability_io, b.data_dir.clone(), relay_url_env));
    let webhook_automation: Arc<dyn easyhub_services::channels::ports::AutomationServices> =
        Arc::new(easyhub_services::channels::ports::WebhookAutomation::new(
            channel_settings.clone(),
            webhook_service.clone(),
            Arc::new(crate::domain_seams::channel_stack::ServerListener::new(webhook_service.clone(), tunnels)),
        ));
    let channel_runtime = easyhub_services::channels::runtime::ChannelRuntime::new(scheduler, schedules.clone(), webhook_automation, channel_agent_runtime);
    let outbound_manager = Arc::new(easyhub_services::channels::outbound::OutboundChannelManager::new());
    let outbound_sink: Arc<dyn easyhub_services::channels::outbound::InboundEventSink> =
        crate::channel_router::InboundChannelRouterSink::over_directory(config.clone(), late.clone());
    channel_runtime.bind_outbound(Arc::new(crate::domain_seams::channel_stack::HostOutboundServices::new(
        config.clone(),
        b.env.clone(),
        outbound_manager,
        outbound_sink,
    )));
    // `<data>/channels/status-snapshot.json` (cron next fire, deferred count, relay hook URL), written while the scheduler is armed.
    channel_runtime.bind_status_snapshot(easyhub_services::channels::status_snapshot::StatusSnapshot::new(
        channel_runtime.scheduler().clone(),
        public_base.clone(),
        channel_clock.clone(),
        b.data_dir.join("channels").join("status-snapshot.json"),
        b.tokens.durability_io,
    ));
    // The channels' config hot reload (Node's worker `configReloadWatch`): an edit of `channels` or `voice`, from any process, reloads the runtime.
    let channel_config_follow = easyhub_core_config::config::ChannelConfigFollow::start(config.clone(), channel_runtime.clone());
    let channel_admin = easyhub_services::channels::ChannelAdmin::new(easyhub_services::channels::AdminDeps {
        schedules: schedules.clone(),
        webhooks: webhooks.clone(),
        owned: Arc::new(easyhub_services::channels::routines_db::OwnedRoutines::new(b.core_state.clone())),
        routines: routines.clone(),
        runtime: channel_runtime.clone(),
        settings: channel_settings,
        base: public_base,
        probe: Arc::new(easyhub_services::channels::ports::ReqwestProbe::new(reqwest::Client::new())),
        clock: channel_clock.clone(),
        local_tz,
        channel_start_disabled: easyhub_services::memory::cycles::config::env_flag((b.env)("EASYHUB_DISABLE_CHANNEL_START").as_deref(), false),
        close_requested: close_requested.clone(),
    });
    // The effects' channel cell: the stack exists now (it was the cycle with `definitions`).
    agent_channels
        .bind(Arc::new(crate::domain_seams::agent_effects::ServiceChannels { admin: channel_admin.clone(), runtime: channel_runtime.clone() }))
        .map_err(|_| ComposeError::AlreadyBound("agent channels"))?;
    // `skills/skillsStatus{options:{projectPath}}`: bound with the workspace and the worktree manager, which are built after the skills.
    let project_workspaces = Arc::new(crate::project_workspaces::LateProjectWorkspaces::default());
    let mcp = mcp_services(McpInputs {
        project_workspaces: project_workspaces.clone(),
        tokens: b.tokens,
        data_dir: b.data_dir.clone(),
        package_root: b.package_root.clone(),
        home: process.home_dir.clone(),
        process_env: std::env::vars().collect(),
        env: b.env.clone(),
        hub: hub.clone(),
        config: config.clone(),
        tool_modules: pre.tool_modules.clone(),
        extensions: pre.extensions.clone(),
        extension_host: extension_host.clone(),
        plugins: pre.plugins.clone(),
        workflow: pre.workflow.clone(),
        secret_store: easyhub_core_config::config::secret_changes::AnnouncingStore::new(keychain_store.clone(), secret_changes.clone()), // a saved/forgotten secret announces itself on the config's signal
        verifier: gmail_mail.clone(),
        surface: crate::mcp_surface::DaemonMcpSurface::new(
            easyhub_core_session::session::UserCwd::new(b.data_dir.clone(), b.tokens.interactive_io),
            Arc::new(easyhub_core::run_host::compose_parts::LateHeaders(late.clone())),
            tool_surface.clone(),
            pre.extensions.clone(),
            plugins_announce.clone(), // cloned before it is moved to `announce:` below
            crate::mcp_surface::UrlOpener::new(
                b.tokens.spawn_io,
                (b.env)("SystemRoot").or_else(|| (b.env)("WINDIR")),
                crate::mcp_surface::UrlOpener::is_wsl(&b.env),
            ),
            surface_generation.clone(),
        ),
        scoped_feeds: b.scoped_feeds.clone(),
        toasts: Arc::new(crate::compose_mcp::LateSessionToasts(late.clone())),
        bridges: bridges.clone(),
        hooks: hook_status.clone(),
        hook_observer: hook_log.clone(),
        skills_watch: skills_watch.clone(),
        git: crate::domain_seams::git::ProcessGit::new(b.tidy_processes.clone(), tokio::runtime::Handle::current(), b.data_dir.clone()),
        announce: plugins_announce,
        settings_effects: settings_effects.clone(),
        agents: agents.clone(),
        setup: SetupSeams {
            sessions: Arc::new(crate::late_session::LateCallerSessions(late.clone())), // TRUE CYCLE (setup tool -> callers -> directory -> pool)
            heartbeat: heartbeats.clone(),
            runs: held_home.clone(),
            facts: session_facts.clone(),
            desktop: pre.setup_requests.clone(),
            // wp-svc-misc-28: `VoiceToggle` over the one `VoiceSetup` that `compose_domains` built for the voice service (`PreDomains.voice_setup`, see the brief).
            voice: Arc::new(crate::compose_domains::VoiceToggle(pre.voice_setup.clone())),
            // Every other owner's `SetupActions` as `compose_domains` collected them (wp-config-setup-1: `SettingsSetup`, ...);
            // `SetupService::with_actions` takes them one at a time (compose_mcp.rs).
            other_actions: {
                let mut owners = pre.setup_actions.clone();
                // `forget_provider_auth`, `set_provider_account`: over the one `ProviderAdmin`.
                owners.push(Arc::new(easyhub_core_domains::domains::ai_admin::account_actions::AccountActions::over(
                    provider_admin.clone(),
                    easyhub_tools::orch::setup_input::input_schema(),
                )));
                // `set_route`, `set_agent_route`, `reset_route_fallback`, `continue_in_model` and the quota resume pair: a late cell, bound
                // where the route service and the directory exist.
                owners.push(route_setup_actions.clone());
                owners.push(agent_settings_actions.clone());
                owners
            },
            automation: channel_admin.clone(), // `schedules` / `webhooks` status and actions (`AutomationActions`)
            // wp-config's `ConfigStatus` (the config-backed domains) first, then each other owner's reader; one reader per domain.
            other_status: {
                let mut readers = pre.status_readers.clone();
                readers.push(Arc::new(crate::domain_seams::media_status::MediaStatus::new(pre.media_store.clone()))); // wp-svc-misc-29 `MediaStatus` (`domains() = ["media"]`), built over the media store
                readers.push(Arc::new(easyhub_core_agents::setup::AgentsStatus::new(agents.clone(), pre.late.clone(), route_positions.clone()))); // wp-agent: `status agents`
                // `status providers` (wp-ai-admin-5): pushed into `other_status`, never `with_status` on a built service; `config` is the `QuotaAutoResumeSetting` (`quotaAutoResume !== false`, wp-ai-admin-20).
                readers.push(Arc::new(easyhub_core::run_host::provider_status_reader::ProvidersStatusReader::new(
                    easyhub_core_domains::domains::ai_admin::provider_status::ProvidersStatus::new(
                        provider_setup.clone(),
                        provider_admin.clone(),
                        Arc::new(config.clone()),
                    ),
                )));
                readers
            },
        },
    })
    .await;
    // The runtime scope connects while the daemon boots, without holding the boot up (boot/tools.mjs:57).
    drop(mcp.glue.start_runtime_scope());
    (
        domain_inputs,
        route_positions,
        route_setup_actions,
        agent_settings_actions,
        pre,
        media_service,
        route_setup_calls,
        workflow_config,
        pre_late,
        output_styles,
        auto_resume,
        _quota_switch,
        skills_watch,
        transcript_sink,
        git_watch_sink,
        core_watcher,
        channel_work,
        channel_clock,
        routine_sessions,
        routine_agents,
        routine_records,
        local_tz,
        routines,
        event_pipeline,
        webhook_service,
        channel_runtime,
        channel_config_follow,
        channel_admin,
        project_workspaces,
        mcp,
    )
}

{
    // ---- the services whose constructors the tree and the draft both have (registration-inventory.md; flip-brief.md "Unregistered services") ----
    // memory (`memory/recall`, `memory/memoryControl`): the memory stack's service over the stored sessions it recalls from.
    builder.register(Arc::new(memory.service(Arc::new(easyhub_core_ports::ports::memory_source::SessionRecallSource::new(
        Arc::new(LateThreads(late.clone())),
        Arc::new(LateThreads(late.clone())),
        Arc::new(config.clone()),
    )))))?;
    // thread/search: the read side of the session-search database the stack's ingest writer owns. A session still owing its
    // sensitive rewrite is never answered: its copy holds text from before the rewrite until the rewrite drops it.
    let search_hidden = store_threads.clone();
    builder.register(easyhub_services::memory::thread_search::ThreadSearchService::hiding(
        memory.search_access(),
        Arc::new(move || search_hidden.search_withheld()),
    ))?;
    // channel/*: the admin and the call dispatch of the channel worker; `ChannelRuntime` is the lifecycle `activate_channel_bridge`/`reload_config` drive.
    // `degraded` is `isChannelsDegraded()`, a constant `false` in Node (`crash-log.mjs:12`).
    let channel_calls = easyhub_services::channels::CallDispatch::new(
        Arc::new(easyhub_services::channels::bridge::BridgeCalls::new(easyhub_services::channels::ToolDispatch::new(
            channel_runtime.clone(),
            channel_work.clone(),
            Box::new(|| false),
        ))),
        channel_work.clone(),
    );
    channel_calls.hear_bridge(&channel_runtime);
    // `hostState.remoteSession`: the session the bridge is pinned to, published now and at each change of the binding.
    let session_publisher = state.publisher.clone();
    channel_calls.observe_binding(Arc::new(move |remote| {
        easyhub_core_domains::domains::host::publish_remote_session(session_publisher.as_ref(), remote.acquired, remote.pinned_session_id, remote.cwd)
    }));
    // The pin a manual Remote ON saved (`channel-remote-intent.json` in the runtime root, where Node keeps it); `restore_remote_intent` activates it after ready.
    boot.boot_mark("before-channel-intent-load");
    channel_calls.load_intent(easyhub_services::channels::intent::IntentFile::new(&b.runtime_root, b.tokens.maintenance_io, b.log.line_log())).await;
    boot.boot_mark("channel-intent-load-ended");
    // The restore drops a pin only to a session known to be deleted (`storedSessionPresence`); an unreadable record keeps it.
    let restore_directory = directory.clone();
    channel_calls.bind_session_presence(Arc::new(move |id: String| {
        let directory = restore_directory.clone();
        Box::pin(async move { directory.stored_presence(&easyhub_core_api::ids::ThreadId::from(id.as_str())).await })
    }));
    builder.register(Arc::new(easyhub_services::channels::ChannelService::new(channel_admin.clone(), channel_calls.clone())))?;
    // agent/*, lead, home: definitions with the connector and permission stores the tool gate holds, the Lead's appearance, and the bots' homes.
    // The home threads, one value for the home methods, the lifecycle of the definition calls and Mixy's status: the stored
    // sessions the retire pass reads, and the room ports a deleted agent leaves (`home_rooms`, above).
    let agent_homes = easyhub_core_agents::agents::AgentHomeSessions::new(Arc::new(easyhub_core::run_host::agent_home_deps::SessionHomeDeps::new(
        mcp.agents.clone(),
        room_sessions.clone(),
        directory.clone(),
        stored_sessions.clone(),
        home_rooms,
    )));
    let agent_greetings = easyhub_core_agents::agents::AgentGreetings::new(Arc::new(crate::agent_lifecycle::SessionGreetingDeps::new(
        config.clone(),
        mcp.agents.clone(),
        agent_homes.clone(),
        directory.clone(),
    )));
    // Node ran the agent-home retire and the greeting reconcile whenever `listAgents` was read; the pushed `agents`
    // section calls `listed` after each catalog build, and builds once more now that the hook exists.
    let agent_lifecycle = easyhub_core_agents::agents::AgentLifecycle::new(agent_homes.clone(), agent_greetings);
    let listed_lifecycle = agent_lifecycle.clone();
    assert!(agent_listed.set(Arc::new(move |agents| listed_lifecycle.listed(agents))).is_ok(), "the list hook is bound once");
    agent_list_changed.notify_one();
    builder.register(Arc::new(easyhub_core_agents::agents::AgentService::new(
        mcp.agents.clone(),
        easyhub_core_agents::agents::AgentConnectors::new(mcp.agents.clone(), connector_catalog.clone()),
        easyhub_core_agents::agents::AgentPermissions::new(grants.clone()),
        agent_lifecycle,
    )))?;
    builder.register(Arc::new(easyhub_core_agents::agents::DesktopLeadStatus::new(
        easyhub_core_agents::agents::LeadService::new(
            mcp.agents.clone(),
            easyhub_core_agents::agents::LeadAppearance::new(config.clone()),
            domain_inputs.scopes.scopes("agent").map_err(ComposeError::ComposeDomains)?,
        ),
        mcp.agents.clone(),
        agent_homes.clone(),
    )))?;
    builder.register(Arc::new(easyhub_core_agents::agents::AgentHomeService::new(
        agent_homes,
        easyhub_core_agents::agents::AgentMemoryHost::new(Arc::new(easyhub_core_rooms::rooms::memory_control::RuntimeMemoryControl::scoped(
            memory.memory_control(),
        ))),
        agent_pool,
    )))?;
    // thread/getSessionUsage; route/set and fast/set; thread/continueInModel and thread/quotaResume/*. The op scopes are `account` and `thread`
    // (Node gates the model routes with the provider accounts, the thread routes with the thread ops).
    builder.register(easyhub_core_domains::domains::ai_account::usage::session_usage::SessionUsageService::new(
        ledger_source.clone(),
        account_store.clone(),
        threads.clone(),
        threads.clone(),
    ))?;
    builder.register(Arc::new(easyhub_core_domains::domains::ai_admin::route_set_service::RouteSetService {
        routes: route_service.clone(),
        agents: route_setter.clone(),
        ops: domain_inputs.scopes.scopes("account").map_err(ComposeError::ComposeDomains)?,
    }))?;
    builder.register(Arc::new(easyhub_core_domains::domains::ai_admin::thread_route_service::ThreadRouteService {
        routes: route_service.clone(),
        quota: quota_store.clone(),
        sessions: directory.clone(),
        ops: domain_inputs.scopes.scopes("thread").map_err(ComposeError::ComposeDomains)?,
    }))?;
    // account/* (+ `account/listWebSearchModels`) and usage/*: the provider admin and the sign-in flows over the one ledger source, the custom-provider admin (a transaction per key, over the
    // stores the provider admin holds), the web-search catalog (wp-ai-admin-19) and the dashboards; the usage dashboard also reads the stored sessions' metadata (session-metadata-1: the directory).
    let custom_providers = easyhub_core_domains::domains::ai_account::custom_admin::CustomAdmin::new(
        easyhub_core_domains::domains::ai_account::custom_admin::CustomHost::new(
            config.clone(),
            process.vault.clone(),
            media_keys.clone(),
            account_store.clone(),
            default_builder.clone(),
            process.env.clone(),
            easyhub_core_domains::domains::ai_account::custom_admin::CustomSeams {
                broker: broker.clone(),
                rotation: (*rotation).clone(),
                log: b.log.line_log(),
            },
        ),
        refresh.clone(),
    );
    let login_flows = easyhub_core_domains::domains::ai_account::flows::OAuthFlows::new(
        std::time::Duration::from_millis(easyhub_core_domains::domains::ai_account::flows::DEFAULT_FLOW_TTL_MS),
        Arc::new(easyhub_core_api::feed_publisher::LoginFeeds::new(b.scoped_feeds.clone())),
    );
    // The account service, with an ACP agent's sign-in among its login flows: one begun for an agent's route provider runs the agent's own login.
    let account_ops = domain_inputs.scopes.scopes("account").map_err(ComposeError::ComposeDomains)?;
    builder.register(Arc::new(easyhub_acp::login::AgentLogins {
        agents: acp_agents.clone(),
        flows: login_flows.clone(),
        ops: account_ops.clone(),
        inner: easyhub_core_domains::domains::ai_account::account::AccountService::new(
            easyhub_core_domains::domains::ai_account::account::AccountServiceDeps {
                admin: provider_admin.clone(),
                flows: login_flows,
                ledger: ledger_source.clone(),
                custom: custom_providers,
                web_search: Arc::new(easyhub_acp::routes::AgentWebSearchModels {
                    inner: web_search_models.clone(),
                    agents: acp_agents.clone(),
                    settings: {
                        let config = config.clone();
                        Arc::new(move || config.agent().get("modelSettings").and_then(serde_json::Value::as_object).cloned().unwrap_or_default())
                    },
                }),
                setup: provider_setup.clone(),
                dashboards: dashboards.clone(),
                sources: usage_sources.clone(),
                ops: account_ops,
                publisher: state.publisher.clone(), // `providerSetup` and `providerAccounts`
                wake: easyhub_core_domains::domains::ai_account::account::SectionWake {
                    config: config.changes(),
                    // The credential files Node reads on every call, and the stored-secret marker.
                    files: easyhub_core_config::section_watch::Watched {
                        roots: vec![b.data_dir.join("provider-accounts")],
                        files: [
                            easyhub_ai::accounts::ACCOUNT_PROVIDERS.iter().map(|provider| format!("{provider}.json")).collect::<Vec<_>>(),
                            vec![
                                "provider-accounts.json".to_owned(),
                                "anthropic-oauth-credentials.json".to_owned(),
                                easyhub_core_config::config::secret_changes::SecretChanges::marker_name().to_owned(),
                            ],
                        ]
                        .concat()
                        .into_iter()
                        .map(|name| (b.data_dir.clone(), std::ffi::OsString::from(name)))
                        .collect(),
                    },
                },
            },
        )
        .map_err(|error| {
            ComposeError::ComposeDomains(crate::compose_domains::ComposeDomainsError::Watch(easyhub_core_config::config::ConfigError::Io(
                std::io::Error::other(error),
            )))
        })?,
    }))?;
    // The usage service carries the ACP agents' quota in the dashboard it answers and in the one the section is fed.
    let agent_usage = crate::acp_usage::AgentUsage::new(
        easyhub_core_domains::domains::ai_account::usage::UsageService::new(
            ledger_source.clone(),
            directory.clone(),
            usage_sources.clone(),
            account_store.clone(),
            dashboards.clone(),
        ),
        Arc::new(acp_agents.clone()),
        Arc::new(easyhub_core::run_host::quota_history::LedgerQuotaHistory::new(ledger_source.clone())),
        {
            let now = now_ms_epoch.clone();
            Arc::new(move || now() as i64)
        },
        usage_push.publisher.clone(),
    );
    usage_push
        .dashboard
        .bind(Arc::new(crate::acp_usage::WithAgents {
            providers: Arc::new(easyhub_core::run_host::usage_stats_feed::DashboardReading {
                dashboards: dashboards.clone(),
                sources: usage_sources.clone(),
                accounts: account_store.clone(),
            }),
            usage: agent_usage.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("usage dashboard source"))?;
    // The ledger opens here, at startup, rather than at its first record or statistics question: opening starts the feeds, which publish both
    // `usage` entries at once, so a client that subscribes later is handed them. An open that fails is logged and tried again at the next ask.
    boot.boot_mark("before-ledger-source");
    if let Err(error) = ledger_source.get().await {
        tracing::warn!(%error, "[usage] the ledger could not be opened at startup");
    }
    boot.boot_mark("ledger-open-attempted");
    builder.register(agent_usage)?;
    // modelProxy/run, modelProxy/cancel (and the `modelProxy/run/event` notifications): the PC end of the model proxy (model-proxy-1). They are in the method and notification tables at 51e73b496, so the
    // unclaimed check asks for them. Every input is an instance held above: the registry, the one broker, the one account store and OAuth usage, the config, the registry's builder, key store and env.
    // The PC's provider config is also its provider lookup (`runtime.provider`): a server reaches only what this PC's config enables.
    let proxy_config = Arc::new(
        easyhub_core::run_host::model_proxy_pc::PcProviderConfig::new(
            Arc::new({
                let loaded_config = loaded_config.clone();
                move || loaded_config.providers()
            }),
            registry.clone(),
            Arc::new(easyhub_core::run_host::model_proxy_pc::RegistryCredentials {
                builder: default_builder.clone(),
                keys: media_keys.clone(),
                env: process.env.clone(),
            }),
        )
        .with_switched_off(Arc::new({
            let config = config.clone();
            move |name| pc_provider_switched_off(&config.agent(), name)
        })),
    );
    let proxy_runner = Arc::new(easyhub_core_domains::domains::ai_admin::model_proxy::ProxyRunner {
        providers: proxy_config.clone(),
        broker: broker.clone(),
        quota: Arc::new(easyhub_core::run_host::model_proxy_pc::PcQuotaProbe::new(
            Arc::new(easyhub_core::run_host::model_proxy_pc::UsageMeasure(Arc::new(easyhub_core::run_host::quota_usage::UsageReadings {
                store: account_store.clone(),
                usage: oauth_usage.clone(),
            }))),
            {
                let now = now_ms_epoch.clone();
                Arc::new(move || now() as i64)
            },
        )),
        wire: Arc::new(easyhub_core::run_host::model_proxy_pc::PcWireRouter),
        config: proxy_config,
        catalog: b.catalog.clone(),
    });
    let model_proxy =
        Arc::new(easyhub_core_domains::domains::ai_admin::model_proxy_service::ModelProxyService::new(proxy_runner, b.host.clone(), b.notifier.clone()));
    builder.register(model_proxy.clone())?;
    // The saved servers, their links and windows, the connect flow and the saved computers (`connections/*`, `remoteHosts/*`, `host/window/closed`).
    let connections = crate::compose_connections::compose_connections(crate::compose_connections::ConnectionsInputs {
        home: home.clone(),
        data_dir: b.data_dir.clone(),
        user_data_dir: b.user_data_dir.clone(),
        env: b.env.clone(),
        config: config.clone(),
        processes: b.local_processes.clone(),
        spawn_io: b.tokens.spawn_io,
        durability_io: b.tokens.durability_io,
        host: b.host.clone(),
        outgoing: b.outgoing.clone(),
        notifier: b.notifier.clone(),
        scoped_feeds: b.scoped_feeds.clone(),
        sections: b.sections.clone(),
        model_proxy: model_proxy.clone(),
        workspace: workspace.clone(),
        style: toast_style,
        claims: resource_claims.clone(),
    })
    .await;
    builder.register(connections.service().clone())?;
    connections_power.bind(connections.service().clone()).map_err(|_| ComposeError::AlreadyBound("connections power"))?;
    // browser/stream, browser/webrtcSignal, browser/screenDisplays, browser/streamAck, host/browser/page, host/browser/frame: the phone's live
    // view of Browser Use (SPEC R36) and its JPEG view.
    let live_view = Arc::new(crate::live_view::LiveViewService::new(
        b.host.clone(),
        b.notifier.clone(),
        b.host_media.clone(),
        built_remote.runtime.clone(),
        b.tokens.media_thread,
        Arc::new(crate::live_view::PairedScreenAccess::new(
            crate::domain_seams::remote::phone_credential(built_remote.registry.clone()),
            crate::domain_seams::remote::screen_revoked(built_remote.registry.clone()),
            crate::domain_seams::remote::peer_attached(built_remote.registry.clone()),
        )),
    ));
    let _ = live_view_slot.set(Arc::downgrade(&live_view));
    browser_input.bind(Arc::new(crate::live_view::LiveInputGate(Arc::downgrade(&live_view))));
    visualize_panes
        .bind_push(Arc::new(crate::domain_seams::remote::VisualizeNotifications { notifier: b.notifier.clone(), registry: built_remote.registry.clone() }));
    builder.register(live_view.clone())?;
    // The phone's whole-PC screen control (compose_screen): its access, displays, input, pill and quit step; the live view asks it for the picker's displays and grants it each paired connection.
    let screens = crate::compose_screen::compose_screen(crate::compose_screen::ScreenInputs {
        host: b.host.clone(),
        registry: built_remote.registry.clone(),
        events: screen_events,
        pool: computer_pool.clone(),
        native: native_paths.clone(),
        manager: b.process_manager.clone(),
        pc_access: pc_access.clone(),
        helper: pc_helper,
        blobs: Arc::new(crate::compose_computer::CoreComputerBlobs::new(blobs.clone(), b.tokens.interactive_io)),
        data_dir: b.data_dir.clone(),
    })
    .await;
    if let Some(phone) = screens.phone() {
        live_view.bind_screens(phone).map_err(|_| ComposeError::AlreadyBound("phone screens"))?;
    }
    // The browser engine's host lane: what the claimed desktop pushes, and the end of its claim (s4-core-events-service).
    let browser_engine = crate::browser_engine_service::BrowserEngineService::new(
        engine_sink.clone(),
        Arc::new(crate::compose_browser_engine::OutgoingClaimants(b.outgoing.clone())),
    );
    #[cfg(feature = "test-hooks")]
    let browser_engine = browser_engine.with_test_hook(&*b.env, Arc::new(crate::compose_browser_engine::EngineToolRunner(engine_tool_host.clone())));
    let browser_engine = Arc::new(browser_engine);
    builder.register(browser_engine.clone())?;
    // The desktop's loopback browser bridge runs each command it accepts through the same engine and host commands (browser/bridge/*).
    builder.register(Arc::new(easyhub_tools::desktop::browser_bridge_run::BrowserBridgeRun::new(
        bridge_host,
        bridge_engine,
        b.host.clone(),
        Arc::new(crate::compose_browser_engine::FillSecretGuard { fill: fill.clone(), redactor: redactor.clone() }),
    )))?;
    // host/claim is answered by the server itself (it owns the connection registry, ClientRequest::HostClaim), so no domain service claims it.
    let mut unclaimed = builder.unclaimed();
    unclaimed.retain(|method| *method != "host/claim");
    // Rows ahead of their service (see `SERVICE_PENDING`).
    unclaimed.retain(|method| !SERVICE_PENDING.contains(method));
    if !unclaimed.is_empty() {
        return Err(ComposeError::Unclaimed { methods: unclaimed });
    }
    let domains = Arc::new(builder.build());
    // The registered table, bound into the cell the doctor (`diagnostics/runDoctor`), the setup status readers and `load_tool`'s `mcpStatus` call through (`LateDomains`); unbound, every such read was "status unavailable".
    composed.late.bind(domains.clone()).map_err(|_| ComposeError::AlreadyBound("domains"))?;
    // Every late cell, once the last of them (the session workspaces) is bound.
    // The five owners of per-connection state (run-host-36); `compose()` binds them into `ComposedCore::connection_owners()`, which `verify_bound` checks.
    let connection_owners = crate::connection_close::ConnectionOwnersCell::default();
    connection_owners
        .bind(
            crate::connection_close::ConnectionOwners::new(crate::connection_close::CoreConnectionOwners {
                terminal: terminal.clone(),
                screen: screen.clone(),
                workspace: workspace.clone(),
                system: composed.system.clone(),
                devices: built_remote.registry.clone(),
                live_view,
                scm: scm_service.clone(),
                browser_engine,
            })
            .with_owner(connections.service().clone())
            .with_owner(built_remote.runtime.clone())
            .with_owner(computer.scope_reports.clone())
            .with_owner(composed.host.clone())
            .with_owner(composed.client.clone())
            .with_owner(composed.setup_requests.clone()),
        )
        .map_err(|_| ComposeError::AlreadyBound("connection owners"))?;
    crate::compose::verify_bound(&[
        &*late_requests,
        &*bot_world,
        &*late_new_place,
        &*late_draft_settings,
        &connection_owners,
        &*late_agent_status,
        &*late_turn_admission,
        &*late_live_workspace,
        &*room_approvals,
        &*late,
        &crate::late_session::LateReadinessHook(readiness.clone()),
        &*late_room_summaries,
        &*late_computer_hosts,
        &*late_dispatcher,
        &*late_catalog,
        &*late_list_catalog,
        &*late_listing,
        &*late_send,
        &*late_attachments,
        &*late_bot_sources,
        &*late_skills,
        &*project_workspaces,
        &*bot_summaries,
        &*late_reactions,
        &*late_agent_port,
        &*late_cycle_llm,
        &*route_positions,
        &*live_route,
        &*agent_channels,
        &*chat_routes,
        &*routine_sessions,
        &easyhub_core::run_host::late_chats::LateAgentChats(late.clone()),
        &*late_setup_ui,
        &*late_workspaces,
        &*path.turn_settings,
        &*late_new_route,
        &*late_pending_route,
        &*late_route_session,
        &*extension_host,
        &crate::late_session::LateCallerSessions(late.clone()),
        &easyhub_core::run_host::compose_parts::LateHeaders(late.clone()),
        &easyhub_core::run_host::compose_parts::HookCommonCell(late.clone()),
        &crate::late_session::LateMediaProbe(provider_layer.clone()),
        &*setup_warmup,
        &crate::setup_host::ModelWarmupCell(model_warmup.clone()),
        &crate::setup_host::StatuslineWarmupCell(statusline_warmup.clone()),
        &*b.thread_gates,
        &*agent_evidence,
        &*session_facts,
        &*held_home,
        &*live_route,
        &*tool_surface,
    ])?;
    boot.boot_mark("cells-bound");
    // `rearmCacheWarmsAfterRestart` (`daemon.mjs:1160`): the chains died with the previous process; the saved touches re-arm
    // them once the providers are up. It rebuilds each request from its session, so it starts once the directory is bound.
    drop(easyhub_rt::spawn("cache-warm-rearm", easyhub_rt::TaskClass::Work, async move {
        warm_rearm.rearm_after_restart().await;
    }));
    // The restart failure notices open their owners' threads, and an opened thread's recovery starts a completion wake at once: its
    // run reads the late cells above (turn admission, catalog, workspaces, ..), which panic while unbound and leave the thread with
    // a started run no task drives. So the notices go only once every cell is bound. They go beside the start, not on its path:
    // opening an owner replays its whole log (tens of MB for a long desktop session), which held `ready` back by seconds after
    // every unclean exit. A notice not stored here stays owed on its row, and the maintenance sweep (`restart_sweep`) retries it.
    {
        let (registry, directory, board, stamp) =
            (agent_registry.clone(), directory.clone(), job_board.clone(), easyhub_agent::agent_tool::stamp::iso_from_ms(clock.now_ms()));
        drop(easyhub_rt::spawn("agent-restart-notices", easyhub_rt::TaskClass::Work, async move {
            if let Err(error) = easyhub_core_session::session::agent_registry::restart::notify_restart_failures(&registry, &*directory, &board, &stamp).await {
                tracing::warn!("[agent-tool] restart notifications at start failed; the sweep retries them: {error}");
            }
        }));
    }
    Ok(Real {
        session_notifier,
        screens,
        defaults_separation,
        control_route_sync,
        late_lifecycle,
        connection_owners,
        local_dialer: late_dialer.clone(),
        remote: built_remote,
        directory,
        agent_dispatch,
        agent_host,
        code_graph_host,
        exec: b.exec.clone(),
        maintenance_io: b.tokens.maintenance_io,
        domains,
        config,
        close_requested,
        resume_timer,
        goal_recovery,
        worktree_stop,
        maintenance_stop,
        worktree_task,
        maintenance_loop: std::sync::Mutex::new(maintenance_loop),
        mark_rewrites,
        ledgers: ledger_source,
        computer: computer_pool,
        terminal,
        room_host: room_host_registration,
        channels: channel_runtime,
        channel_admin: channel_admin.clone(),
        channel_calls,
        channel_config_follow,
        config_watch: composed.watcher,
        memory,
        log: b.log.clone(),
        publisher: state.publisher.clone(),
        gateway_routes: gateway_settle,
        model_proxy,
        connections,
        event_pipeline,
        catalog_index: catalog_handle,
        heartbeat,
        heartbeat_run: Arc::default(),
        sub_agent_retention: Arc::default(),
        archive_stamps,
        archive_trees,
        system_idle: Arc::new(crate::session_retention::HostIdle(b.host.clone())),
        core_state: b.core_state.clone(),
        skip_memory,
        gateway_usage,
        workers: workers.clone(),
        #[cfg(feature = "replay-controls")]
        replay_writers: crate::replay_stores_settled::WriteBehind { workers, read_state: read_state.clone() },
        #[cfg(test)]
        turn_review,
        #[cfg(test)]
        tool_pool: kept_tool_pool,
        #[cfg(test)]
        handed_tools: kept_handed_tools,
        acp_agents,
        #[cfg(test)]
        agent_registry,
    })
}

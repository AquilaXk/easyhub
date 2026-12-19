{
    // ---- 9. the ready rows --------------------------------------------------------------------
    let ready = ready_rows(
        &process,
        ReadyIn {
            data_dir: b.data_dir.clone(),
            env: b.env.clone(),
            tool_pool: tool_pool.clone(),
            hub: hub.clone(),
            skills: mcp.catalog.clone(),
            heartbeats: heartbeats.clone(),
            blobs: blobs.clone(),
        },
    );
    let ready_resolver = ready.resolver.clone(); // the dispatcher is built from the very values the turn path holds
    boot.boot_mark("before-approval-ids");
    let approval_ids = Arc::new(easyhub_core_base::approvals::StoreApprovalIds::open(b.core_state.clone()).await.map_err(ComposeError::State)?);
    // The one side-question store and what a capture reads; `SideWiring` hands out the request source, the next-request source and the questions service.
    let _sections = b.sections.clone(); // the composed one (`ComposedCore::sections()`), the same `serving::start` takes
    // The purge hooks a deleted session runs (warm cache, read state, transcript offsets, provider connections, worker turns, the worker index).
    // The worker index (flip-ce-7): `turn_starts` binds to it, the `Owed` rows and the host runtime read it. `StoreWorkers` hears the status signals (flip-ce-10).
    let reap = Arc::new(easyhub_core::run_host::agent_inputs::ConfigReap::new(config.clone())); // the one reap `recover` also takes
    let store_workers = Arc::new(easyhub_core_session::session::agent_registry::StoreWorkers::new(
        catalog_index.clone(),
        Arc::new(LateThreads(late.clone())),
        b.tokens.interactive_io,
        // The rows of sessions deleted while they still count, kept in the core's state as Node's index file keeps them.
        Arc::new(easyhub_core_session::session::agent_registry::KeptRows::new(b.core_state.clone())),
    ));
    store_workers.bind_signals(activity.signals()).map_err(|_| ComposeError::AlreadyBound("store worker signals"))?;
    let workers = store_workers.clone();
    let agent_registry = Arc::new(easyhub_core_session::session::agent_registry::AgentRegistry::new(
        store_workers,
        Arc::new(easyhub_core::run_host::agent_inputs::LateLiveSessions(late.clone())),
        reap.clone(),
        clock.clone(),
    ));
    // A start whose index owes sessions their rows (a rebuild, or the repair of sessions an unclean exit left behind their
    // log) holds the worker rows until the index has them all and the restart has settled them (below): no reader sees a
    // worker before that, nor the rows of part of the index. Decided once, here: the hold and the settlement that opens it
    // go together, whatever the repairs do meanwhile.
    let worker_rows_held = catalog_index.rebuilding() || catalog_index.owes_projection();
    if worker_rows_held {
        agent_registry.hold_worker_rows();
    }
    // `sweepRestartFailures`: the recover call and every maintenance pass run it (the pass's timer is started below).
    let restart_sweeper = Arc::new(crate::restart_sweep::RestartSweeper {
        registry: Arc::downgrade(&agent_registry),
        late: late.clone(),
        reap: reap.clone(),
        clock: clock.clone(),
        board: job_board.clone(),
    });
    agent_registry.bind_sweeper(restart_sweeper.clone()).map_err(|_| ComposeError::AlreadyBound("agent restart sweep"))?;
    // flip-gaps-pool-3: the computer-use helper pool (`Services.computer` of the tool pool) and its two lifetime hooks. The shells compose hands out as `Arc<dyn OwnedShells>`
    // (`SessionDeletion.shells`, `SessionClose::new`, `AgentSessions::new`, the context-switch host) are the `ReapingShells` decorator, which releases the closing owner's computer
    // session; `SessionDeps.snapshots` is `SettlingSnapshots`, which ends the turn's computer execution and defers the release. Without a helper (`None`) both are the plain values.
    let owned_shells: Arc<dyn easyhub_core_session::session::shell_jobs::OwnedShells> = match &computer_pool {
        Some(pool) => Arc::new(easyhub_core::run_host::native_tools::ReapingShells::new(b.shell_control.clone(), pool.clone())),
        None => b.shell_control.clone(),
    };
    // A released session (a close or a delete) reaches the browser engine too.
    let owned_shells: Arc<dyn easyhub_core_session::session::shell_jobs::OwnedShells> =
        Arc::new(crate::compose_browser_engine::EngineSessionRelease::new(owned_shells, engine.clone()));
    // And the calls of its tools that went on in the background.
    let owned_shells: Arc<dyn easyhub_core_session::session::shell_jobs::OwnedShells> =
        Arc::new(easyhub_core_session::session::shell_jobs::ReleasesToolCalls { shells: owned_shells, calls: call_board.clone() });
    let shell_strips: Arc<dyn easyhub_core_session::session::shell_jobs::ShellStrips> = b.shell_control.clone();
    // The one archive retention record (`desktop.retentionState`): `PurgeOwners.retention` (wp-session-33/-40).
    let archive_retention = Arc::new(easyhub_core_session::session::thread_settings::ConfigArchiveRetention::new(
        config.clone(),
        Arc::new(|| easyhub_rt::utc_now!().timestamp_millis()),
    ));
    // flip-gaps-agent: the agent tool's `WorkerTurns` (the SAME value is `AgentParts.turns` and `PurgeOwners.worker_turns`); `changed` is `statusMayHaveChanged`.
    let worker_turns = easyhub_agent::agent_tool::flow::worker_turns::WorkerTurns::new(
        Arc::new(easyhub_core::run_host::agent_inputs::LateTurnSource(late.clone())),
        agent_registry.clone(),
        agent_registry.clone(),
        clock_agent.clone(),
        {
            let activity = activity.clone();
            Arc::new(move || activity.everyone())
        },
    );
    // The conversation transcripts' writers, one per process: the sessions append through them, a delete stops them, and a marked
    // value is redacted in their files through memory's ingest (its read position kept on the same line).
    let transcript_files =
        easyhub_core_session::session::transcript_writer::TranscriptFiles::new(&easyhub_home, b.tokens.durability_io, clock.clone(), sensitive.clone());
    transcript_files.attach_ingest(memory.transcripts() as Arc<dyn easyhub_core_session::session::purge::IngestOffsets>);
    let purge = easyhub_core_session::session::delete::PurgeHooks::new(easyhub_core_session::session::purge::PurgeOwners {
        data_dir: b.data_dir.clone(),
        easyhub_home: easyhub_home.clone(),
        maintenance: b.tokens.maintenance_io,
        read_state: read_state.clone(),
        warm: warmer.clone(),
        ingest_offsets: Some(memory.transcripts() as Arc<dyn easyhub_core_session::session::purge::IngestOffsets>), // accessor in HEAD (hang-lanes)
        transcripts: Some(transcript_files.clone()),
        providers: registry.clone(),
        worker_turns: worker_turns.clone(),
        retention: archive_retention.clone(), // wp-session-40: a delete forgets the restore Node's record kept
        agents: agent_registry.clone(),
    });
    // The compaction world, built once: the session compactors take it (run-host-33, passed into the path), and so does the inheritance fit below.
    // One summary host per process (`summary_host.rs`); no tool is offered to a summary, so its file/process services and progress sink are never used by it.
    let summaries = Arc::new(easyhub_core::run_host::summary_host::SummaryServices::new(easyhub_core::run_host::summary_host::SummaryDeps {
        facts: provider_facts.clone(),
        catalog: b.catalog.clone(),
        config: config_snapshot.clone(),
        env: b.env.clone(),
        clock: clock_agent.clone(),
        data_dir: easyhub_core_api::domain::common::AbsPath::new(b.data_dir.clone())
            .ok_or_else(|| ComposeError::Config("the data dir is not absolute".to_owned()))?,
        files: b.files.clone(),
        processes: b.process_manager.clone(),
        progress: Arc::new(easyhub_core::run_host::summary_host::DroppedProgress), // Node emits no summary progress (run-host-38, D-sp-1)
        io: easyhub_core_api::domain::tool::ToolIo {
            interactive: b.tokens.interactive_io,
            durability: b.tokens.durability_io,
            maintenance: b.tokens.maintenance_io,
        },
    }));
    // The Goal runtime was built before the providers: its title model (`wireGoalRuntime`'s `generateTitle`) is bound here.
    early.goal_titles.bind(Arc::new(summaries.title_completion()));
    // The automatic session titles (`createSessionTitleController`): the title model on the maintainer route, promoted over the stored sessions, its
    // outcomes in the core's log. The sessions' turns reach it through `SessionDeps.titles`; the shutdown of the session directory disposes it.
    let session_titles = {
        use easyhub_core_session::session::session_title::{LineTitleLog, SessionTitles, StoredTitles, TitleDeps, TitleHooks};
        let stored = Arc::new(StoredTitles::new(thread_state.clone(), thread_state.clone(), clock_agent.clone()));
        let deps =
            TitleDeps::new(Arc::new(summaries.title_completion()), stored, Arc::new(LineTitleLog(b.log.line_log())), Arc::new(easyhub_js::default_locale_tag));
        Arc::new(TitleHooks::new(SessionTitles::new(deps)))
    };
    {
        let (titles, closing) = (session_titles.clone(), close_requested.clone());
        drop(easyhub_rt::spawn("session-titles-dispose", easyhub_rt::TaskClass::Work, async move {
            closing.cancelled().await;
            titles.dispose();
        }));
    }
    // The attachment ports are shared by the compaction world and the context world's per-thread lowering (flip-attach).
    let route_traits = Arc::new(easyhub_core::run_host::compaction_world::RegisteredRouteTraits::new(provider_facts.clone()));
    let compaction_services = easyhub_core::run_host::compaction_world::CompactionServices {
        config: config.clone(),
        sensitive: sensitive.clone(),
        docs: documents.clone(),
        reader: attachments.clone(),
        attachment_facts: attachment_facts.clone(),
        files: attachment_files.clone(),
        routes: easyhub_core::run_host::compaction_world::RegisteredRouteTraits::new(provider_facts.clone()),
        requests: easyhub_core::run_host::compaction_world::ProcessSessionRequests::new(side_store.clone()),
        summaries: summaries.clone(),
    };
    let compaction_world = Arc::new(easyhub_core::run_host::compaction_world::ProcessCompactionWorld::new(compaction_services));
    let config_seams = Arc::new(
        easyhub_core::run_host::run_seams::ConfigRunSeams::new(config.clone(), agents.clone(), b.package_root.join("src"), b.data_dir.clone(), b.env.clone())
            .with_main_route({
                let main = main_route.clone();
                Arc::new(move || main.route())
            })
            .with_settings_changes(easyhub_core::run_host::settings_changes::SettingsChanges::start(config.clone(), secret_changes.clone())),
    ); // run-host-28
    let late_route_session = Arc::new(crate::late_session::LateRouteSession::default());
    // The route service is built after the directory and reads it: the route a `thread/start` thread begins on and the pick held for a turn start are late cells, bound where it is built.
    let late_new_route = Arc::new(easyhub_core::run_host::route_start::LateNewRoute::default());
    let late_new_place = Arc::new(crate::late_session::LateNewPlace::default());
    let late_draft_settings = Arc::new(crate::late_session::LateDraftSettings::default());
    let late_pending_route = Arc::new(easyhub_core::run_host::route_start::LatePendingRoute::default());
    // flip-surface: the one production `SurfaceHost`. It is built BEFORE the directory (it goes into `SessionDeps.new_tools` and the compaction world), so the
    // directory-side reads are the late forms (`LateThreads`: `ThreadState` + `ThreadMessages`; `LateLiveSessions`), not `directory`/`SessionThreads` as the wiring row writes.
    // The same `core_memory` value feeds the prompt rebuild and the host runtime.
    let core_memory = easyhub_services::memory::core::context::CoreMemoryContext::new(b.tokens.durability_io, b.data_dir.clone(), {
        let env = b.env.clone();
        let config = config.clone();
        Arc::new(move || {
            config.agent().get("memoryTools").and_then(|tools| tools.get("enabled")).and_then(serde_json::Value::as_bool) == Some(false)
                || easyhub_core_config::tool_modules::value::feature_env_override(&*env, "EASYHUB_BOOT_CORE_MEMORY") == Some(false)
        })
    });
    // The workflow surface (flip-workflow-4): the `WorkflowSurface`, the `FeatureDenied` and the connector/contact reads of `LeadSurfaceHost`, one value.
    // The standalone tools are the pool's own (`wireToolSurface`); the one delegation tool is `agent`.
    // The prompt composition's shared inputs (ComposedPrompt and the host runtime's `workspace_context`).
    let prompt_io = easyhub_core_api::domain::tool::ToolIo {
        interactive: b.tokens.interactive_io,
        durability: b.tokens.durability_io,
        maintenance: b.tokens.maintenance_io,
    };
    let startup_probes = Arc::new(easyhub_core::run_host::prewarm::StartupProbes::new(prompt_io, b.tokens.cpu_interactive, b.process_manager.clone()));
    let startup_observed = Arc::new(easyhub_core_prompt::prompt::probes::StartupObservations::new(clock_agent.clone()));
    let prompt_facts =
        Arc::new(easyhub_core::run_host::prewarm::PromptFacts::from_process(b.package_root.join("src"), b.data_dir.clone(), config.stored_instruction_files()));
    let run_workflow_surface =
        Arc::new(easyhub_core::run_host::workflow_surface::RunWorkflowSurface::new(easyhub_core::run_host::workflow_surface::SurfaceParts {
            lane: b.tokens.interactive_io,
            paths: easyhub_core_config::workflow::WorkflowPaths { root: b.package_root.join("src"), data: b.data_dir.clone() },
            config: config.clone(),
            agents: agents.clone(),
            probes: Arc::new(crate::feature_probes::HostFeatureProbes::new(bridges.clone(), b.tokens.interactive_io, b.env.clone(), clock_agent.clone())),
            env: b.env.clone(),
            tool_profile: easyhub_app_protocol::v2::thread::ToolProfile::Interactive, // `normalizeToolProfile(undefined)`: the daemon's lead runtime is interactive; headless and heartbeat sessions carry their own profile in the header
            // `standaloneTools`, not the whole pool: the built-ins, `todo` and `call_tool` are no standalone tools (`collectStandaloneToolDefs`).
            standalone: easyhub_core::run_host::session_tools::internal_tools(&tool_pool),
            agent_tools: vec!["agent".to_owned()],
        }));
    // The connected servers' tools per folder, read by the surface host and by the route change's tool refill (ResumeTools).
    let session_mcp: Arc<dyn easyhub_core::run_host::session_tools::SessionMcp> = Arc::new(easyhub_core::run_host::session_tools::HubMcp {
        hub: hub.clone(),
        scopes: Arc::new({
            let config = config.clone();
            move || easyhub_mcp::scopes::ExtensionScopes::from_config(config.agent().get("extensionScopes").unwrap_or(&serde_json::Value::Null))
        }),
        connects: mcp.glue.clone(),
    });
    let hub_surface_host = Arc::new(easyhub_core::run_host::surface_host::HubSurfaceHost::new(&tool_pool, hub.clone())); // the bridge definitions and MCP instructions (`tool_surface::SurfaceHost`)
    let skill_arm = Arc::new(easyhub_core::run_host::skill_session::HeaderSkillArm::new(
        thread_state.clone(),
        thread_state.clone(),
        exclusions.clone(),
        connector_policy.clone(),
        hub_surface_host.clone(),
        clock_agent.clone(),
    ));
    let compactors = Arc::new(
        easyhub_core::run_host::compactors::SessionCompactors::new(compaction_world.clone(), clock_agent.clone())
            .with_skills(mcp.catalog.clone(), skill_arm.clone()),
    );
    let surface_host = Arc::new(
        easyhub_core::run_host::surface_host::LeadSurfaceHost::new(easyhub_core::run_host::surface_host::SurfaceSources {
            mode: easyhub_core_session::session::thread_settings::normalize_tool_mode("").to_owned(), // `normalizeToolMode(undefined)`: the runtime default; a thread's own `toolMode` is read from its header by `mode(Some(&header))`
            pool: tool_pool.clone(),
            agent_tools: std::collections::HashSet::from(["agent"]),
            mcp: session_mcp.clone(),
            scopes: mcp.glue.clone(), // a new thread's own MCP scope (`rt.mcpScopeId`), opened on the hub by the glue
            cwd: startup_cwd.clone(), // `rt.currentCwd` before any session exists
            routes: routes.clone() as Arc<dyn easyhub_core_ports::ports::route::LiveRoute>,
            feature_denied: run_workflow_surface.clone(), // `Arc<dyn FeatureDenied>`, read fresh per use
            connectors: connector_policy.clone(),         // the `HostServices.connectors` Arc
            orchestration_mode: Arc::new({
                let config = config.clone();
                move || easyhub_core_config::workflow::ids::configured_orchestration_mode(&config.agent())
            }),
            hidden_agent: Arc::new(|agent| agent.is_some_and(|a| easyhub_core_config::config::hidden_agents::hidden_agents().contains(a))),
            prompt: Arc::new(easyhub_core::run_host::prompt_rebuild::ComposedPrompt {
                io: prompt_io,
                probes: startup_probes.clone(),
                observed: startup_observed.clone(),
                facts: prompt_facts.clone(),
                config: Arc::new({
                    let config = config.clone();
                    move || prompt_config_slice(&config.full())
                }),
                core_memory: core_memory.clone(),
                skills: Arc::new(easyhub_core::run_host::prompt_rebuild::CatalogPromptSkills(mcp.catalog.clone())),
                user_cwd: easyhub_core_session::session::UserCwd::new(b.data_dir.clone(), b.tokens.interactive_io),
            }),
            skills: Arc::new(easyhub_core::run_host::mcp_seams::CatalogSkillsListed(mcp.catalog.clone())),
            tool_host: hub_surface_host.clone(),
            clock: clock_agent.clone(),
            threads: Arc::new(easyhub_core::run_host::compose_parts::LateThreads(late.clone())),
            messages: Arc::new(easyhub_core::run_host::compose_parts::LateThreads(late.clone())),
            live: Arc::new(easyhub_core::run_host::agent_inputs::LateLiveSessions(late.clone())),
            workflow: run_workflow_surface.clone(),
            config_revision: Arc::new({
                let config = config.clone();
                move || config.revision()
            }),
            surface_generation: surface_generation.clone(),
        })
        .map_err(ComposeError::SurfaceVariant)?, // fallible: a `git`/`task` tool without the Lead text is refused (`VariantError`)
    );
    // The one context world: the manual compaction and `thread/contextStatus` read it.
    let context_world = Arc::new(easyhub_core::run_host::context_world::LiveContextWorld {
        threads: Arc::new(easyhub_core::run_host::compose_parts::LateThreads(late.clone())),
        messages: Arc::new(easyhub_core::run_host::compose_parts::LateThreads(late.clone())),
        routes: routes.clone() as Arc<dyn easyhub_core_ports::ports::route::LiveRoute>,
        session: late_route_session.clone(), // a late cell: the adapter needs the directory, bound where `hop_sessions` builds it
        host: surface_host.clone(),
        // `MediaLowering` is the one meter and the image identities of a thread on a provider (compaction's own, `compaction_world.rs`).
        lowering: Arc::new({
            let (docs, reader, facts, route_traits) = (documents.clone(), attachments.clone(), attachment_facts.clone(), route_traits.clone());
            move |thread: &easyhub_core_api::ids::ThreadId, provider: &str| {
                let lowering = Arc::new(easyhub_core::run_host::media::MediaLowering::new(
                    thread.clone(),
                    docs.clone(),
                    reader.clone(),
                    facts.clone(),
                    route_traits.no_documents(provider),
                    easyhub_protocol::ProviderId::from(provider),
                ));
                (
                    lowering.clone() as Arc<dyn easyhub_agent::compact::estimate::MediaMeter>,
                    lowering as Arc<dyn easyhub_agent::compact::pressure::ImageIdentities>,
                )
            }
        }),
    });
    // The route change of the session's route adapter and the fallback hop: context windows from the catalog, the cache policy of `autoClear` (read live),
    // the tool surface a new route rebuilds through the surface host. `prepare_tools` is Node's `_prepareResumeTools`.
    let route_facts_ai = Arc::new(easyhub_core::run_host::route_surface::AiRouteFacts {
        catalog: b.catalog.clone(),
        agent_window: {
            let agents = acp_agents.clone();
            Arc::new(move |provider: &str, model: &str| agents.preset_of_route(provider).and_then(|preset| agents.reported_window(preset, model)))
        },
        auto_clear: Arc::new({
            let config = config.clone();
            move || config.agent().get("autoClear").cloned().unwrap_or(serde_json::Value::Null)
        }),
        surface_host: hub_surface_host.clone(),
        clock: clock_agent.clone(),
        // wp-session-43/-46 (ResumeTools; AiRouteFacts.prepare_tools is then an Arc<dyn PrepareTools>): the same pool, MCP view and skill listing the surface host holds.
        prepare_tools: Arc::new(easyhub_core::run_host::resume_tools::ResumeTools {
            pool: tool_pool.clone(),
            mcp: session_mcp.clone(),
            skills: Arc::new(easyhub_core::run_host::mcp_seams::CatalogSkillsListed(mcp.catalog.clone())),
            policy: Arc::new(easyhub_core::run_host::rules::ConfigRulesPolicy), // run-host-44
        }),
        hidden_agent: Arc::new(|agent| agent.is_some_and(|a| easyhub_core_config::config::hidden_agents::hidden_agents().contains(a))),
        scopes: mcp.glue.clone(),              // a resumed thread takes (or opens) its MCP scope
        resumed_surface: surface_host.clone(), // `restoreResumedToolSurface`: the Lead surface host puts a resumed thread's deferred surface back
    });
    let route_facts: Arc<dyn easyhub_core::run_host::route_change::RouteFacts> = route_facts_ai.clone();
    let delegated = easyhub_core_session::session::delegated_host::DelegatedApprovalHost::new(); // also the hub below and `HostHandoffs`
    let handoff_hub = easyhub_core_session::session::runtime_hooks::HandoffQuestionsHub::new(delegated.clone()); // `SessionDeps.runtime_hooks`; the room approvals ask the same hub
    let late_agent_status = Arc::new(crate::late_session::LateAgentStatus::default()); // `SessionDeps.agent_status`, bound once the agent registry and the shell jobs exist
    let late_turn_admission = Arc::new(crate::late_session::LateTurnAdmission::default()); // `SessionDeps.turn_admission`, bound with the session workspaces
    let late_live_workspace = Arc::new(crate::late_session::LateLiveWorkspace::default()); // `SessionDeps.live_workspace`, bound with the session workspaces
    let late_room_members = Arc::new(easyhub_core::run_host::room_approvals::LateRoomMembers::default()); // `SessionDeps.room_members`: bound to the rooms below
    let late_live_rooms: Arc<std::sync::OnceLock<std::sync::Weak<easyhub_core_rooms::rooms::live::LiveRooms>>> = Arc::default();
    let route_change = Arc::new(easyhub_core::run_host::route_change::RunHostRouteChange::new(route_facts, clock_agent.clone()));
    // The manual compaction and the inheritance fit (composition values, built before the path: they need the compaction world and the hook bus).
    let host_compaction = Arc::new(
        easyhub_core::run_host::manual_compaction::HostManualCompaction::new(easyhub_core::run_host::manual_compaction::ManualParts {
            world: context_world.clone(),
            threads: Arc::new(easyhub_core::run_host::compose_parts::LateThreads(late.clone())),
            config: config_seams.clone(),
            compactors: compactors.clone(),
            directory: late.clone(),
            hooks: Arc::new(easyhub_core::run_host::compact_hooks::BusCompactHooks::new(hook_bus.clone(), {
                // `session.cwd` and `hookCommonPayload` of the loaded session (`common_of_header`); a session that is not loaded runs hooks in the startup folder with Node's defaults.
                let (late, startup_cwd) = (late.clone(), startup_cwd.clone());
                Arc::new(move |thread: &easyhub_core_api::ids::ThreadId| match late.live_header(thread.as_str()) {
                    Some(header) => (
                        header.get("cwd").and_then(|v| v.as_str()).filter(|c| !c.is_empty()).map_or_else(|| startup_cwd.clone(), std::path::PathBuf::from),
                        easyhub_core::run_host::compose_parts::common_of_header(&header),
                    ),
                    None => (startup_cwd.clone(), easyhub_mcp::hook_bus::HookCommon { permission_mode: Some("default".to_owned()), ..Default::default() }),
                })
            })),
            gauge: gauge.clone(),
            clock: clock_agent.clone(),
            recover: {
                // `recoverAgentWorkers()` (`session-ops.mjs:28-31`): the dead-row settlement, the restart notices (unawaited) and the tag refresh, on a Work task, never inline.
                let (late, agent_registry, restart_sweeper) = (late.clone(), agent_registry.clone(), restart_sweeper.clone());
                Arc::new(move |thread: &easyhub_core_api::ids::ThreadId| {
                    let Some(directory) = late.directory() else { return };
                    let pid = easyhub_core_session::session::agent_registry::LiveSessions::header(&*directory, thread.as_str())
                        .and_then(|header| easyhub_agent::agent_tool::scope::positive_int(header.get("clientHostPid")))
                        .unwrap_or(u64::from(std::process::id()));
                    let (agent_registry, restart_sweeper) = (agent_registry.clone(), restart_sweeper.clone());
                    drop(easyhub_rt::spawn("agent-recover", easyhub_rt::TaskClass::Work, async move {
                        restart_sweeper.settle().await;
                        {
                            let restart_sweeper = restart_sweeper.clone();
                            drop(easyhub_rt::spawn("agent-restart-notify", easyhub_rt::TaskClass::Work, async move { restart_sweeper.notify().await }));
                        }
                        if let Err(error) = easyhub_agent::agent_tool::host::Registry::refresh_tags_from_sessions(
                            &*agent_registry,
                            true,
                            &easyhub_agent::agent_tool::scope::Scope { caller_session_id: None, host_pid: Some(pid) },
                        )
                        .await
                        {
                            tracing::warn!("[agent] the worker rows could not be read for the recovery's tag refresh: {error}");
                        }
                    }));
                })
            },
            io: easyhub_core_api::domain::tool::ToolIo {
                interactive: b.tokens.interactive_io,
                durability: b.tokens.durability_io,
                maintenance: b.tokens.maintenance_io,
            },
            data_dir: b.data_dir.clone(),
            blobs: store_blobs.clone(),
            reuses: reuses.clone(),
        })
        .with_warm_uses(warm_touches.clone()),
    ); // the cache warmer's record: the idle auto-clear measures idleness from the last use of the prompt cache, warms included
    // A thread that unloads or closes lets go of the media meters its compaction prepared and any pinned ext-host worker state.
    side_store.on_end({
        let compaction = host_compaction.clone();
        let ext_host = b.ext_host.clone();
        move |thread, end| {
            if matches!(
                end,
                easyhub_core_session::session::turn_ops::SideEnd::Detach
                    | easyhub_core_session::session::turn_ops::SideEnd::Tombstone
                    | easyhub_core_session::session::turn_ops::SideEnd::Unload
            ) {
                compaction.release_thread(thread);
                ext_host.release_thread(thread);
            }
        }
    });
    let manual_compaction: Arc<dyn easyhub_core_session::session::turn_ops::ManualCompaction> = host_compaction;
    let snapshot_source = side_wiring.next();
    let inheritance_fit: Arc<dyn easyhub_core_session::session::inheritance::InheritanceFit> =
        Arc::new(easyhub_core::run_host::inheritance_fit::HostInheritanceFit::process(
            b.catalog.clone(),
            config_seams.clone(),
            side_wiring.next(),
            compaction_world.clone(),
        ));
    // `onSessionTurnStart(store.clearReleased)`: a turn of any origin clears the owner's release mark and its parked flag in the worker index.
    let turn_starts: Arc<dyn easyhub_core_session::session::TurnStarts> = agent_registry.clone();
    // An idle worker's completion wake is its owner's agent task: the agent tool, assembled after the sessions, takes it.
    let late_worker_wakes = Arc::new(easyhub_core_session::session::LateWorkerWakes::default());
    // `writeStatuslineRoute` / `clearGatewaySessionRoute`: ONE value, cloned (a clone shares the write queue): the route hop and the session deletion.
    let gateway_routes = easyhub_core_session::session::gateway_routes::GatewaySessionRoutes::new(&b.data_dir, b.tokens.maintenance_io);
    let gateway_settle = gateway_routes.clone(); // the stop procedure's drain (`gatewaySessionRoutesSettled`)
    let liveness = easyhub_services::task_reports::runtime_state::RuntimeLiveness::new();
    // The `agentPool` section lists a child as working from this map: a turn that starts or ends re-lists it, so a running
    // agent stays listed for as long as it runs (the signals that wake it otherwise name no run's start or end).
    liveness.bind_working_changed({
        let changed = activity.changed();
        Arc::new(move || changed.notify_one())
    });
    // flip-ce-12 + batch i: the code-graph prewarm timer over the runtime's side, built before the session deps because `SessionDeps.code_graph_prewarm` holds it (the sessions' busy-state changes, first
    // visible output and cwd applications reach it: `prewarm_signals.rs`). Its busy probe reads the liveness map, which the composition makes first (`TurnPathParts.liveness`): no cycle through the path.
    let runtime_cwd = Arc::new(std::sync::Mutex::new(startup_cwd.to_string_lossy().into_owned()));
    let prewarm_world = Arc::new(crate::prewarm_world::DaemonPrewarmWorld {
        tool: code_graph.clone(),
        close_requested: close_requested.clone(),
        cancel: b.cancel.child_token(),
        liveness: liveness.clone(),
        directory: late.clone(),
        cwd: runtime_cwd,
        env: b.env.clone(),
    });
    let prewarm_lazy = prewarm_world.lazy();
    let code_graph_prewarm = easyhub_core::run_host::code_graph_prewarm::CodeGraphPrewarm::new(prewarm_world);
    // The catalog warm-up defers while a turn runs or a session is being created (the same probe) and is woken with the prewarm.
    b.catalog_warmup.bind_gates(Arc::new(crate::prewarm_world::DaemonWarmupGates {
        liveness: liveness.clone(),
        directory: late.clone(),
        close_requested: close_requested.clone(),
    }));
    model_warmup
        .bind(
            model_list.clone(),
            Arc::new(crate::prewarm_world::DaemonWarmupGates { liveness: liveness.clone(), directory: late.clone(), close_requested: close_requested.clone() }),
        )
        .map_err(|()| ComposeError::AlreadyBound("provider model warm-up"))?;
    provider_warmup
        .bind(
            provider_init,
            Arc::new(crate::prewarm_world::DaemonWarmupGates { liveness: liveness.clone(), directory: late.clone(), close_requested: close_requested.clone() }),
        )
        .map_err(|()| ComposeError::AlreadyBound("provider warm-up"))?;
    let warmup_schedulers = Arc::new(crate::prewarm_world::WarmupSchedulers {
        providers: provider_warmup.clone(),
        models: model_warmup.clone(),
        setup: setup_warmup.clone(),
        catalog: b.catalog_warmup.clone(),
        statusline: statusline_warmup.clone(),
    });
    let session_prewarm: Arc<dyn easyhub_core_session::session::prewarm_signals::CodeGraphPrewarmSignals> = Arc::new(crate::prewarm_world::WarmupSignals {
        prewarm: easyhub_core::run_host::code_graph_prewarm::SessionPrewarm { prewarm: code_graph_prewarm, lazy: prewarm_lazy },
        schedulers: warmup_schedulers.clone(),
        channel_admin: channel_admin.clone(),
    });
    // The deferred channel start parks on the same busy probe (`channel-start.mjs:50-56`) and is woken with the warm-ups.
    channel_admin.bind_busy({
        let (liveness, late) = (liveness.clone(), late.clone());
        Arc::new(move || crate::prewarm_world::busy_reason(&liveness, &late))
    });
    // The third wake source: a provider catalog refresh settling (failed or not) wakes every parked background warm-up
    // (`provider-readiness.mjs` `settle` -> `rt.wakeDeferredWarmups()`), the same wake the sessions' busy-state changes give.
    b.catalog.on_refresh_settled({
        let signals = session_prewarm.clone();
        Arc::new(move || signals.wake())
    });
    let gateway_usage = easyhub_core_session::session::gateway_usage::GatewayUsage::new(
        &b.data_dir,
        b.tokens.durability_io,
        clock.clone(),
        Arc::new(easyhub_ai::catalog::CatalogPricing(b.catalog.clone())),
        Arc::new(easyhub_core_session::session::gateway_usage::TokioScheduler),
    );
    // `agentDisplayName` over the agents' definitions (`mcp.agents` is this same Arc): the session tool's envelopes and a
    // sub-agent's approval card name who asks by it.
    let agent_names: Arc<dyn easyhub_core_session::session::delegation::AgentNames> =
        Arc::new(easyhub_core::run_host::tool_pool::session_send::DefinitionNames {
            definitions: agents.clone(),
            data_dir: b.data_dir.clone(),
            io: b.tokens.interactive_io,
        });
    let owed = Owed {
        approvals: run_gates.clone(),
        liveness: liveness.clone(),
        search_usage,
        reuses: reuses.clone(),
        // A session whose route names an ACP agent preset runs its turns in that agent, each begun by the turn path as every turn is.
        outside: Some(Arc::new(crate::acp_tools::AgentTurns {
            agents: acp_agents.clone(),
            now_ms: now_ms.clone(),
            blobs: blobs.clone(),
            interactive: b.tokens.interactive_io,
            media: Arc::new(easyhub_services::media::MediaStore::new(&b.data_dir, b.tokens.durability_io)),
            ledger: ledger_source.sink(),
            pricing: Arc::new(easyhub_ai::catalog::CatalogPricing(b.catalog.clone())),
        })),
        tokens: b.tokens,
        clock: clock_agent.clone(),
        paths: easyhub_store::paths::Paths { plugin_root: b.package_root.join("src"), data_dir: b.data_dir.clone() },
        effort_judge: b.models.effort_judge.clone(),
        side: side_wiring.requests(),
        next: side_wiring.next(),
        files: b.files.clone(),
        processes: b.process_manager.clone(),
        policy,
        connectors,
        agents: agents.clone(),
        hub: hub.clone(),
        blobs: store_blobs.clone(),
        mcp: Arc::new(easyhub_core::run_host::session_tools::HubMcp {
            hub: hub.clone(),
            scopes: {
                let config = config.clone();
                Arc::new(move || easyhub_mcp::scopes::ExtensionScopes::from_config(config.agent().get("extensionScopes").unwrap_or(&serde_json::Value::Null)))
            },
            connects: mcp.glue.clone(),
        }),
        skills: mcp.catalog.clone(),
        ext_pool: b.ext_host.clone(),
        hook_bus: hook_bus.clone(),
        config: config_seams.clone(),
        // `SessionDeps`, built once the run factory exists. Every field is a constructor read from the tree;
        // a `compile_error!` names the input that is not wired yet (all of them mine unless an owner is named).
        // wp-session-22: `auto_resume` is `quota_lane::auto_resume_enabled` (config `quotaAutoResume`, on unless `false`).
        // The resume timer takes this same closure, so the sessions and the timer read one switch.
        deps: Box::new({
            // `deps` is a `move` closure: it takes its own clones, so the composition below still holds every one of these.
            let (config, gateway_routes, exclusions, registry, worktree_maintenance, surface_host, worktrees, owned_shells, job_board, blobs) = (
                config.clone(),
                gateway_routes.clone(),
                exclusions.clone(),
                registry.clone(),
                worktree_maintenance.clone(),
                surface_host.clone(),
                worktrees.clone(),
                owned_shells.clone(),
                job_board.clone(),
                blobs.clone(),
            );
            let (late_agent_status, late_turn_admission, late_room_members, handoff_hub, activity, turn_review, computer_pool) = (
                late_agent_status.clone(),
                late_turn_admission.clone(),
                late_room_members.clone(),
                handoff_hub.clone(),
                activity.clone(),
                turn_review.clone(),
                computer_pool.clone(),
            );
            let late_new_route = late_new_route.clone();
            let late_live_workspace = late_live_workspace.clone();
            let late_draft_settings = late_draft_settings.clone();
            let (reuses, side_store, late_live_rooms, session_ext_host) = (reuses.clone(), side_store.clone(), late_live_rooms.clone(), b.ext_host.clone());
            let office_startup = crate::office_startup::OfficeStartup::new(handoff_hub.clone(), b.ext_host.clone(), b.data_dir.to_string_lossy().into_owned());
            let mcp_glue = mcp.glue.clone();
            // The sessions' lifecycle hooks (`SessionStart`, `UserPromptSubmit`, `Stop`, `StopFailure`, `SessionEnd`, `CwdChanged`) over the one bus; a moved folder reconciles the session's MCP scope.
            let lifecycle: Arc<dyn easyhub_core_session::session::lifecycle_hooks::LifecycleHooks> =
                Arc::new(easyhub_core::run_host::lifecycle_hooks::BusLifecycleHooks::new(hook_bus.clone(), startup_cwd.clone(), mcp_glue.clone()));
            let (session_routes, session_worker_turns, session_agents, session_saved_logins, session_delegated) =
                (routes.clone(), worker_turns.clone(), agent_registry.clone(), saved_login_turns.clone(), delegated.clone());
            let (early_todos, early_work) = (early.todos.clone(), early.work.clone());
            let (early_goals, mcp_catalog, memory_module, memory_search) = (early.goals.clone(), mcp.catalog.clone(), memory.module(), memory.search());
            // `SessionQuota::over_config(goals, config)` is exactly `{ goals, auto_resume: over_config }`; the closure is the one hoisted above.
            let quota = easyhub_core_session::session::quota_lane::SessionQuota {
                goals: easyhub_core_goal::goal::quota::GoalQuotaResume::new(
                    quota_store.clone(),
                    early_goals.clone(), /* batch-d: `early_rows` returns `Arc<GoalRuntime>` */
                ),
                auto_resume: auto_resume.clone(),
            };
            let session_surface = surface_generation.clone();
            let store_threads = store_threads.clone();
            let thread_deletions = thread_deletions.clone();
            let transcript_files = transcript_files.clone();
            let task_workspace: Arc<dyn easyhub_core_session::session::TaskWorkspace> = agents.clone();
            let agent_names = agent_names.clone();
            let new_place = late_new_place.clone();
            let gateway_usage = gateway_usage.clone();
            let _easyhub_home = easyhub_home.clone();
            let sensitive = sensitive.clone();
            // A turn's PDFs meet Node's intake limits before the message is accepted (`preparePromptSubmissionForProvider`).
            let prompt_intake: Arc<dyn easyhub_core_session::session::PromptIntake> = Arc::new(easyhub_core::run_host::prompt_intake::PdfPromptIntake {
                reader: attachments.clone(),
                docs: documents.clone(),
                native_pdf: {
                    let routes = route_traits.clone();
                    Arc::new(move |provider: &str| routes.native_pdf(provider))
                },
            });
            let live_workspace: Arc<dyn easyhub_core_session::session::worktree::LiveWorkspace> = late_live_workspace.clone();
            let context_status: Arc<dyn easyhub_core_session::session::thread_context::ContextStatusHost> =
                Arc::new(easyhub_core_session::session::thread_context::LiveContextStatus::new(context_world.clone()));
            let (data_dir, tokens, clock, features, route_change, quota, session_search) = (
                b.data_dir.clone(),
                b.tokens,
                clock.clone(),
                (
                    Arc::new(WaitTap::new(b.server_requests.clone(), notifier_input.clone(), b.sections.clone()))
                        as Arc<dyn easyhub_core_api::ServerRequestSink>,
                    built_remote.registry.clone(),
                ),
                route_change.clone(),
                quota,
                session_search.clone(),
            );
            // The lifecycle's hold on turn starts (LR §5.1 step 1), through the late cell: `serving::attach` keeps it at the bound lifecycle's.
            let start_hold = late_lifecycle.start_hold();
            // A busy session is running work of the lifecycle (Node's `busySessions`), through the same cell.
            let core_work: Arc<dyn easyhub_core_session::session::CoreWork> = late_lifecycle.clone();
            let worker_wakes: Arc<dyn easyhub_core_session::session::WorkerWakes> = late_worker_wakes.clone();
            let archive = archive_states.clone();
            let read_state = read_state.clone();
            let agents = agents.clone();
            // A warm of a session that is not loaded leaves its book's evidence in the warmer's touch file, which the next load reads.
            let kept_books = warm_touches.clone();
            let acp_processes: Arc<dyn easyhub_core_session::session::purge::SessionAgentProcesses> =
                Arc::new(crate::acp_tools::SessionAgents { agents: acp_agents.clone(), config: config.clone() });
            let forget_shell_strip = crate::exec::forget_thread_for(&b.exec);
            move |runs| easyhub_core_session::session::SessionDeps {
                archive: archive.clone(),
                completion_holders: Arc::default(),
                store: store_threads,
                cache_tail: Arc::new(easyhub_ai::cache_tail::Books::kept_in(kept_books)),
                codec: Arc::new(easyhub_core_session::session::StoreCodec),
                transcript: Arc::new(easyhub_core_session::session::transcript::RecordTranscript::new()),
                prompts: Arc::new(easyhub_core_session::session::FilePromptHistory::new(&data_dir)),
                runs,
                surfaces: Arc::new(easyhub_core_session::session::HeaderToolSurfaces::new(exclusions.clone())), // the same exclusions the tool pool's catalog takes
                wakes: b.wakes.clone(),                                                                         // `Exec.wakes`
                search: session_search,
                memory: Arc::new(easyhub_core_session::session::MemoryCloseIngest::new((!skip_memory).then(|| memory_module.clone()), sensitive.clone())),
                transcripts: Some(transcript_files.clone()),
                sensitive: sensitive_marks.clone(),
                user_cwd: easyhub_core_session::session::UserCwd::new(data_dir.to_path_buf(), tokens.interactive_io),
                // Over the ONE `blobs`: the session's attachments share its layout.
                attachments: easyhub_core_session::session::user_facts::AttachmentStore(blobs),
                session_grants: session_grants.clone(),
                staged_originals: Arc::new(easyhub_core_session::session::staged_originals::StagedOriginals::new(&data_dir)),
                prompt_intake,
                feeds: Arc::new(easyhub_core_session::session::CoreThreadFeeds::new(&Default::default(), tokens.cpu_interactive)),
                server_requests: features.0,
                approval_ids,
                devices: Arc::new(easyhub_core_base::approvals::devices::RegistryDevices::new(features.1)),
                clock: clock.clone(),
                turn_starts: turn_starts.clone(),
                worker_wakes: worker_wakes.clone(),
                start_hold,
                core_work,
                turn_review: turn_review.clone(),
                side: side_wiring.questions(),
                compaction: manual_compaction,
                inherit: inheritance_fit,
                route_change,
                deletion: Arc::new(easyhub_core_session::session::purge::SessionDeletion {
                    deleted: thread_deletions.clone(),
                    search: Some(memory_search.clone()),
                    worktrees: worktree_maintenance.clone(),
                    board: job_board.clone(),
                    gateway_routes: gateway_routes.clone(),
                    shells: owned_shells.clone(),
                    tool_events: Arc::new(easyhub_core_session::session::tool_events::ToolEventsLog::new(&data_dir, tokens.maintenance_io, clock.clone())),
                    mcp_scopes: mcp_glue.clone(), // a closed session's MCP scope goes with it
                    read_state: read_state.clone(),
                    agents: Some(Arc::new(RetiredAgentPurge(agents.clone()))),
                    agent_processes: Some(acp_processes), // a non-worker's ACP agent ends on unload/close/delete; a worker's ends on close, cleanup, park, or delete
                    releases: {
                        let (providers, worker_turns, agents, unloaded_routes, unloaded_goals, unloaded_rooms, unloaded_ext_host) = (
                            registry.clone(),
                            session_worker_turns.clone(),
                            session_agents.clone(),
                            session_routes.clone(),
                            early_goals.clone(),
                            late_live_rooms.clone(),
                            session_ext_host.clone(),
                        );
                        let (rested_reuses, rested_sides) = (reuses.clone(), side_store.clone());
                        let (routes, exclusions, logins, delegated, deleted_goals) =
                            (session_routes.clone(), exclusions.clone(), session_saved_logins.clone(), session_delegated.clone(), early_goals.clone());
                        let ended_providers = registry.clone();
                        let (ended_shell_strip, deleted_shell_strip) = (forget_shell_strip.clone(), forget_shell_strip.clone());
                        easyhub_core_session::session::purge::SessionReleases {
                            // The thread rested: drop its reusable read-text cache and cached last side-question request/response.
                            rested: vec![
                                Arc::new(move |id: &str| rested_reuses.release_rested(id)),
                                Arc::new(move |id: &str| rested_sides.release_rested(&easyhub_core_api::ids::ThreadId::from(id))),
                            ],
                            // The runtime is gone: its parked provider sockets and chains (the session's HTTP pin and throttled conversation stay until it ends), the listener on its turns, its Lead's view of its agents, its idle goal slot, idle room recent rows, and any pinned ext-host worker state.
                            unloaded: vec![
                                Arc::new(move |id: &str| providers.release_unloaded_session(id)),
                                Arc::new(move |id: &str| worker_turns.forget(id)),
                                Arc::new(move |id: &str| agents.forget_scope(id)),
                                Arc::new(move |id: &str| unloaded_routes.release_unloaded(&easyhub_core_api::ids::ThreadId::from(id))),
                                Arc::new(move |id: &str| unloaded_goals.release_unloaded(id)),
                                Arc::new(move |id: &str| {
                                    if let Some(rooms) = unloaded_rooms.get().and_then(std::sync::Weak::upgrade) {
                                        rooms.release_session(id);
                                    }
                                }),
                                Arc::new(move |id: &str| unloaded_ext_host.release_thread(&easyhub_core_api::ids::ThreadId::from(id))),
                            ],
                            // The session is over: what only the session itself owned, its HTTP pin and throttled conversation included.
                            ended: vec![
                                Arc::new(move |id: &str| ended_providers.release_session(id)),
                                Arc::new(move |id: &str| routes.forget(&easyhub_core_api::ids::ThreadId::from(id))),
                                Arc::new(move |id: &str| exclusions.forget(&easyhub_core_api::ids::ThreadId::from(id))),
                                Arc::new(move |id: &str| delegated.session_ended(id)),
                                ended_shell_strip,
                            ],
                            deleted: vec![
                                Arc::new(move |id: &str| logins.session_deleted(&easyhub_core_api::ids::ThreadId::from(id))),
                                Arc::new(move |id: &str| deleted_goals.forget_session(id)),
                                deleted_shell_strip,
                            ],
                        }
                    },
                }),
                purge,
                // A Goal record written before the todo list still carries its tasks: the session's list adopts them (`goal-facade-api.mjs` `adoptLegacyTasks`).
                goals: Arc::new(easyhub_core::run_host::legacy_goal_todos::AdoptingGoals::new(early_goals.clone(), early_todos.clone())),
                todos: early_todos.clone(),
                work: early_work.clone(),
                quota,
                agent_signals: activity.clone(),
                agent_names,
                warm: Arc::new(easyhub_core::run_host::warm_ports::WarmedTurns::new(warmer.clone())), // flip-channel-router-2: the turn-start warmer note (`ask-session.mjs:198-201,313`); the one `Arc<Warmer>`
                notices: Arc::new(easyhub_core::run_host::desktop_notices::SessionDesktopNotices(desktop_notices.clone())), // flip-gaps-ai-3
                titles: Some(session_titles),
                settings_changed: {
                    let config = config.clone();
                    Arc::new(move |scope: &str| config.announce(easyhub_core_config::config::SETTINGS_CHANGED, serde_json::json!({ "scope": scope })))
                },
                surface: session_surface.clone(),
                builtin_skills: Arc::new(CatalogBuiltinSkills(mcp_catalog.clone())), // turn-failure-4: the built-in skill names of the catalog the pool's Skill tool reads
                shell_strips,
                lifecycle,
                code_graph_prewarm: session_prewarm.clone(), // batch i: the sessions' busy-state, first-visible and cwd events reach the one timer
                agent_status: late_agent_status.clone(),
                live_workspace: live_workspace.clone(),
                context_status: context_status.clone(), // the load's status pass fills the display fields from the one context world
                turn_admission: late_turn_admission.clone(),
                runtime_hooks: Arc::new(SavedLoginRuntimeHooks { inner: office_startup, clock: saved_login_turns.clone() }),
                resumed_tools: route_facts_ai.clone(), // `AiRouteFacts` is the `ResumedTools` too
                room_members: late_room_members.clone(),
                new_tools: surface_host.clone(), // `thread/start` composes its tools and prompt through it (flip-surface-2, -6)
                new_tasks: easyhub_core_session::session::new_task::NewTaskReceipts::new(&data_dir.join("userdata"), tokens.durability_io), // the receipts of `thread/start` new tasks (<data>/userdata/new-task-receipts)
                new_place,      // the registered Projects (`thread/fork`) and the draft's worktree step (`thread/start`); bound with the workspaces
                task_workspace, // `thread/start` of `kind: task` begins in it (Node `taskWorkspace()`, `AgentDefinitions::task_workspace`)
                empty_surface: surface_host.clone(), // `thread/clear` with `rebuildPrompt` rebuilds the emptied thread's surface and prompt through it
                new_route: late_new_route.clone(), // `thread/start` settles its route first (the draft's pick, else the default) and seats it once created
                draft_settings: late_draft_settings.clone(), // the new task's draft workflow and mode, through `thread/setWorkflow` / `thread/setOrchestrationMode` (bound below)
                snapshots: Arc::new(crate::compose_browser_engine::EngineTurnSnapshots::new(
                    Arc::new(easyhub_core_session::session::secret_input::SettlingSavedLogins::new(
                        {
                            let worktree_snapshots: Arc<dyn easyhub_core_session::session::turn_snapshots::TurnSnapshots> = Arc::new(
                                easyhub_core_session::session::turn_snapshots::WorktreeTurnSnapshots::new(snapshot_cleanups.clone(), worktrees.clone()),
                            );
                            match &computer_pool {
                                Some(pool) => Arc::new(easyhub_core::run_host::native_tools::SettlingSnapshots::new(worktree_snapshots, pool.clone())),
                                None => worktree_snapshots,
                            }
                        },
                        saved_login_turns.clone(),
                    )),
                    engine.clone(),
                )), // wp-session-30; `directory.shutdown()` ends with `snapshots.dispose()`
                lanes: easyhub_core_session::session::SessionLanes { cpu: tokens.cpu_interactive, io: tokens.interactive_io, durability: tokens.durability_io },
                limits: Default::default(),
                gateway_usage,
            }
        }),
        compactors: compactors.clone(), // run-host-33
        hop_sessions: {
            let (config, bots, gauge, clock, route_change, gateway_routes, late_route_session) =
                (config.clone(), ready.bots.clone(), gauge.clone(), clock.clone(), route_change.clone(), gateway_routes.clone(), late_route_session.clone());
            Box::new(move |directory| {
                let adapter = Arc::new(easyhub_core_session::session::route_session::SessionRouteAdapter::new(
                    directory.clone(),
                    Arc::new(easyhub_core_session::session::thread_state::SessionThreads::new(directory.clone())),
                    route_change,
                    Arc::new(gateway_routes),
                    gauge,
                    Arc::new(easyhub_core::run_host::route_config::ConfigRouteConfig::new(config, bots)),
                    clock,
                ));
                // A fresh cell bound once, by the one call of this closure.
                late_route_session.bind(adapter.clone()).expect("the route session cell is bound once, by the directory build");
                Arc::new(easyhub_core_session::session::route_session::SessionHops::new(adapter))
            })
        },
        directory: late.clone(),
        tool_pool,
        shells: Some(b.shell_control.clone()),
        unattended: unattended.clone(),
        exclusions: exclusions.clone(),
    };
    let route_bots = ready.bots.clone(); // read again after the path (route positions); `ready` moves into the parts
    let notification_goals = early.goals.clone();
    let path = TurnPath::new(turn_path_parts(&process, provider_facts.clone(), early, ready, owed)).map_err(ComposeError::TurnPath)?;
    let directory = path.directory.clone();
    // Every tool gate of the runtime refuses a call to a tool a setting switched off, as the settings stand at that call (a turn already running included).
    path.gate_env.bind_feature_gates(run_workflow_surface.clone());
    late.bind(&directory);
    // The producer of this PC's own session notifications (a turn that finished or failed, an approval or a question that waits, a blocked goal): it decides
    // WHEN and hands each event to the notification engine, which decides who hears it (the host toast, the relay push of each paired device).
    let mut session_notifier = crate::domain_seams::notify_producer::SessionNotifier::start(crate::domain_seams::notify_producer::ProducerEnv {
        engine: notify_engine.clone(),
        audience: audience.clone(),
        host: b.host.clone(),
        push: push_sink.clone(),
        answers: Arc::new(crate::domain_seams::notify_sources::DirectoryFinalAnswers::new(directory.clone())),
        names: agent_names.clone(),
        owners: Arc::new(crate::domain_seams::notify_sources::HeldRunOwners(held_home.clone())),
        texts: Arc::new(crate::domain_seams::notify_sources::CatalogProducerTexts(crate::compose_connections::UiLanguage::over_sections(b.sections.clone()))),
        enabled: Arc::new({
            let closing = close_requested.clone();
            move || !closing.is_cancelled()
        }),
        now_ms: now_ms.clone(),
        log: b.log.line_log(),
    });
    session_notifier.follow_goals(notification_goals);
    notifier_input.set(session_notifier.input()).map_err(|_| ComposeError::AlreadyBound("session notifier input"))?;
    // A config reload or a settings save moves the loaded sessions onto the saved compaction (`adoptFullConfig` -> `syncSessionCompaction`); the daemon's config is never injected.
    drop(easyhub_rt::spawn(
        "compaction-follow",
        easyhub_rt::TaskClass::Work,
        easyhub_core::run_host::compaction_follow::follow(config.clone(), false, Arc::new(LateThreads(late.clone())), {
            let directory = directory.clone();
            Arc::new(move || directory.loaded_ids())
        }),
    ));
    // The idle-time maintenance schedule (Node `startDaemonMaintenance`, daemon.mjs:938-980): one idle probe, the hourly `worktree-cleanup` task, a 60 s tick.
    // Idle = no loaded session has a turn running or a stage still owning provider/tool work (`IN_FLIGHT_STAGES`, runtime-state.mjs:13: connecting,
    // requesting, streaming, tool_running, cancelling). `WorktreeMaintenance::start` also spawns the startup reconcile off the boot path (daemon.mjs:1001-1015) and
    // registers `worktree-cleanup` with `interval 60 * 60_000`, `initialDelay 3 * 60_000` (daemon.mjs:972-976; worktree_maintenance.rs CLEANUP_INTERVAL /
    // CLEANUP_INITIAL_DELAY). The tick is `DEFAULT_TICK` = 60_000 ms (maintenance-schedule.mjs:19). Both lines log to the daemon log.
    let maintenance_schedule = easyhub_core_base::maintenance::MaintenanceSchedule::new();
    {
        use futures::FutureExt;
        let late = late.clone();
        maintenance_schedule.register_idle_probe(Arc::new(move || {
            let late = late.clone();
            async move {
                const IN_FLIGHT_STAGES: [&str; 5] = ["connecting", "requesting", "streaming", "tool_running", "cancelling"];
                use easyhub_core_session::session::agent_registry::LiveSessions;
                // Unbound must never read as idle (cleanup would run with no live-session view): `verify_bound` makes it unreachable.
                let directory = late.directory().expect("session directory bound (compose::verify_bound)");
                !LiveSessions::loaded(&*directory).into_iter().any(|id| {
                    let stage = LiveSessions::runtime_stage(&*directory, &id).unwrap_or_default();
                    LiveSessions::running(&*directory, &id) || IN_FLIGHT_STAGES.contains(&stage.as_str())
                })
            }
            .boxed()
        }));
    }
    let worktree_task = worktree_maintenance.start(&maintenance_schedule, &now_ms, b.log.line_log(), worktree_stop.clone());
    let maintenance_loop = maintenance_schedule.start(easyhub_core_base::maintenance::DEFAULT_TICK, now_ms.clone(), maintenance_stop.clone());
    // The ReadState 30-day sweep (Node `sweepStaleSnapshotScopes`), once at start, best effort, a maintenance-lane job (hang-lanes-143); not on the readiness path.
    {
        let (persist, lane) = (snapshot_persist.clone(), b.tokens.maintenance_io);
        easyhub_rt::spawn("read-snapshot-sweep", easyhub_rt::TaskClass::Work, async move { persist.sweep_stale(lane, easyhub_rt::wall_clock!()).await });
    }
    // The eight inputs of `AgentHomeDelivery::new` (flip-home): one `LiveSurface` for the heartbeat tick, the doctor and the delivery; one delegated-approval host.
    let live_surface = easyhub_core::run_host::heartbeat_parts::DirectoryLiveSurface::new(directory.clone());
    let live_slot = easyhub_services::bots::delivery::env::LiveSlot::new();
    live_slot.set(Some(live_surface.clone()));
    let scheduler_clock: Arc<dyn easyhub_services::scheduler::Clock> = Arc::new(easyhub_services::scheduler::SystemClock);
    let routine_queue = Arc::new(easyhub_services::bots::delivery::queue::RoutineResultQueue::new(
        easyhub_services::bots::state_json::StateJson::new(b.data_dir.join("routine-results.json"), b.tokens.durability_io),
        easyhub_services::bots::delivery::queue::HOME_QUEUE_LIMIT,
        easyhub_services::bots::delivery::queue::QUEUE_CAPS,
        scheduler_clock.clone(),
        easyhub_core_session::session::delegated_host::HostHandoffs::new(delegated.clone()),
    ));
    // Node's `agentRoomHost()` registry: the delivery asks it on every relay, and it refuses with Node's text while no host is registered. The rooms stack below
    // registers its `MemberRelay` once the rooms are recovered, and `Real::runtime_stop_steps` unregisters it (the desktop service's dispose in Node).
    let room_hosts = Arc::new(easyhub_core_rooms::rooms::room_hosts::RoomHostRegistry::default());
    let home_delivery = easyhub_services::bots::delivery::home::AgentHomeDelivery::new(easyhub_services::bots::delivery::home::HomeDeliveryDeps {
        threads: Arc::new(easyhub_core_session::session::home_threads::DirectoryHomeThreads::new(directory.clone())),
        directory: Arc::new(easyhub_core::run_host::home_directory::DefinitionsDirectory::new(agents.clone())),
        live: live_slot.clone(),
        room_relay: room_hosts.clone(),
        queue: routine_queue,
        clock: scheduler_clock,
        retry: Arc::new(easyhub_services::bots::delivery::env::SleepRetry),
        config: easyhub_services::bots::delivery::env::DeliveryConfig::node(),
    });
    home_delivery.redact_with(sensitive.clone());
    held_home.bind_delivery(home_delivery.clone()).map_err(|_| ComposeError::AlreadyBound("held home delivery"))?;
    bot_world.bind(home_delivery.clone()).map_err(|_| ComposeError::AlreadyBound("bot world delivery"))?;
    b.thread_gates.bind(directory.thread_ops()).map_err(|_| ComposeError::AlreadyBound("thread op gates"))?; // `thread_ops()` is called exactly once, here
    let routine_evidence = Arc::new(easyhub_services::bots::StoreRoutineRecords::new(schedules.clone(), webhooks.clone()));
    agent_evidence
        .bind(Arc::new(easyhub_core_session::session::agent_evidence::SessionAgentEvidence::new(directory.clone(), routine_evidence.clone())))
        .map_err(|_| ComposeError::AlreadyBound("agent evidence"))?;
    // Node ran `migrateAgentKindMarkers` then `migrateBotStore` at the agent editor's first use: the stamp reads the home threads' greeting
    // through the evidence bound above.
    {
        let guard = easyhub_core_config::user_data::UserData::process();
        let data = b.data_dir.clone();
        let legacy = b.cutover.as_ref().filter(|cutover| !cutover.legacy_homes.is_empty());
        let evidence = easyhub_core_session::session::agent_evidence::SessionAgentEvidence::new(directory.clone(), routine_evidence);
        let evidence = if let Some(cutover) = legacy { evidence.with_legacy_homes(cutover.legacy_homes.clone()) } else { evidence };
        boot.boot_mark("before-agent-store-migrate");
        let backup = Arc::new(move |lane: &easyhub_rt::InLane<easyhub_rt::DurabilityIo>, reason: &str| {
            if let Err(error) = guard.backup_user_data(lane, &data, reason, &easyhub_core_config::user_data::BOT_SPLIT_BACKUP_DIRS) {
                tracing::warn!("[user-data-backup] {reason}: {error:?}");
            }
        });
        // The evidence is the context of each agent's home thread, read through the index: a home session owed its rows
        // answers once its repair ends, and the start does not wait with it. Outside a cutover (whose home conversion
        // needs the outcome) the migrations then run behind the serving core, so a first request may be served before
        // them; a failure is retried at the next start either way.
        if legacy.is_none() && catalog_index.owes_projection() {
            let (agents, log) = (agents.clone(), b.log.clone());
            drop(easyhub_rt::spawn("agent-store-migrate", easyhub_rt::TaskClass::Work, async move {
                let outcome = agents.migrate_agent_store(&evidence, backup).await;
                log.boot_mark("agent-store-migrated");
                if let Err(error) = outcome {
                    tracing::warn!("[bot-split] the agent store migrations did not run: {error}");
                }
            }));
        } else {
            let outcome = agents.migrate_agent_store(&evidence, backup).await;
            boot.boot_mark("agent-store-migrated");
            match outcome {
                Ok((kinds, split)) if legacy.is_some() && (kinds.failed || split.failed || split.busy) => {
                    return Err(ComposeError::BotCutover("the agent store migration did not finish; retry startup before converting home histories".into()));
                }
                Err(error) if legacy.is_some() => return Err(ComposeError::BotCutover(error.to_string())),
                Err(error) => tracing::warn!("[bot-split] the agent store migrations did not run: {error}"),
                Ok(_) => {}
            }
        }
    }
    let switches = Arc::new(easyhub_core_session::session::thread_switches::SessionSwitchAdapter::new(directory.clone(), run_workflow_surface.clone()));
    session_facts
        .bind(Arc::new(easyhub_core_session::session::setup_facts::SessionSetupFacts::new(directory.clone(), switches.clone(), b.data_dir.clone())))
        .map_err(|_| ComposeError::AlreadyBound("session facts"))?;
    // The quota resume timer, plain build order after the directory. `start()` is Node's `startQuotaResume` boot step (daemon.mjs:1132); `stop()` runs on the
    // session-service stop path, before the store's token is cancelled. Kept in `Real`: a block-local one was dropped at the end of its block.
    let quota_usage: Arc<dyn easyhub_core_session::session::quota_resume_host::QuotaUsage> =
        Arc::new(easyhub_core::run_host::quota_usage::ProviderQuotaUsable::new(
            process.env.clone(),
            Arc::new(easyhub_core::run_host::quota_channel::HostQuotaChannel::new(b.host.clone())),
            Arc::new(easyhub_core::run_host::quota_usage::UsageReadings { store: account_store.clone(), usage: oauth_usage.clone() }),
            now_ms.clone(),
        ));
    let resume_timer = Arc::new(easyhub_core_session::session::quota_resume_scheduler::QuotaResumeScheduler::new(
        quota_store.clone(),
        Arc::new(easyhub_core_session::session::quota_resume_host::SessionResumeHost::new(directory.clone(), quota_usage)),
        Arc::new(easyhub_core_session::session::quota_resume_scheduler::SystemResumeClock),
        auto_resume.clone(), // the one switch
        b.log.line_log(),    // `ResumeLog`
    ));
    let goal_recovery = Arc::new(easyhub_core_session::session::goal_recovery_host::SessionGoalRecovery::new(
        directory.clone(),
        easyhub_core_goal::goal::recovery::StoredGoals::new(b.data_dir.to_string_lossy().into_owned(), b.tokens.durability_io),
        b.log.line_log(),
    ));
    late_setup_ui
        .bind(Arc::new(easyhub_core_session::session::setup_ui::SessionSetupUi::new(directory.clone(), Arc::new(OutgoingWindows(b.outgoing.clone())))))
        .map_err(|_| ComposeError::AlreadyBound("setup ui"))?;
    b.outgoing.set_window_hook(Arc::new(SetupWindowHook(pre.setup_requests.clone()))).map_err(|_| ComposeError::AlreadyBound("window hook"))?;
    warmup_schedulers.schedule_provider_warmup(); // the boot's scheduleProviderWarmup() (session.mjs:121)
    warmup_schedulers.schedule_provider_model_warmup(); // the boot's scheduleProviderModelWarmup() (session.mjs:122): after the model list, the gates and the wakes exist
    // The boot's scheduleAutomationAutostart() (session.mjs:126) without its 1.5 s timer: the compose has finished, so probe once and start enabled automation now.
    channel_admin.schedule_automation_autostart();
    warmup_schedulers.schedule_provider_setup_warmup(None); // the boot's scheduleProviderSetupWarmup() (session.mjs:123), default 300 ms
    warmup_schedulers.schedule_model_catalog_warmup(&|name| std::env::var(name).ok()); // the boot's scheduleModelCatalogWarmup() (session.mjs:124)
    // The pool's directory-side cells (true cycles, bound once, in `verify_bound`): the dispatcher is built from the very values the turn's own gate takes (`policy`, `connectors`, the resolver, `HostGateEnv`, the bus dispatch).
    late_dispatcher
        .bind(Arc::new(
            easyhub_core::run_host::tool_pool::dispatcher::PipelineDispatcher::new(
                directory.clone(),
                dispatch_policy,
                dispatch_connectors,
                ready_resolver,
                path.gate_env.clone(), // the turn's own env, so the bridge's gate reads the same live settings gates
                Arc::new(easyhub_core::run_host::mcp_seams::BusPostToolDispatch::new(hook_bus.clone(), compose_parts::hook_common(late.clone()))),
            )
            .with_mcp(path.turn_settings.clone()),
        ))
        .map_err(|_| ComposeError::AlreadyBound("tool dispatcher"))?;
    // An ACP agent is listed its session's tool surface; a call of one runs in the turn that made it (the `acpAgents` feature, phase 2).
    let handed_tools =
        Arc::new(crate::acp_tools::AgentSessionTools(easyhub_core::run_host::assemble::handed_tools::HandedTools::new(acp_next), call_board.clone()));
    (
        _sections,
        reap,
        workers,
        agent_registry,
        worker_rows_held,
        restart_sweeper,
        owned_shells,
        archive_retention,
        worker_turns,
        transcript_files,
        summaries,
        route_traits,
        compaction_world,
        config_seams,
        late_route_session,
        late_new_route,
        late_new_place,
        late_draft_settings,
        late_pending_route,
        core_memory,
        prompt_io,
        startup_probes,
        startup_observed,
        prompt_facts,
        run_workflow_surface,
        session_mcp,
        hub_surface_host,
        skill_arm,
        compactors,
        surface_host,
        context_world,
        delegated,
        handoff_hub,
        late_agent_status,
        late_turn_admission,
        late_live_workspace,
        late_room_members,
        late_live_rooms,
        route_change,
        snapshot_source,
        late_worker_wakes,
        gateway_routes,
        gateway_settle,
        liveness,
        prewarm_lazy,
        warmup_schedulers,
        gateway_usage,
        agent_names,
        route_bots,
        path,
        directory,
        session_notifier,
        maintenance_schedule,
        worktree_task,
        maintenance_loop,
        live_surface,
        live_slot,
        room_hosts,
        home_delivery,
        switches,
        resume_timer,
        goal_recovery,
        handed_tools,
    )
}

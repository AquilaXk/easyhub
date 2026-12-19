{
    acp_agents.bind_tools(handed_tools);
    late_catalog
        .bind(Arc::new({
            let threads = Arc::new(LateThreads(late.clone()));
            easyhub_core::run_host::session_catalog::SessionCatalog::new(
                directory.clone(),
                threads.clone(),
                threads,
                exclusions.clone(),
                hub_surface_host.clone(),
                clock_agent.clone(),
            )
            .with_refresh(path.turn_settings.clone())
            .with_status(Arc::new(crate::compose_domains::ServiceMcpStatus(pre.late.clone())))
        }))
        .map_err(|_| ComposeError::AlreadyBound("session catalog"))?;
    late_skills
        .bind(Arc::new(easyhub_mcp::skill_port::CatalogSkillPort::new(
            mcp.catalog.clone(),
            skill_arm,
            Arc::new(easyhub_core::run_host::skill_session::ThreadTranscript::new(Arc::new(LateThreads(late.clone())))),
        )))
        .map_err(|_| ComposeError::AlreadyBound("skill port"))?;
    late_reactions
        .bind(Arc::new(easyhub_core::run_host::session_reactions::SessionReactions::new(directory.clone(), path.reaction_targets.clone())))
        .map_err(|_| ComposeError::AlreadyBound("reactions"))?;
    // `late_agent_port.bind(assembled.port())` belongs right after `assemble(AgentParts{..})` (flip-agent-worlds-15), below.
    // flip-surface-11: every turn start reconciles through the late `TurnSettings`; an unbound cell is a typed failure and is in `verify_bound` below.
    // Node's turn preparation applies the route pick held for the turn (`applyPendingRoute`) before it reconciles the settings.
    // The workflow and mode choices a thread made while its last turn ran apply from the next one (`applyPendingSessionSwitches`), after the held route pick and before the settings reconcile.
    let session_switches = Arc::new(easyhub_core_session::session::thread_switches::SessionSwitchAdapter::new(directory.clone(), run_workflow_surface.clone()));
    path.turn_settings
        .bind(Arc::new(easyhub_core::run_host::route_start::TurnStart {
            route: late_pending_route.clone(),
            switches: session_switches.clone(),
            settings: surface_host.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("turn settings"))?;
    // The tool status the `tools/*` service and the MCP surface read (flip-ce-2): `preview` is async/fallible and `mode` takes the thread's header, no wiring change.
    tool_surface
        .bind(Arc::new(
            easyhub_core_ports::ports::tools_status::SessionToolStatus::new(
                Arc::new(easyhub_core_session::session::thread_state::SessionThreads::new(directory.clone())),
                surface_host.clone(),
            )
            // `tools/toolsStatus` with `snapshot`: the provider request the thread's next send would carry.
            .with_snapshots(snapshot_source),
        ))
        .map_err(|_| ComposeError::AlreadyBound("tool surface"))?;
    // flip-gaps-agent, after the directory: the session-close seams, the `cycle1-agent` dispatch (and with it the memory cycles' late LLM), the route positions.
    let runtime_release = Arc::new(easyhub_core_session::session::runtime_release::ThreadRuntimeRelease::new(
        read_state.clone(),
        liveness.clone(),
        worktrees.clone(),
        worktree_stop.clone(),
    ));
    let sensitive_scopes = {
        let folders = [home.clone(), easyhub_home.clone(), b.data_dir.clone()];
        easyhub_workspace::lanes::run_in(b.tokens.interactive_io, &tokio_util::sync::CancellationToken::new(), move |lane| {
            easyhub_services::task_reports::collect::sensitive_scopes(lane, &folders)
        })
        .await
        .map_err(|error| ComposeError::Config(error.to_string()))?
    };
    let session_turns = Arc::new(
        easyhub_core_session::session::agent_registry::flow::SessionTurns::new(directory.clone(), runtime_release)
            .with_shells(b.shell_control.clone())
            .with_admission(agent_registry.clone())
            .with_mcp(mcp.glue.clone())
            .with_files(b.tokens.durability_io, sensitive_scopes.clone()),
    ); // flip-agent-worlds-8: without it a turn is not admission-checked (agent-turns.mjs:96,108,116)
    let session_close =
        Arc::new(easyhub_core_session::session::close::SessionClose::new(directory.clone(), registry.clone(), owned_shells.clone(), read_state.clone()));
    let agent_host = Arc::new(easyhub_core::run_host::agent_world::AgentHost::new(readiness.clone())); // kept concrete: `close()` at shutdown
    // The `stall_abort` rows of a stopped dispatch join the tool-failure log, the one buffer and file of this data directory.
    let stall_failures = Arc::clone(&agent_trace);
    let stall_log: easyhub_core::run_host::agent_world::StallLog = Arc::new(move |ctx| stall_failures.record_watchdog_abort(&ctx));
    let agent_world = Arc::new(easyhub_core::run_host::agent_world::AgentWorld::new(
        config.clone(),
        Arc::new(easyhub_core::run_host::agent_world::CatalogWindows(b.catalog.clone())),
        b.env.clone(),
        clock_agent.clone(),
        stall_log,
    ));
    // ONE admission, shared by agents (`Pool::Agent`) and foreground shells (`Pool::Shell`).
    let agent_admission = Arc::new(easyhub_core::run_host::admission::ResourceAdmission::new(
        easyhub_core::run_host::admission::Limits::from_env(std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get), &*b.env),
        clock_agent.clone(),
    ));
    b.exec.set_admission(agent_admission.clone());
    let dispatch_sessions = Arc::new(
        easyhub_core::run_host::dispatch_sessions::SessionDispatch::new(
            Arc::new(easyhub_core_session::session::dispatch_sessions::DispatchThreads::new(
                directory.clone(),
                session_turns.clone(),
                session_close.clone(),
                Some(b.shell_control.clone()),
            )),
            registry.clone(),
            Some(Arc::new(crate::acp_tools::AgentAdmission(acp_agents.clone()))),
            config.clone(),
        )
        .with_windows(Arc::new(easyhub_core::run_host::agent_world::CatalogWindows(b.catalog.clone()))),
    );
    let hidden_runner = Arc::new(easyhub_core::run_host::agent_dispatch::HiddenRoleRunner::new(agent_admission.clone(), dispatch_sessions, agent_world));
    let agent_dispatch = Arc::new(easyhub_core::run_host::agent_dispatch::InlineAgentDispatch::new(
        hidden_runner,
        agent_host.clone(),
        Arc::new(crate::memory_agent_watch::MemoryAgentWatch { lifecycle: late_lifecycle.clone() }),
    )); // flip-caller-2
    // Shutdown: `Real::session_shutdown_step` aborts the dispatch, then closes the host, before the directory shuts down.
    late_cycle_llm
        .bind(Arc::new(easyhub_core::run_host::cycle1_dispatch::Cycle1Dispatch::new(agent_dispatch.clone())))
        .map_err(|_| ComposeError::AlreadyBound("cycle llm"))?;
    // The owner teardown (flip-agent-worlds-11, replaces the -9 shutdown line): a process-exit stop closes each loaded owner's agents through `AgentSessions::teardown_owner`.
    let agent_sessions = Arc::new(easyhub_core_session::session::agent_registry::sessions::AgentSessions::new(
        directory.clone(),
        Arc::new(LateThreads(late.clone())),
        agent_registry.clone(),
        Arc::new(gateway_routes.clone()),
        clock.clone(),
        owned_shells.clone(),
        read_state.clone(),
    )); // `AgentParts.sessions` and the owner teardown
    directory
        .set_owner_teardown(Arc::new(easyhub_core_session::session::agent_registry::sessions::AgentOwnerTeardown {
            sessions: agent_sessions.clone(),
            board: job_board.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("owner teardown"))?;
    directory.set_row_writes(workers.clone()).map_err(|_| ComposeError::AlreadyBound("row writes"))?;
    directory
        .deps()
        .completion_holders
        .bind(Arc::new(easyhub_core_session::session::completion_holders::ProducerHolds {
            registry: agent_registry.clone(),
            board: job_board.clone(),
            shells: b.exec.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("completion holders"))?;
    // The idle release (`createIdleRelease`, agent-tool.mjs): an idle agent whose result was delivered is parked after 7 minutes.
    drop(easyhub_rt::spawn(
        "agent-idle-release",
        easyhub_rt::TaskClass::Work,
        easyhub_core_session::session::agent_registry::sessions::AgentSessions::keep_idle_release(Arc::downgrade(&agent_sessions), job_board.clone()),
    ));
    // Teardown's `closeOwnSession` (`teardown.mjs:258`): the stop closes each loaded session with the stop's reason, which bumps its generation (`lifecycle-barriers.mjs:272`).
    directory.set_exit_close(session_close.clone()).map_err(|_| ComposeError::AlreadyBound("exit close"))?;
    // `AgentParts.send_world` (flip-agent-send-1, -3): the agent tool's send path over the directory. The runtime facts, the blob sizes (a lane job over the blob store) and
    // the session clock are `flip-agent-send-3`'s three fields; the queue has no `pending` any more. `assemble(AgentParts{..})` (flip-agent-worlds) takes this value.
    let agent_send_world = Arc::new(easyhub_core::run_host::agent_send_world::AgentSendWorld {
        sessions: agent_registry.clone(),
        live: directory.clone(),
        runtime: directory.clone(),
        blob_sizes: Arc::new(easyhub_core::run_host::agent_send_world::StoreBlobSizes { blobs: blobs.clone(), io: b.tokens.interactive_io }),
        clock: clock.clone(),
        config: Arc::new(config.clone()),
        bots: route_bots.clone(),
        routes: chat_routes.clone(),
        queue: Arc::new(easyhub_core::run_host::agent_send_world::DirectoryQueue { directory: directory.clone() }),
        records: directory.clone(),
        runs: unattended.clone(),
        headers: Arc::new(easyhub_core::run_host::agent_send_world::ThreadHeaders(Arc::new(easyhub_core_session::session::thread_state::SessionThreads::new(
            directory.clone(),
        )))),
    });
    // The route positions: the `agents` status reader's third argument and the live-route facade's.
    let route_positions_impl = Arc::new(easyhub_core_session::session::route_setup::SessionRoutePositions::new(
        directory.clone(),
        route_bots.clone(),
        config_snapshot.clone(), // the one the run's hops read (`HopDeps.config`): the agent config
    ));
    route_positions.bind(route_positions_impl.clone()).map_err(|_| ComposeError::AlreadyBound("route positions"))?;
    live_route
        .bind(Arc::new(easyhub_core_session::session::route_setup::SessionLiveRoute::new(
            route_positions_impl,
            routes.clone() as Arc<dyn easyhub_core_ports::ports::route::LiveRoute>,
        )))
        .map_err(|_| ComposeError::AlreadyBound("live route"))?;
    // The routine sessions of the channel stack (`LateRoutineSessions`): `CoreRoutineSessions::new(directory, unattended, spawn_flow, attachment_files, delivery)`.
    // Daemon start (`settleAgentResults`, `daemon.mjs:1108`): dead-owner worker rows are settled here; their failure notices are
    // queued at the end of the composition (below `verify_bound`), awaited (Node's resolves once the notices are queued).
    // While the index projects sessions behind the serving core (a rebuild, or the repairs of a start: one session replayed
    // from its first frame held `ready` back by minutes), the settlement runs behind it too: its read of the stored worker
    // rows is answered by the index once every session that could hold one is projected (or with the failure of one that
    // was not), and the held rows open with the settlement's own result.
    if worker_rows_held {
        let (registry, directory, reap, clock, log) = (agent_registry.clone(), directory.clone(), reap.clone(), clock.clone(), b.log.clone());
        drop(easyhub_rt::spawn("agent-stale-rows-behind-index", easyhub_rt::TaskClass::Work, async move {
            let live = easyhub_core_session::session::agent_registry::restart::Liveness {
                probe: &crate::os_probe::OsProbe,
                own_pid: u64::from(std::process::id()),
                running: &|id| easyhub_core_session::session::agent_registry::LiveSessions::running(&*directory, id),
                reap: &*reap,
                now_ms: clock.now_ms(),
            };
            let settled = registry.recover_held_worker_rows(true, &live).await;
            log.boot_mark("catalog-index-worker-rows-settled");
            match settled {
                Ok(_) => tracing::info!("[agent] worker rows settled once the index held them"),
                // Every reader of the worker rows (the pool, a spawn's tag, the status) reports this failure from here on.
                Err(error) => {
                    tracing::warn!("[agent] restart settlement behind the index's projection failed; the worker rows answer with its failure: {error}")
                }
            }
        }));
    } else {
        let live = easyhub_core_session::session::agent_registry::restart::Liveness {
            probe: &crate::os_probe::OsProbe,
            own_pid: u64::from(std::process::id()),
            running: &|id| easyhub_core_session::session::agent_registry::LiveSessions::running(&*directory, id),
            reap: &*reap,
            now_ms: clock.now_ms(),
        };
        boot.boot_mark("before-stale-worker-rows");
        agent_registry.recover_stale_worker_rows(true, &live).await.map_err(ComposeError::AgentRecover)?;
        boot.boot_mark("stale-worker-rows-recovered");
    }
    // `reconcileRecoveredShellJobCompletions` (`shell-jobs.mjs:697-750`): the background shells the previous process left running end as
    // failed and their owners are told, on a Work task beside the start, not on its path.
    {
        let exec = b.exec.clone();
        drop(easyhub_rt::spawn("shell-restart-reconcile", easyhub_rt::TaskClass::Work, async move {
            let alive = |pid: u32| easyhub_core_session::session::agent_registry::restart::ProcessProbe::alive(&crate::os_probe::OsProbe, u64::from(pid));
            exec.reconcile_lost_jobs(&alive).await;
        }));
    }
    // The maintenance pass's deadline timer: a worker row leaves the index when its reap deadline comes, not at the next agent event.
    drop(easyhub_rt::spawn(
        "agent-row-deadlines",
        easyhub_rt::TaskClass::Work,
        easyhub_core_session::session::agent_registry::AgentRegistry::keep_deadlines(Arc::downgrade(&agent_registry)),
    ));
    // The directory's `ThreadState` + `ThreadMessages` (`thread/header/read|patch`, messages): the memory recall source, the rooms' `DirectorySessions`, the prompt reroot and the workspace host share it.
    let threads = Arc::new(easyhub_core_session::session::thread_state::SessionThreads::new(directory.clone()));
    // flip-ce-13 + run-host-41: the pool's production inputs. `liveness` is the map the runs write; `ShellJobs` answers `waitedJobSilence` and the awaited
    // owners over the whole job table (Node's task registry is process-wide, so no filter by loaded sessions). The pool is read by `AgentHomeService`.
    let shell_jobs = Arc::new(easyhub_core::run_host::shell_jobs::ShellJobs(b.exec.clone()));
    late_agent_status
        .bind(Arc::new(easyhub_core_session::session::agent_registry::status_rows::AgentToolStatus::new(
            agent_registry.clone(),
            job_board.clone(),
            directory.clone(),
            shell_jobs.clone(),
            clock.clone(),
        )))
        .map_err(ComposeError::AlreadyBound)?;
    let agent_pool = Arc::new(easyhub_core_agents::agents::AgentPool::new(
        Arc::new(easyhub_core::run_host::pool_inputs::RegistryPoolStore::new(agent_registry.clone(), directory.clone())),
        Arc::new(easyhub_core::run_host::pool_inputs::DirectoryPoolLive::new(
            directory.clone(),
            liveness.clone(),
            shell_jobs.clone(),
            clock.clone(),
            shell_jobs.clone(),
            easyhub_core::run_host::group_usage_tokens::GroupUsageTokens::new(
                ledger_source.clone(),
                Arc::new({
                    let activity = activity.clone();
                    move || activity.everyone()
                }),
            ),
            b.env.clone(),
        )),
    ));
    // The `agentPool` section: the rows `agent/pool/list` answers, re-listed on every agent status signal (the pool is shared with `AgentHomeService`, whose idle stamps it keeps).
    easyhub_core_agents::agents::pool_section::spawn_pool_section(
        agent_pool.clone(),
        activity.changed(),
        Arc::new(PoolTap { inner: state.publisher.clone(), pool: agent_pool.clone(), input: notifier_input.clone() }),
        b.cancel.clone(),
    );
    (
        session_switches,
        sensitive_scopes,
        session_turns,
        session_close,
        agent_host,
        agent_admission,
        agent_dispatch,
        agent_sessions,
        agent_send_world,
        threads,
        shell_jobs,
        agent_pool,
    )
}

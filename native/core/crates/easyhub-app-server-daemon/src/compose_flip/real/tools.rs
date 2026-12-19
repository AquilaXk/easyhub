{
    // ---- 8. the tool pool and the early rows --------------------------------------------------
    // The agent job board: finished jobs are delivered through the (late-bound) session directory. FINDING: `on_change(owner)` is Node's session
    // activity signal and no Rust consumer of it exists yet (SessionDirectory has no activity-touch API), so it stays `None` until wp-session adds one.
    // The one agent-status listener over the late directory (flip-ce-6): the job board, `StoreWorkers` and `SessionDeps.agent_signals` (flip-ce-10) share it.
    let activity = easyhub_core::run_host::agent_activity::AgentActivity::new(late.clone());
    let job_board = easyhub_agent::agent_tool::board::JobBoard::new(
        clock_agent.clone(),
        Some(Arc::new(crate::compose_mcp::LateBoardNotifier(late.clone()))),
        // The session-activity signal: the one `AgentActivity` listener (flip-ce-6); unbound, no thread is loaded, so nothing hears it, as in Node.
        Some(activity.name_listener()),
    );
    // `completeBackgroundTask`: a job's error is stored as `presentErrorText(error, { surface: 'agent' })` (a cut provider stream reads as a lost
    // connection, not `terminated`).
    job_board.set_error_text(Arc::new(easyhub_agent::agent_tool::error_text::PresentedErrorText));
    // The calls of EasyHub's tools an ACP agent made that went on past the time it waits for a call: delivered to their
    // sessions as the agent jobs are, and read by the same `task` tool.
    let call_board =
        easyhub_agent::agent_tool::board::JobBoard::of_tool_calls(clock_agent.clone(), Some(Arc::new(crate::compose_mcp::LateBoardNotifier(late.clone()))));
    // An agent stopping its own turn cancels the agent jobs it started (`abortSession`, `session-turns.mjs`).
    {
        let board = job_board.clone();
        let cancel = Arc::new(move |session: &str| {
            board.cancel_all(&easyhub_agent::agent_tool::board::CancelAll {
                reason: "parent Agent turn aborted".to_owned(),
                scope: easyhub_agent::agent_tool::scope::Scope { caller_session_id: Some(session.to_owned()), host_pid: None },
                ..Default::default()
            });
        });
        let _ = activity.bind_cancel_jobs(cancel);
    }
    let early = early_rows(EarlyIn {
        data_dir: b.data_dir.clone(),
        durability: b.tokens.durability_io,
        threads: late_threads,
        clock: clock.clone(),
        board: job_board.clone(),
        calls: call_board.clone(),
        exec: b.exec.clone(),
    });
    // The `git` tool's `SessionWorktrees` (`WorktreeServices.sessions`): a late cell, bound right after `SessionWorkspaces` is built (it needs the directory) and in `verify_bound`.
    let late_workspaces = Arc::new(crate::late_session::LateWorkspaces::default());
    // ---- the tool pool: `orch::register::tools(Services{..})` ----
    // Inputs the pool and the later stages both hold (moved up from where they were first needed): the one SCM engine, the turn review, the config document.
    // The ONE SCM engine (git and `gh` through the process manager): the turn review's git runner, `Worktrees` (and so the worktree maintenance, the workspace
    // sessions, the project service, the setup and the git tool) and the scm domain service take the same `Arc`. `<data>/scm-scratch` is review scratch only
    // (flip-worktree-2): commit scratch is `<os tmp>/easyhub-commit-<pid>-*`, swept per commit by dead pid, so there is no boot sweep (`boot_sweep` is removed).
    let scm = easyhub_scm::engine::Scm::new(b.process_manager.clone(), b.tokens.maintenance_io, b.data_dir.join("scm-scratch"));
    let review_bases = Arc::new(easyhub_scm::worktree::review_bases::CapturedBases::new());
    let turn_review =
        Arc::new(easyhub_core_review::turn_review::TurnReview::over_scm(scm.clone(), b.tokens, &b.data_dir, |name| (b.env)(name), review_bases.clone()));
    easyhub_core_review::turn_review::seams::follow_read_state(turn_review.clone(), &read_state);
    // `getConfigSnapshot({ secrets: false })` (the route hop's `HopDeps.config`, the summary, explorer, maintainer and title hosts): the live agent config. The hosts read its
    // `providers`, `agents`, `default` and the agent roster (`agent_disabled`), all of which are keys of the `agent` section, not of the file's root.
    let config_snapshot: easyhub_core_run::run_host::hop_host::ConfigSnapshot = Arc::new({
        let config = config.clone();
        move || config.agent()
    });
    // The ONE human-only lock (`human-only-approval.ts`): the core sends the agent's Computer Use input to its own helper, so it holds that input while a session's screen
    // takeover is open or the desktop shows a dialog only the person may answer (`host/humanOnly/*`, registered with the domains). The fill's gate and commands and every
    // session's backend go through it.
    let takeover_holds: Arc<dyn easyhub_core_session::session::secret_input::TakeoverHolds> = Arc::new(crate::late_session::LateHolds(late.clone()));
    let human_only = Arc::new(easyhub_core_session::session::secret_input::HumanOnlyLock::new(takeover_holds.clone()));
    // The core's takeover owner (the engine's `TakeoverPort`, `takeover/ready`): the takeover card and the sign-in window ask it whether the person may act.
    let takeover = Arc::new(crate::takeover_port::CoreTakeover::new(takeover_holds.clone()).with_computer_drain(human_only.clone()));
    // The human-only holds of the core's own cards (review-SINGLETONS-CORE: the Browser Use approval only); the browser engine's
    // approval port takes one for a card's life.
    let card_holds = Arc::new(easyhub_core_session::session::secret_input::CardHolds::new(human_only.clone()));
    let tool_io = easyhub_core_api::domain::tool::ToolIo {
        interactive: b.tokens.interactive_io,
        durability: b.tokens.durability_io,
        maintenance: b.tokens.maintenance_io,
    };
    // The agent trace and tool-failure log of this data directory: one buffer and file per kind, shared with every run's tool log.
    let agent_trace = easyhub_core_run::run_host::failure_log::FailureWriter::for_data_dir(&b.data_dir, tool_io, clock_agent.clone());
    // The timing row of each browser command (`traceBrowserTiming`), from the browser host and the secret fill alike, joins the agent trace only while it writes
    // them (EASYHUB_AGENT_TRACE_TIMING / _VERBOSE and a trace file): otherwise no command is timed and no row is built.
    let browser_timing: Option<easyhub_tools::desktop::host::BrowserTimingLog> = if agent_trace.timing_rows() {
        let trace = Arc::clone(&agent_trace);
        Some(Arc::new(move |args: serde_json::Map<String, serde_json::Value>| trace.record_browser_timing(&args)))
    } else {
        None
    };
    // The ONE secret fill (`approval/provideSecret`'s slots, the takeover gates, Computer Use commands on the session's helper, the claimed desktop channel): the redactor of each session's computer backend and the
    // handoff env's `fill` (`compose-seams.md`, "secret redaction in tool replies"). TRUE CYCLE: the fill types on the helper pool and the pool wraps its backends with the fill's redaction: the pool is bound into `late_computer_hosts` right after it is built.
    let fill = easyhub_core_session::session::secret_input::SecretFill::new(
        secret.slots.clone(),
        Arc::new(easyhub_core_session::session::secret_input::TakeoverGates::new(takeover_holds, human_only.clone())),
        Arc::new(easyhub_core_session::session::secret_input::HostComputerCommands::new(late_computer_hosts.clone(), human_only.clone())),
        b.claimed_host.clone(),
    );
    let fill = Arc::new(match &browser_timing {
        Some(timing) => fill.with_timing(Arc::clone(timing)),
        None => fill,
    });
    // Saved-login fills (s3-06, g25-fu-cu-a): the one registry of filled passwords, the redactor that hides them and the session
    // secrets from every computer reply, and the turn clock that settles them (`SettlingSavedLogins` in `SessionDeps.snapshots`),
    // started and stopped with each runtime (`SavedLoginRuntimeHooks` in `SessionDeps.runtime_hooks`).
    let saved_logins = easyhub_core_session::session::secret_input::SavedLoginRegistry::new();
    let saved_login_turns = easyhub_core_session::session::secret_input::SavedLoginTurnClock::new(saved_logins.clone());
    // s3-bridge-core: the backend's saved-login fill takes the bridge's fill turn (the runtime's own turn number) before the core's clock.
    let bridge_fill_turns = Arc::new(easyhub_tools::desktop::computer_bridge_run::FillTurns::default());
    let bridge_saved_login_turns: Arc<dyn easyhub_core_session::session::secret_input::SavedLoginTurns> =
        Arc::new(crate::compose_computer_bridge::BridgeFillTurns { fills: bridge_fill_turns.clone(), clock: saved_login_turns.clone() });
    let redactor: Arc<dyn easyhub_core_session::session::secret_input::Redact> =
        Arc::new(easyhub_core_session::session::secret_input::FullRedactor { saved: saved_logins.clone(), sessions: fill.clone() });
    // The helper binary (`EASYHUB_COMPUTER_BIN`, else bundled `native-tools/`, else the local build); `cached` is `None`: nothing in this core downloads a native tool (the Computer places do not include the download).
    let native_paths = Arc::new(easyhub_core::run_host::native_tools::NativeToolPaths::new(
        b.env.clone(),
        b.package_root.clone(),
        Arc::new(easyhub_core::run_host::native_tools::FileServiceExists { files: b.files.clone(), lane: b.tokens.interactive_io }),
        None,
    ));
    // s3-19: the pool, the desktop channel binding and the GNOME extension follower in one call; `computer.register` (below) serves
    // `computer/userControl`, `computer/pointerReleased` and, in a test-hooks build, `dev/computer/run`.
    let computer = crate::compose_computer::compose_computer(crate::compose_computer::ComputerInputs {
        env: b.env.clone(),
        paths: native_paths.clone(),
        manager: b.process_manager.clone(),
        wrap: Arc::new({
            let (human_only, redactor, saved_logins, saved_login_turns, late_computer_hosts, host) =
                (human_only.clone(), redactor.clone(), saved_logins.clone(), bridge_saved_login_turns.clone(), late_computer_hosts.clone(), b.host.clone());
            move |session: &str, inner: Arc<dyn easyhub_core_api::domain::computer::ComputerBackend>| {
                let redacted = Arc::new(easyhub_core_session::session::secret_input::RedactingComputerBackend::new(
                    inner,
                    easyhub_core_api::ids::ThreadId::from(session),
                    redactor.clone(),
                ));
                let gated = Arc::new(easyhub_core_session::session::secret_input::GatedComputerBackend::new(redacted, human_only.clone()));
                // The vault's answer is consumed by the fill and never reaches a model, so the desktop channel needs no redaction.
                Arc::new(easyhub_core_session::session::secret_input::SavedLoginComputerBackend::new(
                    gated,
                    easyhub_core_api::ids::ThreadId::from(session),
                    easyhub_tools::desktop::host::ChannelHostCommands::new(host.clone()),
                    Arc::new(easyhub_core_session::session::secret_input::HostComputerCommands::new(late_computer_hosts.clone(), human_only.clone())),
                    saved_logins.clone(),
                    redactor.clone(),
                    saved_login_turns.clone(),
                )) as Arc<dyn easyhub_core_api::domain::computer::ComputerBackend>
            }
        }),
        publisher: pre.state.publisher.clone(),
        data_dir: b.data_dir.clone(),
        config: config.clone(),
        presence: computer_host.clone(),
        blobs: blobs.clone(),
        tokens: &b.tokens,
        claimants: Arc::new(crate::computer_scope_report_service::ComputerClaimants(b.outgoing.clone())),
        cancel: b.cancel.clone(),
    })
    .await;
    let computer_pool: Option<Arc<easyhub_core::run_host::native_tools::ComputerSessionPool>> = computer.pool.clone();
    late_computer_hosts.bind(computer_pool.clone()).map_err(|_| ComposeError::AlreadyBound("computer hosts"))?;
    // Directory-side inputs of the pool, bound after `TurnPath::new` (true cycles, `flip-brief.md`): the `call_tool` dispatcher resolves through the pool it sits in, the session catalog reads the surface
    // host that holds the pool, the react tool's reactions open threads on the directory, and the `agent` tool needs the `AgentPort` of `assemble(AgentParts{..})` (flip-agent-worlds-15 `LateAgentPort`).
    let late_dispatcher = Arc::new(crate::late_session::LateDispatcher::default());
    let late_catalog = Arc::new(crate::late_session::LateCatalog::default());
    let late_list_catalog = Arc::new(crate::late_session::LateListCatalog::default()); // the `session` tool's list reads the thread list service, bound once it is built (below); in `verify_bound`
    let late_listing = Arc::new(easyhub_core::run_host::tool_pool::session_control::LateListing::default());
    let late_send = Arc::new(easyhub_core::run_host::tool_pool::session_send::LateSend::default());
    let late_attachments = Arc::new(easyhub_core::run_host::tool_pool::session_attachments::LateAttachments::default()); // the `attachments` of a `session` or `agent` call
    let late_bot_sources = Arc::new(easyhub_core::run_host::tool_pool::session_bots::LateBotSources::default());
    let late_skills = Arc::new(crate::late_session::LateSkills::default());
    let late_reactions = Arc::new(crate::late_session::LateReactions::default());
    let late_agent_port = Arc::new(easyhub_core::run_host::late_agent_port::LateAgentPort::default());
    // The process, terminal and pending-wait services the pool's `terminals`/`pending` are built over (compose-seams.md 'process, terminal, system'): ONE `PendingWaits` (also registered as a domain service
    // for `ui/newTab/created` and `ui/terminalRun/claimed`; `cancel_all` at shutdown), ONE `TerminalService` whose tabs the `terminal` tool shares with the desktop's.
    let pending_waits = easyhub_tools::desktop::pending::PendingWaits::new(
        easyhub_rt::ticker().clone(),
        easyhub_tools::desktop::pending::NEW_TAB_WAIT,
        easyhub_tools::desktop::pending::TERMINAL_CLAIM_WAIT,
    );
    let process_feeds = easyhub_spawn::service::ProcessFeeds::new(b.local_processes.clone(), b.scoped_feeds.clone());
    let detached_worker = std::env::current_exe().ok().and_then(|exe| easyhub_spawn::pty_worker::DetachedWorkerConfig::from_opt_in_env(&b.user_data_dir, exe));
    let terminal = easyhub_spawn::service::TerminalService::new(
        b.local_processes.clone(),
        process_feeds.clone(),
        pre.state.publisher.clone(),
        easyhub_spawn::service::TerminalServiceConfig { shell_integration_dir: Some(b.user_data_dir.join("shell-integration")), detached_worker }, // `join(userDataPath, 'shell-integration')`, desktop-operations.ts:625
    );
    // The one "a folder is going away" hook set: `project/delete` (workspace) and worktree removal run it; the terminals register here (`termDisposeUnder`), the language servers where they are built.
    let folder_releases = easyhub_workspace::release::FolderReleases::new();
    folder_releases.add(Arc::new(crate::terminal_folder_release::TerminalFolderRelease::new(terminal.tabs().clone())));
    // Browser/handoff host: the desktop channel, its replies redacted, and the runtime-only secret actions served by the fill (compose-seams.md 'secret redaction in tool replies').
    let browser_channel = match browser_timing.clone() {
        Some(timing) => easyhub_tools::desktop::host::ChannelHostCommands::with_timing(b.host.clone(), timing),
        None => easyhub_tools::desktop::host::ChannelHostCommands::new(b.host.clone()),
    };
    // The browser engine (s4-engine-runner, s4-tool-adapter, s4-core-events-service): its host lane over the desktop channel, the one blob
    // store, the frame files, the one secret fill, the core takeover and the one approval path. It runs a Browser Use action only when the
    // connected desktop serves `browserEngine` (`EngineHostCommands`); any other desktop is sent `host/browser/command` as before.
    let session_grants = easyhub_tools::policy::SessionGrantRegistry::new(); // the one "allow for this session" registry: the sessions' gates and the browser cards
    let definition_names = Arc::new(easyhub_core::run_host::member_names::DefinitionNames::new(agents.clone())); // the room labels, the thread list's room rows and the browser card's requester share it
    let run_gates = Arc::new(crate::compose_browser_engine::RunGates::new(Arc::new(crate::held_requests::HeldGates(held_requests.clone())))); // every run's approval gate (the held layer in front of the session's port), kept while the run holds it: a bridge command raises its card on its session's running turn
    let engine_catalog: Arc<std::sync::OnceLock<Arc<easyhub_store::sqlite::SqliteStore>>> = Arc::default(); // bound once the session catalog is opened (below)
    let engine_blobs: Arc<dyn easyhub_browser_engine::BlobPort> =
        Arc::new(crate::compose_browser_engine::StoreBlobPort { blobs: blobs.clone(), lane: b.tokens.interactive_io });
    let engine_files: Arc<dyn easyhub_browser_engine::FilePort> =
        Arc::new(crate::compose_browser_engine::EngineFiles { lane: b.tokens.interactive_io, durability: b.tokens.durability_io });
    let engine_lane = Arc::new(easyhub_browser_engine::lane::host_lane::HostLane::new(b.host.clone(), engine_blobs.clone()));
    let engine = Arc::new(easyhub_browser_engine::runner::runner::BrowserEngine::new(
        engine_lane.clone(),
        easyhub_browser_engine::runner::runner::EnginePorts {
            mirror: engine_lane.mirror().clone(),
            hold: engine_lane.hold().clone(),
            approvals: easyhub_tools::desktop::browser_bridge_run::BridgeApprovals::new(
                easyhub_tools::desktop::browser_approval::BrowserApprovals::new(
                    grants.clone(),
                    Arc::new(crate::compose_browser_engine::BrowserApprovalContext {
                        late: late.clone(),
                        allow_all: Arc::new(easyhub_core::run_host::mcp_seams::ConfigAllowAll(config.clone())),
                        session_grants: session_grants.clone(),
                        card_holds: card_holds.clone(),
                        names: definition_names.clone(),
                        catalog: engine_catalog.clone(),
                        run_gates: run_gates.clone(),
                        unattended: unattended.clone(),
                    }),
                    engine_files.clone(),
                ),
                grants.clone(),
                session_grants.clone(),
            ),
            takeover: takeover.clone(),
            blobs: engine_blobs,
            files: engine_files,
            secrets: Arc::new(crate::compose_browser_engine::FillSecretGuard { fill: fill.clone(), redactor: redactor.clone() }),
            approval_policy: crate::compose_browser_engine::action_policy(&*b.env),
            urls: crate::compose_browser_engine::url_policy(&*b.env),
            frame_dir: crate::compose_browser_engine::frame_dir(&b.data_dir),
        },
    ));
    // `downloads` with `attach: true` reads the completed download through the core.
    engine.set_download_files(Arc::new(crate::compose_browser_engine::EngineFiles { lane: b.tokens.interactive_io, durability: b.tokens.durability_io }));
    // What the desktop pushes reaches the engine's facts memory first, then the lane's sink (`host/browser/events`, `page/facts`, `userInput`, host gone).
    let engine_sink = engine.sink(Arc::new(easyhub_browser_engine::lane::sink::EngineSinkImpl::new(engine_lane.mirror().clone(), engine_lane.hold().clone())));
    let pool_host: Arc<dyn easyhub_tools::desktop::host::HostCommands> = Arc::new(easyhub_core_session::session::secret_input::SecretHostCommands::new(
        Arc::new(easyhub_core_session::session::secret_input::RedactingHostCommands::new(
            match browser_timing {
                Some(timing) => {
                    easyhub_tools::desktop::browser_engine::EngineHostCommands::with_timing(browser_channel, engine.clone(), b.host.clone(), timing)
                }
                None => easyhub_tools::desktop::browser_engine::EngineHostCommands::new(browser_channel, engine.clone(), b.host.clone()),
            }
            // Browser Use switched off in Settings fails the next command, and one in flight, as Node's `setBridgeEnabled(false)` did.
            .switched(crate::compose_browser_engine::ConfigBrowserSwitch::new(config.clone())),
            redactor.clone(),
        )),
        fill.clone(),
    ));
    let (bridge_host, bridge_engine) = (pool_host.clone(), engine.clone()); // `browser/bridge/run` runs over the same host commands and engine
    #[cfg(feature = "test-hooks")]
    let engine_tool_host = pool_host.clone(); // `test/browserEngine/run` runs over the same host commands the `browser` tools are built over
    // The explorer (flip-agent-worlds-15): `AgentExplorer::standalone` over the shared lanes; the host is bound to the finished pool below.
    let explorer_host = Arc::new(easyhub_core::run_host::explorer_host::ConfigExplorerHost::new(config_snapshot.clone(), provider_facts.clone()));
    let explorer = Arc::new(
        easyhub_core::run_host::explorer_env::ExplorerEnv {
            clock: clock_agent.clone(),
            cwd: easyhub_core_api::domain::common::AbsPath::new(startup_cwd.clone())
                .ok_or_else(|| ComposeError::Config("the startup folder is not absolute".to_owned()))?,
            files: b.files.clone(),
            processes: b.process_manager.clone(),
            io: tool_io,
        }
        .explorer(explorer_host.clone()),
    );
    let contacts = Arc::new(easyhub_core_agents::agents::ContactIds::new(mcp.agents.clone()));
    let thread_state = Arc::new(LateThreads(late.clone()));
    let late_requests = Arc::new(crate::late_session::LateRequests::default());
    let (dispatch_policy, dispatch_connectors) = (policy.clone(), connectors.clone()); // both move into the turn path parts
    // The project registry is the `projects` rows of the core state, the one the workspace's `project/*` methods write: the code-graph trust and the `session` tool's
    // project listing read it too. A profile that came from Node brings its `projects.json` into the rows once, here, before anything reads them.
    let project_registry = Arc::new(easyhub_workspace::catalog::Catalog::new(
        b.core_state.clone(),
        easyhub_workspace::lanes::Lanes {
            interactive: b.tokens.interactive_io,
            durability: b.tokens.durability_io,
            maintenance: b.tokens.maintenance_io,
            cpu_bulk: b.tokens.cpu_bulk,
        },
    ));
    boot.boot_mark("before-project-registry-import");
    match project_registry.import_registry(&easyhub_home).await {
        Ok(true) => tracing::info!("[projects] projects.json joined the project rows of the core state"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "[projects] projects.json could not be joined into the project rows; the next start tries again"),
    }
    let project_list: Arc<dyn easyhub_core::run_host::tool_pool::session_port::ProjectList> =
        Arc::new(crate::code_graph_trust::RegistryProjects { registry: project_registry.clone() });
    let bot_ids: Arc<dyn easyhub_core::run_host::tool_pool::session_port::BotIds> =
        Arc::new(easyhub_core::run_host::tool_pool::session_port::ContactBotIds::new(mcp.agents.clone(), contacts.clone()));
    // What `session bots` reads besides the catalog; its report watches are the home delivery's, bound once that exists (in `verify_bound`).
    let bot_world = Arc::new(crate::late_session::DaemonBotWorld::new(bot_ids.clone(), config.clone(), channel_admin.clone(), held_requests.clone()));
    let mut tool_pool: Vec<Arc<dyn easyhub_core_api::domain::tool::Tool>> = easyhub_tools::orch::register::tools(easyhub_tools::orch::register::Services {
        facts: Arc::new(easyhub_core::run_host::tool_pool::callers::ThreadCallers::new(thread_state.clone(), heartbeats.clone(), unattended.clone())),
        sessions: Arc::new(
            easyhub_core::run_host::tool_pool::session_port::DirectorySessionPort::new(easyhub_core::run_host::tool_pool::session_port::SessionPortParts {
                callers: Arc::new(easyhub_core::run_host::tool_pool::callers::ThreadCallers::new(thread_state.clone(), heartbeats.clone(), unattended.clone())),
                threads: thread_state.clone(),
                requests: late_requests.clone(),
                titles: Arc::new(easyhub_core_session::session::session_title::StoredTitles::new(
                    thread_state.clone(),
                    thread_state.clone(),
                    clock_agent.clone(),
                )),
                ai_titles: Arc::new(config.clone()),
                projects: project_list.clone(),
                bots: bot_ids.clone(),
                world: bot_world.clone(),
                quota: quota_store.clone(),
                suggestions: Arc::new(easyhub_core::run_host::tool_pool::session_port::HeartbeatSuggestions::new(heartbeat_store.clone(), now_ms.clone())),
                catalog: late_list_catalog.clone(),
                clock: clock_agent.clone(),
                listing: late_listing.clone(),
                send: late_send.clone(),
                bot_sources: late_bot_sources.clone(),
                io: b.tokens.interactive_io,
            })
            .with_attachments(late_attachments.clone()),
        ),
        agents: late_agent_port.clone(),
        explorer: explorer.clone(),
        skills: late_skills.clone(), // `CatalogSkillPort`, bound once the surface host exists (skills-producers-1)
        catalog: late_catalog.clone(),
        dispatcher: late_dispatcher.clone(),
        setup: mcp.setup.clone(),
        media: Arc::new(easyhub_services::media::tool::MediaToolService::new(
            Arc::new(easyhub_services::media::tool::StudioGraph {
                jobs: pre.media_jobs.clone(),
                store: pre.media_store.clone(),
                accounts: Some(Arc::new(easyhub_services::media::accounts::StudioAccounts {
                    data_dir: b.data_dir.clone(),
                    host: Vec::new(),
                    selected: selected_accounts.clone(),
                    probe: probe.clone(),
                })),
                dreamina: Some(dreamina),
            }),
            b.tokens.durability_io,
            // `getSession(sessionId)?.sourceType`: the loaded session's header (a session that is not loaded has none).
            Arc::new({
                let late = late.clone();
                move |session: &str| {
                    use easyhub_core::run_host::session_catalog::RunningHeaders as _;
                    let directory = late.directory().expect("session directory bound (compose::verify_bound)");
                    directory
                        .header(&easyhub_core_api::ids::ThreadId::from(session))
                        .and_then(|header| header.get("sourceType").and_then(serde_json::Value::as_str).map(str::to_owned))
                        .unwrap_or_default()
                }
            }),
        )),
        tidy: Arc::new(easyhub_services::tidy::front::TidyToolService(easyhub_services::tidy::tool::TidyTool::new(
            Arc::new(easyhub_core::run_host::tidy_write_host::ProcessTidyHost {
                plugin_data: b.data_dir.clone(),
                native: native_paths.clone(),
                write_host: Arc::new(easyhub_core::run_host::tidy_write_host::ReviewedWriteHost::new(
                    b.files.clone(),
                    tool_io,
                    read_state.clone(),
                    turn_review.clone(),
                )),
                outline_source: Arc::new(easyhub_services::tidy::graph_outline::GraphOutlineSource::new(b.tokens.cpu_bulk)),
                fetcher: Arc::new(easyhub_services::local_provider::assets::ReqwestFetcher::default()),
            }),
            b.tidy_processes.clone(),
        ))),
        ext_pool: b.ext_host.clone(),
        office_writes: Arc::new(easyhub_tools::orch::office_writes::TurnReviewWrites::new(Arc::new(
            easyhub_core_review::turn_review::seams::ToolReviewRecorder::new(turn_review.clone(), Arc::new(crate::late_session::LiveThreadCwd(late.clone()))),
        ))),
        data_dir: b.data_dir.to_string_lossy().into_owned(),
        todos: early.todos.clone(),
        goals: early.goals.clone(),
        reactions: late_reactions.clone(),
        handoff: Arc::new(easyhub_core::run_host::handoff_env::SessionHandoffEnv::new(
            unattended.clone(),
            grants.clone(),
            fill.clone(),
            late_computer_hosts.clone(),
            Arc::new(crate::late_session::LateAborts(late.clone())),
        )),
        ids: Arc::new(|| format!("secret_{}", easyhub_ai::registry::accounting::random_uuid())),
        host: pool_host,
        pending: pending_waits.clone(),
        terminals: Arc::new(easyhub_tools::desktop::terminal::TabsTerminalPort::new(
            terminal.tabs().clone(),
            Arc::new(easyhub_tools::desktop::reveal::RevealingTerminalHost::new(
                Arc::new(easyhub_core_session::session::terminal_host::DirectoryCwds::new(late.clone())),
                Arc::new(easyhub_core_session::session::terminal_host::AudienceReveal::new(Arc::new(OutgoingAudience(b.outgoing.clone())), b.notifier.clone())),
                pending_waits.clone(),
            )),
        )),
        command_policy: Arc::new(easyhub_tools::desktop::terminal::ExecPolicyGate::node()),
        computer: computer_pool.clone().map(|pool| pool as Arc<dyn easyhub_core_api::domain::computer::ComputerSessions>),
        codemode: (std::env::var("EASYHUB_CODEMODE").as_deref() == Ok("1")).then(|| {
            Arc::new(easyhub_codemode::SandboxedProcessRunner::new(easyhub_codemode::WorkerBinary {
                program: b.js_runtime.core_program.clone(),
                args: vec!["codemode-worker".to_owned()],
            })) as Arc<dyn easyhub_codemode::CodemodeRunner>
        }),
    });
    if easyhub_mcp::skill_catalog::skills_disabled_by_env() {
        tool_pool.retain(|tool| tool.spec().name != "Skill");
    }
    // The code graph helper (this executable run as `graph-worker`) owns the graphs and their cache; its one host serves the tool, the
    // workspace `project/codeGraph` adapter, the prewarm timer, the write notices, the worktree cleanup and the stop step
    // (`Real::session_shutdown_step`). Nothing but a call starts it.
    let code_graph_dir = b.data_dir.join("code-graph-cache");
    let (code_graph_host, code_graph_driver) = easyhub_graph_host::GraphHost::new(easyhub_graph_host::HostConfig::new(
        easyhub_graph_host::OwnedCommand::new(b.js_runtime.core_program.clone()).arg("graph-worker").arg("--cache-dir").arg(code_graph_dir.clone()),
        code_graph_drain_limit(),
    ));
    drop(easyhub_rt::spawn("code-graph-host", easyhub_rt::TaskClass::Work, code_graph_driver));
    let code_graph_host = Arc::new(code_graph_host);
    // The files the session's own tools write re-read themselves in a running helper's held graphs at its next query (no walk of the tree).
    read_state.on_invalidated(Arc::new({
        let host = code_graph_host.clone();
        move |paths: &[String]| host.changed(easyhub_tools::code_graph::changed_files(paths))
    }));
    // The `code_graph` tool: built here (the pool's `Services` does not carry it) so the composition keeps the Arc the prewarm timer and the
    // workspace adapter share.
    let code_graph = Arc::new(easyhub_tools::code_graph::CodeGraphTool::new(
        Arc::new(crate::code_graph_trust::UserTrustedRoots {
            registry: project_registry.clone(),
            user_cwd: easyhub_core_session::session::UserCwd::new(b.data_dir.clone(), b.tokens.interactive_io),
        }),
        code_graph_host.clone(),
    ));
    tool_pool.push(code_graph.clone());
    // The built-in file, process, git and web tools, the explorer's bind and the ready rows follow the worktrees (below): the `git` tool needs them, and the ready rows and the explorer keep a snapshot of the finished pool.
    #[cfg(feature = "test-hooks")]
    let engine_tool_host_out = Some(engine_tool_host);
    #[cfg(not(feature = "test-hooks"))]
    let engine_tool_host_out = None::<Arc<dyn easyhub_tools::desktop::host::HostCommands>>;
    (
        activity,
        job_board,
        call_board,
        early,
        late_workspaces,
        scm,
        review_bases,
        turn_review,
        config_snapshot,
        human_only,
        takeover,
        card_holds,
        tool_io,
        agent_trace,
        fill,
        saved_logins,
        saved_login_turns,
        bridge_fill_turns,
        bridge_saved_login_turns,
        redactor,
        native_paths,
        computer,
        computer_pool,
        late_dispatcher,
        late_catalog,
        late_list_catalog,
        late_listing,
        late_send,
        late_attachments,
        late_bot_sources,
        late_skills,
        late_reactions,
        late_agent_port,
        pending_waits,
        process_feeds,
        terminal,
        folder_releases,
        session_grants,
        definition_names,
        run_gates,
        engine_catalog,
        engine_lane,
        engine,
        engine_sink,
        bridge_host,
        bridge_engine,
        explorer_host,
        explorer,
        contacts,
        thread_state,
        late_requests,
        dispatch_policy,
        dispatch_connectors,
        project_registry,
        project_list,
        bot_ids,
        bot_world,
        tool_pool,
        code_graph_dir,
        code_graph_host,
        code_graph,
        engine_tool_host_out,
    )
}

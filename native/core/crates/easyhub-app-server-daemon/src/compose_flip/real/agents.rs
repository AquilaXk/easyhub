{
    // ---- 5. the agents, the hosts and the domain seams ------------------------------------------------------------------
    // The ACP agents (the `acpAgents` built-in feature): the one object behind the feature's switch that the run backend, the route services, `model/list`,
    // the settings value and a closing session share. Its processes run under the one process manager, so the daemon's stop ends them.
    let mut agent_presets = b.agent_presets.clone();
    agent_presets.extend(easyhub_acp::preset::load_custom_presets(&serde_json::Value::Object(config.agent()), &agent_presets));
    let acp_agents = easyhub_acp::agents::Agents::new(easyhub_acp::agents::AgentsParts {
        // An agent's refusal of the signed-in account stands across a restart: it is kept in the data folder.
        refusals: Arc::new(crate::acp_tools::KeptRefusals::in_data_dir(&b.data_dir, b.tokens.durability_io)),
        presets: agent_presets,
        processes: b.process_manager.clone(),
        files: Arc::new(easyhub_acp::files::ServiceFiles { files: b.files.clone(), lane: b.tokens.interactive_io, write_lane: b.tokens.durability_io }),
        fit: Arc::new(easyhub_exthost::ExtImageCodec::new(b.ext_host.clone())),
        enabled: {
            let (config, env) = (config.clone(), b.env.clone());
            Arc::new(move || easyhub_core_config::tool_modules::builtin_feature_active(&config.agent(), easyhub_acp::FEATURE, &|name| env(name), false))
        },
        changed: {
            let tick = b.models.tick.clone();
            Arc::new(move || tick.bump())
        },
        // A CLI's version, check, install, update and sign-in runs start in the system's temp folder, none of EasyHub's own.
        probe_cwd: std::env::temp_dir(),
        definitions: b.data_dir.join("acp-agents"),
        // The host's own where the core is a run's (`easyhub exec`): the build the app installed and the sign-in it holds.
        data_dir: b.acp_data_dir.clone().unwrap_or_else(|| crate::acp_tools::acp_data_dir(&b.data_dir)),
        env: b.env.clone(),
        registry: match crate::acp_tools::RegistryDownloads::new(b.tokens.durability_io) {
            Ok(downloads) => Some(Arc::new(downloads)),
            Err(error) => {
                tracing::warn!("[acp] the ACP registry cannot be reached from this process: {error}");
                None
            }
        },
        // An agent that takes no HTTP MCP server starts this program, in its bridge mode, as its session's tool server.
        mcp_bridge: std::env::current_exe().ok().map(|program| easyhub_acp::preset::Command {
            program: program.to_string_lossy().into_owned(),
            args: vec![crate::acp_tools::BRIDGE_SUBCOMMAND.to_owned()],
        }),
    });
    // The window each agent reported before this start is the one its routes are sized by until it reports again.
    acp_agents.restore_windows().await;
    // A profile from when the agents ran unless switched off keeps them on only where it used them.
    let acp_providers: Vec<String> = acp_agents.presets().iter().map(|preset| preset.provider.clone()).collect();
    match easyhub_core_config::tool_modules::carry_acp_agents(&config, &acp_providers, acp_agents.used_before()).await {
        Ok(true) => easyhub_rt::node_stderr!("[acp] ACP agents kept on: this profile used them while they ran unless switched off"),
        Ok(false) => {}
        Err(error) => easyhub_rt::node_stderr!("[acp] whether this profile used the ACP agents was not kept: {error}"),
    }
    // What earlier runs left: the servers' temporary folders of daemons gone since, builds that are not the installed one,
    // and the staging homes of sign-ins that did not end.
    acp_agents.sweep_leftovers().await;
    // The turn path's own request source, for the tools an agent is handed (bound to the agents once the dispatcher is).
    let acp_next = side_wiring.next();
    // A reply an agent begins with no prompt open gets a turn of its own, queued as a notification of the thread.
    acp_agents.bind_wake({
        let late = late.clone();
        Arc::new(move |thread: &easyhub_core_api::ids::ThreadId| {
            let (late, thread) = (late.clone(), thread.clone());
            drop(easyhub_rt::spawn("acp.wake", easyhub_rt::TaskClass::Work, async move {
                if let Some(directory) = late.directory() {
                    directory.queue_channel_notification(&thread, easyhub_acp::runs::WAKE_TEXT.to_owned()).await;
                }
            }));
        })
    });
    let facts = Arc::new(easyhub_core_domains::domains::ai_admin::chain::CatalogFacts {
        catalog: b.catalog.clone(),
        readiness: readiness.clone(),
        registry: registry.clone(),
        config: config.clone(),
    });
    // What every reader of a route asks of its provider, a route on an ACP agent answered as a provider's: no reader takes
    // a route's provider to the catalog or the registry past these.
    let provider_facts: Arc<dyn easyhub_core_domains::domains::ai_admin::chain::RouteFacts> =
        Arc::new(easyhub_acp::routes::AgentRouteFacts { inner: facts.clone(), agents: acp_agents.clone() });
    let routes = compose_parts::live_routes(config.clone(), provider_facts.clone());
    // wp-ai-admin-19/-22: the Main route of thread-less reads (`MainRoute`: the live config route at every call), the model list both `model/list` and the web-search rows call, and the
    // web-search route (`webSearchRouteOrDefault` over the stored config route). `cells` is the route cell of every conversation (the one `routes`).
    let unsupported = process.unsupported.clone(); // the SAME Arc<UnsupportedEfforts> as the route wirer and the effort judge
    let main_route = Arc::new(easyhub_core::run_host::main_route::MainRoute::new(loaded_config.clone(), {
        let facts = provider_facts.clone();
        Arc::new(move |provider: &str, config: &serde_json::Map<String, serde_json::Value>| {
            easyhub_core_domains::domains::ai_admin::chain::RouteFacts::is_known(&*facts, provider, config)
        })
    }));
    let model_list = Arc::new(easyhub_core_domains::domains::ai_admin::model_list::ModelListService {
        catalog: b.catalog.clone(),
        config: config.clone(),
        primary_provider: {
            let main = main_route.clone();
            Arc::new(move || main.provider())
        },
        unsupported: unsupported.clone(),
        host: Some(easyhub_core_domains::domains::ai_admin::model_list::ListHost::new(
            readiness.clone(),
            effective.clone(),
            config.clone(),
            {
                let main = main_route.clone();
                Arc::new(move || main.route())
            },
            loaded_providers.clone(),
        )),
    });
    // The `modelCatalog` section (`model/catalog/updated`): the `model/list` rows, pushed when they change.
    let model_catalog = easyhub_core_domains::domains::ai_admin::model_catalog_feed::ModelCatalogFeed::start(
        model_list.clone(),
        state.publisher.clone(),
        _provider_sync.applied.clone(),
    );
    let web_search_models = Arc::new(easyhub_core_domains::domains::ai_admin::web_search_models::WebSearchModelsService::new(
        b.catalog.clone(),
        config.clone(),
        model_list.clone(),
        easyhub_core_domains::domains::ai_admin::web_search_models::WebSearchRoutes {
            cells: routes.clone() as Arc<dyn easyhub_core_ports::ports::route::LiveRoute>,
            main_route: {
                let main = main_route.clone();
                Arc::new(move || serde_json::Value::Object(main.route()))
            },
            web_search_route: {
                let config = config.clone();
                Arc::new(move || {
                    easyhub_ai::service::routes::web_search_route_or_default(&[&config
                        .agent()
                        .get("webSearchRoute")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null)])
                    .unwrap_or(serde_json::Value::Null)
                })
            },
            facts: provider_facts.clone(),
        },
    ));
    // The ONE readiness invalidation (Node `invalidateProviderCaches()`, wp-ai-svc-24): every cache Node drops there, in one closure.
    // The feed is told last, of every invalidation but a settled startup catalog refresh's (Node sends no hint then).
    readiness
        .bind_invalidation(Arc::new(easyhub_core_domains::domains::ai_admin::model_catalog_feed::FeedToldDrop {
            drop: Arc::new({
                let (setup, dashboards, web_search_models, model_list) =
                    (provider_setup.clone(), dashboards.clone(), web_search_models.clone(), model_list.clone());
                move || {
                    model_list.invalidate();
                    setup.invalidate();
                    dashboards.invalidate();
                    web_search_models.invalidate(None);
                }
            }),
            feed: model_catalog.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("readiness invalidation"))?;
    // The re-warm a settled startup catalog refresh starts (`warmProviderModelCache({ loadSecrets: true })`,
    // provider-readiness.mjs:166).
    readiness
        .bind_rewarm(Arc::new({
            let model_list = Arc::downgrade(&model_list);
            move || {
                if let Some(model_list) = model_list.upgrade() {
                    model_list.warm_cache(true);
                }
            }
        }))
        .map_err(|_| ComposeError::AlreadyBound("readiness re-warm"))?;
    // `model/list` and `account/listWebSearchModels` are registered with the domains at the flip (`model_list` / `web_search_models` are the services).
    // `resolveRoute(config, {})` for the agent definitions: the same Main route the chain resolves (`CatalogRouteContext`).
    // An agent's (worker's, reviewer's) route may name an ACP agent's model as a session's does: the catalog is asked through the same facts.
    let route_context = Arc::new(easyhub_core_domains::domains::ai_admin::chain::CatalogRouteContext { config: config.clone(), facts: provider_facts.clone() });
    // flip-gaps-agent: `AgentEffects`. Two cycles are cut by late cells: effects -> `ServiceChannels` -> `DefinitionAgents(definitions)` (the channel stack is bound once it exists)
    // and effects -> `ChatRoutes(route_service)` -> `SessionRouteAdapter(directory)` (bound once `route_service` exists). Both are in `verify_bound`.
    let agent_profile = Arc::new(crate::domain_seams::profile_changes::AgentProfileChanges::default()); // also `InstructionsAnnounce` and the session layer's `ProfileListener`
    let agent_channels = Arc::new(crate::late_agent_cells::LateRoutineChannels::default());
    let chat_routes = Arc::new(crate::late_agent_cells::LateChatRoutes::default());
    let route_setter = Arc::new(easyhub_core_domains::domains::ai_admin::agent_route_service::AgentRouteSetter {
        routes: easyhub_core_config::config::agent_routes::AgentRoutes::new(config.clone(), b.data_dir.clone()),
        config: config.clone(),
        context: route_context.clone(),
        publisher: easyhub_core_session::session::agent_route::SessionRoutePublisher::new(Arc::new(easyhub_core_ports::ports::route::AgentRouteFollow::new(
            Arc::new(easyhub_core::run_host::late_chats::LateAgentChats(late.clone())),
            chat_routes.clone(),
        ))),
        hidden: easyhub_core_config::config::hidden_agents::hidden_agents(),
    });
    // A saved, archived or restored definition also wakes the `agents` section (the pushed `listAgents`).
    let agent_list_changed = Arc::new(tokio::sync::Notify::new());
    let agent_effects: Arc<dyn easyhub_core_agents::agents::AgentEffects> = Arc::new(easyhub_core_agents::agents::section::AnnouncingEffects {
        inner: Arc::new(crate::domain_seams::agent_effects::DaemonAgentEffects::new(agent_profile.clone(), agent_channels.clone(), route_setter.clone())),
        changed: agent_list_changed.clone(),
    });
    // The agent definitions are built once, before `ConfigHosts` and `mcp_services` (both take this `Arc`).
    let agents = build_agents(
        &b.tokens,
        &config,
        &b.package_root,
        &b.data_dir,
        &task_workspace,
        AgentSeams {
            evidence: agent_evidence.clone(),
            effects: agent_effects.clone(),
            main_route: {
                let route_context = route_context.clone();
                Arc::new(move || {
                    easyhub_core_domains::domains::ai_admin::chain::RouteContext::resolve_main(&*route_context)
                        .map(serde_json::Value::Object)
                        .unwrap_or(serde_json::Value::Null)
                })
            },
            now: {
                let clock = clock.clone();
                Arc::new(move || easyhub_agent::agent_tool::stamp::iso_from_ms(clock.now_ms()))
            },
        },
    );
    let agent_listed: Arc<std::sync::OnceLock<easyhub_core_agents::agents::section::ListedHook>> = Arc::new(std::sync::OnceLock::new());
    // Every `thread/deleted` (the explicit delete and a row that stopped being listed) leaves through this one publisher, which tells the paired
    // phones' downloads the conversation is gone in the same step, before the notification (bound once the workspace exists).
    let thread_deletions = easyhub_core_session::session::thread_edges::ThreadDeletions::new(b.sections.clone());
    easyhub_core_agents::agents::section::spawn_agents_section(
        agents.clone(),
        config.changes(),
        agent_list_changed.clone(),
        easyhub_core_config::section_watch::Watched { roots: vec![b.package_root.join("src").join("agents"), b.data_dir.join("agents")], files: Vec::new() },
        agent_listed.clone(),
        state.publisher.clone(),
        b.cancel.clone(),
    )
    .map_err(|error| {
        ComposeError::ComposeDomains(crate::compose_domains::ComposeDomainsError::Watch(easyhub_core_config::config::ConfigError::Io(std::io::Error::other(
            error,
        ))))
    })?;
    let config_hosts = compose_parts::config_hosts(ConfigHostsIn {
        config: config.clone(),
        routes: routes.clone(),
        gauge: gauge.clone(),
        agents: agents.clone(), // flip-home: the shared Arc<AgentDefinitions> is also the home directory's
        facts: provider_facts.clone(),
        ready: facts.clone(),
        refresh: refresh.clone(),
        env: b.env.clone(),
        agent_providers: {
            let agents = acp_agents.clone();
            Arc::new(move |provider: &str| agents.preset_of_route(provider).is_some())
        },
        surface: surface_generation.clone(),
    });

    // The remote runtime (relay off until the user has chosen to use it). `state` exists since step 1, so the
    // publisher is bound at once; the dialer is bound by `serving::start` once the connection hub exists.
    let remote_publisher = Arc::new(crate::domain_seams::remote::LatePublisher::default());
    remote_publisher.bind(state.publisher.clone());
    let built_remote = crate::domain_seams::remote::build_remote(crate::domain_seams::remote::RemoteInputs {
        dir: b.data_dir.join("remote"),
        migrated_activation: config.get(easyhub_protocol::config::keys::REMOTE_ACTIVATED_AT).and_then(|stamp| stamp.as_f64()).is_some_and(|at| at > 0.0),
        relay_env: (b.env)("EASYHUB_RELAY_URL"),
        app_version: (build_version.clone(), None),
        durability: b.tokens.durability_io,
        dialer: late_dialer.clone(),
        publisher: remote_publisher,
    })
    .map_err(ComposeError::Remote)?;

    // The notify domain (WP-NOTIFY-ROOMS), built right after the remote runtime it reads: the phone audience (`RuntimePresence` over the roster and the
    // UI screen sessions), the engine, and the sink every push goes through. The held-request push and `notify/*` share them (flip-home-2).
    let screen = Arc::new(easyhub_core_domains::notify::screen::ScreenSessions::new(built_remote.registry.clone()));
    // The one reader of this PC's toast sound and volume: the notify engine and the servers' toasts.
    let toast_style: easyhub_core_domains::notify::engine::ToastStyleReader = {
        let config = config.clone();
        Arc::new(move || easyhub_core_domains::notify::engine::ToastStyle::for_volume(config.desktop_settings().notification_volume))
    };
    // What the claiming desktop says it holds for ssh (server cores, the askpass helper): set by each host/claim, cleared when it goes.
    let resource_claims: Arc<crate::compose_connections::ResourceClaims> = Arc::default();
    // The session notification producer's input, filled once the producer starts (after the session directory): the catalog's rows, the agent pool and a
    // desktop host's claim reach it through this cell.
    let notifier_input: Arc<std::sync::OnceLock<crate::domain_seams::notify_producer::NotifierInput>> = Arc::default();
    b.outgoing
        .set_claim_hook(Arc::new(HostClaimNotify {
            resources: crate::compose_connections::ResourceClaimHook(resource_claims.clone()),
            input: notifier_input.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("host claim hook"))?;
    let notify_engine = Arc::new(easyhub_core_domains::notify::engine::NotificationEngine::new(
        // flip-rooms-1: the volume is read at toast time (`ToastStyleReader`); `sound` follows it (`none` at 0).
        toast_style.clone(),
    ));
    let audience = Arc::new(easyhub_core_domains::notify::audience::LiveAudience::new(
        Arc::new(config.clone()),
        Arc::new(easyhub_core_domains::notify::presence::RuntimePresence::new(built_remote.runtime.clone(), screen.clone())),
        b.host.clone(),
    ));
    let push_sink = Arc::new(easyhub_core_domains::domains::remote_push::RemotePushSink::new(built_remote.runtime.clone()));
    // The held-request phone push (flip-home-2): ids and the agent's name only; fired only while the daemon is not closing.
    let held_notifier: crate::held_home_draft::HeldNotifier = {
        let held_push = easyhub_core_domains::notify::held::HeldPushNotifier::new(
            notify_engine.clone(),
            audience.clone(),
            push_sink.clone(),
            Arc::new({
                let closing = close_requested.clone();
                move || !closing.is_cancelled()
            }),
            now_ms.clone(),
            b.log.line_log(),
        );
        Arc::new(move |p: &crate::held_requests::HeldPush| {
            held_push.notify(easyhub_core_domains::notify::held::HeldRequestEvent {
                session_id: p.session_id.clone(),
                agent_id: p.agent_id.clone(),
                agent_name: p.agent_name.clone(),
                request_id: p.request_id.clone(),
            })
        })
    };
    // The surface check is a late form (the held home exists before the directory): flip-home-1.
    let held_home = crate::held_home_draft::ProcessHeldHome::new(
        unattended.clone(),
        Arc::new(easyhub_core::run_host::compose_parts::LateApprovalSurfaces { directory: late.clone(), presence: b.approval_presence.clone() }),
        b.tokens.interactive_io,
        b.data_dir.clone(),
        held_notifier,
        grants.clone(), // the store the tool gate audits in: an answered held request is audited in it too
    );
    // The held-request registry: Mixy's heartbeat counts it (pendingHeldRequests) and every run's approval asks pass its gate (`TurnPathParts.approvals`).
    let held_requests = crate::held_requests::HeldRequests::new(held_home.clone(), now_ms.clone());

    // The computer helper pool's cell, bound once the pool is built (below): the secret fill types on it, and the bridge fact asks it whether the `computer` tool exists.
    let late_computer_hosts = Arc::new(crate::late_session::LateComputerHosts::default());
    // The one bridge fact: the skill gate (`McpInputs.bridges`), `DomainSeams.feature_activity` and the feature probes all read this value.
    // wp-mcp-4: nothing is up until `bridge_files.start(watcher)` runs below, once the core's one FolderWatcher exists.
    let bridge_files = crate::mcp_surface::BridgeFiles::new(crate::mcp_surface::discovery_dir(&b.env, &home), b.tokens.maintenance_io);
    // FEATURE-FACTS: the facts come from the host claims, `desktop.*` and the helper pool, not the bridge files (`bridge_files` is still
    // built and watched for the golden bridge.json loading). s3-19: `computer` is the gate (`desktop.computerControl` and a claimed
    // `host.computer`, or a resolvable helper), told by `compose_computer` below whether the helper resolved.
    let computer_host = Arc::new(crate::compose_computer::ComputerHostPresence::new(b.host.clone()));
    let bridges: Arc<dyn crate::compose_mcp::BridgeFeatures> = Arc::new(crate::compose_mcp::ComputerGatedBridges::new(
        Arc::new(crate::mcp_surface::ToolBridges {
            host: b.host.clone(),
            desktop: {
                let config = config.clone();
                Arc::new(move || config.desktop_settings())
            },
            computer: late_computer_hosts.clone(),
        }),
        config.clone(),
        computer_host.clone(),
    ));

    // The media generator and its ledger (wp-svc-misc-12..-29, wp-ai-svc-18, wp-ws-2). One routed JSON post, one `FileAccountProbe`.
    let selected_accounts: Arc<dyn easyhub_services::media::SelectedAccounts> = Arc::new(crate::compose_mcp::AccountPoolSelected(account_store.clone())); // async trait (wp-svc-misc-13): read per call, no snapshot
    let json_post = Arc::new(easyhub_services::media::adapter_http::RoutedJsonPost::new(routed_clients.clone()));
    let provider_layer = Arc::new(easyhub_services::media::provider_layer::ProviderLayer::new(easyhub_services::media::provider_layer::ProviderLayerDeps {
        http: http_send.clone(),
        post: json_post.clone(),
        io: credential_io,
        default_file: easyhub_services::media::provider_layer::ProviderLayer::default_file_of(account_store.clone()),
        versions: client_versions.clone(),
        registry: registry.clone(),
        now: easyhub_ai::client_versions::system_clock(),
        codex: easyhub_services::media::provider_layer::CodexClient {
            user_agent: client_ids.codex.user_agent.clone(),
            version: client_ids.codex.version.clone(),
            originator: easyhub_services::media::provider_layer::CodexProviderSession::originator_of(b.env.clone()),
            random_hex: Arc::new(|| rand::random::<[u8; 16]>().iter().map(|byte| format!("{byte:02x}")).collect()),
        },
    }));
    let acp_image: Arc<dyn easyhub_services::media::AcpImageBackend> =
        Arc::new(crate::acp_tools::AcpImageAdapter(easyhub_acp::image::AgentImageGen::new(acp_agents.clone())));
    // The Dreamina connector: the lane's sign-in check and catalog, its generations, and the connector settings.
    let dreamina = easyhub_services::media::Dreamina::new(
        Arc::new(easyhub_services::media::ProcessCli::new(
            b.tidy_processes.clone(),
            (b.env)("USERPROFILE").or_else(|| (b.env)("HOME")).filter(|home| !home.is_empty()).map(std::path::PathBuf::from),
            b.data_dir.clone(),
        )),
        &b.data_dir,
        b.tokens.durability_io,
    );
    let file_probe = Arc::new(easyhub_services::media::FileAccountProbe::new(easyhub_services::media::ProbeParts {
        data_dir: b.data_dir.clone(),
        lane: b.tokens.durability_io,
        now: now_ms.clone(),
        env: b.env.clone(),
        keys: Arc::new(easyhub_services::media::provider_layer::StoreKeys(media_keys.clone())), // the registry's own `ApiKeyStore`
        settings: Arc::new(easyhub_services::media::provider_layer::ConfigSettings {
            agent: {
                let config = config.clone();
                Arc::new(move || serde_json::Value::Object(config.agent()))
            },
        }),
        provider_auth: provider_layer.clone(),
        http: Arc::new(easyhub_services::media::RoutedCatalogHttp::new(routed_clients.clone())),
        revision: easyhub_services::media::provider_layer::catalog_revision(registry.clone()),
        acp_image: Some(acp_image.clone()),
        dreamina: Some(dreamina.clone()),
    }));
    let probe = Arc::new(easyhub_services::media::AccountedProbe(file_probe.clone()));
    // The layer's late cell: it asks this probe whether a login exists. Bound once, right here; `verify_bound` checks it.
    provider_layer.attach_probe(probe.clone());
    // `CodexProviderSession::for_account(&layer, file)`: a missing login answers Node's "OpenAI OAuth not authenticated" at `auth()`.
    let default_codex_file = account_store.credential_file("openai-oauth", "default").map_err(|e| ComposeError::AccountFile(e.to_string()))?; // new variant, with the flip
    let codex_sessions: easyhub_services::media::generator::CodexSessions = {
        let layer = provider_layer.clone();
        Arc::new(move |file: Option<&std::path::Path>| {
            let credential = match file {
                Some(path) => easyhub_ai::oauth::CredentialFile::new(path.to_path_buf(), credential_io),
                None => default_codex_file.clone(),
            };
            Arc::new(easyhub_services::media::provider_layer::CodexProviderSession::for_account(&layer, credential))
                as Arc<dyn easyhub_services::media::codex_image::CodexSession>
        })
    };
    // Empty `host`: the credential bindings a pristine unattended run hands the generator; the daemon is never one.
    let media_generator: Arc<dyn easyhub_services::media::MediaGenerator> =
        Arc::new(easyhub_services::media::StudioGenerator::new(easyhub_services::media::GeneratorParts {
            data_dir: b.data_dir.clone(),
            host: Vec::new(),
            selected: selected_accounts.clone(),
            accounts: probe.clone(),
            http: json_post.clone(),
            public: Arc::new(easyhub_services::media::RoutedPublicFetch::new(
                routed_clients.clone(),
                // The `WebLanes` the web tools are composed with (a plain pair of lane tokens, `easyhub_tools::web::WebLanes`).
                easyhub_tools::web::WebLanes { extract: b.tokens.cpu_interactive, dns: b.tokens.interactive_io },
            )),
            pacer: Arc::new(easyhub_services::media::TokioPacer),
            probe: file_probe.clone(),
            provider_auth: provider_layer.clone(),
            codex: codex_sessions,
            acp_image: Some(acp_image),
            dreamina: Some(dreamina.clone()),
        }));
    let media_ledger: Arc<dyn easyhub_services::media::MediaUsageLedger> = Arc::new(easyhub_services::media::QueuedLedger {
        sink: usage_sink.clone(),
        pricing: Arc::new(easyhub_ai::catalog::CatalogPricing(b.catalog.clone())),
        now: now_ms.clone(),
        new_id: Arc::new(easyhub_ai::registry::accounting::random_uuid),
        account_of: easyhub_services::media::ledger_account_of(b.data_dir.clone(), Vec::new(), selected_accounts.clone()),
    });

    // The one `ProviderAdmin`: the account services (`AccountActions::over`, the account domain) and `DomainSeams.provider_roster` hold this same
    // `Arc` (`impl ProviderRoster for ProviderAdmin`, wp-ai-admin-4). `new` takes `refresh`, `registry` and `config` (all built above) plus:
    let provider_admin: Arc<easyhub_core_domains::domains::ai_account::admin::ProviderAdmin> =
        easyhub_core_domains::domains::ai_account::admin::ProviderAdmin::production(easyhub_core_domains::domains::ai_account::production::AdminParts {
            oauth: oauth_wiring,
            builder: default_builder.clone(),
            vault: process.vault.clone(),
            config: config.clone(),
            refresh: refresh.clone(),
            registry: registry.clone(),
            oauth_usage: oauth_usage.clone(),
            io: credential_io,
            browser: crate::mcp_surface::UrlOpener::new(
                b.tokens.spawn_io,
                (b.env)("SystemRoot").or_else(|| (b.env)("WINDIR")),
                crate::mcp_surface::UrlOpener::is_wsl(&b.env),
            ),
        });
    // The one settings effects: `DomainSeams.settings_effects` and the MCP inputs hold this `Arc`.
    let settings_effects = crate::domain_seams::settings_effects::DaemonSettingsEffects::new(
        configured_shell.clone(),
        warmer.clone(),
        config.clone(),
        readiness.clone(),
        registry.clone(),
    );
    // wp-svc-misc-9: the voice runtime installer. The manifest is the raw JSON of the bundled file (`local.rs::voice_manifest` parses the same file for the voice service; read twice, once per owner).
    let voice_manifest: serde_json::Value = {
        let path = b.package_root.join("src").join("runtime").join("channels").join("data").join("voice-runtime-manifest.json");
        let shown = path.display().to_string();
        let text = easyhub_core_base::support::on_lane(b.tokens.interactive_io, &easyhub_rt::CancellationToken::new(), move |lane| {
            easyhub_fsio::read_to_string(lane, path)
        })
        .await
        .map_err(|error| ComposeError::VoiceManifest(format!("reading {shown}: {error:?}")))?
        .map_err(|error| ComposeError::VoiceManifest(format!("reading {shown}: {error}")))?;
        serde_json::from_str(&text).map_err(|error| ComposeError::VoiceManifest(format!("{shown} is not valid: {error}")))?
    };
    let voice_installer: Arc<dyn easyhub_services::voice::VoiceInstaller> = {
        Arc::new(easyhub_services::voice::ManagedVoiceInstaller::new(easyhub_services::voice::InstallerParts {
            data_dir: b.data_dir.clone(),
            manifest: voice_manifest.clone(),
            platform_keys: easyhub_services::tidy::install::platform_key_candidates(),
            env_vars: std::env::vars().collect(),
            pid: std::process::id(),
            durability: b.tokens.durability_io,
            maintenance: b.tokens.maintenance_io,
            now: now_ms.clone(),
        }))
    };
    let visualize_panes = Arc::new(easyhub_exthost::VisualizePanes::default());
    let browser_input = Arc::new(easyhub_exthost::InputGateSlot::default());
    // The desktop's screen reports (a display changed, the pill's Stop), bound to the phone's screen sessions once they are composed (below).
    let screen_events = Arc::new(crate::compose_screen::ScreenEventsCell::default());
    let connections_power: Arc<crate::compose_connections::LateConnectionsPower> = Arc::default();
    let seams = DomainSeams {
        provider_roster: provider_admin.clone(),
        quota_resume: quota_store.clone(),
        feature_activity: Arc::new(crate::compose_mcp::BridgeActivity::new(b.env.clone(), bridges.clone())),
        live_route: live_route.clone(), // a late cell: SessionRoutePositions::new takes the built directory (flip-ce-2 LateLiveRoute)
        settings_effects: settings_effects.clone(),
        feature_effects: crate::domain_seams::feature_effects::DaemonFeatureEffects::new(
            crate::domain_seams::office_fonts::OfficeFonts::new(
                Arc::new(easyhub_services::local_provider::assets::ReqwestFetcher::default()),
                b.tidy_processes.clone(),
                b.tokens.durability_io,
                crate::domain_seams::office_fonts::FontDirs::for_host(&|name| (b.env)(name), &home),
                std::env::vars().collect(),
            ),
            config.clone(),
            readiness.clone(),
            registry.clone(),
            gauge.clone(),
            surface_generation.clone(),
            acp_agents.clone(),
        ),
        local: crate::compose_domains::LocalSeams {
            media_generator,
            media_ledger,
            dreamina: Some(dreamina.clone()),
            voice_installer,
            // wp-svc-misc-31: the hint line of the thread that asked for `voice/toggleVoice` (Node `setProgressHint`); published through the directory's ThreadState (late form here).
            voice_progress: Arc::new(crate::domain_seams::thread_progress_hints::ThreadProgressHints::new(Arc::new(
                easyhub_core::run_host::compose_parts::LateThreads(late.clone()),
            ))),
            voice_prompt: Some(Arc::new(DirectoryVoicePromptSource(late.clone()))),
        },
        user_activity: user_activity.clone(),
        draft_routes: Arc::new(crate::compose_domains::AcpDraftStandby::new(acp_agents.clone())),
        remote: built_remote.runtime.clone(),
        connections_power: connections_power.clone(),
        local_target: late_dialer.clone(), // bound by `serving::start` once the connection hub exists (true cycle: hub is built after compose)
        notification_clicks: Arc::new(crate::domain_seams::notification_clicks::LoggedClicks),
        screen_events: screen_events.clone(),
        browser_surfaces: Arc::new(crate::domain_seams::browser_surfaces::FeedSurfaces::new(easyhub_core_session::session::terminal_host::AppFeedOpen::new(
            b.sections.clone(),
            b.presence.clone(),
        ))),
        visualize_panes: visualize_panes.clone(),
        browser_input: browser_input.clone(),
        instructions_changed: crate::domain_seams::profile_changes::InstructionsAnnounce::new(gauge.clone(), Arc::default()),
        plugins: PluginSeams {
            host: extension_host.clone(),
            git: crate::domain_seams::git::ProcessGit::new(b.tidy_processes.clone(), tokio::runtime::Handle::current(), b.data_dir.clone()),
            announce: plugins_announce.clone(),
        },
        setup_ui: late_setup_ui.clone(), // TRUE CYCLE (pool -> setup tool -> SetupRequests -> setup_ui -> directory -> pool): bound after `TurnPath::new`
        network_proxy,
        routed_clients,
        system_proxy: net.system.clone(),
        session_cwds: Arc::new(crate::compose_domains::HeaderCwds(late_headers.clone())),
        compaction_host: config_hosts.clone(),
        workflow_host: config_hosts.clone(),
    };
    (
        acp_agents,
        acp_providers,
        acp_next,
        facts,
        provider_facts,
        routes,
        unsupported,
        main_route,
        model_list,
        model_catalog,
        web_search_models,
        route_context,
        agent_profile,
        agent_channels,
        chat_routes,
        route_setter,
        agent_list_changed,
        agent_effects,
        agents,
        agent_listed,
        thread_deletions,
        config_hosts,
        built_remote,
        screen,
        toast_style,
        resource_claims,
        notifier_input,
        notify_engine,
        audience,
        push_sink,
        held_home,
        held_requests,
        late_computer_hosts,
        bridge_files,
        computer_host,
        bridges,
        selected_accounts,
        json_post,
        provider_layer,
        dreamina,
        file_probe,
        probe,
        provider_admin,
        settings_effects,
        voice_manifest,
        visualize_panes,
        browser_input,
        screen_events,
        connections_power,
        seams,
    )
}

{
    let boot = b.log.clone();
    boot.boot_mark("real-core-start");
    // ---- 1. state, config ---------------------------------------------------------------------
    let (state, config, defaults_separation) = open_state_and_config(&b).await?;
    // Node's `surfaceGeneration`: the extension and feature seams move it, the Lead's surface host checks an empty thread against it.
    let surface_generation = easyhub_core::run_host::surface_host::SurfaceGeneration::default();

    // ---- 2. policy, hub, hook bus; the late views and the one secret input ---------------------
    let PolicyParts { policy: _, connectors, grants, connector_policy } = build_policy(&b.tokens, &b.data_dir);
    // The connector policies on disk at start; a call and a turn read them again as saved (`ConnectorPolicy::refresh`).
    connector_policy.reload().await;
    // The hook event log (`createHookEventLog`, the hook bus's observer) and the one `HookStatus` over it that the doctor and the `hooks` status read; the first
    // config lookup starts at the process's directory. The bus emits into this log (run-host-34).
    let startup_cwd = std::env::current_dir().map_err(ComposeError::StateDir)?; // the folder the daemon started in: a session with no folder of its own runs hooks here
    let hook_log = crate::domain_seams::hook_status::HookEventLog::new(startup_cwd.clone());
    let hook_status = crate::domain_seams::hook_status::HookStatus::new(b.data_dir.clone(), b.tokens.maintenance_io, hook_log.clone(), hook_log.clone());
    let McpParts { hub, hook_bus } = build_mcp(&b.tokens, &b.data_dir, b.process_manager.clone(), hook_log.clone());
    // The one `DesktopNotices` (the `notice` section): the sessions report turn ends and failed saves, the connector hub its sign-in problems (flip-gaps-ai-3).
    let desktop_notices = easyhub_core_domains::notify::desktop_notice::DesktopNotices::new(state.publisher.clone());
    hub.set_sign_in_notices(Arc::new(easyhub_core::run_host::desktop_notices::ConnectorDesktopNotices(desktop_notices.clone())));
    // `serverConnector` and the tool-name resolver of the connector policy read the hub as it is when a call is judged: a catalog
    // connector's high-risk tools ask, and a name cut with a hash suffix is told back to its server and tool.
    connector_policy.set_server_connectors({
        let hub = hub.clone();
        Arc::new(move |server: &str| hub.connector_of(server))
    });
    connector_policy.set_resolver({
        let hub = hub.clone();
        Arc::new(move |name: &str| hub.resolve_any(name))
    });
    let late = Arc::new(LateDirectory::default());
    hook_bus.bind_scopes(compose_parts::hook_scope(late.clone())).map_err(|_| ComposeError::AlreadyBound("hook scopes"))?;
    // `sessionProjectPaths`: a project's connector switches apply where a loaded thread runs, read off its live header.
    connector_policy.set_thread_paths({
        let late = late.clone();
        Arc::new(move |thread: &easyhub_core_api::ids::ThreadId| {
            late.live_header(thread.as_str()).map_or_else(Vec::new, |header| easyhub_mcp::permissions::session_project_paths(&header))
        })
    });
    // The PreToolUse bridge (`attachSessionHooks` `beforeToolHook`): the tool gate asks the hook bus before every call, so a hook's deny or ask reaches the model and the failure log.
    let reviewer = easyhub_tools::policy::reviewer::build_pre_approval_reviewer_from_json(config.get("preApprovalReviewer").as_ref(), &*b.env)
        .map_err(ComposeError::Config)?;
    let policy = {
        let common = compose_parts::hook_common(late.clone());
        let source: easyhub_mcp::pre_tool::CommonSource = Arc::new(move |thread: &easyhub_protocol::ThreadId| common(thread.as_str()));
        // `describeEmails` (human-gate/gate.mjs): a mail or trash card of the Gmail connector names the account and the messages, asked of the connector's server.
        let enricher = Arc::new(easyhub_mcp::policy::GmailCardEnricher::new(hub.clone()));
        let mut policy = easyhub_tools::policy::ToolPolicy::new(grants.clone(), connectors.clone())
            .with_hook(Arc::new(easyhub_mcp::pre_tool::BusPreToolHook::new(hook_bus.clone(), source)))
            .with_enricher(enricher);
        if let Some(reviewer) = reviewer {
            policy = policy.with_reviewer(reviewer);
        }
        Arc::new(policy)
    };
    // The heartbeat state file: the user-activity probe and the `session` tool's suggestions share the one store.
    let heartbeat_store = easyhub_services::bots::beat::HeartbeatStore::new(easyhub_services::bots::state_json::StateJson::new(
        b.data_dir.join("heartbeat.json"),
        b.tokens.durability_io,
    ));
    // The one UserActivity: the setup/user-activity domain and Mixy's heartbeat both read it (heartbeat-1).
    let user_activity = easyhub_services::bots::beat::UserActivity::new(heartbeat_store.clone(), Arc::new(easyhub_services::scheduler::SystemClock));
    // The lifecycle serving::start builds after compose() (flip-caller-1): the fencing ownership below, the service-call count, the memory-agent run watch, the sessions' hold on turn
    // starts and their busy turns, and the running background shells (exec_events) read it. The flip hands this Arc to ComposedCore (its lifecycle field) so serving::start binds the
    // same cell; it is not in verify_bound (bound after compose(), before the listener accepts). Running work begun before the bind is said in the daemon log.
    let late_lifecycle = Arc::new(crate::late_lifecycle::LateLifecycle::logging(b.log.line_log()));
    // flip-caller-3: the ONE ownership every consumer takes: the data-dir lock whose failed revalidation at a durability barrier moves the core to Fenced (Node's owner-lock watcher, replaced per LR §2.3-2.4).
    let ownership: Arc<dyn easyhub_core_api::domain::ownership::Ownership> = Arc::new(crate::fencing_ownership::FencingOwnership::new(
        b.ownership.clone(),
        late_lifecycle.clone(),
        b.data_dir.join(crate::ownership::LOCK_FILE),
        b.log.line_log(),
    ));
    let late_setup_ui = Arc::new(crate::late_session::LateSetupUi::default());
    let live_route = Arc::new(crate::late_live_route::LateLiveRoute::default()); // flip-ce-2
    // The schedule table and the webhook endpoint table: rows are meta keys in the core state store; ONE instance each, shared by every consumer
    // (`StoreRoutineRecords`, the channel runtime/admin, the home schedule runner, the webhook service). Production, no new code (flip-ce-misc).
    let schedule_store =
        Arc::new(easyhub_services::scheduler::StateScheduleStore::new(b.core_state.clone(), Arc::new(easyhub_services::scheduler::SystemClock)));
    let schedules: Arc<dyn easyhub_services::scheduler::ScheduleRecords> = schedule_store.clone();
    let webhook_store =
        Arc::new(easyhub_services::webhooks::records::StateWebhookStore::new(b.core_state.clone(), Arc::new(easyhub_services::scheduler::SystemClock)));
    let webhooks: Arc<dyn easyhub_services::webhooks::EndpointRecords> = webhook_store.clone();
    let tool_surface = Arc::new(crate::late_tool_surface::LateToolSurface::default()); // flip-ce-2
    // The unattended-run registry the setup tool's held requests read AND the turn path takes (run-host-29), over the late run stamps; and the tool exclusions
    // the pool's catalog, the sessions' surfaces and the path share.
    let unattended =
        easyhub_core::run_host::unattended::UnattendedRunRegistry::new(Arc::new(easyhub_core::run_host::compose_parts::LateRunStamps(late.clone())));
    let exclusions = Arc::new(easyhub_core_session::session::SessionToolExclusions::new());
    // The three seams whose impls need the directory, in parts built before it (wp-session-28, `late_seams.rs`): bound right after `TurnPath::new`.
    let agent_evidence = Arc::new(crate::late_seams::LateAgentEvidence::default());
    let session_facts = Arc::new(crate::late_seams::LateSessionFacts::default());
    // Node's `rt.closeRequested`: set by `quiesce()` first thing in the runtime close (teardown.mjs:99-100), which the session service's stop
    // reaches (`entries.destroy` -> close, session-service.mjs:263-271). Here: cancelled at the start of the session directory's shutdown step
    // (`Real::session_shutdown_step`), not at the end of the stop (`b.cancel`).
    let close_requested = tokio_util::sync::CancellationToken::new();
    let maintenance_stop = b.cancel.child_token();
    let worktree_stop = b.cancel.child_token(); // `WorktreeMaintenance::start(.., cancel)` takes this; the boot step starts it with the maintenance schedule
    // One instance each of what several seams share.
    let heartbeats = easyhub_services::bots::HeartbeatSessions::new();
    let extension_host = crate::compose_mcp::LateExtensionHost::new();
    let late_dialer = Arc::new(crate::domain_seams::remote::LateDialer::default());
    let build_version = crate::compose_domains::package_version(&b.package_root, b.tokens.interactive_io).await;
    let plugins_announce = crate::domain_seams::plugin_announce::plugins_announce(b.data_dir.clone(), b.tokens.durability_io);
    let late_threads = Arc::new(LateThreads(late.clone()));
    let late_headers = Arc::new(LateHeaders(late.clone()));
    let secret = secret_input();
    let clock: Arc<dyn easyhub_core_session::session::Clock> = Arc::new(easyhub_core_session::session::SystemClock);
    // The agent crate's `Clock` trait is a second trait with the same one method; this is the one clock under it.
    let clock_agent: Arc<dyn easyhub_agent::env::Clock> = Arc::new(crate::compose_mcp::AgentClock(clock.clone()));

    // `os.homedir()` and the folder unclassified tasks run in (`<userData>/workspace/unclassified`, `session-host.ts`).
    let documents = Arc::new(easyhub_exthost::ExtDocumentText::new(b.ext_host.clone()));
    let home = std::env::home_dir().ok_or(ComposeError::NoHome)?;
    // `easyhubHome()`: `EASYHUB_HOME`, else `~/.easyhub` (the layout `server_ensure` hands the daemon); the conversation transcripts live under its `projects`.
    let easyhub_home = (b.env)("EASYHUB_HOME").filter(|v| !v.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".easyhub"));
    // A profile migrated from Node keeps the folder its tasks already ran in (the migration records it as
    // `desktop.unclassifiedWorkspaceRoot`); without it a new install starts in `<userData>/workspace/unclassified`.
    let task_workspace = recorded_task_workspace(config.get(easyhub_protocol::config::keys::DESKTOP_UNCLASSIFIED_WORKSPACE_ROOT))
        .unwrap_or_else(|| b.user_data_dir.join("workspace").join("unclassified"));
    let workspace_task_folder = task_workspace.clone();
    crate::compose::create_dir(&b.tokens, task_workspace.clone()).await.map_err(ComposeError::StateDir)?;
    // The local provider needs only the data folder, the process manager, the config and the stop token.
    let local_provider = build_local_provider(&b.data_dir, &b.tidy_processes, &config, &b.cancel).map_err(ComposeError::ComposeDomains)?;
    // The one network stack (wp-ai-svc-13): after Config is open, before `ProcessServices` and `compose_domains`.
    let net = easyhub_ai::netproxy::stack::NetworkStack::new(easyhub_ai::transport::KeepaliveSchedule::SPEC, b.tokens.cpu_bulk);
    boot.boot_mark("before-network-proxy");
    net.start(&easyhub_ai::service::network_proxy::NetworkProxyStore::network_proxy(&config)).await;
    let _network_follow = net.follow(Arc::new(config.clone()), config.changes()); // kept for the daemon's life
    let (network_proxy, routed_clients) = (net.policy.clone(), net.clients.clone());
    // The one usage ledger source (wp-ai-admin-1 `LedgerSource::get()`): `ProcessInputs.ledger` (the registry's accounting) and
    // `LocalSeams.media_ledger` (wp-svc-misc-24 `QueuedLedger`) both write through it, and it is asked per row, as Node asks `getUsageLedger()`.
    // The `usage` section (DS §15 P7): every ledger the source opens publishes its statistics and, once `usage_push.dashboard` is bound below, the dashboard,
    // through the one publisher; the statistics are read with the clock `getUsageStats` uses.
    let usage_push =
        easyhub_core::run_host::usage_stats_feed::UsagePush::new(state.publisher.clone(), Arc::new(easyhub_core_domains::domains::ai_account::usage::now_ms));
    let ledger_source = easyhub_core::run_host::ledger_source::LedgerSource::new(
        Arc::new(easyhub_ai::registry::keys::ProcessEnv),
        b.data_dir.clone(),
        b.tokens,
        Arc::new(easyhub_core_base::pricing::ledger_pricer::CatalogPricer::ungated(&b.catalog)),
        usage_push.clone(),
    );
    let usage_sink: Arc<dyn easyhub_ai::registry::accounting::UsageSink> = Arc::new(crate::compose_mcp::SourcedSink(ledger_source.sink()));
    let now_ms_epoch: Arc<dyn Fn() -> u64 + Send + Sync> = easyhub_ai::client_versions::system_clock(); // Date.now() for the OAuth wiring
    let now_ms: Arc<dyn Fn() -> i64 + Send + Sync> = {
        let clock = clock.clone();
        Arc::new(move || clock.now_ms())
    };
    // ---- 3. the local provider, process services, registry and readiness (plain build order) --
    // The three stores several parts share, each built once: the blob store (one instance), the process's sensitive-value
    // store (memory's search copy and the session turns share it), and the route exclusions the tool pool's catalog and the sessions' tool surfaces read.
    let blobs = easyhub_store::blobs::BlobStore::new(&b.data_dir);
    // The attachment ports (flip-attach-1..4), all over the ONE `blobs`: the reader is the one `ProcessInputs.attachments` takes.
    let attachments: Arc<dyn easyhub_ai::service::model_proxy_inline::AttachmentReader> =
        Arc::new(easyhub_core_domains::domains::ai_admin::model_proxy::StoreAttachments { store: blobs.clone(), interactive: b.tokens.interactive_io });
    let store_blobs: Arc<dyn easyhub_agent::compact::blob_reads::BlobReads> =
        Arc::new(easyhub_core::run_host::attachment_store::StoreBlobs::new(blobs.clone(), &b.tokens));
    let attachment_files = Arc::new(easyhub_core::run_host::attachment_store::StoreFiles::new(blobs.clone(), &b.data_dir, &b.tokens));
    let attachment_facts: Arc<dyn easyhub_core::run_host::media::AttachmentFacts> =
        Arc::new(easyhub_core::run_host::attachment_store::StoreFacts::new(blobs.clone(), &b.tokens).with_documents(documents.clone()));
    // The one observed-file / read-cache state of the read, edit and apply_patch tools (and the purge hooks, the workspace host): persisted under
    // `<data>/read-snapshots`. NOT here: `FileSnapshotPersist::sweep_stale` (30-day sweep, blocking `std::fs`): it must run once at boot as a lane job.
    let snapshot_persist = Arc::new(easyhub_core::run_host::read_snapshots::FileSnapshotPersist::new(&b.data_dir));
    let read_state =
        Arc::new(easyhub_tools::fs::ReadState::new(Some(easyhub_tools::fs::read_state::Persistence::new(snapshot_persist.clone(), b.tokens.durability_io))));
    // The sessions' result caches (Node's `read-cache.mjs` maps): they live as long as the session, so one value serves every run, the manual
    // compaction and the workspace change; a session the read state releases or forgets loses them.
    let reuses: Arc<easyhub_core::run_host::result_reuse::LiveReuses> = Arc::default();
    reuses.bind(&read_state);
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    let process = ProcessServices::production(ProcessInputs {
        attachment_facts: attachment_facts.clone(),
        config: config.clone(),
        catalog: b.catalog.clone(),
        network: network_proxy.clone(),
        lanes: b.tokens,
        plugin_data: b.data_dir.clone(),
        home_dir: home.clone(),
        build_version: build_version.clone(),
        ledger: ledger_source.sink(),
        sessions: Arc::new(compose_parts::DirectoryHeaders(late.clone())),
        local_provider: local_provider.clone(),
        documents: documents.clone(),
        attachments: attachments.clone(),
    })
    .await
    .map_err(ComposeError::Process)?;
    // One `ConfiguredShell` and one `Warmer` per process: the settings effects, the purge hooks and
    // (for the shell) the exec shell resolver share them.
    let configured_shell = b.configured_shell.clone(); // the exec runtime's own, not a second one
    // The registry's builder inputs, keeping the link, the client versions and the identity they were built with (the media layer reuses them).
    let (builder_env, builder_shared) = easyhub_core::run_host::builder_env::builder_env_shared(&process);
    // Read from the builder inputs before the registry takes them: the media lanes' key store and the provider gate switch.
    let (media_keys, gated_off) = (builder_env.keys.clone(), builder_env.gated_off.clone());
    // `EASYHUB_MODEL_PROXY=client`: this server holds no model credentials, and every provider is the connected PC's.
    let model_proxy_client_mode = easyhub_core::run_host::process::remote_client(&*process.env);
    let model_proxy_client = model_proxy_client_mode.then(|| compose_parts::ModelProxyClient {
        transport: Arc::new(easyhub_core_domains::domains::ai_admin::model_proxy_service::HostProxyTransport { host: b.host.clone() }),
        attachments: attachments.clone(),
        providers: Arc::new(easyhub_core::run_host::proxy_providers::HostProxyProviders::for_registry(b.host.clone(), b.client_epoch.clone(), now_ms.clone())),
    });
    let (registry, default_builder) =
        compose_parts::provider_registry(&process, builder_env, Arc::new(easyhub_exthost::ExtImageCodec::new(b.ext_host.clone())), model_proxy_client); // run-host-26
    // The registry's own routed link, `ClientVersions` and client identity (`builder_env.http`, per wp-ai-svc), not a second set.
    let (http_send, client_versions, client_ids) = (builder_shared.http.clone(), builder_shared.versions.clone(), builder_shared.identity.clone());
    let readiness = easyhub_ai::catalog::ProviderReadiness::new(registry.clone(), b.catalog.clone());
    // The providers of the loaded config (`loadConfig().providers`): the runtime's own provider config that
    // `ensure_providers_ready(None)` initializes, and the view the dashboards and the model lists read.
    let effective = Arc::new(easyhub_ai::registry::effective::EffectiveProviders::new(default_builder.clone(), media_keys.clone(), process.env.clone()));
    // `getConfig()` of the runtime: the loaded config, which the Main route resolves over and the sync task rebuilds.
    let loaded_config = Arc::new(easyhub_core_domains::domains::ai_admin::provider_sync::LoadedConfig::new(
        easyhub_core_domains::domains::ai_admin::provider_sync::load_config(&config, &effective).await.map_err(ComposeError::Providers)?,
    ));
    let loaded_providers = loaded_config.providers();
    readiness.set_providers(loaded_providers.clone());
    // The runtime's own provider config follows the loaded config.
    let _provider_sync = easyhub_core_domains::domains::ai_admin::provider_sync::spawn_provider_sync(
        config.clone(),
        effective.clone(),
        readiness.clone(),
        loaded_config.clone(),
        b.cancel.child_token(),
    );
    // In the client mode the provider set is the PC's: a PC that connects (another one, or the same one again) is read
    // afresh, as Node's registry init reads the PC's config once per client generation. A PC leaving changes nothing here:
    // the providers stay, and a send with no PC fails as such.
    if model_proxy_client_mode {
        let (readiness, host, mut epoch, stop) = (readiness.clone(), b.host.clone(), b.client_epoch.client_epoch(), b.cancel.child_token());
        drop(easyhub_rt::spawn("model-proxy.providers", easyhub_rt::TaskClass::Work, async move {
            while stop.run_until_cancelled(epoch.changed()).await.is_some_and(|changed| changed.is_ok()) {
                if host.serves(easyhub_core_api::HostCapability::ModelProxy) {
                    // A PC that left again before it answered is read when the next one comes.
                    let _ = readiness.reinit_providers(|| None).await;
                }
            }
        }));
    }

    // The stores the warm gate, the resume timer, the media layer and the provider admin share (built here, ahead of step 5: the warmer\n    // needs the gate, and the gate needs the registry above).
    // The one `quota-resume.json` store: the setup tool's switch (`DomainSeams.quota_resume`, wp-config-setup-1), the goal
    // suspension notes and the resume timer all hold this `Arc`.
    let quota_store = Arc::new(
        easyhub_core_base::quota_resume::QuotaResumeStore::open(&b.data_dir, b.tokens.durability_io, b.cancel.child_token())
            .await
            .map_err(ComposeError::QuotaResume)?,
    );
    // The `quotaAutoResume` switch going off, by whichever writer, drops every pending resume (Node's `setQuotaAutoResumeEnabled`); held for
    // the daemon's life and stopped with the daemon's token.
    let _quota_follow = easyhub_core_agents::setup::QuotaAutoResume::new(config.clone(), quota_store.clone()).follow(b.cancel.child_token());
    // The one `AccountStore` over the data dir: `ProviderAdmin`, the provider layer's default credential files and the selected-account fact share it.
    let credential_io = easyhub_ai::oauth::CredentialIo { read: b.tokens.interactive_io, write: b.tokens.durability_io };
    // Over the process environment, as the provider layer's store is: a send and a usage reading use the same credential.
    let account_store = easyhub_ai::accounts::AccountStore::new(b.data_dir.clone(), credential_io).with_env(process.env.clone());
    // wp-ai-svc-21 (`ai_account/production.rs`): every input is the host's one instance. Order: builder -> registry -> effects -> admin.
    let oauth_wiring = Arc::new(easyhub_core_domains::domains::ai_account::production::OAuthWiring {
        accounts: account_store.clone(),
        http: http_send.clone(), // BuilderEnv.http (`builder_shared.http`)
        pace: Arc::new(easyhub_ai::oauth::SystemPace),
        file: easyhub_core_domains::domains::ai_account::production::OAuthWiring::files_of(account_store.clone()),
        io: credential_io,
        plugin_data: b.data_dir.clone(),
        versions: client_versions.clone(),
        now_ms: {
            let epoch = now_ms_epoch.clone();
            Arc::new(move || epoch() as i64)
        },
        env: process.env.clone(),
        cli_auth: easyhub_core_domains::domains::ai_account::production::OAuthWiring::default_cli_auth(),
    });
    // The one `OAuthUsage` (`easyhub_ai::service::oauth_usage`, `OAuthUsage::new(UsageDeps)`): the warm gate's snapshots, the account rotation,
    // `ProviderAdmin`, the account services and the quota usage reading all hold this Arc. The constructor exists; its four ports have test fakes only.
    let oauth_usage = easyhub_ai::service::oauth_usage::OAuthUsage::new(easyhub_ai::service::oauth_usage::UsageDeps {
        http: Arc::new(easyhub_ai::service::usage_ports::RoutedUsageHttp::new(http_send.clone())), // wp-ai-admin-7: `redirect: 'error'` over the routed link
        source: Arc::new(
            easyhub_ai::service::usage_ports::ProviderUsageSource::new(account_store.clone(), http_send.clone())
                .with_versions(client_versions.clone())
                .with_cursor_api(media_keys.clone(), {
                    let loaded_config = loaded_config.clone();
                    Arc::new(move || {
                        let providers = loaded_config.providers();
                        let cursor = providers.get("cursor-api");
                        let field = |name| cursor.and_then(|cfg| cfg.get(name)).and_then(serde_json::Value::as_str).map(str::to_owned);
                        easyhub_ai::registry::keys::KeyConfig { api_key: field("apiKey"), api_key_env: field("apiKeyEnv") }
                    })
                }),
        ),
        grok: Arc::new(easyhub_ai::service::usage_ports::GrokVersionHeaders::new(client_versions.clone())), // the minimum learned from a 426 reaches the next usage request
        history: Arc::new(easyhub_core::run_host::quota_history::LedgerQuotaHistory::new(ledger_source.clone())),
        store: account_store.clone(),
        io: credential_io,
        log: b.log.line_log(),
        data_dir: b.data_dir.clone(),
    });
    // The one model broker, and with it the one `Admission` (wp-ai-svc-24): `AccountGate`, `ProviderEffects` and every send take
    // `broker.admission()`; nothing else calls `Admission::new()`.
    let broker =
        Arc::new(easyhub_ai::broker::ModelBroker::new(Arc::new(easyhub_ai::admission::Admission::new()), Arc::new(easyhub_ai::retry::StandardRetryDecider)));
    let admission = broker.admission().clone();
    // The provider setup chain (wp-ai-svc-23/-25): oauth providers -> gatherer -> cached setup -> dashboards -> effects -> refresh.
    let oauth_providers = easyhub_core_domains::domains::ai_account::production::oauth_providers(&oauth_wiring); // the same Vec `ProviderAdmin` holds
    // wp-ai-svc-27: ONE tracked secret store. The vault goes over it (`AnnouncingStore`, below, at the config-setup seam) and the status holder reads it, so the retry
    // probe notes its outcome. The desktop notice raise is the daemon's `notice` section (`DesktopNotices`, the one built at the top of this function).
    boot.boot_mark("before-secret-changes");
    let secret_changes = easyhub_core_config::config::secret_changes::SecretChanges::open(config.clone()).await;
    let (keychain_store, keychain_tracker) = tracked_secret_store(b.tokens.durability_io, &b.data_dir, &desktop_notices);
    // One Gmail app-password check and mail access for the connector's verify step and for its MCP server, which answers the
    // connector's reserved address in this process and reads the password from the keychain on each request.
    let gmail_mail = Arc::new(easyhub_mcp::gmail_verify::GmailAppPassword::default());
    hub.set_gmail_server(Arc::new(easyhub_mcp::gmail_app_password::GmailMcp::new(gmail_mail.clone(), keychain_store.clone())));
    let keychain_live: Arc<dyn easyhub_core_domains::domains::ai_account::setup_cache::KeychainLive> =
        Arc::new(easyhub_core_domains::domains::ai_account::keychain_live::HolderLive::new(
            keychain_tracker,
            keychain_store.clone(),
            b.tokens.durability_io,
            b.data_dir.clone(),
        ));
    // The catalog itself: each provider's reason is the one its latest listing left in the snapshot, beside its rows.
    let catalog_failures: Arc<dyn easyhub_core_domains::domains::ai_account::setup_overlays::CatalogFailures> = b.catalog.catalog();
    let overlays =
        Arc::new(easyhub_core_domains::domains::ai_account::setup_overlays::LiveOverlays { failures: catalog_failures, keychain: keychain_live.clone() });
    let gatherer = Arc::new(easyhub_core_domains::domains::ai_account::setup_world::SetupGatherer {
        // `displayConfig: () => getConfig()` (config-lifecycle.mjs:399): the live config the daemon holds, never a re-read from disk.
        config: {
            let config = config.clone();
            Arc::new(move || serde_json::Value::Object(config.agent()))
        },
        developer: {
            let config = config.clone();
            Arc::new(move || config.agent().get("developer").cloned().unwrap_or(serde_json::Value::Null))
        },
        env: process.env.clone(),
        keys: media_keys.clone(), // the registry's `ApiKeyStore`
        vault: process.vault.clone(),
        accounts: account_store.clone(),
        providers: oauth_providers,
        builder: default_builder.clone(),
        keychain: keychain_live.clone(),
        local: Arc::new(crate::compose_mcp::LocalStatusOf(local_provider.clone())),
        proxy: Arc::new(easyhub_core::run_host::proxy_providers::HostProxyProviders::new(b.host.clone(), b.client_epoch.clone(), now_ms.clone())),
    });
    // The warm-up slot and the host around the setup (`setup_host.rs`). The slot warms the setup that holds the host: a true cycle, bound below.
    let setup_warmup = crate::setup_host::SetupWarmup::new(
        crate::setup_host::warmup_delay_ms(&*b.env),
        {
            let closing = close_requested.clone();
            Arc::new(move || closing.is_cancelled())
        },
        Arc::new(crate::setup_host::TracedMarks),
    );
    let setup_host = Arc::new(crate::setup_host::DaemonSetupHost { env: b.env.clone(), config: config.clone(), warmup: setup_warmup.clone() });
    let provider_setup =
        Arc::new(easyhub_core_domains::domains::ai_account::setup_cache::CachedProviderSetup::new(gatherer, keychain_live.clone(), overlays, setup_host));
    setup_warmup.bind(provider_setup.clone()).map_err(|_| ComposeError::AlreadyBound("provider setup warm-up"))?;
    let dashboards = easyhub_core_domains::domains::ai_account::dashboards::Dashboards::new(Arc::new(crate::setup_host::SetupSourceOf {
        setup: provider_setup.clone(),
        config: config.clone(),
        effective: effective.clone(),
    }));
    // The provider model cache's warm (`scheduleProviderModelWarmup` and the account flows' `warmProviderModelCache`): built here for the effects, bound to the list and the gates below.
    let model_warmup = easyhub_core_domains::domains::ai_admin::model_warmup::ModelWarmup::new(
        easyhub_core_domains::domains::ai_admin::model_warmup::WarmupConfig::from_env(&*b.env),
    );
    // The statusline usage warm-up (`scheduleStatuslineUsageWarmup`): built here for the prewarm signals, bound to the route and the usage service once those exist.
    let statusline_warmup = easyhub_core_domains::domains::ai_admin::statusline_warmup::StatuslineWarmup::new(&*b.env);
    // The provider initialization warm (`scheduleProviderWarmup`, opt-in): built here for the prewarm signals, bound with the gates below.
    let provider_warmup = easyhub_core_domains::domains::ai_admin::provider_warmup::ProviderWarmup::new(
        easyhub_core_domains::domains::ai_admin::provider_warmup::ProviderWarmupConfig::from_env(&*b.env),
    );
    let provider_init = Arc::new(crate::prewarm_world::DaemonProviderInit {
        keychain: keychain_live.clone(),
        config: config.clone(),
        loaded: loaded_config.clone(),
        readiness: readiness.clone(),
    });
    let provider_effects = easyhub_core_domains::domains::ai_account::auth_refresh::ProviderEffects::new(
        config.clone(),
        readiness.clone(),
        admission.clone(),
        dashboards.clone(),
        model_warmup.clone(),
    );
    // Node's one `invalidateProviderCaches()` also drops the setup cache: the effects the flow runs are `ProviderEffects` plus that drop.
    let refresh: Arc<dyn easyhub_core_domains::domains::ai_account::collaborators::AuthRefresh> =
        easyhub_core_domains::domains::ai_account::auth_refresh::AuthRefreshFlow::new(Arc::new(crate::setup_host::CachesWithSetup {
            inner: provider_effects,
            setup: provider_setup.clone(),
        }));
    // `change.providers` of the config-change effects (`config-change-effects.mjs:157-163`): a change of the stored providers,
    // the developer options or a provider secret releases the admission cooldowns and syncs the registry to the reloaded record.
    // It follows the config for the daemon's life.
    let _provider_changes = easyhub_core_domains::domains::ai_account::provider_changes::spawn_provider_changes(
        config.clone(),
        secret_changes.clone(),
        Arc::new(easyhub_core_domains::domains::ai_account::provider_changes::LiveProviderEffects {
            admission: admission.clone(),
            readiness: readiness.clone(),
            warn: b.log.console_warn_sink(),
            config: config.clone(),
            effective: effective.clone(),
            loaded: loaded_config.clone(),
        }),
        easyhub_core_domains::domains::ai_account::provider_changes::RETRY_DELAYS.to_vec(),
    );
    // The one side-question store and what a capture reads; `SideWiring` hands out the request source, the next-request source (the warmer's and `TurnPathParts.next`) and the questions service.
    let side_store = Arc::new(easyhub_core::run_host::side_question_store::SideQuestionStore::new());
    let side_wiring = easyhub_core::run_host::side_wiring::SideWiring::new(easyhub_core::run_host::side_requests::SideRequests {
        store: side_store.clone(),
        caching: Arc::new({
            let catalog = b.catalog.clone();
            move |provider: &str, model: &str| catalog.prompt_caching(provider, model) // `getCachedModelInfo(model) ?? getModelMetadataSync(model, provider)` (catalog/service.rs)
        }),
        docs: documents.clone(),
        reader: attachments.clone(),
        facts: attachment_facts.clone(),
        clock: clock_agent.clone(),
    });
    // wp-ai-svc-warm-1..-7: the gate a warm passes before it spends a model call.
    let rotation = Arc::new(easyhub_ai::accounts::rotation::AccountRotation::new(
        account_store.clone(),
        Arc::new(oauth_usage.clone()),
        Arc::new(easyhub_ai::oauth::SystemPace),
    ));
    // The sends of every account provider walk their roster with this one rotation (`createAccountPoolProvider`): a quota refusal blocks the account and the next one serves the same request.
    default_builder.bind_account_rotation((*rotation).clone());
    // A provider with no roster is refused before the wire on its stored plan reading once that proves the window spent.
    default_builder.bind_usage_snapshots(oauth_usage.clone());
    let account_gate = Arc::new(easyhub_ai::warmer::gate::AccountGate::new(
        admission.clone(),
        easyhub_ai::admission::provider_lane_settings((b.env)("EASYHUB_PROVIDER_ADMISSION_MAX_QUEUE").as_deref()),
        account_store.clone(),
        rotation.clone(),
        easyhub_ai::warmer::gate::HostSeams {
            switch: Arc::new(easyhub_ai::warmer::gate::GatedOff(gated_off)), // the registry's builder's own live reader (wp-ai-svc-warm-6)
            resumes: quota_store.clone(),
            snapshots: oauth_usage.clone(),
            // The same rule a send follows: a provider the configuration redirects borrows no plan meter.
            scope: Arc::new(easyhub_ai::warmer::gate::ScopeBy({
                let (config, effective) = (config.clone(), effective.clone());
                Arc::new(move |provider: &str| {
                    let (config, effective, provider) = (config.clone(), effective.clone(), provider.to_owned());
                    Box::pin(async move {
                        // Judged on the merged settings a send builds from; an unreadable config proves no scope.
                        let Ok(agent) = config.loaded_agent().await else { return false };
                        let Ok(providers) = effective.load(&agent, false).await else { return false };
                        providers.get(&provider).is_none_or(|cfg| easyhub_ai::registry::builder::plan_meters_describe(&provider, cfg))
                    })
                })
            })),
        },
    ));
    // The warmer: `ProcessWarmDeps` over the ports of `run_host/warm_ports.rs`; `WarmProviders::send` goes through `account_gate`.
    let now_wall: easyhub_ai::warmer::stores::Now = {
        let epoch = now_ms_epoch.clone();
        Arc::new(move || epoch() as f64)
    }; // Date.now()
    let warm_log: easyhub_ai::warmer::stores::Log = b.log.line_log();
    boot.boot_mark("before-warm-touches");
    let warm_touches = Arc::new(
        easyhub_ai::warmer::stores::TouchStore::open(b.data_dir.join("prompt-cache-touches.json"), b.tokens.durability_io, warm_log.clone(), now_wall.clone())
            .await
            .map_err(ComposeError::WarmStore)?,
    );
    let warm_gaps = Arc::new(
        easyhub_ai::warmer::stores::GapStore::open(
            b.data_dir.join("prompt-cache-idle-gaps.json"),
            b.tokens.durability_io,
            easyhub_ai::warmer::stores::GapRules {
                lookback_ms: easyhub_ai::warmer::plan::IDLE_RETURN_LOOKBACK_MS,
                window_ms: easyhub_ai::warmer::plan::IDLE_RETURN_WINDOW_MS,
                min_ms: easyhub_ai::warmer::plan::warm_delay_ms(5.0 * 60_000.0),
            },
            warm_log.clone(),
            now_wall.clone(),
        )
        .await
        .map_err(ComposeError::WarmStore)?,
    );
    let warm_sessions = Arc::new(easyhub_core::run_host::warm_ports::SessionsWarm::new(
        side_wiring.next(), // the ONE `Arc<NextRequestSource>` that is `TurnPathParts.next`, bound by `build_directory`; read at call time
        registry.clone(),
        easyhub_core::run_host::builder_env::CatalogCaps::new(b.catalog.clone(), &*process.env),
        side_wiring.next(), // as `Arc<dyn WarmStore>`: the session's stored request and its language and role per warm (`cache-warm.mjs:207`)
    ));
    let warmer: Arc<easyhub_ai::warmer::Warmer> = easyhub_ai::warmer::Warmer::new(
        Arc::new(easyhub_ai::warmer::process::ProcessWarmDeps {
            now: now_wall,
            timers: easyhub_ai::warmer::process::TokioTimers,
            config: Arc::new(easyhub_core::run_host::warm_ports::ConfigWarm::new(config.clone())),
            sessions: warm_sessions.clone(),
            providers: Arc::new(easyhub_core::run_host::warm_ports::ProvidersWarm::new(
                registry.clone(),
                b.catalog.clone(),
                account_gate.clone(),
                easyhub_ai::warmer::send::deadlines_from_env(|name| (b.env)(name)),
                warm_log.clone(),
            )),
            pricing: Arc::new(easyhub_ai::catalog::pricing::CatalogPricing(b.catalog.clone())),
            ledger: {
                let ledger_source = ledger_source.clone();
                Arc::new(move || (ledger_source.sink())())
            },
            log: warm_log,
        }),
        warm_touches.clone(),
        warm_gaps,
    );
    // The store tells the warmer of every main-loop send (`side-question-store.mjs`): built before it, bound here.
    side_store.bind_warm(Arc::new(easyhub_core::run_host::warm_ports::SessionWarmth::new(warmer.clone(), warm_sessions)));
    let warm_rearm = warmer.clone();
    // ---- 4. the live gauge and the one auth refresh -------------------------------------------
    let gauge = easyhub_core::run_host::live_gauge::LiveGauge::new(); // wu-context-status-13 (FILED)
    (
        boot,
        state,
        config,
        defaults_separation,
        surface_generation,
        connectors,
        grants,
        connector_policy,
        startup_cwd,
        hook_log,
        hook_status,
        hub,
        hook_bus,
        desktop_notices,
        late,
        policy,
        heartbeat_store,
        user_activity,
        late_lifecycle,
        ownership,
        late_setup_ui,
        live_route,
        schedule_store,
        schedules,
        webhook_store,
        webhooks,
        tool_surface,
        unattended,
        exclusions,
        agent_evidence,
        session_facts,
        close_requested,
        maintenance_stop,
        worktree_stop,
        heartbeats,
        extension_host,
        late_dialer,
        build_version,
        plugins_announce,
        late_threads,
        late_headers,
        secret,
        clock,
        clock_agent,
        documents,
        home,
        easyhub_home,
        task_workspace,
        workspace_task_folder,
        local_provider,
        net,
        _network_follow,
        network_proxy,
        routed_clients,
        usage_push,
        ledger_source,
        usage_sink,
        now_ms_epoch,
        now_ms,
        blobs,
        attachments,
        store_blobs,
        attachment_files,
        attachment_facts,
        snapshot_persist,
        read_state,
        reuses,
        sensitive,
        process,
        configured_shell,
        builder_shared,
        media_keys,
        model_proxy_client_mode,
        registry,
        default_builder,
        http_send,
        client_versions,
        client_ids,
        readiness,
        effective,
        loaded_config,
        loaded_providers,
        _provider_sync,
        quota_store,
        _quota_follow,
        credential_io,
        account_store,
        oauth_wiring,
        oauth_usage,
        broker,
        admission,
        secret_changes,
        keychain_store,
        gmail_mail,
        keychain_live,
        setup_warmup,
        provider_setup,
        dashboards,
        model_warmup,
        statusline_warmup,
        provider_warmup,
        provider_init,
        refresh,
        _provider_changes,
        side_store,
        side_wiring,
        rotation,
        account_gate,
        warm_touches,
        warmer,
        warm_rearm,
        gauge,
    )
}

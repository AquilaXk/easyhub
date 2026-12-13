use super::*;
use easyhub_core_api::mock::MockStatePublisher;
use easyhub_core_api::state::SectionChange;
use easyhub_protocol::SectionName;

#[test]
fn the_recorded_task_folder_is_used_only_when_absolute() {
    let absolute = std::env::temp_dir().join("old-tasks");
    let recorded = |v: serde_json::Value| recorded_task_workspace(Some(v));
    assert_eq!(recorded(serde_json::json!(absolute.to_str().unwrap())), Some(absolute.clone()));
    assert_eq!(recorded(serde_json::json!(format!("  {}  ", absolute.display()))), Some(absolute));
    assert_eq!(recorded(serde_json::json!("")), None);
    assert_eq!(recorded(serde_json::json!("   ")), None);
    assert_eq!(recorded(serde_json::json!("workspace/unclassified")), None);
    assert_eq!(recorded(serde_json::json!(7)), None);
    assert_eq!(recorded_task_workspace(None), None);
}

/// The first start's downloads are a notice while they run and no notice after: a progress report raises it once, the end removes it.
#[test]
fn a_first_start_download_is_a_notice_until_it_ends() {
    let publisher = Arc::new(MockStatePublisher::default());
    let notices = MemoryStartNotices::new(easyhub_core_domains::notify::desktop_notice::DesktopNotices::new(publisher.clone()));
    let sink = notices.sink(MemoryStartNotices::DATABASE);
    for downloaded in [1, 2, 3] {
        sink(easyhub_services::model_install::Progress { label: "postgres".to_owned(), downloaded, total: 3 });
    }
    notices.clear(MemoryStartNotices::DATABASE);
    notices.clear(MemoryStartNotices::DATABASE);
    let published = publisher.published();
    assert_eq!(published.len(), 2, "one raise for three reports, one removal for two clears");
    let (section, key, change) = &published[0];
    assert!(matches!(section, SectionName::Notice));
    assert_eq!(key.as_deref(), Some("memory-runtime:database"));
    let SectionChange::Set(bytes) = change else { panic!("a raise sets the entry") };
    let notice: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(notice, serde_json::json!({ "key": "memory-runtime:database", "code": "memory-runtime-preparing", "params": { "stage": "database" } }));
    assert!(matches!(published[1].2, SectionChange::Removed));
}

struct EmptyEnv;
impl easyhub_ai::registry::keys::Environment for EmptyEnv {
    fn var(&self, _: &str) -> Option<String> {
        None
    }
}

struct SignedInOAuthBuilder {
    provider: &'static str,
}
#[async_trait::async_trait]
impl easyhub_ai::registry::providers::ProviderBuilder for SignedInOAuthBuilder {
    async fn build(&self, name: &str, _: &serde_json::Value) -> Result<Arc<dyn easyhub_core_api::domain::provider::ProviderAdapter>, String> {
        let mut provider =
            easyhub_core_api::domain::mock::MockProvider::new([easyhub_core_api::domain::mock::MockAttempt::Body(b"t:compact summary ok\ndone\n".to_vec())]);
        provider.id = easyhub_protocol::ProviderId::from(name.to_owned());
        Ok(Arc::new(provider))
    }
    async fn custom_key_ids(&self, _: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn available(&self, _: &str) -> bool {
        true
    }
    async fn oauth_credentials_usable(&self, name: &str) -> Result<bool, String> {
        Ok(name == self.provider)
    }
    async fn oauth_credential_state(&self, name: &str) -> Result<easyhub_ai::accounts::CredentialState, String> {
        Ok(if name == self.provider { easyhub_ai::accounts::CredentialState::Present } else { easyhub_ai::accounts::CredentialState::Absent })
    }
}

struct FixedClock;
impl easyhub_agent::env::Clock for FixedClock {
    fn now_ms(&self) -> i64 {
        1_800_000_000_000
    }
}

struct OfflineHttp;
#[async_trait::async_trait]
impl easyhub_ai::transport::HttpSend for OfflineHttp {
    async fn send(
        &self,
        _: easyhub_core_api::domain::provider::WireRequest,
        _: easyhub_ai::transport::Exchange,
    ) -> Result<easyhub_ai::transport::HttpResponse, easyhub_core_api::domain::provider::ProviderError> {
        Err(easyhub_core_api::domain::provider::ProviderError::new(
            easyhub_core_api::domain::provider::ErrorKind::Transient,
            easyhub_core_api::domain::provider::DeliveryState::NotSent,
        ))
    }
}

async fn open_loaded(
    dir: &std::path::Path,
    agent: serde_json::Value,
    builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder>,
) -> (
    easyhub_core_config::config::Config,
    easyhub_ai::registry::keys::ApiKeyStore,
    Arc<dyn easyhub_ai::registry::keys::Environment>,
    Arc<easyhub_core_domains::domains::ai_admin::provider_sync::LoadedConfig>,
) {
    let tokens = easyhub_rt::testing::tokens();
    let lanes = easyhub_core_config::config::ConfigLanes { read: tokens.interactive_io, write: tokens.durability_io };
    let path = dir.join("easyhub-config.json");
    easyhub_testkit::write(&path, serde_json::to_vec(&serde_json::json!({ "agent": agent })).unwrap());
    let (config, _) = easyhub_core_config::config::Config::open(path, Arc::new(MockStatePublisher::default()), lanes).await.unwrap();
    let env: Arc<dyn easyhub_ai::registry::keys::Environment> = Arc::new(EmptyEnv);
    let keys = easyhub_ai::registry::keys::ApiKeyStore::new(Arc::new(easyhub_ai::registry::keys::MemoryVault::default()), env.clone(), false);
    let effective = easyhub_ai::registry::effective::EffectiveProviders::new(builder, keys.clone(), env.clone());
    let loaded = Arc::new(easyhub_core_domains::domains::ai_admin::provider_sync::LoadedConfig::new(
        easyhub_core_domains::domains::ai_admin::provider_sync::load_config(&config, &effective).await.unwrap(),
    ));
    (config, keys, env, loaded)
}

async fn cold_catalog_in(dir: &std::path::Path) -> Arc<easyhub_ai::catalog::CatalogService> {
    let tokens = easyhub_rt::testing::tokens();
    let metadata = easyhub_ai::catalog::ModelsDevSource::new(
        Arc::new(OfflineHttp),
        dir.to_path_buf(),
        easyhub_ai::oauth::CredentialIo { read: tokens.interactive_io, write: tokens.durability_io },
    );
    Arc::new(easyhub_ai::catalog::CatalogService::cold_start(Default::default(), Vec::new(), metadata).await)
}

/// Issues #429 & #431: an OAuth Maintainer route whose provider is absent from stored `agent.providers`
/// must still resolve and send compaction summaries through `ProviderReadiness` while decisions keep reading stored `config.agent()`.
#[tokio::test]
async fn summary_maintainer_route_succeeds_when_stored_providers_empty() {
    use easyhub_agent::compact::summary_run::{RouteResolver, RouteStep, SummaryCall};
    use easyhub_agent::one_shot::CallShape;
    use easyhub_core::run_host::summary_host::{SummaryDeps, SummaryServices};
    use easyhub_core::run_host::summary_routes::SummaryRoutes;

    let dir = tempfile::tempdir().unwrap();
    let builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder> = Arc::new(SignedInOAuthBuilder { provider: "opencode-go-oauth" });
    let (config, _, _, loaded) = open_loaded(
        dir.path(),
        serde_json::json!({
            "enabledAgents": ["maintainer"],
            "agents": { "maintainer": { "provider": "opencode-go-oauth", "model": "deepseek-v4.1-flash" } },
            "compaction": { "auto": true, "onModelChange": true, "summaryMode": "smart" },
        }),
        builder.clone(),
    )
    .await;
    let tokens = easyhub_rt::testing::tokens();
    let catalog = cold_catalog_in(dir.path()).await;
    let registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder));
    let readiness = easyhub_ai::catalog::ProviderReadiness::new(registry.clone(), catalog.clone());
    readiness.set_providers(loaded.providers());
    let facts: Arc<dyn easyhub_core_ports::ports::route_facts::RouteFacts> =
        Arc::new(easyhub_core_ports::ports::route_facts::CatalogFacts { catalog: catalog.clone(), readiness, registry, config: config.clone() });
    let summaries = SummaryServices::new(SummaryDeps {
        facts,
        catalog,
        config: Arc::new({
            let config = config.clone();
            move || config.agent()
        }),
        env: Arc::new(|_| None),
        clock: Arc::new(FixedClock),
        data_dir: easyhub_core_api::domain::common::AbsPath::new(dir.path()).unwrap(),
        files: Arc::new(easyhub_core_api::domain::mock::MockFileService::default()),
        processes: Arc::new(easyhub_core_api::domain::mock::MockProcessManager::default()),
        progress: Arc::new(easyhub_core_api::domain::mock::MockProgress::default()),
        io: easyhub_core_api::domain::tool::ToolIo { interactive: tokens.interactive_io, durability: tokens.durability_io, maintenance: tokens.maintenance_io },
    });
    let serde_json::Value::Object(header) = serde_json::json!({ "provider": "acp-antigravity", "model": "gemini-4-neon" }) else { unreachable!() };
    let routes = SummaryRoutes::new(summaries.host(&easyhub_core_api::ids::ThreadId::from("sess_acp".to_owned()), &header));
    let route = routes.resolve(RouteStep::Maintainer).await.expect("maintainer route initializes from loaded providers").expect("maintainer configured");
    assert_eq!((route.provider_name.as_str(), route.model.as_str()), ("opencode-go-oauth", "deepseek-v4.1-flash"));
    let call = SummaryCall { model: route.model.clone(), max_output_tokens: None, fast: false, shape: CallShape::compaction() };
    let reply = route.sender.send("sys", "user", &call).await.expect("summary request succeeds");
    assert_eq!(reply.text, "compact summary ok");
}

/// Issue #429: memory `cycle1` (`AgentHost::prepare_providers`), channel runtime (`RegistryAgentRuntime::init_providers`),
/// and `PcProviderConfig` must initialize from loaded providers when stored `agent.providers` is empty.
#[tokio::test]
async fn cycle1_agent_host_and_channel_runtime_succeed_when_stored_providers_empty() {
    use easyhub_core::run_host::agent_dispatch::HostWorld;
    use easyhub_core_domains::domains::ai_admin::model_proxy::{ProviderConfigSource, ProviderLookup};
    use easyhub_services::channels::AgentRuntime;

    let dir = tempfile::tempdir().unwrap();
    let builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder> = Arc::new(SignedInOAuthBuilder { provider: "opencode-go-oauth" });
    let (config, keys, env, loaded) = open_loaded(
        dir.path(),
        serde_json::json!({
            "agents": { "maintainer": { "provider": "opencode-go-oauth", "model": "deepseek-v4.1-flash" } },
        }),
        builder.clone(),
    )
    .await;
    let catalog = cold_catalog_in(dir.path()).await;

    let cycle1_registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder.clone()));
    let cycle1_readiness = easyhub_ai::catalog::ProviderReadiness::new(cycle1_registry.clone(), catalog.clone());
    cycle1_readiness.set_providers(loaded.providers());
    let agent_host = easyhub_core::run_host::agent_world::AgentHost::new(cycle1_readiness);
    agent_host.prepare_providers(&easyhub_agent::cancel::Cancel::new()).await.expect("cycle1 prepare_providers succeeds");
    assert!(cycle1_registry.registered("opencode-go-oauth").is_some(), "cycle1 registered signed-in OAuth provider");

    let channel_registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder.clone()));
    let channel_readiness = easyhub_ai::catalog::ProviderReadiness::new(channel_registry.clone(), catalog);
    channel_readiness.set_providers(loaded.providers());
    let channel_runtime = crate::domain_seams::channel_stack::RegistryAgentRuntime::new(channel_readiness);
    channel_runtime.init_providers().await.expect("channel init_providers succeeds");
    assert!(channel_registry.registered("opencode-go-oauth").is_some(), "channel runtime registered signed-in OAuth provider");

    let proxy_registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder.clone()));
    let pc = easyhub_core::run_host::model_proxy_pc::PcProviderConfig::new(
        Arc::new({
            let loaded = loaded.clone();
            move || loaded.providers()
        }),
        proxy_registry,
        Arc::new(easyhub_core::run_host::model_proxy_pc::RegistryCredentials { builder, keys, env }),
    )
    .with_switched_off(Arc::new({
        let config = config.clone();
        move |name| pc_provider_switched_off(&config.agent(), name)
    }));
    let (advertised, _) = pc.public().await.expect("pc public config succeeds");
    assert!(advertised.iter().any(|(name, info)| name == "opencode-go-oauth" && info.enabled));
    assert!(pc.adapter("opencode-go-oauth").await.is_some());
}

/// Partial stored `agent.providers` keeps loaded OAuth providers available in `PcProviderConfig`, and a saved
/// `enabled: false` vetoes `adapter()` and `public()` immediately right after `config.update` without waiting for `provider_sync`.
#[tokio::test]
async fn config_snapshot_preserves_loaded_providers_with_partial_stored_overrides_and_live_disable() {
    use easyhub_core_domains::domains::ai_admin::model_proxy::{ProviderConfigSource, ProviderLookup};

    let dir = tempfile::tempdir().unwrap();
    let builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder> = Arc::new(SignedInOAuthBuilder { provider: "opencode-go-oauth" });
    let (config, keys, env, loaded) = open_loaded(
        dir.path(),
        serde_json::json!({
            "providers": { "openai": { "enabled": false } },
            "agents": { "maintainer": { "provider": "opencode-go-oauth", "model": "deepseek-v4.1-flash" } },
        }),
        builder.clone(),
    )
    .await;
    let registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder.clone()));
    let pc = easyhub_core::run_host::model_proxy_pc::PcProviderConfig::new(
        Arc::new({
            let loaded = loaded.clone();
            move || loaded.providers()
        }),
        registry,
        Arc::new(easyhub_core::run_host::model_proxy_pc::RegistryCredentials { builder, keys, env }),
    )
    .with_switched_off(Arc::new({
        let config = config.clone();
        move |name| pc_provider_switched_off(&config.agent(), name)
    }));

    let (before_public, _) = pc.public().await.expect("public before disable");
    assert!(before_public.iter().any(|(name, info)| name == "opencode-go-oauth" && info.enabled));
    assert!(pc.adapter("opencode-go-oauth").await.is_some());
    assert!(pc.adapter("openai").await.is_none());

    config
        .update(|doc| {
            doc.entry("agent")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .unwrap()
                .entry("providers")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .unwrap()
                .insert("opencode-go-oauth".into(), serde_json::json!({ "enabled": false }));
            Ok(())
        })
        .await
        .unwrap();

    // No provider_sync spawned or awaited: stored `enabled: false` must veto immediately.
    assert_eq!(loaded.providers()["opencode-go-oauth"]["enabled"], serde_json::json!(true), "loaded config has not rebuilt yet");
    assert!(pc.adapter("opencode-go-oauth").await.is_none(), "stored disable vetoes adapter immediately");
    let (after_public, _) = pc.public().await.expect("public after disable");
    assert!(!after_public.iter().any(|(name, info)| name == "opencode-go-oauth" && info.enabled), "stored disable vetoes public immediately");
}

/// Removing a keyless (`auth: "none"`) custom provider deletes its stored entry rather than writing `enabled: false`;
/// before `provider_sync` rebuilds `LoadedConfig`, `PcProviderConfig` must veto both lookup and advertisement immediately
/// without vetoing absent built-in providers.
#[tokio::test]
async fn removed_keyless_custom_provider_is_vetoed_immediately_before_provider_sync() {
    use easyhub_core_domains::domains::ai_admin::model_proxy::{ProviderConfigSource, ProviderLookup};

    let dir = tempfile::tempdir().unwrap();
    let builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder> = Arc::new(SignedInOAuthBuilder { provider: "opencode-go-oauth" });
    let (config, keys, env, loaded) = open_loaded(
        dir.path(),
        serde_json::json!({
            "providers": {
                "custom-local": {
                    "type": "custom",
                    "name": "Local",
                    "auth": "none",
                    "baseURL": "http://127.0.0.1:8080/v1",
                    "enabled": true,
                },
            },
        }),
        builder.clone(),
    )
    .await;
    let registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder.clone()));
    let credentials = Arc::new(easyhub_core::run_host::model_proxy_pc::RegistryCredentials { builder: builder.clone(), keys, env });
    let pc = easyhub_core::run_host::model_proxy_pc::PcProviderConfig::new(
        Arc::new({
            let loaded = loaded.clone();
            move || loaded.providers()
        }),
        registry,
        credentials.clone(),
    )
    .with_switched_off(Arc::new({
        let config = config.clone();
        move |name| pc_provider_switched_off(&config.agent(), name)
    }));

    let (before_public, _) = pc.public().await.expect("public before removal");
    assert!(before_public.iter().any(|(name, info)| name == "custom-local" && info.enabled));
    assert!(before_public.iter().any(|(name, info)| name == "opencode-go-oauth" && info.enabled));
    assert!(pc.adapter("custom-local").await.is_some());
    assert!(pc.adapter("opencode-go-oauth").await.is_some());

    config
        .update(|doc| {
            doc.get_mut("agent")
                .and_then(serde_json::Value::as_object_mut)
                .and_then(|agent| agent.get_mut("providers"))
                .and_then(serde_json::Value::as_object_mut)
                .unwrap()
                .shift_remove("custom-local");
            Ok(())
        })
        .await
        .unwrap();

    // No provider_sync spawned or awaited: missing stored `custom-*` entry must veto immediately.
    assert_eq!(loaded.providers()["custom-local"]["enabled"], serde_json::json!(true), "loaded config has not rebuilt yet");
    assert!(pc.adapter("custom-local").await.is_none(), "removed custom provider vetoes adapter immediately");
    let (after_public, _) = pc.public().await.expect("public after removal");
    assert!(!after_public.iter().any(|(name, info)| name == "custom-local" && info.enabled), "removed custom provider is not advertised enabled");
    assert!(pc.adapter("opencode-go-oauth").await.is_some(), "absent built-in OAuth provider stays reachable");
    assert!(after_public.iter().any(|(name, info)| name == "opencode-go-oauth" && info.enabled), "absent built-in OAuth provider stays advertised");

    // Even on a cold registry before provider_sync runs, neither lookup nor public may re-register the removed custom provider.
    let cold_registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder));
    let cold_pc = easyhub_core::run_host::model_proxy_pc::PcProviderConfig::new(
        Arc::new({
            let loaded = loaded.clone();
            move || loaded.providers()
        }),
        cold_registry.clone(),
        credentials,
    )
    .with_switched_off(Arc::new({
        let config = config.clone();
        move |name| pc_provider_switched_off(&config.agent(), name)
    }));
    assert!(cold_pc.adapter("custom-local").await.is_none());
    let (cold_public, _) = cold_pc.public().await.expect("cold public after removal");
    assert!(!cold_public.iter().any(|(name, info)| name == "custom-local" && info.enabled));
    assert!(cold_registry.registered("custom-local").is_none(), "removed custom provider is not re-registered");
}

/// Regression (1): a provider with a stored `apiKey` and no `enabled` field is marked `enabled: false` in `LoadedConfig`,
/// so `SessionDispatch` must keep reading stored `config.agent()` to admit its route.
#[tokio::test]
async fn stored_api_key_provider_without_enabled_flag_is_admitted_by_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder> = Arc::new(SignedInOAuthBuilder { provider: "opencode-go-oauth" });
    let (config, _, _, loaded) = open_loaded(
        dir.path(),
        serde_json::json!({
            "providers": { "openai": { "apiKey": "sk-file-only" } },
        }),
        builder.clone(),
    )
    .await;

    assert_eq!(loaded.get()["providers"]["openai"]["enabled"], serde_json::json!(false));
    let loaded_registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder.clone()));
    assert!(
        easyhub_core::run_host::dispatch_sessions::admit_route_async(&loaded_registry, None, &loaded.get(), "openai").await.is_err(),
        "whole-loaded snapshot rejects stored key without enabled flag"
    );

    let stored_registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder));
    let admitted = easyhub_core::run_host::dispatch_sessions::admit_route_async(&stored_registry, None, &config.agent(), "openai")
        .await
        .expect("stored agent config admits key-only provider without enabled flag");
    assert!(admitted.is_some());
}

/// Regression (2): in model-proxy client mode the server's local `LoadedConfig` marks `openai.enabled: false`,
/// but `SummaryServices` reads stored `config.agent()` for `maintainer_of` and readies the remote registry through `ProviderReadiness`.
#[tokio::test]
async fn client_mode_summary_maintainer_route_succeeds_without_local_credentials() {
    use easyhub_agent::compact::summary_run::{RouteResolver, RouteStep, SummaryCall};
    use easyhub_agent::one_shot::CallShape;
    use easyhub_core::run_host::summary_host::{SummaryDeps, SummaryServices};
    use easyhub_core::run_host::summary_routes::SummaryRoutes;

    struct RemotePc;
    #[async_trait::async_trait]
    impl easyhub_ai::registry::providers::RemoteProviders for RemotePc {
        async fn providers(&self, _force: bool) -> Result<serde_json::Map<String, serde_json::Value>, String> {
            Ok(serde_json::json!({ "openai": { "enabled": true } }).as_object().cloned().unwrap())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let builder: Arc<dyn easyhub_ai::registry::providers::ProviderBuilder> = Arc::new(SignedInOAuthBuilder { provider: "opencode-go-oauth" });
    let (config, _, _, loaded) = open_loaded(
        dir.path(),
        serde_json::json!({
            "enabledAgents": ["maintainer"],
            "agents": { "maintainer": { "provider": "openai", "model": "gpt-5" } },
        }),
        builder.clone(),
    )
    .await;
    assert_eq!(loaded.get()["providers"]["openai"]["enabled"], serde_json::json!(false), "local server has no openai credential");

    let tokens = easyhub_rt::testing::tokens();
    let catalog = cold_catalog_in(dir.path()).await;
    let registry = Arc::new(easyhub_ai::registry::providers::ProviderRegistry::new(builder).with_remote(Arc::new(RemotePc)));
    let readiness = easyhub_ai::catalog::ProviderReadiness::new(registry.clone(), catalog.clone());
    readiness.set_providers(loaded.providers());
    let facts: Arc<dyn easyhub_core_ports::ports::route_facts::RouteFacts> =
        Arc::new(easyhub_core_ports::ports::route_facts::CatalogFacts { catalog: catalog.clone(), readiness, registry, config: config.clone() });
    let summaries = SummaryServices::new(SummaryDeps {
        facts,
        catalog,
        config: Arc::new({
            let config = config.clone();
            move || config.agent()
        }),
        env: Arc::new(|_| None),
        clock: Arc::new(FixedClock),
        data_dir: easyhub_core_api::domain::common::AbsPath::new(dir.path()).unwrap(),
        files: Arc::new(easyhub_core_api::domain::mock::MockFileService::default()),
        processes: Arc::new(easyhub_core_api::domain::mock::MockProcessManager::default()),
        progress: Arc::new(easyhub_core_api::domain::mock::MockProgress::default()),
        io: easyhub_core_api::domain::tool::ToolIo { interactive: tokens.interactive_io, durability: tokens.durability_io, maintenance: tokens.maintenance_io },
    });
    let serde_json::Value::Object(header) = serde_json::json!({ "provider": "acp-antigravity", "model": "gemini-4-neon" }) else { unreachable!() };
    let routes = SummaryRoutes::new(summaries.host(&easyhub_core_api::ids::ThreadId::from("sess_remote".to_owned()), &header));
    let route = routes.resolve(RouteStep::Maintainer).await.expect("client-mode maintainer initializes remote registry").expect("maintainer route kept");
    assert_eq!((route.provider_name.as_str(), route.model.as_str()), ("openai", "gpt-5"));
    let call = SummaryCall { model: route.model.clone(), max_output_tokens: None, fast: false, shape: CallShape::compaction() };
    let reply = route.sender.send("sys", "user", &call).await.expect("client-mode summary succeeds");
    assert_eq!(reply.text, "compact summary ok");
}

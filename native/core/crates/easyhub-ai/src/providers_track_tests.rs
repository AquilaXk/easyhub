//! Clean-room unit and wire tests for Wave 2 / Track 3 (`providers-ledger`):
//! StepFun provider & Step Plan metering, GPT-6.3 Persistent mode, DeepSeek 4 reasoning levels,
//! OpenAI/Anthropic/Vertex/Gemini/Custom/Devin fixes, live catalog refresh, concurrent Anthropic
//! OAuth write-lock merge, scoped quota exhaustion, and pricing accuracy.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use bytes::Bytes;
use easyhub_core_api::domain::keepalive::TransportKind;
use easyhub_core_api::domain::provider::Content;
use easyhub_core_api::domain::provider::ListedRoster;
use easyhub_core_api::domain::provider::Message;
use easyhub_core_api::domain::provider::ModelListing;
use easyhub_core_api::domain::provider::ModelRecord;
use easyhub_core_api::domain::provider::ModelRequest;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::ProviderReplay;
use easyhub_core_api::domain::provider::RequestOptions;
use easyhub_core_api::domain::provider::Role;
use easyhub_core_api::domain::provider::RosterIdentity;
use easyhub_core_api::domain::provider::StreamEvent;
use easyhub_core_api::domain::provider::ToolCall;
use easyhub_core_api::domain::provider::Usage;
use easyhub_core_api::domain::provider::WireCodec;
use easyhub_core_api::domain::provider::WireDecoder;
use easyhub_core_api::domain::provider::WireRequest;
use easyhub_protocol::ProviderId;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use crate::accounts::Account;
use crate::accounts::Block;
use crate::accounts::Usage as AccountUsage;
use crate::accounts::Window as AccountWindow;
use crate::accounts::policy;
use crate::catalog::Cached;
use crate::catalog::CatalogService;
use crate::catalog::CatalogSnapshot;
use crate::catalog::LITELLM_CACHE_FILE;
use crate::catalog::MODELS_DEV_CACHE_FILE;
use crate::catalog::Media;
use crate::catalog::ModelSource;
use crate::catalog::OauthModelCache;
use crate::catalog::Roster;
use crate::catalog::RosterAccounts;
use crate::catalog::SanitizeContext;
use crate::catalog::UsageArgs;
use crate::catalog::sanitize_model_list;
use crate::effort;
use crate::oauth::CredentialFile;
use crate::oauth::CredentialIo;
use crate::oauth::Probe;
use crate::providers::anthropic::AnthropicCodec;
use crate::providers::anthropic::AnthropicConfig;
use crate::providers::anthropic::AnthropicDecoder;
use crate::providers::anthropic::Flavor;
use crate::providers::anthropic::fast_mode::Capacity;
use crate::providers::anthropic::fast_mode::CapacityError;
use crate::providers::anthropic::fast_mode::FastMode;
use crate::providers::anthropic::is_compaction_cut_error;
use crate::providers::compat::chat::ChatDecoder;
use crate::providers::compat::chat::CompatChatCodec;
use crate::providers::compat::chat::CompatConfig;
use crate::providers::compat::chat::deepseek_messages_reasoning;
use crate::providers::compat::profile::CompatProfile;
use crate::providers::compat::profile::STEPFUN_CHINA_BASE_URL;
use crate::providers::compat::profile::STEPFUN_CHINA_STEP_PLAN_BASE_URL;
use crate::providers::compat::profile::STEPFUN_GLOBAL_BASE_URL;
use crate::providers::compat::profile::STEPFUN_GLOBAL_STEP_PLAN_BASE_URL;
use crate::providers::compat::profile::stepfun_base_url;
use crate::providers::connect::pb::Writer as PbWriter;
use crate::providers::custom::config::resolve_custom_provider_by_name;
use crate::providers::devin::schema::ChatResponse;
use crate::providers::google::claude::is_thinking_summary_refusal;
use crate::providers::google::claude::strip_thinking_summary;
use crate::providers::openai::config::WireContext;
use crate::providers::openai::decoder::Framing;
use crate::providers::openai::decoder::ResponsesDecoder;
use crate::providers::openai::effort_retry::is_reasoning_context_error;
use crate::providers::openai::effort_retry::is_unverified_org_summary_error;
use crate::providers::openai::effort_retry::strip_reasoning_context;
use crate::providers::openai::effort_retry::strip_reasoning_summary;
use crate::registry::accounting::Facts;
use crate::registry::keys::ApiKeyStore;
use crate::registry::keys::Environment;
use crate::registry::keys::SecretVault;
use crate::registry::keys::VaultError;
use crate::service::admin_route::Obj;
use crate::service::admin_route::refresh_route_fields;
use crate::service::api_usage::ApiUsageService;
use crate::service::oauth_usage::UsageError;
use crate::service::oauth_usage::UsageHttp;
use crate::service::oauth_usage::UsageResponse;
use crate::transport::Exchange;
use crate::transport::http::HttpResponse;
use crate::transport::http::HttpSend;
use crate::transport::testing::Once;

struct StaticWireContext;
impl WireContext for StaticWireContext {
    fn request_id(&self) -> String {
        "req-0".into()
    }
    fn now_unix_ms(&self) -> u64 {
        1_800_000_000_000
    }
    fn turn_state(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

struct MapEnv(HashMap<String, String>);
impl Environment for MapEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

struct EmptyVault;
#[async_trait]
impl SecretVault for EmptyVault {
    async fn get(&self, _: &str) -> Result<Option<String>, VaultError> {
        Ok(None)
    }
    async fn set(&self, _: &str, _: &str) -> Result<(), VaultError> {
        Ok(())
    }
    async fn delete(&self, _: &str) -> Result<(), VaultError> {
        Ok(())
    }
}

struct NoopHttp;
#[async_trait]
impl HttpSend for NoopHttp {
    async fn send(&self, _: WireRequest, _: Exchange) -> Result<HttpResponse, ProviderError> {
        Ok(HttpResponse { status: 200, headers: Vec::new(), body: Box::new(Once(Some(Bytes::from_static(b"{}")))) })
    }
}

async fn warm_catalog_service(litellm: Value) -> (tempfile::TempDir, Arc<CatalogService>) {
    let tokens = easyhub_rt::testing::tokens();
    let io = CredentialIo { read: tokens.interactive_io, write: tokens.durability_io };
    let dir = tempfile::tempdir().unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let litellm_path = dir.path().join(LITELLM_CACHE_FILE);
    let md_path = dir.path().join(MODELS_DEV_CACHE_FILE);
    let litellm_text = format!("{{\"fetchedAt\":{now},\"data\":{litellm}}}\n");
    let md_text = format!("{{\"fetchedAt\":{now},\"data\":{{}}}}\n");
    io.write_job(move |lane| {
        easyhub_statefile::write_file(lane, &litellm_path, litellm_text.as_bytes(), &easyhub_statefile::Opts::default()).map_err(std::io::Error::other)?;
        easyhub_statefile::write_file(lane, &md_path, md_text.as_bytes(), &easyhub_statefile::Opts::default()).map_err(std::io::Error::other)?;
        Ok(())
    })
    .await
    .unwrap();
    let service = CatalogService::composed(CatalogSnapshot::default(), Vec::new(), Arc::new(NoopHttp), dir.path().to_path_buf(), io).await;
    (dir, Arc::new(service))
}

// ── 1. StepFun Provider & Step Plan Usage Metering ─────────────────────────

#[test]
fn stepfun_endpoints_and_profile_cover_global_china_and_step_plan() {
    assert_eq!(stepfun_base_url(None, false), STEPFUN_GLOBAL_BASE_URL);
    assert_eq!(stepfun_base_url(Some("global"), false), STEPFUN_GLOBAL_BASE_URL);
    assert_eq!(stepfun_base_url(Some("cn"), false), STEPFUN_CHINA_BASE_URL);
    assert_eq!(stepfun_base_url(Some("china"), false), STEPFUN_CHINA_BASE_URL);
    assert_eq!(stepfun_base_url(None, true), STEPFUN_GLOBAL_STEP_PLAN_BASE_URL);
    assert_eq!(stepfun_base_url(Some("china"), true), STEPFUN_CHINA_STEP_PLAN_BASE_URL);
    let profile = CompatProfile::stepfun();
    assert_eq!(profile.id, "stepfun");
    assert_eq!(profile.base_url, STEPFUN_GLOBAL_BASE_URL);
    assert!(crate::registry::builder::buildable_names().contains(&"stepfun"));
}

#[tokio::test]
async fn stepfun_step_plan_usage_metering_supports_global_and_china_endpoints() {
    struct MockStepFunHttp {
        urls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl UsageHttp for MockStepFunHttp {
        async fn get(&self, url: &str, _headers: &[(String, String)], _timeout: std::time::Duration) -> Result<UsageResponse, UsageError> {
            self.urls.lock().unwrap().push(url.to_owned());
            let body = json!({
                "plan_name": "Step Plan Pro",
                "five_hour": { "used_percent": 32.5, "reset_at": 1_800_010_000_000_i64 },
                "weekly": { "used": 140, "limit": 1000, "reset_at": 1_800_500_000_000_i64 }
            });
            Ok(UsageResponse { status: 200, body: body.to_string(), headers: Vec::new() })
        }
        async fn post_json(
            &self,
            _url: &str,
            _headers: &[(String, String)],
            _body: &Value,
            _timeout: std::time::Duration,
        ) -> Result<UsageResponse, UsageError> {
            unreachable!()
        }
    }

    let tokens = easyhub_rt::testing::tokens();
    let dir = tempfile::tempdir().unwrap();
    let io = CredentialIo { read: tokens.interactive_io, write: tokens.durability_io };
    let http = Arc::new(MockStepFunHttp { urls: Mutex::new(Vec::new()) });
    let vault: Arc<dyn SecretVault> = Arc::new(EmptyVault);

    let env_global: Arc<dyn Environment> = Arc::new(MapEnv(HashMap::from([("STEPFUN_API_KEY".into(), "sf-global-key".into())])));
    let keys_global = ApiKeyStore::new(vault.clone(), env_global.clone(), false);
    let usage_global =
        ApiUsageService::new(http.clone(), keys_global, vault.clone(), env_global, io.clone(), dir.path().to_path_buf(), Arc::new(|| 1_800_000_000_000));
    let global_snap = usage_global.fetch("stepfun", true).await.unwrap().expect("global step plan snapshot");
    assert_eq!(global_snap["provider"], "stepfun");
    assert_eq!(global_snap["plan"], "Step Plan Pro");
    let windows = global_snap["quotaWindows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0]["label"], "5H");
    assert_eq!(windows[0]["usedPercent"].as_f64(), Some(32.5));
    assert_eq!(windows[1]["label"], "7D");
    assert_eq!(windows[1]["usedPercent"].as_f64(), Some(14.0));

    let env_cn: Arc<dyn Environment> =
        Arc::new(MapEnv(HashMap::from([("STEPFUN_API_KEY".into(), "sf-cn-key".into()), ("STEPFUN_REGION".into(), "cn".into())])));
    let keys_cn = ApiKeyStore::new(vault.clone(), env_cn.clone(), false);
    let usage_cn = ApiUsageService::new(http.clone(), keys_cn, vault, env_cn, io, dir.path().to_path_buf(), Arc::new(|| 1_800_000_000_000));
    let china_snap = usage_cn.fetch("stepfun", true).await.unwrap().expect("china step plan snapshot");
    assert_eq!(china_snap["provider"], "stepfun");

    let urls = http.urls.lock().unwrap().clone();
    assert!(urls.iter().any(|u| u.starts_with("https://api.stepfun.ai/")), "global endpoint hit: {urls:?}");
    assert!(urls.iter().any(|u| u.starts_with("https://api.stepfun.com/")), "china endpoint hit: {urls:?}");
}

// ── 2. GPT-6.3 Persistent Mode ─────────────────────────────────────────────

#[test]
fn gpt_6_3_persistent_mode_normalizes_displays_and_validates_routes() {
    assert_eq!(effort::normalize_effort_input(Some(&json!("persistent"))), Ok(Some("persistent".to_owned())));
    assert_eq!(effort::normalize_effort_input(Some(&json!("∞"))), Ok(Some("persistent".to_owned())));
    assert_eq!(effort::normalize_effort_input(Some(&json!("/persistent"))), Ok(Some("persistent".to_owned())));

    let api_row = json!({ "id": "gpt-6.3-astra" });
    let api_opts = effort::effort_options_for("openai", &api_row, None);
    assert!(api_opts.contains(&"persistent".to_owned()), "openai gpt-6.3 includes persistent: {api_opts:?}");
    let items = effort::effort_items_for("openai", &api_row, Some("persistent"), None);
    let persistent_item = items.iter().find(|i| i.value == "persistent").expect("persistent display item");
    assert!(persistent_item.label.contains('∞'), "persistent label displays ∞: {}", persistent_item.label);
    assert_eq!(persistent_item.description, "current");

    let sub_row = json!({
        "id": "gpt-6.3-astra",
        "reasoningLevels": ["low", "medium", "high", "xhigh"],
        "supportsPersistentReasoning": true
    });
    let sub_opts = effort::effort_options_for("openai-oauth", &sub_row, None);
    assert!(sub_opts.contains(&"persistent".to_owned()), "eligible ChatGPT subscription includes persistent: {sub_opts:?}");

    let ineligible = json!({ "id": "gpt-5.2" });
    assert!(!effort::effort_options_for("openai", &ineligible, None).contains(&"persistent".to_owned()));
}

// ── 3. DeepSeek 4 Reasoning Levels ─────────────────────────────────────────

#[test]
fn deepseek_exposes_four_reasoning_levels_on_chat_and_messages_routes() {
    let row = json!({ "id": "deepseek-v4-pro" });
    assert_eq!(effort::effort_options_for("deepseek", &row, None), vec!["none", "low", "high", "max"]);

    // Messages route mapping for all four levels
    for (level, want_type, want_effort) in
        [("none", "disabled", None), ("low", "enabled", Some("low")), ("high", "enabled", Some("high")), ("max", "enabled", Some("max"))]
    {
        let req = ModelRequest {
            model: "deepseek-v4-pro".into(),
            messages: Vec::new(),
            tools: Vec::new(),
            options: RequestOptions { effort: Some(level.into()), ..RequestOptions::default() },
        };
        let body = deepseek_messages_reasoning(&req);
        assert_eq!(body["thinking"]["type"], json!(want_type), "level={level}: {body:?}");
        assert_eq!(body.get("output_config").and_then(|c| c.get("effort")).and_then(Value::as_str), want_effort, "level={level}: {body:?}");
    }

    // Chat route mapping via CompatProfile::deepseek() + CompatChatCodec
    let profile = CompatProfile::deepseek();
    let cfg = CompatConfig::for_profile(&profile);
    let codec = CompatChatCodec::new(profile, cfg);
    for (level, want_thinking) in [("none", "disabled"), ("low", "enabled"), ("high", "enabled"), ("max", "enabled")] {
        let mut req = ModelRequest {
            model: "deepseek-v4-pro".into(),
            messages: vec![Message::new(Role::User, Content::Text("hi".to_owned().into()))],
            tools: Vec::new(),
            options: RequestOptions { effort: Some(level.into()), ..RequestOptions::default() },
        };
        req.options.model_parameters = Some(json!({ "deepseekReasoningEffort": level }));
        let wire = codec.encode(&req).unwrap();
        let body: Value = serde_json::from_slice(&wire.body).unwrap();
        assert_eq!(body["thinking"]["type"], json!(want_thinking), "chat level={level}: {body}");
        if level != "none" {
            assert_eq!(body["reasoning_effort"], json!(level), "chat level={level}: {body}");
        }
    }
}

// ── 4A. OpenAI Bug Fixes ───────────────────────────────────────────────────

#[test]
fn openai_retry_helpers_unverified_org_and_specific_reasoning_context() {
    assert!(is_unverified_org_summary_error(Some(400), "Your organization must be verified to generate reasoning summaries.", None));
    assert!(!is_unverified_org_summary_error(Some(400), "invalid model", None));

    assert!(is_reasoning_context_error(Some(400), "Unknown parameter: 'reasoning.context'.", None));
    assert!(!is_reasoning_context_error(Some(400), "Invalid reasoning parameter", None));
    assert!(!is_reasoning_context_error(Some(400), "context_length_exceeded", None));

    let req = WireRequest {
        transport: TransportKind::Http1,
        method: "POST".into(),
        url: "https://api.openai.com/v1/responses".into(),
        headers: Vec::new(),
        body: serde_json::to_vec(&json!({ "model": "gpt-6.3-astra", "reasoning": { "effort": "high", "summary": "auto", "context": "full" } })).unwrap(),
    };
    let no_summary = strip_reasoning_summary(&req).expect("stripped summary");
    let body1: Value = serde_json::from_slice(&no_summary.body).unwrap();
    assert!(body1["reasoning"].get("summary").is_none());
    assert_eq!(body1["reasoning"]["context"], "full");

    let no_context = strip_reasoning_context(&no_summary).expect("stripped context");
    let body2: Value = serde_json::from_slice(&no_context.body).unwrap();
    assert!(body2["reasoning"].get("context").is_none());
    assert_eq!(body2["reasoning"]["effort"], "high");
}

#[tokio::test]
async fn openai_general_models_not_hidden_when_healthcare_variants_appear_and_astra_vision_enabled() {
    let make = ModelRecord::new;
    let rows = vec![make("gpt-6-luna"), make("gpt-6-luna-healthcare"), make("gpt-6.1-terra"), make("gpt-6.1-terra-healthcare")];
    let ctx = SanitizeContext { models_dev: None, now_ms: 1_800_000_000_000, stale_months: 9.0 };
    let kept = sanitize_model_list(rows, "openai", &ctx);
    let ids: Vec<&str> = kept.iter().map(|r| r.id.as_str()).collect();
    assert!(ids.contains(&"gpt-6-luna"), "general gpt-6-luna must stay visible: {ids:?}");
    assert!(ids.contains(&"gpt-6.1-terra"), "general gpt-6.1-terra must stay visible: {ids:?}");

    let (_dir, service) = warm_catalog_service(json!({})).await;
    let meta = service.sync_meta("gpt-6.3-astra", "openai-oauth").expect("gpt-6.3-astra metadata");
    assert_eq!(meta["supportsVision"], json!(true), "gpt-6.3-astra ChatGPT subscription allows image input");
}

#[test]
fn openai_responses_decoder_emits_finished_item_only_reasoning_without_duplicating_deltas() {
    let mut dec = ResponsesDecoder::new(Framing::Sse, Arc::new(StaticWireContext), ProviderId::from("openai"));
    let done_frame = json!({
        "type": "response.output_item.done",
        "item": {
            "id": "rs_1",
            "type": "reasoning",
            "summary": [{ "type": "summary_text", "text": "Final summary reasoning" }]
        }
    });
    let chunk = format!("data: {done_frame}\n\n");
    let events = dec.feed(chunk.as_bytes()).unwrap();
    let reasoning: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ReasoningDelta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning, vec!["Final summary reasoning"]);
}

// ── 4B. Anthropic / Claude & Vertex Claude Bug Fixes ───────────────────────

#[tokio::test]
async fn opus_5_6_fast_mode_removed_and_per_model_fast_refusal_remembered() {
    let (_dir, service) = warm_catalog_service(json!({})).await;
    assert!(!service.supports_anthropic_fast_mode("claude-opus-5-6"));
    assert!(!service.supports_anthropic_fast_mode("claude-opus-5.6"));

    let gate = FastMode::new();
    let now = 1_800_000_000_000.0;
    assert!(gate.available_for_model("claude-opus-4-7", now));
    let err = CapacityError { status: 400, message: "fast mode is not supported for this model", headers: &[], retry_after_ms: None };
    assert_eq!(gate.note_model_error("claude-opus-4-7", &err, true, now), Capacity::Downgrade);
    assert!(!gate.available_for_model("claude-opus-4-7", now), "refused model is remembered");
    assert!(gate.available_for_model("claude-opus-4-6", now), "unrelated model remains eligible");
}

#[test]
fn anthropic_progress_text_between_tool_calls_surfaces_as_visible_reply_text() {
    let mut dec = AnthropicDecoder::for_model(ProviderId::from("anthropic"), "claude-opus-4-7").relaying_updates(true);
    let frames = [
        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "Checking repository layout." } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "signature_delta", "signature": "sig-abc" } }),
        json!({ "type": "content_block_stop", "index": 0 }),
    ];
    let mut emitted = Vec::new();
    for frame in frames {
        emitted.extend(dec.feed(format!("data: {frame}\n\n").as_bytes()).unwrap());
    }
    assert!(
        emitted.iter().any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "Checking repository layout.")),
        "progress text must surface as visible TextDelta: {emitted:?}"
    );
    assert!(!emitted.iter().any(|e| matches!(e, StreamEvent::ReasoningDelta(_))), "must not be swallowed into ReasoningDelta");
}

#[test]
fn anthropic_compaction_cut_and_subagent_1h_caching_and_vertex_summary_refusal() {
    assert!(is_compaction_cut_error("compaction_error", "stream ended"));
    assert!(is_compaction_cut_error("invalid_request_error", "context_management compaction truncated stream"));
    assert!(!is_compaction_cut_error("rate_limit_error", "too many requests"));

    // Delegated sub-agent gets 1-hour prompt caching on the Anthropic wire body.
    let codec = AnthropicCodec::new(Flavor::ApiKey, AnthropicConfig::new(Arc::new(|_| None)));
    let subagent_req = ModelRequest {
        model: "claude-sonnet-4-6".into(),
        messages: vec![Message::new(Role::User, Content::Text("subtask".to_owned().into()))],
        tools: Vec::new(),
        options: RequestOptions { parent_session_id: Some("parent-1".into()), source_type: Some("agent".into()), ..RequestOptions::default() },
    };
    let wire_req = codec.encode(&subagent_req).unwrap();
    let body: Value = serde_json::from_slice(&wire_req.body).unwrap();
    let msg_ttl = body["messages"][0]["content"][0]["cache_control"]["ttl"].as_str();
    assert_eq!(msg_ttl, Some("1h"), "delegated sub-agent uses 1h cache TTL: {body}");

    // Vertex AI Claude thinking summary refusal strips `thinking.display`.
    assert!(is_thinking_summary_refusal(400, br#"{"error":{"message":"thinking.display is not supported"}}"#));
    let wire = WireRequest {
        transport: TransportKind::Http1,
        method: "POST".into(),
        url: "https://us-central1-aiplatform.googleapis.com/v1/projects/p/locations/us-central1/publishers/anthropic/models/claude-sonnet-4-6:streamRawPredict"
            .into(),
        headers: Vec::new(),
        body: serde_json::to_vec(&json!({
            "anthropic_version": "vertex-2023-10-16",
            "thinking": { "type": "adaptive", "display": "summarized" },
            "anthropic_beta": ["thinking-display-2026-01-01", "tool-search-tool-2025-10-19"]
        }))
        .unwrap(),
    };
    let stripped = strip_thinking_summary(&wire).expect("stripped thinking summary");
    let parsed: Value = serde_json::from_slice(&stripped.body).unwrap();
    assert!(parsed["thinking"].get("display").is_none());
    assert_eq!(parsed["thinking"]["type"], "adaptive");
    assert_eq!(parsed["anthropic_beta"], json!(["tool-search-tool-2025-10-19"]));
}

// ── 4C. Google-Compat Thought Signatures, Custom Display Name, Devin Reasoning ─

#[test]
fn google_openai_compat_preserves_per_tool_call_thought_signatures_roundtrip() {
    let profile = CompatProfile::openrouter();
    let owner = ProviderId::from(profile.id);
    let mut dec = ChatDecoder::new(profile.clone(), owner.clone());
    let sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"read\",\"arguments\":\"{}\"},\"extra_content\":{\"google\":{\"thought_signature\":\"sig-call-1\"}}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let mut events = dec.feed(sse.as_bytes()).unwrap();
    events.extend(dec.finish().unwrap());
    let replay: ProviderReplay = events
        .into_iter()
        .find_map(|e| match e {
            StreamEvent::ReasoningReplay(r) => Some(r),
            _ => None,
        })
        .expect("replay envelope with per-tool-call thought signature");
    assert_eq!(replay.items["toolCallThoughtSignatures"]["call_1"], json!("sig-call-1"));

    let mut assistant = Message::new(Role::Assistant, Content::Text(String::new().into()));
    assistant.tool_calls = vec![ToolCall { id: "call_1".into(), name: "read".into(), arguments: json!({}), native_type: None }];
    assistant.push_replay(replay);
    let mut tool_msg = Message::new(Role::Tool, Content::Text("ok".to_owned().into()));
    tool_msg.tool_call_id = Some("call_1".into());
    let req = ModelRequest {
        model: "gemini-3-pro".into(),
        messages: vec![Message::new(Role::User, Content::Text("go".to_owned().into())), assistant, tool_msg],
        tools: Vec::new(),
        options: RequestOptions::default(),
    };
    let codec = CompatChatCodec::new(profile.clone(), CompatConfig::for_profile(&profile));
    let wire = codec.encode(&req).unwrap();
    let encoded: Value = serde_json::from_slice(&wire.body).unwrap();
    let assistant_msg = &encoded["messages"][1];
    assert_eq!(assistant_msg["tool_calls"][0]["extra_content"]["google"]["thought_signature"], json!("sig-call-1"));
}

#[test]
fn custom_provider_resolves_by_display_name_and_devin_decodes_reasoning_tokens() {
    let config = json!({
        "providers": {
            "custom-0123abcd-0123-4567-89ab-0123456789ab": {
                "type": "custom",
                "name": "My Google Proxy",
                "baseURL": "https://generativelanguage.googleapis.com/v1beta/openai"
            }
        }
    });
    let providers = config["providers"].as_object().unwrap();
    assert_eq!(resolve_custom_provider_by_name(providers, "My Google Proxy").as_deref(), Some("custom-0123abcd-0123-4567-89ab-0123456789ab"));
    assert_eq!(resolve_custom_provider_by_name(providers, "my google proxy").as_deref(), Some("custom-0123abcd-0123-4567-89ab-0123456789ab"));

    // Devin protobuf `ModelUsageStats` field 8 (`reasoning_tokens`).
    let mut usage_pb = PbWriter::new();
    usage_pb.varint_if(2, 1200);
    usage_pb.varint_if(3, 300);
    usage_pb.varint_if(8, 220);
    let mut resp_pb = PbWriter::new();
    resp_pb.message(7, usage_pb);
    let decoded = ChatResponse::decode(&resp_pb.finish()).unwrap();
    let stats = decoded.usage.expect("decoded usage stats");
    assert_eq!((stats.input_tokens, stats.output_tokens, stats.reasoning_tokens), (1200, 300, 220));
}

// ── 5. Live Model Catalog Refresh, effortAuto, Fast vs Ultrafast ───────────

#[tokio::test]
async fn live_catalog_refresh_revalidates_after_5_minutes_and_pushes_additions() {
    struct ChangingListing {
        calls: Arc<AtomicUsize>,
        identity: RosterIdentity,
        models: Mutex<Vec<ModelRecord>>,
    }
    #[async_trait]
    impl ModelListing for ChangingListing {
        async fn roster_identity(&self) -> RosterIdentity {
            self.identity.clone()
        }
        async fn list_models(&self) -> Result<Vec<ModelRecord>, ProviderError> {
            Ok(self.list_roster().await?.rows)
        }
        async fn list_roster(&self) -> Result<ListedRoster, ProviderError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ListedRoster::fetched(self.models.lock().unwrap().clone(), self.identity.clone()))
        }
    }

    let tokens = easyhub_rt::testing::tokens();
    let dir = tempfile::tempdir().unwrap();
    let io = CredentialIo { read: tokens.interactive_io, write: tokens.durability_io };
    let identity =
        RosterIdentity { account: Some(crate::catalog::account_fingerprint(&["acct-live"])), client_version: Some("0.172.0".into()), ..Default::default() };
    let calls = Arc::new(AtomicUsize::new(0));
    let listing = Arc::new(ChangingListing { calls: calls.clone(), identity: identity.clone(), models: Mutex::new(vec![ModelRecord::new("gpt-6.2-astra")]) });

    let t0 = 1_800_000_000_000_i64;
    let cache1 = OauthModelCache::new(dir.path().to_path_buf(), io.clone()).with_clock(Arc::new(move || t0)).with_accounts(RosterAccounts::default());
    let src1 = ModelSource::new(ProviderId::from("openai-oauth"), listing.clone()).with_oauth_cache(cache1);
    let first = src1.listing().await.unwrap();
    assert_eq!(first.rows.len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 6 minutes later (> 5 min): returns cached immediately as FreshRevalidate AND carries background `rest`.
    *listing.models.lock().unwrap() = vec![ModelRecord::new("gpt-6.2-astra"), ModelRecord::new("gpt-6.3-astra")];
    let t_later = t0 + 6 * 60_000;
    let cache2 = OauthModelCache::new(dir.path().to_path_buf(), io.clone()).with_clock(Arc::new(move || t_later)).with_accounts(RosterAccounts::default());
    assert!(matches!(cache2.clone().for_roster(Roster::Codex).read_for(&identity).await, Cached::FreshRevalidate(_)));
    let src2 = ModelSource::new(ProviderId::from("openai-oauth"), listing.clone()).with_oauth_cache(cache2);
    let immediate = src2.listing().await.unwrap();
    assert!(immediate.saved);
    assert_eq!(immediate.rows.len(), 1, "returns cached rows immediately without blocking");
    let rest = immediate.rest.expect("background revalidator attached after >5 min");
    let updated = src2.completed(&rest).await.expect("background revalidation yields updated roster");
    let updated_ids: Vec<&str> = updated.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(updated_ids, vec!["gpt-6.2-astra", "gpt-6.3-astra"]);
}

#[test]
fn effort_auto_false_for_non_auto_models_and_fast_ultrafast_preserved_across_account_switch() {
    let no_auto_meta = json!({ "id": "claude-haiku-4-5", "provider": "anthropic", "display": "Haiku 4.5", "autoEffortCapable": false });
    let target = json!({ "provider": "anthropic", "model": "claude-haiku-4-5", "effortAuto": true }).as_object().cloned().unwrap();
    let refreshed = refresh_route_fields(&Obj::new(), &target, Some(&no_auto_meta), "anthropic", &|_, _, _, _| false, &|_, _| None);
    assert_eq!(refreshed["effortAuto"], json!(false));

    // Pending tier metadata on openai-oauth preserves Ultrafast.
    let pending_meta = json!({ "id": "gpt-6.3-astra", "provider": "openai-oauth", "display": "GPT-6.3 Astra" });
    let ultrafast_target = json!({
        "provider": "openai-oauth",
        "model": "gpt-6.3-astra",
        "fast": true,
        "modelParameters": { "serviceTier": "ultrafast" }
    })
    .as_object()
    .cloned()
    .unwrap();
    let preserved = refresh_route_fields(&Obj::new(), &ultrafast_target, Some(&pending_meta), "openai-oauth", &|_, _, _, _| false, &|_, _| None);
    assert_eq!(preserved["fast"], json!(true));
    assert_eq!(preserved["modelParameters"]["serviceTier"], json!("ultrafast"));

    // Loaded account row that supports priority but lacks ultrafast gracefully downgrades to priority.
    let priority_only_meta = json!({
        "id": "gpt-6.3-astra",
        "provider": "openai-oauth",
        "display": "GPT-6.3 Astra",
        "serviceTiers": [{ "id": "default" }, { "id": "priority" }]
    });
    let downgraded = refresh_route_fields(&Obj::new(), &ultrafast_target, Some(&priority_only_meta), "openai-oauth", &|_, _, _, _| true, &|_, _| None);
    assert_eq!(downgraded["fast"], json!(true));
    assert_eq!(downgraded["modelParameters"]["serviceTier"], json!("priority"));
}

// ── 6. Concurrent Anthropic OAuth Write Lock / Merge ───────────────────────

#[tokio::test]
async fn concurrent_anthropic_oauth_metadata_merge_never_clobbers_rotated_tokens() {
    let tokens = easyhub_rt::testing::tokens();
    let dir = tempfile::tempdir().unwrap();
    let io = CredentialIo { read: tokens.interactive_io, write: tokens.durability_io };
    let file = CredentialFile::new(dir.path().join(".claude.json"), io);
    let initial = json!({
        "claudeAiOauth": {
            "accessToken": "acc-1",
            "refreshToken": "ref-1",
            "expiresAt": 1_800_000_000_000_u64,
            "subscriptionType": "pro"
        },
        "otherAppKey": "keep-me"
    });
    file.replace(initial.as_object().cloned().unwrap()).await.unwrap();

    // Concurrent token rotation + concurrent metadata patch trying to sneak stale tokens.
    let f1 = file.clone();
    let f2 = file.clone();
    let rotate = tokio::spawn(async move {
        f1.update_locked(|probe| {
            let mut doc = match probe {
                Probe::Present(m) => m,
                _ => panic!("expected present"),
            };
            let entry = doc.get_mut("claudeAiOauth").and_then(Value::as_object_mut).unwrap();
            entry.insert("accessToken".into(), json!("acc-rotated-2"));
            entry.insert("refreshToken".into(), json!("ref-rotated-2"));
            entry.insert("expiresAt".into(), json!(1_900_000_000_000_u64));
            Ok((Some(doc), true))
        })
        .await
        .unwrap()
    });
    let meta_patch = tokio::spawn(async move {
        let mut patch = Map::new();
        patch.insert("accessToken".into(), json!("stale-acc-0"));
        patch.insert("refreshToken".into(), json!("stale-ref-0"));
        patch.insert("expiresAt".into(), json!(1_000_u64));
        patch.insert("rateLimitTier".into(), json!("max_5x"));
        crate::providers::anthropic::oauth::merge_metadata(&f2, patch).await.unwrap()
    });
    assert!(rotate.await.unwrap());
    assert!(meta_patch.await.unwrap());

    let final_doc = match file.load_document().await {
        Probe::Present(m) => Value::Object(m),
        other => panic!("unexpected probe: {other:?}"),
    };
    assert_eq!(final_doc["claudeAiOauth"]["accessToken"], json!("acc-rotated-2"));
    assert_eq!(final_doc["claudeAiOauth"]["refreshToken"], json!("ref-rotated-2"));
    assert_eq!(final_doc["claudeAiOauth"]["expiresAt"], json!(1_900_000_000_000_u64));
    assert_eq!(final_doc["claudeAiOauth"]["rateLimitTier"], json!("max_5x"));
    assert_eq!(final_doc["otherAppKey"], json!("keep-me"));
}

// ── 7. Scoped Quota Exhaustion & Pricing Accuracy ──────────────────────────

#[test]
fn unnamed_quota_exhaustion_scopes_to_refused_model_without_blocking_unrelated_models() {
    let now = 1_800_000_000_000_i64;
    let mut acct = Account {
        id: "acct-1".into(),
        usage: Some(AccountUsage {
            checked_at: now,
            windows: vec![AccountWindow { label: "5H".into(), used_pct: Some(25.0), reset_at: Some(now + 3_600_000), ..AccountWindow::default() }],
        }),
        ..Account::default()
    };
    acct.set_blocks(vec![Block {
        blocked_until: now + 600_000,
        blocked_model: Some("gpt-6.3-astra".into()),
        blocked_quota: Some(true),
        blocked_limit: None,
        ..Block::default()
    }]);
    assert!(policy::account_exhausted(&acct, now, "gpt-6.3-astra", false));
    assert!(!policy::account_exhausted(&acct, now, "gpt-5.2", false), "unrelated model on same account must not be blocked");
    assert_eq!(policy::account_limit(&acct, now, false), Some(policy::Limit::Model(vec!["gpt-6.3-astra".into()])));
}

#[tokio::test]
async fn pricing_covers_served_tier_audio_input_web_searches_long_grok_fast_and_chatgpt_images() {
    let litellm = json!({
        "openai/gpt-6-sol": {
            "litellm_provider": "openai",
            "input_cost_per_token": 2e-6,
            "output_cost_per_token": 8e-6,
            "input_cost_per_token_priority": 4e-6,
            "output_cost_per_token_priority": 1.6e-5,
            "input_cost_per_audio_token": 2e-5,
            "mode": "chat"
        },
        "xai/grok-4.7": {
            "litellm_provider": "xai",
            "input_cost_per_token": 2e-6,
            "output_cost_per_token": 6e-6,
            "cache_read_input_token_cost": 5e-7,
            "mode": "chat"
        }
    });
    let (_dir, service) = warm_catalog_service(litellm).await;
    let pricing = service.pricing_unchecked();

    // 1. Served tier/speed: served priority bills priority rates even without request_service_tier;
    //    API served standard/default downgrades priority request to standard rates.
    let served_priority = pricing.price_usage(&UsageArgs {
        provider: "openai".into(),
        model: "gpt-6-sol".into(),
        input_tokens: 1_000_000.0,
        output_tokens: 0.0,
        service_tier: Some("priority".into()),
        kind: Some("api".into()),
        ..UsageArgs::default()
    });
    assert_eq!(served_priority.cost_usd, Some(4.0));

    let downgraded = pricing.price_usage(&UsageArgs {
        provider: "openai".into(),
        model: "gpt-6-sol".into(),
        input_tokens: 1_000_000.0,
        output_tokens: 0.0,
        request_service_tier: Some("priority".into()),
        service_tier: Some("standard".into()),
        kind: Some("api".into()),
        ..UsageArgs::default()
    });
    assert_eq!(downgraded.cost_usd, Some(2.0));

    // 2. Audio input tokens split from total input and billed at inputAudioCostPerM ($20/M vs $2/M text).
    let audio = pricing.price_usage(&UsageArgs {
        provider: "openai".into(),
        model: "gpt-6-sol".into(),
        input_tokens: 1_000_000.0,
        input_audio_tokens: 500_000.0,
        output_tokens: 0.0,
        kind: Some("api".into()),
        ..UsageArgs::default()
    });
    assert_eq!(audio.cost_usd, Some(11.0)); // 0.5M * $2 + 0.5M * $20

    // 3. Hosted web searches billed once per search (no double count when passed on both args & media).
    let search = pricing.price_usage(&UsageArgs {
        provider: "openai".into(),
        model: "gpt-6-sol".into(),
        input_tokens: 0.0,
        output_tokens: 0.0,
        web_searches: 2.0,
        media: Some(Media { web_searches: 2.0, ..Media::default() }),
        kind: Some("api".into()),
        ..UsageArgs::default()
    });
    assert_eq!(search.cost_usd, Some(0.02));

    // 4. Long Grok Fast prompt (>256K) uses elevated tier ($6/$18 vs $4/$12).
    let short_grok = pricing.price_usage(&UsageArgs {
        provider: "xai".into(),
        model: "grok-4.7".into(),
        input_tokens: 100_000.0,
        output_tokens: 0.0,
        request_service_tier: Some("fast".into()),
        kind: Some("api".into()),
        ..UsageArgs::default()
    });
    let long_grok = pricing.price_usage(&UsageArgs {
        provider: "xai".into(),
        model: "grok-4.7".into(),
        input_tokens: 300_000.0,
        output_tokens: 0.0,
        request_service_tier: Some("fast".into()),
        kind: Some("api".into()),
        ..UsageArgs::default()
    });
    assert_eq!(short_grok.cost_usd, Some(0.4)); // 0.1M * $4
    assert_eq!(long_grok.cost_usd, Some(1.8)); // 0.3M * $6

    // 5. ChatGPT subscription images priced cleanly via openai-oauth image rates.
    let chatgpt_img = pricing.price_usage(&UsageArgs {
        provider: "openai-oauth".into(),
        model: "gpt-6-sol".into(),
        input_tokens: 0.0,
        output_tokens: 0.0,
        media: Some(Media { images: 2.0, ..Media::default() }),
        kind: Some("oauth".into()),
        ..UsageArgs::default()
    });
    assert_eq!(chatgpt_img.cost_usd, Some(0.08));

    // Verify Facts::from extracts Anthropic `speed`, audio tokens, and web search counts cleanly.
    let raw_usage = Usage {
        input_tokens: 1000,
        output_tokens: 200,
        raw: Some(json!({
            "speed": "fast",
            "input_tokens_details": { "audio_tokens": 400 },
            "server_tool_use": { "web_search_requests": 3 }
        })),
        ..Usage::default()
    };
    let facts = Facts::from(&raw_usage);
    assert_eq!(facts.raw_service_tier.as_deref(), Some("fast"));
    assert_eq!(facts.input_audio_tokens, 400.0);
    assert_eq!(facts.web_searches, 3.0);
}

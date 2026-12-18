//! The production generator's dispatch: which adapter a lane runs (told by the first request each
//! makes: the adapters themselves are golden-tested), under which credentials, and as which
//! account. Every request is answered 500, so each adapter stops after its first request.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use easyhub_ai::providers::custom::config::PUBLIC_MEDIA_HTTPS_MESSAGE;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::accounts::SelectedAccounts;
use super::adapter_http::{BytesReply, JsonPost, PostReply};
use super::catalog_fetch::{Auth, CatalogHttp, FetchError, HttpFailure, HttpReply};
use super::codex_image::{CodexAuth, CodexSession};
use super::download::{AdapterError, PublicFetch, PublicResponse};
use super::generator::{GeneratorParts, StudioGenerator};
use super::jobs::{GenerationRequest, MediaGenerator, Reference, ResolvedMedia};
use super::probe::{AccountedProbe, AgentKeys, AgentSettings, FileAccountProbe, ProbeParts, ProviderAuth};
use super::xai::Pacer;

struct Keys;

#[async_trait]
impl AgentKeys for Keys {
    async fn has(&self, _: &str) -> bool {
        true
    }

    async fn get(&self, _: &str) -> Option<String> {
        Some("key".to_owned())
    }
}

struct Settings(Value);

impl AgentSettings for Settings {
    fn providers(&self) -> Value {
        self.0.clone()
    }
}

struct NoCatalog;

#[async_trait]
impl CatalogHttp for NoCatalog {
    async fn get(&self, _: &str, _: &[(String, String)], _: Duration) -> Result<HttpReply, HttpFailure> {
        Err(HttpFailure::new("offline", false))
    }
}

/// The OAuth stores: a bearer for the account file it is asked about, noted.
#[derive(Default)]
struct Stores(Mutex<Vec<Option<PathBuf>>>);

#[async_trait]
impl ProviderAuth for Stores {
    async fn oauth(&self, _: &str, account: Option<&Path>) -> Result<Auth, FetchError> {
        self.0.lock().unwrap().push(account.map(Path::to_owned));
        Ok(Auth { token: "bearer".to_owned(), base_url: "https://api.x.ai/v1".to_owned(), ..Auth::default() })
    }

    async fn provider_rows(&self, _: &str, _: &Auth) -> Result<Value, FetchError> {
        Ok(json!([]))
    }
}

struct NoneSelected;

#[async_trait]
impl SelectedAccounts for NoneSelected {
    async fn selected(&self, _: &str) -> Option<String> {
        None
    }
}

/// Every request answered 500; the addresses asked, in order.
#[derive(Default)]
struct Wire(Mutex<Vec<String>>);

#[async_trait]
impl JsonPost for Wire {
    async fn post(&self, url: &str, _: &[(String, String)], _: &Value, _: Duration, _: &CancellationToken) -> Result<PostReply, HttpFailure> {
        self.0.lock().unwrap().push(url.to_owned());
        Ok(PostReply { status: 500, headers: Vec::new(), body: String::new() })
    }

    async fn get(&self, url: &str, _: &[(String, String)], _: Duration, _: &CancellationToken) -> Result<PostReply, HttpFailure> {
        self.0.lock().unwrap().push(url.to_owned());
        Ok(PostReply { status: 500, headers: Vec::new(), body: String::new() })
    }

    async fn post_for_bytes(&self, url: &str, _: &[(String, String)], _: &Value, _: Duration, _: &CancellationToken) -> Result<BytesReply, HttpFailure> {
        self.0.lock().unwrap().push(url.to_owned());
        Ok(BytesReply { status: 500, headers: Vec::new(), body: Vec::new() })
    }
}

struct NoPublic;

#[async_trait]
impl PublicFetch for NoPublic {
    async fn get(&self, _: &str, _: &[(String, String)], _: &CancellationToken) -> Result<Box<dyn PublicResponse>, AdapterError> {
        unreachable!("no download is reached")
    }
}

struct NoWait;

#[async_trait]
impl Pacer for NoWait {
    fn now(&self) -> i64 {
        0
    }

    async fn sleep(&self, _: u64) {}
}

struct Codex;

#[async_trait]
impl CodexSession for Codex {
    async fn auth(&self) -> Result<CodexAuth, AdapterError> {
        Ok(CodexAuth { access_token: "t".to_owned(), account_id: None })
    }

    async fn warm_version(&self) {}

    fn user_agent(&self) -> String {
        "ua".to_owned()
    }

    fn version_header(&self) -> String {
        "1".to_owned()
    }

    fn originator(&self) -> String {
        "o".to_owned()
    }

    fn responses_url(&self) -> String {
        "https://chatgpt.com/backend-api/codex/responses".to_owned()
    }

    fn request_id(&self) -> String {
        "0".repeat(32)
    }

    async fn lookup_reset(&self, _: &CodexAuth, _: &str, _: &CancellationToken) -> Option<i64> {
        None
    }
}

struct Rig {
    generator: StudioGenerator,
    wire: Arc<Wire>,
    stores: Arc<Stores>,
    codex_files: Arc<Mutex<Vec<Option<PathBuf>>>>,
    data: tempfile::TempDir,
}

fn rig() -> Rig {
    let data = tempfile::tempdir().unwrap();
    let tokens = easyhub_rt::testing::tokens();
    let stores = Arc::new(Stores::default());
    let probe = Arc::new(FileAccountProbe::new(ProbeParts {
        data_dir: data.path().to_owned(),
        lane: tokens.durability_io,
        now: Arc::new(|| 0),
        env: Arc::new(|_| None),
        keys: Arc::new(Keys),
        settings: Arc::new(Settings(json!({}))),
        provider_auth: stores.clone(),
        http: Arc::new(NoCatalog),
        revision: Arc::new(String::new),
        acp_image: None,
        dreamina: None,
    }));
    let wire = Arc::new(Wire::default());
    let codex_files = Arc::new(Mutex::new(Vec::new()));
    let seen = codex_files.clone();
    let generator = StudioGenerator::new(GeneratorParts {
        data_dir: data.path().to_owned(),
        host: Vec::new(),
        selected: Arc::new(NoneSelected),
        accounts: Arc::new(AccountedProbe(probe.clone())),
        http: wire.clone(),
        public: Arc::new(NoPublic),
        pacer: Arc::new(NoWait),
        probe,
        provider_auth: stores.clone(),
        codex: Arc::new(move |file| {
            seen.lock().unwrap().push(file.map(Path::to_owned));
            Arc::new(Codex)
        }),
        acp_image: None,
        dreamina: None,
    });
    Rig { generator, wire, stores, codex_files, data }
}

fn request(lane: &str, kind: &str, model: &str, account: &str) -> GenerationRequest {
    easyhub_core_api::mock::install_mock_image_supply();
    GenerationRequest {
        resolved: ResolvedMedia { kind: kind.into(), lane: lane.into(), model: model.into(), max_references: 1, request_model: None, controls: Value::Null },
        prompt: "a cat".into(),
        options: json!({}),
        references: vec![Reference::base64("AAAA")],
        clips: Vec::new(),
        cancel: CancellationToken::new(),
        account: account.into(),
        session_id: "s".into(),
        source_type: "lead".into(),
        progress: Arc::new(|_| {}),
    }
}

#[tokio::test]
async fn each_lane_runs_its_own_adapter() {
    let cases = [
        ("xai", "image", "grok-imagine-image", "https://api.x.ai/v1/images/edits"),
        ("xai", "video", "grok-imagine-video", "https://api.x.ai/v1/videos/generations"),
        ("grok-oauth", "image", "grok-imagine-image", "https://api.x.ai/v1/images/edits"),
        ("openrouter", "image", "m", "https://openrouter.ai/api/v1/images"),
        ("gemini", "image", "gemini-3-pro-image", "https://generativelanguage.googleapis.com/v1beta/models/gemini-3-pro-image:generateContent"),
        ("gemini", "video", "veo-3.1", "https://generativelanguage.googleapis.com/v1beta/models/veo-3.1:predictLongRunning"),
        ("gemini", "video", "gemini-omni-flash", "https://generativelanguage.googleapis.com/v1beta/interactions"),
        ("openai-oauth", "image", "gpt-image-2", "https://chatgpt.com/backend-api/codex/images/edits"),
        ("openai", "image", "gpt-image-2", "https://api.openai.com/v1/images/edits"),
    ];
    for (lane, kind, model, first) in cases {
        let rig = rig();
        let failure = rig.generator.generate(request(lane, kind, model, "")).await.unwrap_err();
        assert_eq!(rig.wire.0.lock().unwrap().first().map(String::as_str), Some(first), "{lane} {kind} {model}: {}", failure.message);
    }
    let rig = rig();
    let mut clip = request("openrouter", "video", "google/veo-3.1", "");
    clip.resolved.controls = json!({ "maxReferences": 1 });
    let failure = rig.generator.generate(clip).await.unwrap_err();
    assert_eq!(rig.wire.0.lock().unwrap().first().map(String::as_str), Some("https://openrouter.ai/api/v1/videos"), "{}", failure.message);
}

#[tokio::test]
async fn a_lane_without_an_adapter_is_refused() {
    let failure = rig().generator.generate(request("midjourney", "image", "m", "")).await.unwrap_err();
    assert_eq!((failure.message.as_str(), failure.code.as_deref()), ("lane \"midjourney\" has no adapter", Some("MEDIA_LANE_UNKNOWN")));
}

#[tokio::test]
async fn a_pinned_account_is_the_credential_file_of_the_whole_job() {
    // An account id is a UUID (`requireAccountId`); anything else is refused before the job runs.
    const WORK: &str = "3f2a7c1e-9b4d-4e6a-8c10-5d7e2a9b1f44";
    let rig = rig();
    let work = rig.data.path().join("provider-accounts").join("openai-oauth").join(format!("{WORK}.json"));
    rig.generator.generate(request("openai-oauth", "image", "gpt-image-2", WORK)).await.unwrap_err();
    assert_eq!(rig.codex_files.lock().unwrap().first(), Some(&Some(work)));
    // The OAuth stores of the other lanes are asked about the same account's file.
    let grok = rig.data.path().join("provider-accounts").join("grok-oauth").join(format!("{WORK}.json"));
    rig.generator.generate(request("grok-oauth", "image", "grok-imagine-image", WORK)).await.unwrap_err();
    assert_eq!(rig.stores.0.lock().unwrap().first(), Some(&Some(grok)));
    // No pin: the provider's own file.
    let rig = rig_unpinned().await;
    assert_eq!(rig.stores.0.lock().unwrap().first(), Some(&None));
}

async fn rig_unpinned() -> Rig {
    let rig = rig();
    rig.generator.generate(request("grok-oauth", "image", "grok-imagine-image", "")).await.unwrap_err();
    rig
}

#[tokio::test]
async fn an_account_that_is_not_the_providers_is_refused_before_any_request() {
    let rig = rig();
    let failure = rig.generator.generate(request("openai-oauth", "image", "gpt-image-2", "../escape")).await.unwrap_err();
    assert!(failure.code.is_none(), "{}", failure.message);
    assert!(rig.wire.0.lock().unwrap().is_empty());
}

#[derive(Default)]
struct RecordingAcpImage {
    seen: Mutex<Vec<super::acp_image::AcpImageRequest>>,
}

#[async_trait]
impl super::acp_image::AcpImageBackend for RecordingAcpImage {
    async fn authenticated(&self, provider: &str) -> bool {
        provider == "acp-antigravity"
    }

    async fn catalog_models(&self, _provider: &str) -> Result<Vec<Value>, super::catalog::CatalogFailure> {
        Ok(vec![json!({ "id": "antigravity-image", "displayName": "Antigravity Image", "imageGeneration": true })])
    }

    async fn generate(
        &self,
        request: super::acp_image::AcpImageRequest,
        _cancel: &CancellationToken,
    ) -> Result<super::acp_image::AcpImageReply, super::jobs::MediaFailure> {
        self.seen.lock().unwrap().push(request);
        Ok(super::acp_image::AcpImageReply {
            bytes: b"\x89PNG\r\n\x1a\nacp-out".to_vec(),
            mime: "image/png".into(),
            revised_prompt: Some("refined cat".into()),
            usage: Some(json!({ "inputTokens": 100, "outputTokens": 20, "images": 1 })),
        })
    }
}

#[tokio::test]
async fn acp_antigravity_lane_routes_generate_and_edit_through_acp_backend() {
    let data = tempfile::tempdir().unwrap();
    let tokens = easyhub_rt::testing::tokens();
    let stores = Arc::new(Stores::default());
    let acp = Arc::new(RecordingAcpImage::default());
    let probe = Arc::new(FileAccountProbe::new(ProbeParts {
        data_dir: data.path().to_owned(),
        lane: tokens.durability_io,
        now: Arc::new(|| 0),
        env: Arc::new(|_| None),
        keys: Arc::new(Keys),
        settings: Arc::new(Settings(json!({}))),
        provider_auth: stores.clone(),
        http: Arc::new(NoCatalog),
        revision: Arc::new(String::new),
        acp_image: Some(acp.clone()),
        dreamina: None,
    }));
    let generator = StudioGenerator::new(GeneratorParts {
        data_dir: data.path().to_owned(),
        host: Vec::new(),
        selected: Arc::new(NoneSelected),
        accounts: Arc::new(AccountedProbe(probe.clone())),
        http: Arc::new(Wire::default()),
        public: Arc::new(NoPublic),
        pacer: Arc::new(NoWait),
        probe,
        provider_auth: stores,
        codex: Arc::new(|_| Arc::new(Codex)),
        acp_image: Some(acp.clone()),
        dreamina: None,
    });

    let resolved = generator.resolve("acp-antigravity", "image", "").await.expect("resolve acp-antigravity");
    assert_eq!((resolved.lane.as_str(), resolved.model.as_str(), resolved.max_references), ("acp-antigravity", "antigravity-image", 3));

    let mut req = request("acp-antigravity", "image", "antigravity-image", "");
    req.options = json!({ "aspectRatio": "16:9" });
    let generated = generator.generate(req).await.expect("acp-antigravity generate succeeds");
    assert_eq!(generated.outputs[0].bytes, b"\x89PNG\r\n\x1a\nacp-out");
    assert_eq!(generated.outputs[0].mime, "image/png");
    assert_eq!(generated.revised_prompt.as_deref(), Some("refined cat"));
    assert_eq!(generated.usage, Some(json!({ "inputTokens": 100, "outputTokens": 20, "images": 1 })));

    let recorded = acp.seen.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].provider, "acp-antigravity");
    assert_eq!(recorded[0].aspect_ratio.as_deref(), Some("16:9"));
    assert_eq!(recorded[0].references.len(), 1);
    assert!(!recorded[0].references[0].bytes.is_empty());
}

struct StaticCatalog(Value);

#[async_trait]
impl CatalogHttp for StaticCatalog {
    async fn get(&self, _: &str, _: &[(String, String)], _: Duration) -> Result<HttpReply, HttpFailure> {
        Ok(HttpReply { status: 200, body: self.0.to_string() })
    }
}

#[tokio::test]
async fn a_model_declaring_zero_references_resolves_to_zero_and_xai_speech_refuses_pictures() {
    let data = tempfile::tempdir().unwrap();
    let tokens = easyhub_rt::testing::tokens();
    let stores = Arc::new(Stores::default());
    let catalog = json!({
        "data": [{
            "id": "vendor/text-only",
            "architecture": { "output_modalities": ["image"], "input_modalities": ["text"] }
        }]
    });
    let probe = Arc::new(FileAccountProbe::new(ProbeParts {
        data_dir: data.path().to_owned(),
        lane: tokens.durability_io,
        now: Arc::new(|| 0),
        env: Arc::new(|_| None),
        keys: Arc::new(Keys),
        settings: Arc::new(Settings(json!({}))),
        provider_auth: stores.clone(),
        http: Arc::new(StaticCatalog(catalog)),
        revision: Arc::new(String::new),
        acp_image: None,
        dreamina: None,
    }));
    let wire = Arc::new(Wire::default());
    let generator = StudioGenerator::new(GeneratorParts {
        data_dir: data.path().to_owned(),
        host: Vec::new(),
        selected: Arc::new(NoneSelected),
        accounts: Arc::new(AccountedProbe(probe.clone())),
        http: wire.clone(),
        public: Arc::new(NoPublic),
        pacer: Arc::new(NoWait),
        probe,
        provider_auth: stores,
        codex: Arc::new(|_| Arc::new(Codex)),
        acp_image: None,
        dreamina: None,
    });
    let resolved = generator.resolve("openrouter", "image", "vendor/text-only").await.unwrap();
    assert_eq!(resolved.max_references, 0, "explicit 0 must not fall back to 5");
    let failure = generator.generate(request("xai", "audio", "grok-tts", "")).await.unwrap_err();
    assert_eq!(failure.code.as_deref(), Some("MEDIA_TOO_MANY_REFERENCES"));
    assert!(wire.0.lock().unwrap().is_empty(), "no TTS request is sent when pictures are attached");
}

/// Answers image requests with one PNG and records what each call carried.
#[derive(Default)]
struct RecordingImages {
    calls: Mutex<Vec<(String, Vec<(String, String)>, Value)>>,
    status: Mutex<u16>,
    body: Mutex<Option<String>>,
}

#[async_trait]
impl JsonPost for RecordingImages {
    async fn post(&self, url: &str, headers: &[(String, String)], body: &Value, _: Duration, _: &CancellationToken) -> Result<PostReply, HttpFailure> {
        self.calls.lock().unwrap().push((url.to_owned(), headers.to_vec(), body.clone()));
        let status = match *self.status.lock().unwrap() {
            0 => 200,
            status => status,
        };
        let body = self.body.lock().unwrap().clone().unwrap_or_else(|| json!({ "data": [{ "b64_json": PNG }] }).to_string());
        Ok(PostReply { status, headers: Vec::new(), body })
    }

    async fn get(&self, _: &str, _: &[(String, String)], _: Duration, _: &CancellationToken) -> Result<PostReply, HttpFailure> {
        unreachable!("no GET is expected")
    }

    async fn post_for_bytes(&self, _: &str, _: &[(String, String)], _: &Value, _: Duration, _: &CancellationToken) -> Result<BytesReply, HttpFailure> {
        unreachable!("no bytes POST is expected")
    }
}

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn custom_rig(providers: Value) -> (StudioGenerator, Arc<RecordingImages>, tempfile::TempDir) {
    let data = tempfile::tempdir().unwrap();
    let tokens = easyhub_rt::testing::tokens();
    let stores = Arc::new(Stores::default());
    let probe = Arc::new(FileAccountProbe::new(ProbeParts {
        data_dir: data.path().to_owned(),
        lane: tokens.durability_io,
        now: Arc::new(|| 0),
        env: Arc::new(|_| None),
        keys: Arc::new(Keys),
        settings: Arc::new(Settings(providers)),
        provider_auth: stores.clone(),
        http: Arc::new(NoCatalog),
        revision: Arc::new(String::new),
        acp_image: None,
        dreamina: None,
    }));
    let http = Arc::new(RecordingImages::default());
    let generator = StudioGenerator::new(GeneratorParts {
        data_dir: data.path().to_owned(),
        host: Vec::new(),
        selected: Arc::new(NoneSelected),
        accounts: Arc::new(AccountedProbe(probe.clone())),
        http: http.clone(),
        public: Arc::new(NoPublic),
        pacer: Arc::new(NoWait),
        probe,
        provider_auth: stores,
        codex: Arc::new(|_| Arc::new(Codex)),
        acp_image: None,
        dreamina: None,
    });
    (generator, http, data)
}

fn image_provider(id: &str, auth: &str, base: &str, media: Value) -> Value {
    let mut entry = json!({
        "type": "custom",
        "name": "Local Images",
        "schemaVersion": 2,
        "enabled": true,
        "baseURL": base,
        "protocol": "openai-chat",
        "auth": auth,
        "headers": { "X-Provider": "header-secret" },
        "modelOverrides": {
            "img-hidden": { "supportsImageGeneration": true, "hidden": true },
            "img-1": { "supportsImageGeneration": true, "name": "Image One" },
            "chat-only": { "name": "Chat" }
        }
    });
    if auth == "key" {
        entry["apiKey"] = json!("sk-secret");
    }
    if !media.is_null() {
        entry["media"] = media;
    }
    json!({ id: entry })
}

#[tokio::test]
async fn a_custom_media_lane_lists_resolves_and_generates_with_its_own_key_and_headers() {
    let id = "custom-11111111-2222-4333-8444-555555555555";
    let (generator, http, _data) = custom_rig(image_provider(id, "key", "https://images.example.test/v1", json!({})));

    let lanes = generator.lanes().await;
    assert_eq!(lanes.as_array().unwrap().last().unwrap()["id"], json!(id), "custom lanes are appended after built-ins");
    let lane = lanes.as_array().unwrap().iter().find(|lane| lane["id"] == json!(id)).unwrap();
    assert_eq!(lane["authenticated"], json!(true));
    assert_eq!(lane["supportedKinds"], json!(["image"]));
    assert_eq!(lane["image"]["defaultModel"], json!("img-1"));
    let models: Vec<&str> = lane["image"]["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(models, vec!["img-1"], "hidden and unflagged models are not offered");
    assert_eq!(lane["image"]["models"][0]["label"], json!("Image One"));

    let resolved = generator.resolve(id, "image", "").await.expect("resolve custom lane");
    assert_eq!((resolved.lane.as_str(), resolved.model.as_str()), (id, "img-1"));

    let mut req = request(id, "image", "img-1", "");
    req.references.clear();
    req.resolved.controls = lane["image"]["controls"].clone();
    let made = generator.generate(req).await.expect("custom generation succeeds");
    assert_eq!(made.outputs.len(), 1);
    assert_eq!(made.outputs[0].mime, "image/png");
    {
        let calls = http.calls.lock().unwrap();
        let (url, headers, body) = &calls[0];
        assert_eq!(url, "https://images.example.test/v1/images/generations");
        let header = |name: &str| headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str());
        assert_eq!(header("authorization"), Some("Bearer sk-secret"));
        assert_eq!(header("x-provider"), Some("header-secret"));
        assert_eq!(body["model"], json!("img-1"));
        assert_eq!(body["prompt"], json!("a cat"));
    }

    let mut edit = request(id, "image", "img-1", "");
    edit.references = vec![Reference::base64(PNG)];
    edit.resolved.controls = lane["image"]["controls"].clone();
    generator.generate(edit).await.expect("custom edit succeeds");
    {
        let calls = http.calls.lock().unwrap();
        let (url, _, body) = &calls[1];
        assert_eq!(url, "https://images.example.test/v1/images/edits");
        assert!(body["images"][0]["image_url"].as_str().unwrap_or_default().starts_with("data:image/png;base64,"));
    }
}

#[tokio::test]
async fn a_stored_custom_media_lane_with_public_plain_http_fails_closed_with_the_clear_error() {
    let id = "custom-11111111-2222-4333-8444-555555555560";
    let provider = image_provider(id, "none", "https://images.example.test/v1", json!({ "imageGenerationBaseURL": "http://images.example.test/v1" }));
    let (generator, http, _data) = custom_rig(provider);

    let lanes = generator.lanes().await;
    let lane = lanes.as_array().unwrap().iter().find(|lane| lane["id"] == json!(id)).expect("stored lane stays listed as unavailable");
    assert_eq!(lane["authenticated"], json!(false));
    assert_eq!(lane["unavailableReason"], json!(PUBLIC_MEDIA_HTTPS_MESSAGE));
    assert_eq!(lane["image"], Value::Null);

    let failure = generator.resolve(id, "image", "").await.unwrap_err();
    assert_eq!((failure.message.as_str(), failure.code.as_deref()), (PUBLIC_MEDIA_HTTPS_MESSAGE, Some("MEDIA_CONFIG_INVALID")));

    let mut req = request(id, "image", "img-1", "");
    req.references.clear();
    let failure = generator.generate(req).await.unwrap_err();
    assert_eq!((failure.message.as_str(), failure.code.as_deref()), (PUBLIC_MEDIA_HTTPS_MESSAGE, Some("MEDIA_CONFIG_INVALID")));
    assert!(http.calls.lock().unwrap().is_empty(), "nothing is sent for a blocked stored media endpoint");
}

#[tokio::test]
async fn a_custom_media_lane_without_media_or_visible_models_is_not_offered() {
    let off = "custom-11111111-2222-4333-8444-555555555556";
    let hidden = "custom-11111111-2222-4333-8444-555555555557";
    let mut no_media = image_provider(off, "key", "https://images.example.test/v1", Value::Null);
    no_media[off].as_object_mut().unwrap().remove("media");
    let mut all_hidden = image_provider(hidden, "key", "https://images.example.test/v1", json!({}));
    all_hidden[hidden]["modelOverrides"]["img-1"]["hidden"] = json!(true);
    let (generator, _, _data) = custom_rig(json!({
        off: no_media[off],
        hidden: all_hidden[hidden],
    }));
    let lanes = generator.lanes().await;
    assert!(lanes.as_array().unwrap().iter().all(|lane| lane["id"] != json!(off) && lane["id"] != json!(hidden)));
}

#[tokio::test]
async fn a_keyless_custom_media_lane_keeps_headers_off_another_origin() {
    let id = "custom-11111111-2222-4333-8444-555555555558";
    let provider = image_provider(id, "none", "https://chat.example.test/v1", json!({ "imageGenerationBaseURL": "https://cdn.example.test/v1" }));
    let (generator, http, _data) = custom_rig(provider);
    let mut req = request(id, "image", "img-1", "");
    req.references.clear();
    generator.generate(req).await.expect("keyless custom generation succeeds");
    let calls = http.calls.lock().unwrap();
    let (url, headers, _) = &calls[0];
    assert_eq!(url, "https://cdn.example.test/v1/images/generations");
    assert!(headers.iter().all(|(key, _)| !key.eq_ignore_ascii_case("authorization") && !key.eq_ignore_ascii_case("x-provider")));
}

#[tokio::test]
async fn a_custom_media_error_redacts_the_key_and_header_values() {
    let id = "custom-11111111-2222-4333-8444-555555555559";
    let (generator, http, _data) = custom_rig(image_provider(id, "key", "https://images.example.test/v1", json!({})));
    *http.status.lock().unwrap() = 401;
    *http.body.lock().unwrap() = Some("invalid key sk-secret with header-secret".to_owned());
    let mut req = request(id, "image", "img-1", "");
    req.references.clear();
    let failure = generator.generate(req).await.unwrap_err();
    assert!(!failure.message.contains("sk-secret"), "{}", failure.message);
    assert!(!failure.message.contains("header-secret"), "{}", failure.message);
}

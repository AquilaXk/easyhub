//! What the media lanes take from the chat providers (`media/auth.mjs` `resolveXaiAuth('grok-oauth')`,
//! `resolveCodexAuth` and the Codex model list): the production [`ProviderAuth`] and [`CodexSession`].
//!
//! Nothing here refreshes a token itself. The Grok login is the chat provider's `GrokCredential`,
//! the ChatGPT login its `OpenAiOAuth`, so a refresh the media lane makes is the one the chat provider would make
//! (single flight, rotation published only over the pair that was exchanged). The Codex identity
//! (User-Agent, `version`) is the chat provider's `CodexIdentity`, read per request.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use easyhub_ai::accounts::AccountStore;
use easyhub_ai::client_versions::{ClientVersions, Clock, Dialect, Live};
use easyhub_ai::oauth::{CredentialFile, CredentialIo};
use easyhub_ai::providers::connect::rewrite::Credential as _;
use easyhub_ai::providers::openai::adapter::Credential;

use easyhub_ai::providers::grok::auth::GrokCredential;
use easyhub_ai::providers::openai::adapter::CredentialSource;
use easyhub_ai::providers::openai::oauth::OpenAiOAuth;
use easyhub_ai::registry::keys::ApiKeyStore;
use easyhub_ai::registry::providers::ProviderRegistry;
use easyhub_ai::transport::HttpSend;
use easyhub_core_api::domain::provider::{ModelRecord, ProviderError};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::accounts::AccountProbe;
use super::adapter_http::JsonPost;
use super::catalog_fetch::{Auth, FetchError};
use super::codex_image::{CodexAuth, CodexSession, chatgpt_limit_reset_at};
use super::download::AdapterError;
use super::probe::{AgentKeys, AgentSettings, ProviderAuth};

type OriginatorEnvironment = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

const XAI_BASE_URL: &str = "https://api.x.ai/v1";
const CODEX_RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const CODEX_ORIGINATOR: &str = "codex_cli_rs";

/// The label of the late cell startup verifies (`late::Bound::cell`).
pub const PROBE_CELL: &str = "media account probe";

/// What a read of the unbound probe answers: the check cannot run, and saying "no login" or skipping it
/// would hide a startup that never bound it.
pub const PROBE_UNBOUND: &str = "the media account probe was not bound at startup: the ChatGPT login cannot be checked";

/// The media account probe, bound once after the probe that holds the layer is built (it is a cycle:
/// probe -> `ProbeParts.provider_auth` -> layer -> probe). Sessions share the cell, so one built
/// before the bind sees it once bound; startup verifies it is bound (`ProviderLayer::probe_attached`,
/// the daemon's `LateMediaProbe`).
#[derive(Clone, Default)]
pub struct LateProbe(Arc<OnceLock<Arc<dyn AccountProbe>>>);

impl LateProbe {
    /// The bound probe; reading it unbound is an error that says so, never an absent check.
    #[allow(clippy::result_large_err, reason = "preserve the canonical media AdapterError payload and existing caller/error contract without API boxing")]
    pub fn bound(&self) -> Result<&Arc<dyn AccountProbe>, AdapterError> {
        self.0.get().ok_or_else(|| AdapterError::plain(PROBE_UNBOUND))
    }

    /// Binds the probe once; a second bind is refused.
    pub fn bind(&self, probe: Arc<dyn AccountProbe>) -> Result<(), Arc<dyn AccountProbe>> {
        self.0.set(probe)
    }
}
/// The default account's credential file of a provider (`AccountStore::credential_file(provider, "default")`).
pub type DefaultFile = Arc<dyn Fn(&str) -> Result<CredentialFile, String> + Send + Sync>;

pub struct ProviderLayer {
    pub http: Arc<dyn HttpSend>,
    pub post: Arc<dyn JsonPost>,
    /// A bound account's file is opened on these lanes.
    pub io: CredentialIo,
    pub default_file: DefaultFile,
    pub versions: Arc<ClientVersions>,
    pub registry: Arc<ProviderRegistry>,
    pub now: Clock,
    /// What the Codex image adapter presents (see `CodexProviderSession::for_account`).
    pub codex: CodexClient,
    /// laneAuthenticated, attached once the probe that holds this layer has been built.
    probe: LateProbe,
    grok: Mutex<HashMap<PathBuf, Arc<GrokCredential>>>,
}

impl ProviderLayer {
    #[allow(clippy::too_many_arguments, reason = "preserve the established public provider-layer constructor and independent injected capabilities")]
    pub fn new(
        http: Arc<dyn HttpSend>,
        post: Arc<dyn JsonPost>,
        io: CredentialIo,
        default_file: DefaultFile,
        versions: Arc<ClientVersions>,
        registry: Arc<ProviderRegistry>,
        now: Clock,
        codex: CodexClient,
    ) -> Self {
        Self { http, post, io, default_file, versions, registry, now, codex, probe: LateProbe::default(), grok: Mutex::default() }
    }

    /// The media lanes' credential probe, which is built over this layer (ProbeParts.provider_auth):
    /// attached once after it, so `CodexProviderSession::for_account` can ask it whether a login exists.
    pub fn attach_probe(&self, probe: Arc<dyn AccountProbe>) {
        let _ = self.probe.bind(probe);
    }

    /// Whether the probe has been attached: the late cell startup verifies.
    pub fn probe_attached(&self) -> bool {
        self.probe.0.get().is_some()
    }

    /// The default file of `accounts` for every provider.
    pub fn default_file_of(accounts: AccountStore) -> DefaultFile {
        Arc::new(move |provider| accounts.credential_file(provider, "default").map_err(|error| error.to_string()))
    }

    fn file(&self, provider: &str, account: Option<&Path>) -> Result<CredentialFile, FetchError> {
        match account {
            Some(path) => Ok(CredentialFile::new(path.to_path_buf(), self.io)),
            None => (self.default_file)(provider).map_err(plain),
        }
    }

    /// One instance per credential file, so the in-process refresh gate is shared by every caller.
    fn grok_credential(&self, account: Option<&Path>) -> Result<Arc<GrokCredential>, FetchError> {
        let file = self.file("grok-oauth", account)?;
        let mut held = self.grok.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Arc::clone(held.entry(file.path().to_path_buf()).or_insert_with(|| Arc::new(GrokCredential::new(Arc::clone(&self.http), file)))))
    }

    /// `resolveXaiAuth('grok-oauth')`: the bearer rotates on every refresh, so the account id
    /// (`user_id`) is what identifies the credential.
    async fn grok(&self, account: Option<&Path>) -> Result<Auth, FetchError> {
        let credential = self.grok_credential(account)?;
        let header = credential.header().await.map_err(from_provider)?;
        let token = header.and_then(|(_, value)| value.strip_prefix("Bearer ").map(str::to_owned)).unwrap_or_default();
        Ok(Auth { token, base_url: XAI_BASE_URL.to_owned(), project_id: None, account_id: Some(credential.user_id().unwrap_or_default()) })
    }

    /// `provider.listModels()` of the ChatGPT-subscription provider. Like Node's, a failed fetch is
    /// the empty list (the caller turns that into `Codex catalog unavailable`), never an error.
    async fn codex_rows(&self) -> Value {
        let adapter = self.registry.get("openai-oauth").await;
        let records = match adapter.as_ref().and_then(|adapter| adapter.models()) {
            Some(listing) => listing.list_models().await.unwrap_or_default(),
            None => Vec::new(),
        };
        Value::Array(records.iter().map(codex_row).collect())
    }
}

/// A Codex row as `_normalizeCodexModel` returns it, with the keys the media catalog reads: `id`, `name`,
/// `display`, and the catalog's own statements about the image tool (`supportsImageGeneration` when
/// boolean, `supportedTools` as bare type names from strings or `{ type }` records), which the record
/// keeps in the catalog row it holds verbatim.
pub fn codex_row(record: &ModelRecord) -> Value {
    let mut row = Map::new();
    row.insert("id".to_owned(), json!(record.id));
    if let Some(name) = &record.name {
        row.insert("name".to_owned(), json!(name));
    }
    if let Some(display) = &record.display_name {
        row.insert("display".to_owned(), json!(display));
    }
    if let Some(raw) = &record.raw {
        if let Some(flag) = raw.get("supports_image_generation").and_then(Value::as_bool) {
            row.insert("supportsImageGeneration".to_owned(), json!(flag));
        }
        if let Some(tools) = raw.get("supported_tools").and_then(Value::as_array) {
            let names: Vec<&str> =
                tools.iter().filter_map(|tool| tool.as_str().or_else(|| tool.get("type").and_then(Value::as_str))).filter(|name| !name.is_empty()).collect();
            row.insert("supportedTools".to_owned(), json!(names));
        }
    }
    Value::Object(row)
}

fn plain(message: impl Into<String>) -> FetchError {
    FetchError { message: message.into(), code: None, status: None, timed_out: false }
}

/// A provider's refusal as the `Error` Node's token store threw.
fn from_provider(mut error: ProviderError) -> FetchError {
    FetchError { message: std::mem::take(&mut error.message), code: error.code.take(), status: error.status, timed_out: false }
}

#[async_trait]
impl ProviderAuth for ProviderLayer {
    async fn oauth(&self, lane: &str, account: Option<&Path>) -> Result<Auth, FetchError> {
        match lane {
            "grok-oauth" => self.grok(account).await,
            other => Err(plain(format!("{other} has no OAuth token store"))),
        }
    }

    async fn provider_rows(&self, lane: &str, _auth: &Auth) -> Result<Value, FetchError> {
        match lane {
            "openai-oauth" => Ok(self.codex_rows().await),
            other => Err(plain(format!("{other} has no provider catalog"))),
        }
    }
}

/// The client identity the Codex image adapter presents: the chat provider's own CodexIdentity
/// values (read per request) and the random request id.
#[derive(Clone)]
pub struct CodexClient {
    pub user_agent: Live,
    pub version: Live,
    /// EASYHUB_CODEX_ORIGINATOR, else codex_cli_rs (see [CodexProviderSession::originator_of]).
    pub originator: Live,
    /// Node's `randomBytes(16).toString('hex')`.
    pub random_hex: Arc<dyn Fn() -> String + Send + Sync>,
}

/// Node's text when no ChatGPT login is usable (`openai-oauth.mjs` `ensureAuth`).
pub const CODEX_NOT_AUTHENTICATED: &str = "OpenAI OAuth not authenticated. Sign in in Providers.";

/// The ChatGPT-subscription side of the Codex image adapter.
pub struct CodexProviderSession {
    pub oauth: Arc<OpenAiOAuth>,
    pub versions: Arc<ClientVersions>,
    pub user_agent: Live,
    pub version: Live,
    /// `EASYHUB_CODEX_ORIGINATOR`, else `codex_cli_rs` (read per call, as Node does).
    pub originator: Live,
    pub post: Arc<dyn JsonPost>,
    pub random_hex: Arc<dyn Fn() -> String + Send + Sync>,
    /// Fails `auth()` with Node's text when the account holds no usable login (see `for_account`).
    pub login: Option<(LateProbe, PathBuf)>,
}

impl CodexProviderSession {
    /// The session of the account whose credential file is `file`: it logs in with that file (the
    /// chat provider's `OpenAiOAuth`, so a refresh is the chat provider's), and `auth()` answers Node's
    /// `OpenAI OAuth not authenticated. ...` when the file holds no usable login, which is how a
    /// missing default file is reported. The client identity is the layer's `CodexClient`.
    pub fn for_account(layer: &ProviderLayer, file: CredentialFile) -> Self {
        let path = file.path().to_path_buf();
        Self {
            oauth: Arc::new(OpenAiOAuth::new(file, Arc::clone(&layer.http))),
            versions: Arc::clone(&layer.versions),
            user_agent: layer.codex.user_agent.clone(),
            version: layer.codex.version.clone(),
            originator: layer.codex.originator.clone(),
            post: Arc::clone(&layer.post),
            random_hex: Arc::clone(&layer.codex.random_hex),
            login: Some((layer.probe.clone(), path)),
        }
    }

    /// `originator` as `codexOriginator()` reads it from the environment.
    pub fn originator_of(env: OriginatorEnvironment) -> Live {
        Live::new(move || env("EASYHUB_CODEX_ORIGINATOR").map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).unwrap_or_else(|| CODEX_ORIGINATOR.to_owned()))
    }
}

#[async_trait]
impl CodexSession for CodexProviderSession {
    async fn auth(&self) -> Result<CodexAuth, AdapterError> {
        if let Some((late, path)) = &self.login {
            // The probe is a late cell startup verifies; a read of an unbound one is an error, never a skipped check.
            let probe = late.bound()?;
            if !probe.authenticated("openai-oauth", Some(path)).await {
                return Err(AdapterError::plain(CODEX_NOT_AUTHENTICATED));
            }
        }
        let Credential { bearer, account_id } = self.oauth.current().await.map_err(|error| AdapterError::plain(error.into_message()))?.credential;
        Ok(CodexAuth { access_token: bearer, account_id })
    }

    async fn warm_version(&self) {
        self.versions.warm(Dialect::Codex).await;
    }

    fn user_agent(&self) -> String {
        self.user_agent.get()
    }

    fn version_header(&self) -> String {
        self.version.get()
    }

    fn originator(&self) -> String {
        self.originator.get()
    }

    fn responses_url(&self) -> String {
        CODEX_RESPONSES_URL.to_owned()
    }

    fn request_id(&self) -> String {
        (self.random_hex)()
    }

    async fn lookup_reset(&self, auth: &CodexAuth, limit_id: &str, cancel: &CancellationToken) -> Option<i64> {
        chatgpt_limit_reset_at(self.post.as_ref(), &self.user_agent.get(), auth, limit_id, cancel).await
    }
}

/// `getAgentApiKey` / `hasAgentApiKey` for the media lanes: the environment first, then the keychain,
/// over the registry's `ApiKeyStore` (so a key is read the way the chat providers read it; the
/// remote-client mode holds none). A keychain read that never ran answers "no key", as Node's
/// `catch` does: the lane probes have no error to carry it.
pub struct StoreKeys(pub ApiKeyStore);

#[async_trait]
impl AgentKeys for StoreKeys {
    async fn has(&self, provider: &str) -> bool {
        self.0.has(provider).await.unwrap_or(false)
    }

    async fn get(&self, provider: &str) -> Option<String> {
        self.0.get(provider).await.ok().flatten()
    }
}

/// The agent settings the lanes read: `readSection('agent').providers`.
pub struct ConfigSettings {
    /// `readSection('agent')` as an object (the config's `agent()`).
    pub agent: Arc<dyn Fn() -> Value + Send + Sync>,
}

impl AgentSettings for ConfigSettings {
    fn providers(&self) -> Value {
        // `readSection('agent')?.providers || {}`.
        (self.agent)().get("providers").filter(|providers| !providers.is_null()).cloned().unwrap_or_else(|| json!({}))
    }
}

/// `providerCatalogRevision()`: the registry's catalog revision, the counter the chat path bumps
/// when a provider appears, goes or finishes a catalog refresh. The media loader only compares it
/// for equality, so its text form is enough.
pub fn catalog_revision(registry: Arc<ProviderRegistry>) -> Arc<dyn Fn() -> String + Send + Sync> {
    Arc::new(move || registry.catalog_revision().to_string())
}

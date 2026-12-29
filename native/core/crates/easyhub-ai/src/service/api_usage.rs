//! The API-key providers' balance and usage lookups (`providers/api-usage.mjs`): DeepSeek's balance,
//! OpenAI's credit grants / dashboard billing / organization costs / completion usage, Anthropic's cost
//! report, Gemini's key probe and xAI's prepaid balance, with the snapshot cache file
//! (`api-usage-cache.json`, 5 minutes live, 1 hour stale).
//!
//! The requests follow redirects (Node's `fetch` default) and wait 6.5 s. A lookup the provider
//! refuses (401, 403, 404) is an "unavailable" snapshot that is not cached; any other failure is the
//! caller's error.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;

use easyhub_js::slice_utf16;
use serde_json::Map;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use tokio::sync::watch;

use super::oauth_usage::UsageError;
use super::oauth_usage::UsageHttp;
use super::oauth_usage::read_json_file;
use super::oauth_usage::update_json_atomic_if;
use super::usage_infra::MAX_USAGE_RESPONSE_BYTES;
use super::usage_infra::RetryBackoffState;
use super::usage_infra::merge_observed_windows;
use super::usage_infra::observe_usage_headers;
use super::usage_infra::parse_retry_after_ms;
use super::usage_normalize::jn;
use super::usage_normalize::num;
use super::usage_normalize::num_or;
use super::usage_normalize::round;
use crate::oauth::CredentialIo;
use crate::registry::keys::ApiKeyStore;
use crate::registry::keys::Environment;
use crate::registry::keys::SecretVault;

const CACHE_FILE: &str = "api-usage-cache.json";
const LIVE_TTL_MS: i64 = 5 * 60_000;
const STALE_TTL_MS: i64 = 60 * 60_000;
/// Billing/usage reports cover the trailing 31 days.
const USAGE_LOOKBACK_MS: i64 = 31 * 24 * 60 * 60_000;
const FETCH_TIMEOUT: Duration = Duration::from_millis(6_500);
/// `JsonMemoryCache`'s default: the file is not read again inside a second.
const MEMO_MS: i64 = 1_000;
const OPENAI_USAGE_SESSION_KEY_ACCOUNT: &str = "agent.openai.usageSessionKey";

/// A failed lookup: what Node's `fetchJson` throws (`status`, `body`) or a transport error.
#[derive(Clone, Debug)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
    pub body: Option<Value>,
    pub retry_after_ms: Option<i64>,
}

impl ApiError {
    fn plain(message: &str) -> Self {
        Self { status: None, message: message.to_owned(), body: None, retry_after_ms: None }
    }

    /// 401, 403 and 404 end a lookup as "unavailable".
    fn refused(&self) -> bool {
        matches!(self.status, Some(401 | 403 | 404))
    }
}

type Lookup = Result<Option<Value>, ApiError>;

struct InflightEntry {
    flight_id: u64,
    digest: String,
    rx: watch::Receiver<Option<Lookup>>,
    #[cfg(test)]
    joined: usize,
}

enum FlightElection<'a> {
    Leader(InflightGuard<'a>),
    Join(watch::Receiver<Option<Lookup>>),
}

#[derive(Default)]
struct MemoState {
    /// Monotonic counter incremented under the cache file lock on every committed write.
    next_seq: u64,
    /// Sequence number of the currently cached `entry`, preventing stale reads or out-of-order
    /// write continuations from overwriting a newer disk document.
    entry_seq: u64,
    entry: Option<(i64, Value)>,
}

#[derive(Default)]
struct RuntimeState {
    /// Monotonic identifier fencing [`InflightGuard`] removals and state commits against newer flights.
    next_flight_id: u64,
    /// Latest flight id started per provider; stale completions must not mutate shared state or cache.
    latest_flight_id: HashMap<String, u64>,
    /// Single-flight deduplication map: concurrent callers for the same provider and credential digest await one request.
    inflight: HashMap<String, InflightEntry>,
    /// Per-provider `retryAt` backoff state after transient / 429 failures, paired with its credential digest.
    backoff: HashMap<String, (String, RetryBackoffState)>,
    /// Last successful snapshot per provider, paired with its credential digest.
    last_successful: HashMap<String, (String, Value)>,
}

impl RuntimeState {
    fn is_latest_flight(&self, id: &str, flight_id: u64) -> bool {
        self.latest_flight_id.get(id).copied() == Some(flight_id)
    }

    fn clear_stale_backoff(&mut self, id: &str, current_digest: &str) {
        if self.backoff.get(id).is_some_and(|(saved_digest, _)| saved_digest != current_digest) {
            self.backoff.remove(id);
        }
    }

    fn record_backoff_failure(&mut self, id: &str, digest: &str, now: i64, retry_after_ms: Option<i64>) {
        let entry = self.backoff.entry(id.to_owned()).or_insert_with(|| (digest.to_owned(), RetryBackoffState::default()));
        if entry.0 != digest {
            *entry = (digest.to_owned(), RetryBackoffState::default());
        }
        entry.1.record_failure(now, retry_after_ms);
    }

    fn record_backoff_success(&mut self, id: &str, digest: &str) {
        match self.backoff.get_mut(id) {
            Some((saved_digest, state)) if saved_digest == digest => state.record_success(),
            Some(_) => {
                self.backoff.remove(id);
            }
            None => {}
        }
    }
}

struct InflightGuard<'a> {
    state: &'a Mutex<RuntimeState>,
    key: String,
    flight_id: u64,
    tx: Option<watch::Sender<Option<Lookup>>>,
}

impl InflightGuard<'_> {
    fn remove_if_current(&self) {
        let mut runtime = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if runtime.inflight.get(&self.key).is_some_and(|entry| entry.flight_id == self.flight_id) {
            runtime.inflight.remove(&self.key);
        }
    }

    fn finish(mut self, result: Lookup) -> Lookup {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(result.clone()));
        }
        self.remove_if_current();
        result
    }
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        if self.tx.is_some() {
            self.remove_if_current();
        }
    }
}

pub struct ApiUsageService {
    http: Arc<dyn UsageHttp>,
    keys: ApiKeyStore,
    vault: Arc<dyn SecretVault>,
    env: Arc<dyn Environment>,
    io: CredentialIo,
    data_dir: PathBuf,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    memo: Arc<Mutex<MemoState>>,
    runtime: Arc<Mutex<RuntimeState>>,
}

fn cache_key(provider: &str) -> String {
    easyhub_js::js_trim(provider).to_lowercase()
}

fn object(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// `uniqueValues`: trimmed, non-empty, first occurrence.
fn unique_values(values: Vec<Option<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values.into_iter().flatten() {
        let text = easyhub_js::js_trim(&value).to_owned();
        if !text.is_empty() && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// `URLSearchParams` serialization (`application/x-www-form-urlencoded`).
fn form_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(byte as char),
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `encodeURIComponent`.
fn uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn url_with(base: &str, pairs: &[(&str, String)]) -> String {
    let query: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v))).collect();
    format!("{base}?{}", query.join("&"))
}

/// `ymd`: the UTC day of a millisecond time.
fn ymd(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).map_or_else(|_| String::new(), |d| d.strftime("%Y-%m-%d").to_string())
}

fn auth_headers(key: &str, extra: Vec<(&str, &str)>) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = extra.into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    headers.push(("Authorization".to_owned(), format!("Bearer {key}")));
    headers
}

fn accept() -> Vec<(&'static str, &'static str)> {
    vec![("Accept", "application/json")]
}

fn first_present<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| value.get(*key).filter(|v| !v.is_null()))
}

/// `moneyNumber`: a dollar amount from a number, text such as "$1,234.50", or an object naming one.
fn money_number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Null => None,
        Value::Number(n) => n.as_f64().filter(|n| n.is_finite()),
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => {
            let stripped: String = text.chars().filter(|c| *c != '$' && *c != ',' && !easyhub_js::is_js_space(*c)).collect();
            num(Some(&Value::String(stripped)), None)
        }
        object @ (Value::Object(_) | Value::Array(_)) => {
            let direct = first_present(
                object,
                &[
                    "usd",
                    "dollars",
                    "amountUsd",
                    "amount_usd",
                    "availableUsd",
                    "available_usd",
                    "balanceUsd",
                    "balance_usd",
                    "amount",
                    "value",
                    "balance",
                    "available",
                    "total",
                ],
            );
            if let Some(parsed) = money_number(direct) {
                return Some(parsed);
            }
            num(first_present(object, &["cents", "amountCents", "amount_cents", "usd_cents"]), None).map(|cents| cents / 100.0)
        }
        Value::Bool(_) => None,
    }
}

/// `errorMessage`: the body's error text, else the error's own, as a string.
fn error_message(error: &ApiError) -> String {
    let body = error.body.as_ref();
    let from_body = body
        .and_then(|b| b.get("error").and_then(|e| e.get("message")).filter(|m| !m.is_null()))
        .or_else(|| body.and_then(|b| b.get("error")).filter(|e| !e.is_null()))
        .or_else(|| body.and_then(|b| b.get("message")).filter(|m| !m.is_null()));
    match from_body {
        Some(Value::String(text)) => easyhub_js::js_trim(text).to_owned(),
        Some(value @ (Value::Object(_) | Value::Array(_))) => slice_utf16(&value.to_string(), 300),
        Some(_) => String::new(),
        None => easyhub_js::js_trim(&error.message).to_owned(),
    }
}

impl ApiUsageService {
    pub fn new(
        http: Arc<dyn UsageHttp>,
        keys: ApiKeyStore,
        vault: Arc<dyn SecretVault>,
        env: Arc<dyn Environment>,
        io: CredentialIo,
        data_dir: PathBuf,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            http,
            keys,
            vault,
            env,
            io,
            data_dir,
            now,
            memo: Arc::new(Mutex::new(MemoState::default())),
            runtime: Arc::new(Mutex::new(RuntimeState::default())),
        }
    }

    fn runtime(&self) -> std::sync::MutexGuard<'_, RuntimeState> {
        self.runtime.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Passively merges rate-limit / quota response headers observed on an ordinary API call
    /// into this provider's `lastSuccessful` snapshot and `retryAt` backoff state.
    pub async fn observe_usage(&self, provider: &str, headers: &[(String, String)]) -> Option<Value> {
        let id = cache_key(provider);
        if id.is_empty() {
            return None;
        }
        let now = self.now();
        let observed = observe_usage_headers(headers, now);
        if observed.is_empty() {
            return None;
        }
        let digest = self.credential_digest(&id).await;
        let mut runtime = self.runtime();
        if let Some(retry_after_ms) = observed.retry_after_ms {
            runtime.record_backoff_failure(&id, &digest, now, Some(retry_after_ms));
        }
        if observed.quota_windows.is_empty() {
            return None;
        }
        let existing = runtime.last_successful.get(&id).filter(|(d, _)| d == &digest).map(|(_, v)| v);
        let merged = merge_observed_windows(existing, &id, &observed.quota_windows, now);
        runtime.last_successful.insert(id, (digest, merged.clone()));
        Some(merged)
    }

    /// Returns the `retryAt` epoch timestamp (ms) if `provider` is currently backing off.
    pub fn retry_at(&self, provider: &str) -> Option<i64> {
        let id = cache_key(provider);
        let now = self.now();
        self.runtime().backoff.get(&id).filter(|(_, b)| b.is_backing_off(now)).and_then(|(_, b)| b.retry_at())
    }

    fn now(&self) -> i64 {
        (self.now)()
    }

    fn cache_path(&self) -> PathBuf {
        self.data_dir.join(CACHE_FILE)
    }

    fn env_text(&self, name: &str) -> Option<String> {
        self.env.key_var(name).filter(|v| !v.is_empty())
    }

    /// `getAgentApiKey`: the environment key, else the stored one (never in the remote-client mode).
    async fn agent_key(&self, provider: &str) -> Option<String> {
        self.keys.get(provider).await.ok().flatten()
    }

    /// `getOpenAIUsageSessionKey`.
    async fn usage_session_key(&self) -> Option<String> {
        for name in [
            "OPENAI_USAGE_SESSION_KEY",
            "OPENAI_DASHBOARD_SESSION_KEY",
            "OPENAI_SESSION_KEY",
            "EASYHUB_OPENAI_USAGE_SESSION_KEY",
            "EASYHUB_AGENT_OPENAI_USAGESESSIONKEY",
        ] {
            if let Some(value) = self.env_text(name) {
                return Some(value);
            }
        }
        let stored = self.vault.get(OPENAI_USAGE_SESSION_KEY_ACCOUNT).await.ok().flatten().filter(|v| !v.is_empty());
        crate::oauth::carried::keep(
            &crate::registry::keys::keychain_source(&self.vault.identity(), OPENAI_USAGE_SESSION_KEY_ACCOUNT),
            &stored.as_deref().into_iter().collect::<Vec<_>>(),
        );
        stored
    }

    // the cache file

    /// `diskJsonCache.read`: the file, not read again inside a second.
    async fn read_cache_file(&self) -> Option<Value> {
        let now = self.now();
        let seq_before = {
            let memo = self.memo.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, value)) = &memo.entry
                && now - at < MEMO_MS
            {
                return Some(value.clone());
            }
            memo.next_seq
        };
        let path = self.cache_path();
        let value = self.io.read_job(move |lane| Ok(read_json_file(lane, &path))).await.ok().flatten()?;
        let mut memo = self.memo.lock().unwrap_or_else(PoisonError::into_inner);
        if memo.next_seq == seq_before {
            memo.entry_seq = seq_before;
            memo.entry = Some((now, value.clone()));
        }
        Some(value)
    }

    fn fresh_snapshot(&self, snapshot: Option<&Value>, ttl_ms: i64) -> Option<Value> {
        let snapshot = snapshot?;
        let cached_at = num_or(snapshot.get("cachedAt"), 0.0);
        if cached_at == 0.0 || (self.now() as f64) - cached_at > ttl_ms as f64 {
            return None;
        }
        let truthy = |key: &str| snapshot.get(key).is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
        (truthy("balance") || snapshot.get("quotaWindows").is_some_and(Value::is_array) || truthy("tokenUsage") || truthy("unavailable"))
            .then(|| snapshot.clone())
    }

    /// A digest of every credential the lookup of `id` is made with: a reading belongs to the keys it was measured under.
    async fn credential_digest(&self, id: &str) -> String {
        let parts: Vec<Option<String>> = match id {
            "deepseek" | "gemini" | "openrouter" => vec![self.agent_key(id).await],
            "stepfun" => vec![self.agent_key(id).await, self.env.var("STEPFUN_BASE_URL"), self.env.var("STEPFUN_REGION"), self.env.var("STEPFUN_ENDPOINT")],
            "openai" => vec![self.agent_key(id).await, self.usage_session_key().await],
            "anthropic" => vec![
                self.env_text("ANTHROPIC_ADMIN_API_KEY"),
                self.env_text("EASYHUB_ANTHROPIC_ADMIN_API_KEY"),
                self.env_text("ANTHROPIC_ADMIN_KEY"),
                self.agent_key(id).await,
            ],
            "xai" => vec![self.env_text("XAI_MANAGEMENT_API_KEY"), self.env.var("XAI_TEAM_ID"), self.agent_key(id).await],
            _ => Vec::new(),
        };
        let mut hash = Sha256::new();
        for part in parts {
            hash.update(part.unwrap_or_default().as_bytes());
            hash.update([0]);
        }
        hash.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
    }

    /// `readCachedApiUsageSnapshot`: only a reading measured under the keys in use now.
    pub async fn cached(&self, provider: &str, allow_stale: bool) -> Option<Value> {
        let id = cache_key(provider);
        let raw = self.read_cache_file().await?;
        let measured_under = raw.get("keys").and_then(|k| k.get(&id)).and_then(Value::as_str)?;
        let current_digest = self.credential_digest(&id).await;
        self.runtime().clear_stale_backoff(&id, &current_digest);
        if measured_under != current_digest {
            return None;
        }
        self.fresh_snapshot(raw.get("snapshots").and_then(|s| s.get(&id)), if allow_stale { STALE_TTL_MS } else { LIVE_TTL_MS })
    }

    /// `writeCachedApiUsageSnapshot`: the read-modify-write under the file's lock; best effort. `digest` is of the keys the
    /// lookup was made under, and `flight_id` fences the write against newer flights inside the file lock.
    async fn write_cache(&self, provider: &str, snapshot: &Value, digest: String, flight_id: u64) {
        let (key, snapshot, now) = (cache_key(provider), snapshot.clone(), self.now());
        let path = self.cache_path();
        let written: Arc<Mutex<Option<(u64, Value)>>> = Arc::default();
        let sink = written.clone();
        let runtime = self.runtime.clone();
        let memo = self.memo.clone();
        let result = self
            .io
            .write_job(move |lane| {
                update_json_atomic_if(lane, &path, |current| {
                    let still_current = runtime.lock().unwrap_or_else(PoisonError::into_inner).is_latest_flight(&key, flight_id);
                    if !still_current {
                        return None;
                    }
                    let seq = {
                        let mut memo = memo.lock().unwrap_or_else(PoisonError::into_inner);
                        memo.next_seq = memo.next_seq.saturating_add(1);
                        memo.next_seq
                    };
                    let mut snapshots = current.as_ref().and_then(|c| c.get("snapshots")).and_then(Value::as_object).cloned().unwrap_or_default();
                    let mut keys = current.as_ref().and_then(|c| c.get("keys")).and_then(Value::as_object).cloned().unwrap_or_default();
                    keys.insert(key.clone(), Value::String(digest));
                    snapshots.insert(key, snapshot);
                    let mut doc = Map::new();
                    doc.insert("version".into(), Value::from(1));
                    doc.insert("updatedAt".into(), Value::from(now));
                    doc.insert("snapshots".into(), Value::Object(snapshots));
                    doc.insert("keys".into(), Value::Object(keys));
                    let doc = Value::Object(doc);
                    *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some((seq, doc.clone()));
                    Some(doc)
                })
            })
            .await;
        if result.is_ok()
            && let Some((seq, next)) = written.lock().unwrap_or_else(PoisonError::into_inner).take()
        {
            let mut memo = self.memo.lock().unwrap_or_else(PoisonError::into_inner);
            if seq > memo.entry_seq {
                memo.entry_seq = seq;
                memo.entry = Some((now, next));
            }
        }
    }

    // one request

    /// `fetchJson`: the parsed body (null when empty or not JSON); a non-2xx answer is an error
    /// carrying its status, parsed body, and optional `Retry-After` delay.
    async fn fetch_json(&self, url: &str, headers: Vec<(String, String)>) -> Result<Value, ApiError> {
        // The deadline is an `AbortController`; the transport's `Surface::FetchAborted` words its abort.
        let reply = self.http.get(url, &headers, FETCH_TIMEOUT).await.map_err(|UsageError { message, retry_after_ms, .. }| ApiError {
            status: None,
            message,
            body: None,
            retry_after_ms,
        })?;
        if reply.body.len() > MAX_USAGE_RESPONSE_BYTES {
            return Err(ApiError {
                status: Some(reply.status),
                message: format!("usage response exceeded {MAX_USAGE_RESPONSE_BYTES} bytes"),
                body: None,
                retry_after_ms: None,
            });
        }
        let retry_after_ms = parse_retry_after_ms(&reply.headers, self.now());
        let data = if reply.body.is_empty() { Value::Null } else { serde_json::from_str(&reply.body).unwrap_or(Value::Null) };
        if !(200..300).contains(&reply.status) {
            return Err(ApiError { status: Some(reply.status), message: format!("usage fetch failed ({})", reply.status), body: Some(data), retry_after_ms });
        }
        Ok(data)
    }

    fn unavailable(&self, provider: &str, error: &ApiError) -> Value {
        object(vec![
            ("provider", provider.into()),
            ("source", "provider-api-unavailable".into()),
            ("unavailable", object(vec![("status", error.status.map_or(Value::Null, Value::from)), ("message", error_message(error).into())])),
            ("cachedAt", self.now().into()),
        ])
    }

    fn unavailable_message(&self, provider: &str, message: &str) -> Value {
        self.unavailable(provider, &ApiError::plain(message))
    }

    // StepFun (Step Plan usage metering, global & China endpoints)

    fn stepfun_origin(&self) -> String {
        if let Some(raw) = self.env.var("STEPFUN_BASE_URL").map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
            && let Ok(parsed) = url::Url::parse(&raw)
            && let Some(host) = parsed.host_str()
        {
            let port = parsed.port().map_or_else(String::new, |p| format!(":{p}"));
            return format!("{}://{host}{port}", parsed.scheme());
        }
        let region = self.env.var("STEPFUN_REGION").or_else(|| self.env.var("STEPFUN_ENDPOINT"));
        if region.as_deref().map(str::trim).is_some_and(|r| r.eq_ignore_ascii_case("cn") || r.eq_ignore_ascii_case("china")) {
            "https://api.stepfun.com".to_owned()
        } else {
            "https://api.stepfun.ai".to_owned()
        }
    }

    fn parse_stepfun_window(row: &Value, default_label: &str) -> Option<Value> {
        let obj = row.as_object()?;
        let label = first_present(row, &["label", "window", "name", "period", "meter"])
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_label);
        let used = num(first_present(row, &["used", "used_tokens", "usedTokens", "used_requests", "usedRequests", "consumed"]), None);
        let limit = num(first_present(row, &["limit", "total", "quota", "max", "max_tokens", "maxTokens", "max_requests"]), None);
        let remaining = num(first_present(row, &["remaining", "available"]), None);
        let direct_pct = num(first_present(row, &["used_pct", "usedPct", "usedPercent", "used_percent", "utilization"]), None);
        let used_pct =
            direct_pct.map(|p| if p > 0.0 && p <= 1.0 && obj.contains_key("utilization") { p * 100.0 } else { p }).or_else(|| match (used, limit) {
                (Some(u), Some(l)) if l > 0.0 => Some((u / l) * 100.0),
                _ => match (remaining, limit) {
                    (Some(r), Some(l)) if l > 0.0 => Some(((l - r) / l) * 100.0),
                    _ => None,
                },
            })?;
        let clamped = used_pct.clamp(0.0, 100.0);
        let reset_at = num(first_present(row, &["reset_at", "resetAt", "resets_at", "resetsAt", "expires_at", "expiresAt"]), None)
            .filter(|v| *v > 0.0)
            .map(|v| if v < 10_000_000_000.0 { v * 1000.0 } else { v });
        let mut fields =
            vec![("label", Value::from(label)), ("usedPercent", jn(round(clamped, 2))), ("remainingPercent", jn(round((100.0 - clamped).max(0.0), 2)))];
        if let Some(u) = used {
            fields.push(("used", jn(round(u, 4))));
        }
        if let Some(l) = limit {
            fields.push(("limit", jn(round(l, 4))));
        }
        if let Some(r) = remaining.or_else(|| match (used, limit) {
            (Some(u), Some(l)) => Some((l - u).max(0.0)),
            _ => None,
        }) {
            fields.push(("remaining", jn(round(r, 4))));
        }
        if let Some(reset) = reset_at {
            fields.push(("resetAt", jn(reset)));
        }
        Some(object(fields))
    }

    async fn stepfun(&self) -> Lookup {
        let Some(key) = self.agent_key("stepfun").await else { return Ok(None) };
        let origin = self.stepfun_origin();
        let url = format!("{origin}/step_plan/v1/usage");
        let data = self.fetch_json(&url, auth_headers(&key, accept())).await?;
        let root = data.get("data").filter(|v| v.is_object()).unwrap_or(&data);
        let mut quota_windows: Vec<Value> = first_present(root, &["quota_windows", "quotaWindows", "windows", "limits", "plans"])
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(|row| Self::parse_stepfun_window(row, "Step Plan")).collect())
            .unwrap_or_default();
        if quota_windows.is_empty() {
            for (field, label) in
                [("five_hour", "5H"), ("fiveHour", "5H"), ("daily", "1D"), ("weekly", "7D"), ("seven_day", "7D"), ("sevenDay", "7D"), ("monthly", "30D")]
            {
                if let Some(window) = root.get(field).and_then(|row| Self::parse_stepfun_window(row, label)) {
                    quota_windows.push(window);
                }
            }
        }
        if quota_windows.is_empty()
            && let Some(single) = Self::parse_stepfun_window(root, "Step Plan")
        {
            quota_windows.push(single);
        }
        let default_currency = if origin.contains("api.stepfun.com") { "CNY" } else { "USD" };
        let currency = first_present(root, &["currency"])
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| default_currency.to_owned(), str::to_uppercase);
        let balance_val = num(first_present(root, &["balance", "remaining_balance", "remainingBalance", "available_balance", "total_balance"]), None)
            .or_else(|| root.get("balance").and_then(|b| money_number(Some(b))));
        if quota_windows.is_empty() && balance_val.is_none() {
            return Ok(None);
        }
        let mut fields =
            vec![("provider", "stepfun".into()), ("source", "stepfun-step-plan".into()), ("endpoint", Value::from(origin)), ("cachedAt", self.now().into())];
        if let Some(plan) = first_present(root, &["plan_name", "planName", "plan"]).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            fields.push(("plan", Value::from(plan)));
        }
        if !quota_windows.is_empty() {
            fields.push(("quotaWindows", Value::Array(quota_windows)));
        }
        if let Some(remaining) = balance_val {
            fields.push((
                "balance",
                object(vec![("remainingUsd", jn(round(remaining, 4))), ("currency", Value::from(currency)), ("source", "stepfun-step-plan".into())]),
            ));
        }
        Ok(Some(object(fields)))
    }

    // DeepSeek

    async fn deepseek(&self) -> Lookup {
        let Some(key) = self.agent_key("deepseek").await else { return Ok(None) };
        let data = self.fetch_json("https://api.deepseek.com/user/balance", auth_headers(&key, accept())).await?;
        let usd = data
            .get("balance_infos")
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().find(|row| row.get("currency").map_or(String::new(), easyhub_js::value_to_string).to_uppercase() == "USD"));
        let Some(remaining) = num(usd.and_then(|u| u.get("total_balance")), None) else { return Ok(None) };
        Ok(Some(object(vec![
            ("provider", "deepseek".into()),
            ("source", "deepseek-balance".into()),
            ("balance", object(vec![("remainingUsd", jn(round(remaining, 4))), ("currency", "USD".into()), ("source", "deepseek-balance".into())])),
            ("available", Value::Bool(data.get("is_available") == Some(&Value::Bool(true)))),
            ("cachedAt", self.now().into()),
        ])))
    }

    // OpenAI

    fn parse_openai_credit_grants(&self, data: &Value) -> Option<Value> {
        let remaining = num(first_present(data, &["total_available", "totalAvailable", "available"]), None)?;
        let used = num(first_present(data, &["total_used", "totalUsed"]), None);
        let limit = num(first_present(data, &["total_granted", "totalGranted"]), None);
        let grants = data.get("grants").and_then(|g| g.get("data")).and_then(Value::as_array).cloned().unwrap_or_default();
        let expiries: Vec<f64> = grants
            .iter()
            .filter_map(|grant| num(first_present(grant, &["expires_at", "expiresAt"]), None))
            .filter(|v| *v > 0.0)
            .map(|v| if v < 10_000_000_000.0 { v * 1000.0 } else { v })
            .collect();
        let next_expiry = expiries.iter().copied().reduce(f64::min);
        let round_usd = |v: Option<f64>| v.map_or(Value::Null, |v| jn(round(v, 4)));
        let mut out = vec![
            ("provider", Value::from("openai")),
            ("source", "openai-credit-grants".into()),
            ("balance", object(vec![("remainingUsd", jn(round(remaining, 4))), ("currency", "USD".into()), ("source", "openai-credit-grants".into())])),
            ("cachedAt", self.now().into()),
        ];
        if used.is_some() || limit.is_some() {
            out.push((
                "creditGrants",
                object(vec![("usedUsd", round_usd(used)), ("limitUsd", round_usd(limit)), ("nextExpiry", next_expiry.map_or(Value::Null, jn))]),
            ));
        }
        Some(object(out))
    }

    async fn openai_credit_grants(&self, api_key: Option<&str>) -> Option<Value> {
        // OpenAI does not expose an official remaining-credit endpoint; this dashboard route is optional.
        let keys = unique_values(vec![self.usage_session_key().await, api_key.map(str::to_owned)]);
        for key in keys {
            let Ok(data) = self.fetch_json("https://api.openai.com/dashboard/billing/credit_grants", auth_headers(&key, accept())).await else { continue };
            if let Some(snapshot) = self.parse_openai_credit_grants(&data) {
                return Some(snapshot);
            }
        }
        None
    }

    async fn openai_dashboard(&self, session_key: Option<&str>) -> Option<Value> {
        let session_key = session_key?;
        let headers = auth_headers(session_key, accept());
        let subscription = self.fetch_json("https://api.openai.com/dashboard/billing/subscription", headers.clone()).await.ok();
        let now = self.now();
        let url = format!("https://api.openai.com/dashboard/billing/usage?start_date={}&end_date={}", ymd(now - USAGE_LOOKBACK_MS), ymd(now));
        let usage = self.fetch_json(&url, headers).await.ok();
        let used = num(usage.as_ref().and_then(|u| first_present(u, &["total_usage", "totalUsage"])), None).map(|cents| cents / 100.0);
        let limit = num(
            subscription.as_ref().and_then(|s| {
                first_present(s, &["hard_limit_usd", "hardLimitUsd", "system_hard_limit_usd", "systemHardLimitUsd", "soft_limit_usd", "softLimitUsd"])
            }),
            None,
        );
        if used.is_none() && limit.is_none() {
            return None;
        }
        let mut balance = Map::new();
        balance.insert("source".into(), "openai-dashboard-billing".into());
        if let Some(used) = used {
            balance.insert("usedUsd".into(), jn(round(used, 4)));
        }
        if let Some(limit) = limit {
            balance.insert("limitUsd".into(), jn(round(limit, 4)));
        }
        if let (Some(used), Some(limit)) = (used, limit) {
            balance.insert("remainingUsd".into(), jn(round((limit - used).max(0.0), 4)));
        }
        Some(object(vec![
            ("provider", "openai".into()),
            ("source", "openai-dashboard-billing".into()),
            ("balance", Value::Object(balance)),
            ("cachedAt", self.now().into()),
        ]))
    }

    async fn openai_costs(&self, api_key: Option<&str>) -> Lookup {
        let Some(key) = api_key else { return Ok(None) };
        let start = (self.now() - USAGE_LOOKBACK_MS).div_euclid(1000);
        let url = url_with("https://api.openai.com/v1/organization/costs", &[("start_time", start.to_string()), ("limit", "31".into())]);
        let data = self.fetch_json(&url, auth_headers(key, accept())).await?;
        let mut used = 0.0;
        let mut seen = false;
        for bucket in data.get("data").and_then(Value::as_array).into_iter().flatten() {
            let mut total = 0.0;
            let mut bucket_seen = false;
            for item in bucket.get("results").and_then(Value::as_array).into_iter().flatten() {
                let amount = item.get("amount");
                let value = amount
                    .and_then(|a| a.get("value"))
                    .filter(|v| !v.is_null())
                    .or_else(|| amount.and_then(|a| a.get("usd")).filter(|v| !v.is_null()))
                    .or(amount);
                if let Some(amount) = num(value, None) {
                    total += amount;
                    bucket_seen = true;
                }
            }
            if bucket_seen {
                used += total;
                seen = true;
            }
        }
        if !seen {
            return Ok(None);
        }
        Ok(Some(object(vec![
            ("provider", "openai".into()),
            ("source", "openai-organization-costs".into()),
            ("balance", object(vec![("usedUsd", jn(round(used, 4))), ("source", "openai-organization-costs".into())])),
            ("cachedAt", self.now().into()),
        ])))
    }

    async fn openai_completion_usage(&self, api_key: Option<&str>) -> Lookup {
        let Some(key) = api_key else { return Ok(None) };
        let start = (self.now() - USAGE_LOOKBACK_MS).div_euclid(1000);
        let url = url_with(
            "https://api.openai.com/v1/organization/usage/completions",
            &[("start_time", start.to_string()), ("bucket_width", "1d".into()), ("limit", "31".into())],
        );
        let data = self.fetch_json(&url, auth_headers(key, accept())).await?;
        let buckets = data.get("data").and_then(Value::as_array);
        let (mut input, mut output, mut cached, mut requests) = (0.0, 0.0, 0.0, 0.0);
        for result in buckets.into_iter().flatten().flat_map(|b| b.get("results").and_then(Value::as_array).into_iter().flatten()) {
            input += num_or(result.get("input_tokens"), 0.0);
            output += num_or(result.get("output_tokens"), 0.0);
            cached += num_or(result.get("input_cached_tokens"), 0.0);
            requests += num_or(result.get("num_model_requests"), 0.0);
        }
        // A `data` array, even an empty one, is a reading.
        if buckets.is_none() {
            return Ok(None);
        }
        Ok(Some(object(vec![
            ("provider", "openai".into()),
            ("source", "openai-organization-usage-completions".into()),
            (
                "tokenUsage",
                object(vec![
                    ("inputTokens", jn(input)),
                    ("outputTokens", jn(output)),
                    ("cachedInputTokens", jn(cached)),
                    ("requests", jn(requests)),
                    ("source", "openai-organization-usage-completions".into()),
                ]),
            ),
            ("cachedAt", self.now().into()),
        ])))
    }

    async fn openai(&self) -> Lookup {
        let key = self.agent_key("openai").await;
        if let Some(credit) = self.openai_credit_grants(key.as_deref()).await {
            return Ok(Some(credit));
        }
        let session = self.usage_session_key().await;
        if let Some(dashboard) = self.openai_dashboard(session.as_deref()).await {
            return Ok(Some(dashboard));
        }
        match self.openai_costs(key.as_deref()).await {
            Ok(Some(costs)) => return Ok(Some(costs)),
            Ok(None) => {}
            Err(error) if error.refused() => {}
            Err(error) => return Err(error),
        }
        self.openai_completion_usage(key.as_deref()).await
    }

    // Anthropic

    async fn anthropic(&self) -> Lookup {
        let stored = self.agent_key("anthropic").await;
        let keys = unique_values(vec![
            self.env_text("ANTHROPIC_ADMIN_API_KEY"),
            self.env_text("EASYHUB_ANTHROPIC_ADMIN_API_KEY"),
            self.env_text("ANTHROPIC_ADMIN_KEY"),
            stored,
        ]);
        if keys.is_empty() {
            return Ok(Some(self.unavailable_message("anthropic", "Set ANTHROPIC_ADMIN_API_KEY for usage/cost report")));
        }
        let start = jiff::Timestamp::from_millisecond(self.now() - USAGE_LOOKBACK_MS)
            .map_or_else(|_| String::new(), |d| d.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
        let url = url_with(
            "https://api.anthropic.com/v1/organizations/cost_report",
            &[("starting_at", start), ("bucket_width", "1d".into()), ("limit", "31".into())],
        );
        let mut first_auth_error: Option<ApiError> = None;
        for key in &keys {
            for bearer in [true, false] {
                let mut headers = vec![("Accept".to_owned(), "application/json".to_owned()), ("anthropic-version".to_owned(), "2023-06-01".to_owned())];
                headers.push(if bearer { ("Authorization".to_owned(), format!("Bearer {key}")) } else { ("x-api-key".to_owned(), key.clone()) });
                match self.fetch_json(&url, headers).await {
                    Ok(data) => {
                        return Ok(Some(
                            self.parse_anthropic_cost_report(&data)
                                .unwrap_or_else(|| self.unavailable_message("anthropic", "Anthropic cost report returned no usage data")),
                        ));
                    }
                    Err(error) if error.refused() => {
                        first_auth_error.get_or_insert(error);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        let error = first_auth_error.unwrap_or_else(|| ApiError::plain("Anthropic Admin API usage/cost auth failed"));
        Ok(Some(self.unavailable("anthropic", &error)))
    }

    fn parse_anthropic_cost_report(&self, data: &Value) -> Option<Value> {
        let buckets = data.get("data").and_then(Value::as_array)?;
        let mut used = 0.0;
        for item in buckets.iter().flat_map(|b| b.get("results").and_then(Value::as_array).into_iter().flatten()) {
            let currency = item.get("currency").filter(|c| !c.is_null()).map_or_else(|| "USD".to_owned(), easyhub_js::value_to_string).to_uppercase();
            if !currency.is_empty() && currency != "USD" {
                continue;
            }
            if let Some(cents) = num(item.get("amount"), None) {
                used += cents / 100.0;
            }
        }
        // A `data` array, even an empty one, is a reading.
        Some(object(vec![
            ("provider", "anthropic".into()),
            ("source", "anthropic-cost-report".into()),
            ("balance", object(vec![("usedUsd", jn(round(used, 4))), ("source", "anthropic-cost-report".into())])),
            ("cachedAt", self.now().into()),
        ]))
    }

    // Gemini

    async fn gemini(&self) -> Lookup {
        let Some(key) = self.agent_key("gemini").await else { return Ok(None) };
        let url = format!("https://generativelanguage.googleapis.com/v1beta/models?key={}", uri_component(&key));
        Ok(Some(match self.fetch_json(&url, vec![("Accept".to_owned(), "application/json".to_owned())]).await {
            Ok(_) => self.unavailable_message("gemini", "Gemini API key valid; balance/usage is AI Studio or Cloud Billing only"),
            Err(error) => self.unavailable("gemini", &error),
        }))
    }

    // xAI

    fn parse_xai_prepaid_balance(&self, data: &Value) -> Option<Value> {
        let remaining =
            money_number(first_present(data, &["total", "availableCredits", "available_credits", "creditBalance", "credit_balance", "balance", "credits"]))?;
        Some(object(vec![
            ("provider", "xai".into()),
            ("source", "xai-management-prepaid-balance".into()),
            (
                "balance",
                object(vec![("remainingUsd", jn(round(remaining, 4))), ("currency", "USD".into()), ("source", "xai-management-prepaid-balance".into())]),
            ),
            ("cachedAt", self.now().into()),
        ]))
    }

    async fn xai(&self) -> Lookup {
        let key = self.env_text("XAI_MANAGEMENT_API_KEY");
        let team = self.env.var("XAI_TEAM_ID").filter(|v| !v.is_empty());
        let (Some(key), Some(team)) = (key, team) else {
            return Ok(Some(match self.xai_public().await {
                Some(snapshot) => snapshot,
                None => self.unavailable_message("xai", "Set XAI_MANAGEMENT_API_KEY and XAI_TEAM_ID for prepaid balance"),
            }));
        };
        let url = format!("https://management-api.x.ai/v1/billing/teams/{}/prepaid/balance", uri_component(&team));
        let data = self.fetch_json(&url, auth_headers(&key, accept())).await?;
        Ok(self.parse_xai_prepaid_balance(&data))
    }

    async fn xai_public(&self) -> Option<Value> {
        let key = self.agent_key("xai").await?;
        let mut first_error: Option<ApiError> = None;
        for url in ["https://api.x.ai/v1/usage", "https://api.x.ai/v1/rate_limits"] {
            match self.fetch_json(url, auth_headers(&key, accept())).await {
                Ok(data) => {
                    return Some(match self.parse_xai_prepaid_balance(&data) {
                        Some(Value::Object(mut parsed)) => {
                            parsed.insert("source".into(), "xai-public-usage-probe".into());
                            if let Some(Value::Object(balance)) = parsed.get_mut("balance") {
                                balance.insert("source".into(), "xai-public-usage-probe".into());
                            }
                            Value::Object(parsed)
                        }
                        _ => self.unavailable_message("xai", &format!("xAI public usage probe returned unsupported data from {url}")),
                    });
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        Some(match first_error {
            Some(error) => self.unavailable("xai", &error),
            None => self.unavailable_message("xai", "xAI public usage probes failed"),
        })
    }

    // OpenRouter (official public REST endpoints: /api/v1/key and /api/v1/credits)

    fn parse_openrouter_usage(&self, key_data: Option<&Value>, credits_data: Option<&Value>) -> Option<Value> {
        let key_obj = key_data.and_then(|v| v.get("data").filter(|d| d.is_object()).or(Some(v))).filter(|v| v.is_object());
        let credits_obj = credits_data.and_then(|v| v.get("data").filter(|d| d.is_object()).or(Some(v))).filter(|v| v.is_object());

        let total_credits = credits_obj.and_then(|c| num(first_present(c, &["total_credits", "totalCredits"]), None));
        let total_usage = credits_obj.and_then(|c| num(first_present(c, &["total_usage", "totalUsage"]), None));
        let credits_remaining = match (total_credits, total_usage) {
            (Some(total), Some(used)) => Some((total - used).max(0.0)),
            _ => None,
        };

        let key_limit = key_obj.and_then(|k| num(first_present(k, &["limit"]), None));
        let key_remaining = key_obj.and_then(|k| num(first_present(k, &["limit_remaining", "limitRemaining"]), None));
        let key_usage = key_obj.and_then(|k| num(first_present(k, &["usage"]), None));

        // Keep key-cap scope and account-credits scope coherent so remaining/used/limit are never
        // mixed across mismatched denominators (e.g. account total_credits vs per-key usage).
        let (remaining, limit, used) = if key_limit.is_some() || key_remaining.is_some() {
            let derived_remaining = key_remaining.or_else(|| key_limit.zip(key_usage).map(|(l, u)| (l - u).max(0.0)));
            (derived_remaining, key_limit, key_usage)
        } else if total_credits.is_some() || total_usage.is_some() {
            (credits_remaining, total_credits, total_usage.or(key_usage))
        } else {
            (None, None, key_usage)
        };
        if remaining.is_none() && limit.is_none() && used.is_none() {
            return None;
        }

        let mut balance = Map::new();
        if let Some(remaining) = remaining {
            balance.insert("remainingUsd".into(), jn(round(remaining, 4)));
        }
        if let Some(used) = used {
            balance.insert("usedUsd".into(), jn(round(used, 4)));
        }
        if let Some(limit) = limit {
            balance.insert("limitUsd".into(), jn(round(limit, 4)));
        }
        balance.insert("currency".into(), "USD".into());
        balance.insert("source".into(), "openrouter-api".into());

        let mut out = vec![
            ("provider", Value::from("openrouter")),
            ("source", "openrouter-api".into()),
            ("balance", Value::Object(balance)),
            ("cachedAt", self.now().into()),
        ];
        if let Some(is_free) = key_obj.and_then(|k| first_present(k, &["is_free_tier", "isFreeTier"])).and_then(Value::as_bool) {
            out.push(("isFreeTier", Value::Bool(is_free)));
        }
        Some(object(out))
    }

    async fn openrouter(&self) -> Lookup {
        let Some(key) = self.agent_key("openrouter").await else { return Ok(None) };
        let headers = auth_headers(&key, accept());
        let (key_res, credits_res) = futures::future::join(
            self.fetch_json("https://openrouter.ai/api/v1/key", headers.clone()),
            self.fetch_json("https://openrouter.ai/api/v1/credits", headers),
        )
        .await;
        let key_ok = key_res.as_ref().ok();
        let credits_ok = credits_res.as_ref().ok();
        if let Some(parsed) = self.parse_openrouter_usage(key_ok, credits_ok) {
            return Ok(Some(parsed));
        }
        // No usable reading: propagate any endpoint failure so refusals become `unavailable`
        // and transient/429 failures trigger `retryAt` backoff and `lastSuccessful` fallback.
        match (key_res, credits_res) {
            (Err(err), _) => Err(err),
            (_, Err(err)) => Err(err),
            (Ok(_), Ok(_)) => Ok(None),
        }
    }

    // the entry point

    /// `fetchApiUsageSnapshot` with single-flight deduplication, `retryAt` backoff, and `lastSuccessful` fallback.
    pub async fn fetch(&self, provider: &str, force: bool) -> Lookup {
        let id = cache_key(provider);
        // WHY: Bound leader-takeover retries if preceding single-flight leaders are repeatedly cancelled.
        const MAX_FLIGHT_RETRIES: usize = 4;

        let mut attempt = 0usize;
        let (digest, guard) = loop {
            if !force && let Some(fresh) = self.cached(&id, false).await {
                return Ok(Some(fresh));
            }
            let digest = self.credential_digest(&id).await;

            // Prune stale-credential backoff, honor active `retryAt` backoff on non-forced requests,
            // and join an already-running lookup only for the same provider and credential digest.
            let now = self.now();
            let election = {
                let mut runtime = self.runtime();
                runtime.clear_stale_backoff(&id, &digest);
                if !force && runtime.backoff.get(&id).is_some_and(|(saved_digest, b)| saved_digest == &digest && b.is_backing_off(now)) {
                    if let Some((saved_digest, snap)) = runtime.last_successful.get(&id)
                        && saved_digest == &digest
                    {
                        return Ok(Some(snap.clone()));
                    }
                    return Ok(None);
                }
                if !force
                    && attempt < MAX_FLIGHT_RETRIES
                    && let Some(entry) = runtime.inflight.get_mut(&id)
                    && entry.digest == digest
                {
                    #[cfg(test)]
                    {
                        entry.joined += 1;
                    }
                    FlightElection::Join(entry.rx.clone())
                } else {
                    runtime.next_flight_id = runtime.next_flight_id.wrapping_add(1).max(1);
                    let flight_id = runtime.next_flight_id;
                    let (tx, rx) = watch::channel(None);
                    runtime.latest_flight_id.insert(id.clone(), flight_id);
                    runtime.inflight.insert(
                        id.clone(),
                        InflightEntry {
                            flight_id,
                            digest: digest.clone(),
                            rx,
                            #[cfg(test)]
                            joined: 0,
                        },
                    );
                    FlightElection::Leader(InflightGuard { state: &self.runtime, key: id.clone(), flight_id, tx: Some(tx) })
                }
            };

            let mut rx = match election {
                FlightElection::Leader(guard) => break (digest, guard),
                FlightElection::Join(rx) => rx,
            };
            let _ = rx.wait_for(Option::is_some).await;
            if let Some(res) = rx.borrow().clone() {
                return res;
            }
            // The leader dropped before publishing a result; re-enter to elect a single new leader.
            attempt += 1;
        };

        let flight_id = guard.flight_id;
        let looked_up = match id.as_str() {
            "deepseek" => self.deepseek().await,
            "stepfun" => self.stepfun().await,
            "openai" => self.openai().await,
            "anthropic" => self.anthropic().await,
            "gemini" => self.gemini().await,
            "xai" => self.xai().await,
            "openrouter" => self.openrouter().await,
            _ => Ok(None),
        };
        let digest_matches = self.credential_digest(&id).await == digest;
        let outcome = match looked_up {
            Ok(snapshot) => {
                let should_commit = {
                    let mut runtime = self.runtime();
                    if digest_matches && runtime.is_latest_flight(&id, flight_id) {
                        runtime.clear_stale_backoff(&id, &digest);
                        if let Some(snap) = &snapshot {
                            let is_unavailable = snap.get("unavailable").is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
                            if !is_unavailable {
                                runtime.record_backoff_success(&id, &digest);
                                runtime.last_successful.insert(id.clone(), (digest.clone(), snap.clone()));
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if should_commit && let Some(snap) = &snapshot {
                    self.write_cache(&id, snap, digest, flight_id).await;
                }
                Ok(snapshot)
            }
            Err(error) if error.refused() => {
                {
                    let mut runtime = self.runtime();
                    if digest_matches && runtime.is_latest_flight(&id, flight_id) {
                        runtime.last_successful.remove(&id);
                        runtime.backoff.remove(&id);
                    }
                }
                Ok(Some(self.unavailable(&id, &error)))
            }
            Err(error) => {
                let now = self.now();
                let fallback = {
                    let mut runtime = self.runtime();
                    if digest_matches && runtime.is_latest_flight(&id, flight_id) {
                        runtime.record_backoff_failure(&id, &digest, now, error.retry_after_ms);
                    }
                    runtime.last_successful.get(&id).filter(|(d, _)| d == &digest).map(|(_, snap)| snap.clone())
                };
                match fallback {
                    Some(last_ok) => Ok(Some(last_ok)),
                    None => Err(error),
                }
            }
        };

        guard.finish(outcome)
    }
}

#[cfg(test)]
#[path = "api_usage_tests.rs"]
mod tests;

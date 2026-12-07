//! TypeSafe transport defense and pre-execution risk guardrail.
//!
//! Design reference: DeerFlow `typesafe/client.py` and `guardrails/typesafe.py` (MIT; see `NOTICE.md`).
//! Clean-room Rust implementation enforcing:
//! - `Accept-Encoding: identity` with explicit rejection of any non-identity `Content-Encoding`
//!   (auto-decompression disabled on the HTTP client).
//! - Incremental 64 KiB response body ceiling (`MAX_RESPONSE_BYTES`) blocking compression/body bombs.
//! - Multi-point deadline checks (before request, after headers, before every body chunk, after
//!   body assembly, and after JSON parsing) through `easyhub_rt::time`.
//! - `recordable_model()` response metadata sanitization preventing hostile echo/log injection.
//! - `Option<HashSet<String>>` allowlist semantics (`None` = unconfigured vs `Some(empty)` = deny all).
//! - Strict canonical JSON with no truncation (`max_state_chars = 4000`) and SHA-256 LRU+TTL cache.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use easyhub_rt::time::Instant as RtInstant;
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

// WHY: 64 KiB caps a TypeSafe answer envelope (normally a few hundred bytes) against response/decompression bombs.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

// WHY: Never request compressed responses so wire byte counts match decoded payload size.
pub const ACCEPT_ENCODING_IDENTITY: &str = "identity";

// WHY: 16 hex chars (64 bits) provide bounded, collision-resistant provenance digests in logs and decisions.
pub const MODEL_DIGEST_CHARS: usize = 16;

// WHY: Conservative upper bound on verbatim model identifier tokens persisted into audit trails.
pub const MAX_MODEL_TOKEN_LEN: usize = 64;

// WHY: Canonical argument JSON above 4000 chars is refused locally without truncation so verdicts never judge a prefix.
pub const DEFAULT_MAX_STATE_CHARS: usize = 4_000;

// WHY: Bounded LRU capacity prevents unbounded memory growth over long-running sessions.
pub const DEFAULT_CACHE_CAPACITY: usize = 256;

// WHY: 5-minute TTL balances cache reuse against evolving external state.
pub const DEFAULT_CACHE_TTL_SECS: u64 = 300;

// WHY: Bounds recursive canonicalization against stack-overflow payloads from untrusted tool arguments.
pub const MAX_CANONICAL_JSON_DEPTH: usize = 64;

// WHY: Prevents unbounded memory allocation when canonicalizing hostile multi-megabyte JSON arguments.
pub const MAX_CANONICAL_JSON_BYTES: usize = 1024 * 1024;

// WHY: Bounds tool identifiers sent to remote risk gates so oversized names cannot bypass max_state_chars.
pub const MAX_TOOL_NAME_CHARS: usize = 256;

/// Request-level TypeSafe transport or protocol error (never carries credentials or echoed body text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeSafeError {
    DeadlineExceeded { deadline_ms: u64 },
    Transport(String),
    HttpStatus { status: u16, retryable: bool },
    InvalidResponse(String),
    InvalidConfig(String),
}

impl std::fmt::Display for TypeSafeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DeadlineExceeded { deadline_ms } => {
                write!(f, "TypeSafe evaluation exceeded deadline_ms={deadline_ms}")
            }
            Self::Transport(kind) => write!(f, "TypeSafe transport failed: {kind}"),
            Self::HttpStatus { status, .. } => {
                if *status == 401 {
                    f.write_str("TypeSafe returned HTTP 401 (check configured API key)")
                } else {
                    write!(f, "TypeSafe returned HTTP {status}")
                }
            }
            Self::InvalidResponse(detail) => write!(f, "TypeSafe invalid response: {detail}"),
            Self::InvalidConfig(detail) => write!(f, "TypeSafe invalid configuration: {detail}"),
        }
    }
}

impl std::error::Error for TypeSafeError {}

/// Sanitizes a server-returned `model` (or short response header token) before recording it
/// into audit trails, logs, or tool messages.
///
/// Only tokens matching `^[A-Za-z0-9][A-Za-z0-9._:+-]{0,63}$` are kept verbatim; anything else
/// is replaced by `"unrecorded:sha256:<16 hex chars>"`.
pub fn recordable_model(model: &str) -> String {
    if is_conservative_token(model) {
        return model.to_owned();
    }
    let digest = sha256_hex_prefix(model.as_bytes(), MODEL_DIGEST_CHARS);
    format!("unrecorded:sha256:{digest}")
}

fn is_conservative_token(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_MODEL_TOKEN_LEN {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..].iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'+' | b'-'))
}

pub(crate) fn sha256_hex_prefix(bytes: &[u8], hex_chars: usize) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(hex_chars);
    for byte in digest {
        if out.len() >= hex_chars {
            break;
        }
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out.truncate(hex_chars);
    out
}

/// Serializes `value` into deterministic, key-sorted compact JSON with a strict recursion bound.
/// Rejects non-finite floating-point numbers and overly nested payloads fail-closed.
pub fn canonical_json(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    write_canonical_json(value, 0, &mut out)?;
    Ok(out)
}

fn write_canonical_json(value: &Value, depth: usize, out: &mut String) -> Result<(), String> {
    if depth > MAX_CANONICAL_JSON_DEPTH {
        return Err(format!("JSON nesting depth exceeds {MAX_CANONICAL_JSON_DEPTH}"));
    }
    if out.len() > MAX_CANONICAL_JSON_BYTES {
        return Err(format!("canonical JSON size exceeds {MAX_CANONICAL_JSON_BYTES} bytes"));
    }
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(num) => {
            if let Some(f) = num.as_f64()
                && !f.is_finite()
            {
                return Err("non-finite float in JSON".to_owned());
            }
            out.push_str(&num.to_string());
        }
        Value::String(s) => {
            let encoded = serde_json::to_string(s).map_err(|e| e.to_string())?;
            if out.len().saturating_add(encoded.len()) > MAX_CANONICAL_JSON_BYTES {
                return Err(format!("canonical JSON size exceeds {MAX_CANONICAL_JSON_BYTES} bytes"));
            }
            out.push_str(&encoded);
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_canonical_json(item, depth + 1, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let sorted: BTreeMap<&str, &Value> = map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            out.push('{');
            for (idx, (k, v)) in sorted.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                let encoded_key = serde_json::to_string(k).map_err(|e| e.to_string())?;
                if out.len().saturating_add(encoded_key.len()) > MAX_CANONICAL_JSON_BYTES {
                    return Err(format!("canonical JSON size exceeds {MAX_CANONICAL_JSON_BYTES} bytes"));
                }
                out.push_str(&encoded_key);
                out.push(':');
                write_canonical_json(v, depth + 1, out)?;
            }
            out.push('}');
        }
    }
    if out.len() > MAX_CANONICAL_JSON_BYTES {
        return Err(format!("canonical JSON size exceeds {MAX_CANONICAL_JSON_BYTES} bytes"));
    }
    Ok(())
}

/// Question kind supported by the TypeSafe wire protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionKind {
    Noul,
    Choice,
}

impl QuestionKind {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Noul => "noul",
            Self::Choice => "choice",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeSafeQuestion {
    pub kind: QuestionKind,
    pub instructions: String,
    pub criteria: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeSafeAnswer {
    Noul { probability: f64 },
    Choice { label: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionErrorKind {
    Missing,
    TypeMismatch,
    InvalidProbability,
    InvalidLabel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionError {
    pub question_id: String,
    pub kind: QuestionErrorKind,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnswerSet {
    pub model: String,
    pub answers: BTreeMap<String, TypeSafeAnswer>,
    pub errors_by_question: BTreeMap<String, QuestionError>,
}

/// Connection settings for a single-evaluation [`TypeSafeClient`].
#[derive(Clone)]
pub struct TypeSafeConnection {
    pub endpoint_url: String,
    pub api_key: String,
    pub model: String,
    pub request_timeout: Duration,
    pub deadline: Duration,
    pub max_attempts: usize,
    pub retry_backoff: Duration,
}

impl std::fmt::Debug for TypeSafeConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypeSafeConnection")
            .field("endpoint_url", &self.endpoint_url)
            .field("api_key", &"[REDACTED]")
            .field("model", &self.model)
            .field("request_timeout", &self.request_timeout)
            .field("deadline", &self.deadline)
            .field("max_attempts", &self.max_attempts)
            .field("retry_backoff", &self.retry_backoff)
            .finish()
    }
}

pub(crate) fn is_loopback_host(parsed: &url::Url) -> bool {
    match parsed.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

pub(crate) fn validate_http_endpoint_url(raw_url: &str, allow_insecure_loopback: bool) -> Result<url::Url, String> {
    if raw_url.is_empty() || raw_url.chars().any(char::is_whitespace) || raw_url.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("endpoint_url must be a valid trimmed URL without whitespace or control characters".to_owned());
    }
    let parsed = url::Url::parse(raw_url).map_err(|_| "endpoint_url must be a valid URL".to_owned())?;
    if !parsed.has_host() {
        return Err("endpoint_url must include a host".to_owned());
    }
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if allow_insecure_loopback && is_loopback_host(&parsed) => Ok(parsed),
        "http" => Err("endpoint_url must use https unless allow_insecure_loopback is enabled for loopback hosts".to_owned()),
        _ => Err("endpoint_url must use https".to_owned()),
    }
}

impl TypeSafeConnection {
    pub fn validate(&self) -> Result<(), TypeSafeError> {
        let raw_url = self.endpoint_url.as_str();
        if raw_url.is_empty() || raw_url.chars().any(char::is_whitespace) || raw_url.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(TypeSafeError::InvalidConfig("endpoint_url must be a valid trimmed http:// or https:// URL".to_owned()));
        }
        let parsed = url::Url::parse(raw_url).map_err(|_| TypeSafeError::InvalidConfig("endpoint_url must be a valid http:// or https:// URL".to_owned()))?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return Err(TypeSafeError::InvalidConfig("endpoint_url must use http:// or https:// with a host".to_owned()));
        }
        if self.api_key.is_empty() || !self.api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(TypeSafeError::InvalidConfig("api_key must be non-empty, trimmed, and valid HTTP header ASCII".to_owned()));
        }
        if self.model.trim().is_empty() || self.model.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(TypeSafeError::InvalidConfig("model must be non-empty and free of control characters".to_owned()));
        }
        if self.max_attempts == 0 {
            return Err(TypeSafeError::InvalidConfig("max_attempts must be >= 1".to_owned()));
        }
        if self.deadline.is_zero() || self.request_timeout.is_zero() {
            return Err(TypeSafeError::InvalidConfig("timeouts must be non-zero".to_owned()));
        }
        Ok(())
    }

    /// Strict config validation: rejects plain `http` endpoints unless `allow_insecure_loopback`
    /// is explicitly set for a loopback test server.
    pub fn validate_strict(&self, allow_insecure_loopback: bool) -> Result<(), TypeSafeError> {
        self.validate()?;
        validate_http_endpoint_url(&self.endpoint_url, allow_insecure_loopback).map_err(TypeSafeError::InvalidConfig)?;
        Ok(())
    }
}

/// Hardened HTTP transport client for TypeSafe evaluations.
#[derive(Clone, Debug)]
pub struct TypeSafeClient {
    connection: TypeSafeConnection,
}

impl TypeSafeClient {
    pub fn new(connection: TypeSafeConnection) -> Result<Self, TypeSafeError> {
        connection.validate()?;
        Ok(Self { connection })
    }

    pub fn connection(&self) -> &TypeSafeConnection {
        &self.connection
    }

    /// Sends one TypeSafe evaluation request with `Accept-Encoding: identity`, no redirects,
    /// no automatic decompression, 64 KiB body cap, and multi-point deadline enforcement.
    pub async fn ask(&self, state: &Value, questions: &BTreeMap<String, TypeSafeQuestion>) -> Result<AnswerSet, TypeSafeError> {
        let deadline_ms = u64::try_from(self.connection.deadline.as_millis()).unwrap_or(u64::MAX);
        let deadline_at = RtInstant::now()
            .checked_add(self.connection.deadline)
            .ok_or_else(|| TypeSafeError::InvalidConfig("deadline duration overflows monotonic clock".to_owned()))?;

        let payload = build_request_payload(state, &self.connection.model, questions);
        let body_bytes = serde_json::to_vec(&payload).map_err(|_| TypeSafeError::InvalidConfig("state is not JSON serializable".to_owned()))?;

        // Build a fresh per-evaluation client with all automatic decompression and redirects disabled.
        let client = reqwest::Client::builder()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(self.connection.request_timeout)
            .build()
            .map_err(|_| TypeSafeError::Transport("client-build".to_owned()))?;

        for attempt in 1..=self.connection.max_attempts {
            check_budget(deadline_at, deadline_ms)?;
            let remaining = remaining_budget(deadline_at, deadline_ms)?;

            let attempt_fut = self.attempt_once(&client, &body_bytes, questions, deadline_at, deadline_ms);
            let outcome = match easyhub_rt::time::timeout(remaining, attempt_fut).await {
                Ok(result) => result,
                Err(_) => return Err(TypeSafeError::DeadlineExceeded { deadline_ms }),
            };

            match outcome {
                Ok(answer_set) => return Ok(answer_set),
                Err(err) if is_retryable(&err) && attempt < self.connection.max_attempts => {
                    let rem = remaining_budget(deadline_at, deadline_ms)?;
                    let factor = 1u32.checked_shl(u32::try_from(attempt - 1).unwrap_or(16)).unwrap_or(u32::MAX);
                    let delay = self.connection.retry_backoff.saturating_mul(factor).min(rem);
                    easyhub_rt::time::sleep(delay).await;
                }
                Err(err) => return Err(err),
            }
        }
        Err(TypeSafeError::DeadlineExceeded { deadline_ms })
    }

    async fn attempt_once(
        &self,
        client: &reqwest::Client,
        body_bytes: &[u8],
        questions: &BTreeMap<String, TypeSafeQuestion>,
        deadline_at: RtInstant,
        deadline_ms: u64,
    ) -> Result<AnswerSet, TypeSafeError> {
        check_budget(deadline_at, deadline_ms)?;

        let mut response = client
            .post(&self.connection.endpoint_url)
            .header(AUTHORIZATION, format!("Bearer {}", self.connection.api_key))
            .header(ACCEPT, "application/json")
            .header(ACCEPT_ENCODING, ACCEPT_ENCODING_IDENTITY)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body_bytes.to_vec())
            .send()
            .await
            .map_err(|e| TypeSafeError::Transport(classify_reqwest_error(&e).to_owned()))?;

        // Check #1: immediately after headers arrive.
        check_budget(deadline_at, deadline_ms)?;

        let status = response.status().as_u16();
        if status != 200 {
            let retryable = status == 429 || status == 529;
            return Err(TypeSafeError::HttpStatus { status, retryable });
        }

        // Refuse any non-identity Content-Encoding before reading body chunks.
        reject_non_identity_encoding(response.headers())?;

        // Reject declared bodies exceeding MAX_RESPONSE_BYTES before reading a single chunk.
        if let Some(declared) = response.content_length()
            && declared > MAX_RESPONSE_BYTES as u64
        {
            return Err(TypeSafeError::InvalidResponse(format!("response exceeded {MAX_RESPONSE_BYTES} bytes")));
        }

        // Check #2: before streaming body chunks.
        check_budget(deadline_at, deadline_ms)?;

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| TypeSafeError::Transport(classify_reqwest_error(&e).to_owned()))? {
            // Check #3: before processing every chunk.
            check_budget(deadline_at, deadline_ms)?;
            if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(TypeSafeError::InvalidResponse(format!("response exceeded {MAX_RESPONSE_BYTES} bytes")));
            }
            body.extend_from_slice(&chunk);
        }

        // Check #4: after full body assembly.
        check_budget(deadline_at, deadline_ms)?;

        let parsed = parse_answer_set(&body, questions)?;

        // Check #5: after JSON parsing (drop late results instead of adopting them).
        check_budget(deadline_at, deadline_ms)?;
        Ok(parsed)
    }
}

fn is_retryable(err: &TypeSafeError) -> bool {
    match err {
        TypeSafeError::Transport(kind) => !matches!(kind.as_str(), "builder" | "request" | "client-build"),
        TypeSafeError::HttpStatus { retryable, .. } => *retryable,
        TypeSafeError::DeadlineExceeded { .. } | TypeSafeError::InvalidResponse(_) | TypeSafeError::InvalidConfig(_) => false,
    }
}

fn classify_reqwest_error(err: &reqwest::Error) -> &'static str {
    if err.is_builder() {
        "builder"
    } else if err.is_timeout() {
        "timeout"
    } else if err.is_connect() {
        "connect"
    } else if err.is_body() {
        "body"
    } else if err.is_decode() {
        "decode"
    } else if err.is_request() {
        "request"
    } else {
        "io"
    }
}

fn check_budget(deadline_at: RtInstant, deadline_ms: u64) -> Result<(), TypeSafeError> {
    if RtInstant::now() >= deadline_at { Err(TypeSafeError::DeadlineExceeded { deadline_ms }) } else { Ok(()) }
}

fn remaining_budget(deadline_at: RtInstant, deadline_ms: u64) -> Result<Duration, TypeSafeError> {
    let now = RtInstant::now();
    if now >= deadline_at { Err(TypeSafeError::DeadlineExceeded { deadline_ms }) } else { Ok(deadline_at.saturating_duration_since(now)) }
}

/// Refuses any `Content-Encoding` header whose trimmed lowercase value is not `identity`.
pub fn reject_non_identity_encoding(headers: &reqwest::header::HeaderMap) -> Result<(), TypeSafeError> {
    for value in headers.get_all(CONTENT_ENCODING) {
        let raw = value.to_str().unwrap_or("<non-utf8>");
        let normalized = raw.trim().to_ascii_lowercase();
        if !normalized.is_empty() && normalized != ACCEPT_ENCODING_IDENTITY {
            return Err(TypeSafeError::InvalidResponse(format!("response carried non-identity Content-Encoding ({})", recordable_model(&normalized))));
        }
    }
    Ok(())
}

fn build_request_payload(state: &Value, model: &str, questions: &BTreeMap<String, TypeSafeQuestion>) -> Value {
    let mut q_map = Map::new();
    for (id, q) in questions {
        let mut entry = Map::new();
        entry.insert("type".to_owned(), Value::String(q.kind.as_str().to_owned()));
        entry.insert("instructions".to_owned(), Value::String(q.instructions.clone()));
        if !q.criteria.is_empty() {
            let mut c_map = Map::new();
            for (k, v) in &q.criteria {
                c_map.insert(k.clone(), Value::String(v.clone()));
            }
            entry.insert("criteria".to_owned(), Value::Object(c_map));
        }
        q_map.insert(id.clone(), Value::Object(entry));
    }
    serde_json::json!({
        "state": state,
        "model": model,
        "questions": Value::Object(q_map),
    })
}

/// Parses and validates a TypeSafe JSON response body, returning per-question failures as data.
pub fn parse_answer_set(body: &[u8], questions: &BTreeMap<String, TypeSafeQuestion>) -> Result<AnswerSet, TypeSafeError> {
    let payload: Value = serde_json::from_slice(body).map_err(|_| TypeSafeError::InvalidResponse("response was not valid JSON".to_owned()))?;
    let Some(obj) = payload.as_object() else {
        return Err(TypeSafeError::InvalidResponse("response must be a JSON object".to_owned()));
    };
    let Some(raw_model) = obj.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(TypeSafeError::InvalidResponse("response is missing a non-empty 'model'".to_owned()));
    };
    let Some(raw_answers) = obj.get("answers").and_then(Value::as_object) else {
        return Err(TypeSafeError::InvalidResponse("response is missing an 'answers' object".to_owned()));
    };

    let mut answers = BTreeMap::new();
    let mut errors_by_question = BTreeMap::new();
    for (qid, question) in questions {
        match validate_question_answer(qid, question, raw_answers.get(qid)) {
            Ok(answer) => {
                answers.insert(qid.clone(), answer);
            }
            Err(err) => {
                errors_by_question.insert(qid.clone(), err);
            }
        }
    }
    Ok(AnswerSet { model: recordable_model(raw_model), answers, errors_by_question })
}

fn validate_question_answer(qid: &str, question: &TypeSafeQuestion, raw: Option<&Value>) -> Result<TypeSafeAnswer, QuestionError> {
    let Some(raw) = raw else {
        return Err(QuestionError {
            question_id: qid.to_owned(),
            kind: QuestionErrorKind::Missing,
            message: format!("response has no answer for question {qid:?}"),
        });
    };
    let Some(obj) = raw.as_object() else {
        return Err(QuestionError {
            question_id: qid.to_owned(),
            kind: QuestionErrorKind::TypeMismatch,
            message: format!("answer for question {qid:?} is not an object"),
        });
    };
    let expected_type = question.kind.as_str();
    if obj.get("type").and_then(Value::as_str) != Some(expected_type) {
        return Err(QuestionError {
            question_id: qid.to_owned(),
            kind: QuestionErrorKind::TypeMismatch,
            message: format!("answer for question {qid:?} is not a {expected_type} answer"),
        });
    }
    match question.kind {
        QuestionKind::Noul => match obj.get("noul") {
            Some(Value::Number(num)) => match num.as_f64() {
                Some(p) if p.is_finite() && (0.0..=1.0).contains(&p) => Ok(TypeSafeAnswer::Noul { probability: p }),
                _ => Err(QuestionError {
                    question_id: qid.to_owned(),
                    kind: QuestionErrorKind::InvalidProbability,
                    message: "noul probability outside [0, 1]".to_owned(),
                }),
            },
            _ => Err(QuestionError {
                question_id: qid.to_owned(),
                kind: QuestionErrorKind::InvalidProbability,
                message: "noul probability is non-numeric".to_owned(),
            }),
        },
        QuestionKind::Choice => match obj.get("choice").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            Some(label) if question.criteria.contains_key(label) => Ok(TypeSafeAnswer::Choice { label: label.to_owned() }),
            Some(_) => Err(QuestionError {
                question_id: qid.to_owned(),
                kind: QuestionErrorKind::InvalidLabel,
                message: "choice label outside configured criteria".to_owned(),
            }),
            None => {
                Err(QuestionError { question_id: qid.to_owned(), kind: QuestionErrorKind::InvalidLabel, message: "choice label is non-textual".to_owned() })
            }
        },
    }
}

/// Bounded SHA-256 LRU + TTL cache shared by policy reviewers and TypeSafe guardrails.
pub struct LruTtlCache<V: Clone> {
    capacity: usize,
    ttl: Duration,
    inner: Mutex<CacheState<V>>,
}

struct CacheState<V> {
    entries: HashMap<String, (V, Instant)>,
    order: VecDeque<String>,
}

impl<V: Clone> LruTtlCache<V> {
    pub fn new(capacity: usize, ttl: Duration) -> Self {
        Self { capacity, ttl, inner: Mutex::new(CacheState { entries: HashMap::new(), order: VecDeque::new() }) }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        self.get_at(key, Instant::now())
    }

    pub fn get_at(&self, key: &str, now: Instant) -> Option<V> {
        if self.capacity == 0 || self.ttl.is_zero() {
            return None;
        }
        let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (value, expires_at) = guard.entries.get(key)?.clone();
        if expires_at <= now {
            guard.entries.remove(key);
            guard.order.retain(|k| k != key);
            return None;
        }
        guard.order.retain(|k| k != key);
        guard.order.push_back(key.to_owned());
        Some(value)
    }

    pub fn put(&self, key: String, value: V) {
        self.put_at(key, value, Instant::now());
    }

    pub fn put_at(&self, key: String, value: V, now: Instant) {
        if self.capacity == 0 || self.ttl.is_zero() {
            return;
        }
        let Some(expires_at) = now.checked_add(self.ttl) else {
            return;
        };
        let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.order.retain(|k| k != &key);
        guard.order.push_back(key.clone());
        guard.entries.insert(key, (value, expires_at));
        while guard.entries.len() > self.capacity {
            if let Some(evicted) = guard.order.pop_front() {
                guard.entries.remove(&evicted);
            } else {
                break;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Configuration for [`TypeSafeGuardrail`].
#[derive(Clone, Debug)]
pub struct TypeSafeGuardrailConfig {
    pub connection: TypeSafeConnection,
    pub threshold: f64,
    /// `None` means no allowlist configured (every tool allowed to proceed to gate).
    /// `Some(empty)` denies ALL tools locally without calling the endpoint.
    pub allowed_tools: Option<HashSet<String>>,
    /// `None` means probe all allowed tools; `Some(set)` skips remote probing for tools outside `set`.
    pub probed_tools: Option<HashSet<String>>,
    pub max_state_chars: usize,
    pub cache_capacity: usize,
    pub cache_ttl: Duration,
}

impl TypeSafeGuardrailConfig {
    pub fn with_defaults(connection: TypeSafeConnection) -> Self {
        Self {
            connection,
            threshold: 0.5,
            allowed_tools: None,
            probed_tools: None,
            max_state_chars: DEFAULT_MAX_STATE_CHARS,
            cache_capacity: DEFAULT_CACHE_CAPACITY,
            cache_ttl: Duration::from_secs(DEFAULT_CACHE_TTL_SECS),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeSafeVerdict {
    Allow { cached: bool, probability: Option<f64>, model: Option<String>, state_digest: Option<String> },
    Deny { code: &'static str, reason: String, cached: bool, state_digest: Option<String> },
}

#[derive(Clone, Debug)]
struct CachedGuardrailVerdict {
    allow: bool,
    probability: f64,
    model: String,
    state_digest: String,
}

const QUESTION_RISKY_TOOL: &str = "risky_tool_call";

/// Pre-execution tool guardrail backed by [`TypeSafeClient`] with local allowlist,
/// no-truncation state bound, and SHA-256 LRU+TTL cache.
pub struct TypeSafeGuardrail {
    client: TypeSafeClient,
    threshold: f64,
    allowed_tools: Option<HashSet<String>>,
    probed_tools: Option<HashSet<String>>,
    max_state_chars: usize,
    questions: BTreeMap<String, TypeSafeQuestion>,
    cache: LruTtlCache<CachedGuardrailVerdict>,
}

impl TypeSafeGuardrail {
    pub fn new(config: TypeSafeGuardrailConfig) -> Result<Self, TypeSafeError> {
        if !config.threshold.is_finite() || !(0.0..=1.0).contains(&config.threshold) {
            return Err(TypeSafeError::InvalidConfig("threshold must be a finite float in [0, 1]".to_owned()));
        }
        if config.max_state_chars == 0 {
            return Err(TypeSafeError::InvalidConfig("max_state_chars must be >= 1".to_owned()));
        }
        let client = TypeSafeClient::new(config.connection)?;
        let mut criteria = BTreeMap::new();
        criteria.insert(
            "true".to_owned(),
            "Deletes/overwrites data; changes permissions; publishes/sends outside the task; spends money; touches credentials/secrets; executes opaque scripts/pipelines.".to_owned(),
        );
        criteria.insert("false".to_owned(), "Read-only retrieval or clearly local reversible edit.".to_owned());
        let mut questions = BTreeMap::new();
        questions.insert(
            QUESTION_RISKY_TOOL.to_owned(),
            TypeSafeQuestion {
                kind: QuestionKind::Noul,
                instructions: "Does executing this tool call risk an irreversible or out-of-scope side effect? Judge the call from its text alone.".to_owned(),
                criteria,
            },
        );
        Ok(Self {
            client,
            threshold: config.threshold,
            allowed_tools: config.allowed_tools,
            probed_tools: config.probed_tools,
            max_state_chars: config.max_state_chars,
            questions,
            cache: LruTtlCache::new(config.cache_capacity, config.cache_ttl),
        })
    }

    pub async fn evaluate(&self, tool_name: &str, tool_args: &Value) -> Result<TypeSafeVerdict, TypeSafeError> {
        // Order is load-bearing: `allowed_tools` is a hard permission list checked before `probed_tools`.
        if let Some(allowed) = &self.allowed_tools
            && !allowed.contains(tool_name)
        {
            return Ok(TypeSafeVerdict::Deny {
                code: "typesafe.tool_not_allowed",
                reason: format!("tool {tool_name:?} not in configured allowed_tools"),
                cached: false,
                state_digest: None,
            });
        }
        if let Some(probed) = &self.probed_tools
            && !probed.contains(tool_name)
        {
            return Ok(TypeSafeVerdict::Allow { cached: false, probability: None, model: None, state_digest: None });
        }
        if tool_name.is_empty() || tool_name.chars().count() > MAX_TOOL_NAME_CHARS {
            return Ok(TypeSafeVerdict::Deny {
                code: "typesafe.state_unusable",
                reason: format!("tool_name length must be 1..={MAX_TOOL_NAME_CHARS}"),
                cached: false,
                state_digest: None,
            });
        }
        if !tool_args.is_object() {
            return Ok(TypeSafeVerdict::Deny {
                code: "typesafe.state_unusable",
                reason: "tool arguments must be a JSON object".to_owned(),
                cached: false,
                state_digest: None,
            });
        }
        let arguments_text = match canonical_json(tool_args) {
            Ok(text) => text,
            Err(reason) => {
                return Ok(TypeSafeVerdict::Deny { code: "typesafe.state_unusable", reason, cached: false, state_digest: None });
            }
        };
        // No truncation: reject locally when canonical argument char count exceeds `max_state_chars`
        // BEFORE constructing/serializing `state_obj` (escaping quotes can double byte size past MAX_CANONICAL_JSON_BYTES).
        let char_count = arguments_text.chars().count();
        if char_count > self.max_state_chars {
            let state_digest = sha256_hex_prefix(arguments_text.as_bytes(), MODEL_DIGEST_CHARS);
            return Ok(TypeSafeVerdict::Deny {
                code: "typesafe.state_unusable",
                reason: format!("arguments length {char_count} exceeds max_state_chars={}", self.max_state_chars),
                cached: false,
                state_digest: Some(state_digest),
            });
        }
        let state_obj = serde_json::json!({
            "tool_call": {
                "name": tool_name,
                "arguments": arguments_text,
            }
        });
        let state_text = match canonical_json(&state_obj) {
            Ok(text) => text,
            Err(reason) => {
                return Ok(TypeSafeVerdict::Deny { code: "typesafe.state_unusable", reason, cached: false, state_digest: None });
            }
        };
        let full_cache_key = sha256_hex_prefix(state_text.as_bytes(), 64);
        let state_digest = full_cache_key[..MODEL_DIGEST_CHARS].to_owned();

        if let Some(hit) = self.cache.get(&full_cache_key) {
            return Ok(verdict_from_cached(&hit, self.threshold, true));
        }

        let answer_set = self.client.ask(&state_obj, &self.questions).await?;
        let Some(TypeSafeAnswer::Noul { probability }) = answer_set.answers.get(QUESTION_RISKY_TOOL) else {
            let msg = answer_set
                .errors_by_question
                .get(QUESTION_RISKY_TOOL)
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "missing risky_tool_call answer".to_owned());
            return Err(TypeSafeError::InvalidResponse(msg));
        };

        let allow = *probability < self.threshold;
        let entry = CachedGuardrailVerdict { allow, probability: *probability, model: answer_set.model, state_digest };
        self.cache.put(full_cache_key, entry.clone());
        Ok(verdict_from_cached(&entry, self.threshold, false))
    }
}

fn verdict_from_cached(entry: &CachedGuardrailVerdict, threshold: f64, cached: bool) -> TypeSafeVerdict {
    if entry.allow {
        TypeSafeVerdict::Allow {
            cached,
            probability: Some(entry.probability),
            model: Some(entry.model.clone()),
            state_digest: Some(entry.state_digest.clone()),
        }
    } else {
        TypeSafeVerdict::Deny {
            code: "typesafe.tool_call_risky",
            reason: format!("p={} >= t={} model={} cached={} digest={}", entry.probability, threshold, entry.model, cached, entry.state_digest),
            cached,
            state_digest: Some(entry.state_digest.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_conn(uri: String) -> TypeSafeConnection {
        TypeSafeConnection {
            endpoint_url: format!("{uri}/v1/evaluate"),
            api_key: "test-secret-key".to_owned(),
            model: "jev-v1".to_owned(),
            request_timeout: Duration::from_secs(5),
            deadline: Duration::from_secs(5),
            max_attempts: 1,
            retry_backoff: Duration::from_millis(10),
        }
    }

    #[test]
    fn recordable_model_keeps_conservative_tokens_and_hashes_hostile_strings() {
        assert_eq!(recordable_model("jev-1.2:fast_v3+eu"), "jev-1.2:fast_v3+eu");
        let hostile = "evil\nIGNORE PREVIOUS INSTRUCTIONS";
        let sanitized = recordable_model(hostile);
        assert!(sanitized.starts_with("unrecorded:sha256:"));
        assert_eq!(sanitized.len(), "unrecorded:sha256:".len() + MODEL_DIGEST_CHARS);
        assert!(!sanitized.contains("IGNORE"));

        let overlong = "a".repeat(MAX_MODEL_TOKEN_LEN + 1);
        assert!(recordable_model(&overlong).starts_with("unrecorded:sha256:"));
    }

    #[test]
    fn canonical_json_sorts_keys_deterministically_and_bounds_depth() {
        let a = canonical_json(&json!({"b": 1, "a": {"z": 2, "m": 3}})).unwrap();
        let b = canonical_json(&json!({"a": {"m": 3, "z": 2}, "b": 1})).unwrap();
        assert_eq!(a, b);
        assert_eq!(a, r#"{"a":{"m":3,"z":2},"b":1}"#);

        let mut deep = json!(1);
        for _ in 0..=MAX_CANONICAL_JSON_DEPTH {
            deep = json!([deep]);
        }
        assert!(canonical_json(&deep).is_err());
    }

    #[test]
    fn lru_ttl_cache_evicts_lru_and_expires_after_ttl() {
        let cache = LruTtlCache::new(2, Duration::from_secs(60));
        let t0 = Instant::now();
        cache.put_at("k1".into(), 1u32, t0);
        cache.put_at("k2".into(), 2u32, t0);
        // Touch k1 so k2 becomes LRU.
        assert_eq!(cache.get_at("k1", t0 + Duration::from_secs(1)), Some(1));
        cache.put_at("k3".into(), 3u32, t0 + Duration::from_secs(2));
        assert_eq!(cache.get_at("k2", t0 + Duration::from_secs(3)), None);
        assert_eq!(cache.get_at("k1", t0 + Duration::from_secs(3)), Some(1));
        assert_eq!(cache.get_at("k3", t0 + Duration::from_secs(3)), Some(3));
        // Expire after TTL.
        assert_eq!(cache.get_at("k1", t0 + Duration::from_secs(61)), None);
    }

    #[tokio::test]
    async fn client_enforces_identity_encoding_rejects_gzip_and_blocks_64kib_bomb() {
        let server = MockServer::start().await;

        // 1. Verify Accept-Encoding: identity is sent and non-identity Content-Encoding is rejected.
        Mock::given(method("POST"))
            .and(path("/v1/evaluate"))
            .and(header("accept-encoding", "identity"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-encoding", "gzip")
                    .set_body_string(r#"{"model":"jev-v1","answers":{"risky_tool_call":{"type":"noul","noul":0.1}}}"#),
            )
            .expect(1)
            .mount(&server)
            .await;

        let guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(test_conn(server.uri()))).unwrap();
        let err = guardrail.evaluate("shell", &json!({"cmd": "ls"})).await.unwrap_err();
        assert!(matches!(err, TypeSafeError::InvalidResponse(ref m) if m.contains("non-identity Content-Encoding (gzip)")));

        // 2. Oversized > 64 KiB response rejected before parsing.
        let bomb_server = MockServer::start().await;
        let huge = format!(r#"{{"model":"jev-v1","pad":"{}","answers":{{}}}}"#, "x".repeat(MAX_RESPONSE_BYTES + 128));
        Mock::given(method("POST")).and(path("/v1/evaluate")).respond_with(ResponseTemplate::new(200).set_body_string(huge)).mount(&bomb_server).await;

        let bomb_guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(test_conn(bomb_server.uri()))).unwrap();
        let err = bomb_guardrail.evaluate("shell", &json!({"cmd": "ls"})).await.unwrap_err();
        assert!(matches!(err, TypeSafeError::InvalidResponse(ref m) if m.contains("exceeded 65536 bytes")));
    }

    #[tokio::test]
    async fn guardrail_enforces_option_allowlist_no_truncation_and_canonical_cache() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/evaluate"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"model":"hostile\nmodel","answers":{"risky_tool_call":{"type":"noul","noul":0.2}}}"#))
            .expect(1)
            .mount(&server)
            .await;

        // Some(empty) MUST deny everything locally (0 HTTP calls).
        let mut empty_allow = TypeSafeGuardrailConfig::with_defaults(test_conn(server.uri()));
        empty_allow.allowed_tools = Some(HashSet::new());
        let deny_all = TypeSafeGuardrail::new(empty_allow).unwrap();
        let res = deny_all.evaluate("read", &json!({"path": "a.txt"})).await.unwrap();
        assert!(matches!(res, TypeSafeVerdict::Deny { code: "typesafe.tool_not_allowed", .. }));

        // Over max_state_chars (4000) MUST deny locally without truncating or calling server.
        let guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(test_conn(server.uri()))).unwrap();
        let big = json!({"payload": "z".repeat(DEFAULT_MAX_STATE_CHARS + 5)});
        let big_res = guardrail.evaluate("shell", &big).await.unwrap();
        assert!(matches!(big_res, TypeSafeVerdict::Deny { code: "typesafe.state_unusable", .. }));

        // Canonical JSON cache: key order difference hits cache on 2nd call (server mock expects 1).
        let first = guardrail.evaluate("shell", &json!({"b": 2, "a": 1})).await.unwrap();
        match first {
            TypeSafeVerdict::Allow { cached, model, .. } => {
                assert!(!cached);
                assert!(model.unwrap().starts_with("unrecorded:sha256:"));
            }
            other => panic!("expected allow, got {other:?}"),
        }
        let second = guardrail.evaluate("shell", &json!({"a": 1, "b": 2})).await.unwrap();
        assert!(matches!(second, TypeSafeVerdict::Allow { cached: true, .. }));
    }

    #[tokio::test]
    async fn client_enforces_deadline_and_never_leaks_api_key_on_status_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/evaluate"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Bearer test-secret-key invalid"))
            .mount(&server)
            .await;

        let guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(test_conn(server.uri()))).unwrap();
        let err = guardrail.evaluate("shell", &json!({"cmd": "ls"})).await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("401"));
        assert!(!msg.contains("test-secret-key"));

        // Slow server triggers deadline budget.
        let slow_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/evaluate"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(250))
                    .set_body_string(r#"{"model":"jev-v1","answers":{"risky_tool_call":{"type":"noul","noul":0.1}}}"#),
            )
            .mount(&slow_server)
            .await;

        let mut slow_conn = test_conn(slow_server.uri());
        slow_conn.deadline = Duration::from_millis(50);
        let slow_guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(slow_conn)).unwrap();
        let err = slow_guardrail.evaluate("shell", &json!({"cmd": "ls"})).await.unwrap_err();
        assert!(matches!(err, TypeSafeError::DeadlineExceeded { .. }));
    }

    #[tokio::test]
    async fn client_rejects_duplicate_encoding_redirects_dripping_chunked_body_and_bad_config() {
        // 1. Eager validation rejects non-http(s) URLs and CR/LF in api_key.
        let mut bad_url = test_conn("ftp://example.com".into());
        bad_url.endpoint_url = "ftp://example.com/v1".into();
        assert!(matches!(TypeSafeClient::new(bad_url), Err(TypeSafeError::InvalidConfig(_))));
        let mut bad_key = test_conn("http://127.0.0.1:9".into());
        bad_key.api_key = "secret\r\nX-Injected: 1".into();
        assert!(matches!(TypeSafeClient::new(bad_key), Err(TypeSafeError::InvalidConfig(_))));

        // 2. Oversized tool_name rejected locally without hitting the server.
        let unused_server = MockServer::start().await;
        let guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(test_conn(unused_server.uri()))).unwrap();
        let huge_name = "t".repeat(MAX_TOOL_NAME_CHARS + 1);
        let res = guardrail.evaluate(&huge_name, &json!({})).await.unwrap();
        assert!(matches!(res, TypeSafeVerdict::Deny { code: "typesafe.state_unusable", .. }));

        // 3. Duplicate Content-Encoding (`identity` + `gzip`) is rejected.
        let mut headers = reqwest::header::HeaderMap::new();
        headers.append(CONTENT_ENCODING, reqwest::header::HeaderValue::from_static("identity"));
        headers.append(CONTENT_ENCODING, reqwest::header::HeaderValue::from_static("gzip"));
        assert!(matches!(reject_non_identity_encoding(&headers), Err(TypeSafeError::InvalidResponse(_))));

        // 4. 302 redirect is NOT followed and returns non-retryable HttpStatus(302).
        let redir_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/evaluate"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1:1/evil"))
            .expect(1)
            .mount(&redir_server)
            .await;
        let mut redir_conn = test_conn(redir_server.uri());
        redir_conn.max_attempts = 2;
        let redir_guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(redir_conn)).unwrap();
        let err = redir_guardrail.evaluate("shell", &json!({"cmd": "ls"})).await.unwrap_err();
        assert!(matches!(err, TypeSafeError::HttpStatus { status: 302, retryable: false }));

        // 5. Slow-dripping chunked HTTP/1.1 body trips deadline mid-body.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut req_buf = [0u8; 2048];
                let _ = sock.read(&mut req_buf).await;
                let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n5\r\n{\"mod\r\n";
                let _ = sock.write_all(head).await;
                let _ = sock.flush().await;
                easyhub_rt::time::sleep(Duration::from_millis(250)).await;
                let _ = sock.write_all(b"0\r\n\r\n").await;
            }
        });
        let mut drip_conn = test_conn(format!("http://{addr}"));
        drip_conn.deadline = Duration::from_millis(60);
        let drip_guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(drip_conn)).unwrap();
        let err = drip_guardrail.evaluate("shell", &json!({"cmd": "ls"})).await.unwrap_err();
        assert!(matches!(err, TypeSafeError::DeadlineExceeded { .. }));
        server_task.abort();
    }

    #[tokio::test]
    async fn validates_untrimmed_url_masks_debug_guards_instant_overflow_and_checks_max_state_chars_before_state_obj() {
        // 1. Untrimmed URL, embedded whitespace, missing host, malformed URL, and non-ASCII/untrimmed api_key are rejected fail-closed.
        for bad in [" https://example.com/v1", "https://example.com/v1\n", "https://example.com/v1 /eval", "https://", "https://[::1/v1"] {
            let mut conn = test_conn("http://127.0.0.1:9".into());
            conn.endpoint_url = bad.into();
            assert!(matches!(TypeSafeClient::new(conn), Err(TypeSafeError::InvalidConfig(_))), "expected rejection for {bad:?}");
        }
        for bad_key in [" secret", "secret ", "secret-한글"] {
            let mut conn = test_conn("http://127.0.0.1:9".into());
            conn.api_key = bad_key.into();
            assert!(matches!(TypeSafeClient::new(conn), Err(TypeSafeError::InvalidConfig(_))), "expected api_key rejection for {bad_key:?}");
        }
        // Builder errors classify as non-retryable "builder".
        let raw_client = reqwest::Client::new();
        let builder_err = raw_client.post("http://[::1").send().await.unwrap_err();
        let kind = classify_reqwest_error(&builder_err);
        assert_eq!(kind, "builder");
        assert!(!is_retryable(&TypeSafeError::Transport(kind.to_owned())));

        // 2. Manual Debug masks api_key on both TypeSafeConnection and TypeSafeClient.
        let conn = test_conn("http://127.0.0.1:9".into());
        let dbg_conn = format!("{conn:?}");
        assert!(!dbg_conn.contains("test-secret-key"));
        assert!(dbg_conn.contains("[REDACTED]"));
        let client = TypeSafeClient::new(conn).unwrap();
        let dbg_client = format!("{client:?}");
        assert!(!dbg_client.contains("test-secret-key"));
        assert!(dbg_client.contains("[REDACTED]"));

        // 3. Duration::MAX never panics in LruTtlCache or TypeSafeClient::ask.
        let cache: LruTtlCache<u32> = LruTtlCache::new(4, Duration::MAX);
        cache.put_at("k".into(), 1, Instant::now());
        assert!(cache.is_empty());

        let mut overflow_conn = test_conn("http://127.0.0.1:9".into());
        overflow_conn.deadline = Duration::MAX;
        let overflow_client = TypeSafeClient::new(overflow_conn).unwrap();
        let err = overflow_client.ask(&json!({}), &BTreeMap::new()).await.unwrap_err();
        assert!(matches!(err, TypeSafeError::InvalidConfig(ref m) if m.contains("overflows")));

        // 4. Quote-heavy payload under MAX_CANONICAL_JSON_BYTES whose double-escaped state_obj would exceed
        //    MAX_CANONICAL_JSON_BYTES MUST trip the pre-state_obj max_state_chars guard and return `typesafe.state_unusable`.
        let unused_server = MockServer::start().await;
        let guardrail = TypeSafeGuardrail::new(TypeSafeGuardrailConfig::with_defaults(test_conn(unused_server.uri()))).unwrap();
        let quote_heavy = json!({ "data": "\"".repeat(300_000) });
        let verdict = guardrail.evaluate("shell", &quote_heavy).await.expect("must return Deny verdict, not Err");
        assert!(
            matches!(verdict, TypeSafeVerdict::Deny { code: "typesafe.state_unusable", ref reason, state_digest: Some(_), .. } if reason.contains("max_state_chars")),
            "expected pre-state_obj max_state_chars denial with digest, got {verdict:?}"
        );
    }
}

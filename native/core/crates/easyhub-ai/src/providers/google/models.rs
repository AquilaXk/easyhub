use std::cmp::Ordering;
use std::sync::LazyLock;

use easyhub_core_api::domain::keepalive::TransportKind;
use easyhub_core_api::domain::provider::DeliveryState;
use easyhub_core_api::domain::provider::ErrorKind;
use easyhub_core_api::domain::provider::ModelRecord;
use easyhub_core_api::domain::provider::ParameterOption;
use easyhub_core_api::domain::provider::ParameterValue;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::ReasoningOption;
use easyhub_core_api::domain::provider::WireRequest;
use easyhub_js::JsRegex;
use easyhub_js::locale_compare;
use serde_json::Value;

use super::serving::FLEX_MODELS;
use super::serving::PRIORITY_MODELS;

fn regex(pattern: &str) -> JsRegex {
    JsRegex::new_static(pattern, "")
}

/// An answer that is not a model list comes back the same until the endpoint or the account changes.
fn unreadable(message: impl Into<String>) -> ProviderError {
    let mut err = ProviderError::new(ErrorKind::Unknown, DeliveryState::Accepted);
    err.lasting = true;
    err.message = message.into();
    err
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

/// A count a row states; `None` for anything that is not a positive number.
fn count(value: &Value) -> Option<u64> {
    value.as_f64().filter(|n| n.is_finite() && *n > 0.0).map(|n| n.floor() as u64)
}

// Gemini API

/// One page of `GET /v1beta/models` (`fetchGeminiModelPages`); the key rides
/// in the credential header the adapter adds.
pub fn gemini_request(origin: &str, page_token: Option<&str>) -> WireRequest {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("pageSize", "1000");
    if let Some(token) = page_token {
        query.append_pair("pageToken", token);
    }
    WireRequest {
        transport: TransportKind::Http1,
        method: "GET".into(),
        url: format!("{origin}/v1beta/models?{}", query.finish()),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

pub struct GeminiPage {
    pub models: Vec<Value>,
    /// Absent or empty ends the listing.
    pub next: Option<String>,
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
pub fn gemini_page(body: &[u8]) -> Result<GeminiPage, ProviderError> {
    let data: Value = serde_json::from_slice(body).map_err(|e| unreadable(format!("gemini model listing is not JSON: {e}")))?;
    Ok(GeminiPage {
        models: data.get("models").and_then(Value::as_array).cloned().unwrap_or_default(),
        next: data.get("nextPageToken").and_then(Value::as_str).filter(|token| !token.is_empty()).map(str::to_owned),
    })
}

struct GeminiRow {
    id: String,
    display: String,
    family: &'static str,
    context_window: Value,
    output_tokens: Value,
    description: String,
    latest: bool,
}

/// Most specific family first: a flash-lite id also contains `flash`.
fn gemini_family(id: &str) -> &'static str {
    if id.contains("flash-lite") {
        "gemini-flash-lite"
    } else if id.contains("flash") {
        "gemini-flash"
    } else if id.contains("pro") {
        "gemini-pro"
    } else {
        "gemini"
    }
}

static GEMINI_VERSION: LazyLock<JsRegex> = LazyLock::new(|| regex(r"gemini-(\d+)(?:\.(\d+))?"));

/// `[major, minor]` of a Gemini id; an absent part is 0 (`Number(undefined) || 0`).
fn gemini_version(id: &str) -> Vec<f64> {
    GEMINI_VERSION.captures(id).map_or_else(Vec::new, |caps| (1..=2).map(|i| caps.get(i).and_then(|part| part.parse::<f64>().ok()).unwrap_or(0.0)).collect())
}

/// `compareVersion(a, b) > 0`.
fn newer(a: &str, b: &str) -> bool {
    let (va, vb) = (gemini_version(a), gemini_version(b));
    for i in 0..va.len().max(vb.len()) {
        let (x, y) = (va.get(i).copied().unwrap_or(0.0), vb.get(i).copied().unwrap_or(0.0));
        if x != y {
            return x > y;
        }
    }
    locale_compare(a, b) == Ordering::Greater
}

fn limit(model: &Value, key: &str) -> Value {
    model.get(key).filter(|v| truthy(Some(v))).cloned().unwrap_or(Value::Null)
}

fn text_or(model: &Value, key: &str, fallback: &str) -> String {
    model.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(fallback).to_owned()
}

impl GeminiRow {
    fn of(model: &Value) -> Option<Self> {
        let name = model.get("name").and_then(Value::as_str).unwrap_or("");
        let generates = match model.get("supportedGenerationMethods") {
            Some(Value::Array(methods)) => methods.iter().any(|m| m.as_str() == Some("generateContent")),
            _ => true,
        };
        let excluded = ["embedding", "aqa", "imagen", "robotics", "computer-use"].iter().any(|p| name.contains(p));
        if !name.contains("gemini") || !generates || excluded {
            return None;
        }
        let id = name.strip_prefix("models/").unwrap_or(name).to_owned();
        Some(Self {
            display: text_or(model, "displayName", &id),
            family: gemini_family(&id),
            context_window: limit(model, "inputTokenLimit"),
            output_tokens: limit(model, "outputTokenLimit"),
            description: text_or(model, "description", ""),
            latest: false,
            id,
        })
    }

    fn record(&self) -> ModelRecord {
        let mut record = ModelRecord::new(self.id.clone());
        record.display_name = Some(self.display.clone());
        record.family = Some(self.family.to_owned());
        record.context_window = count(&self.context_window);
        record.max_output_tokens = count(&self.output_tokens);
        record.picker.tier = Some("version".to_owned());
        record.picker.latest = self.latest;
        record.picker.description = Some(self.description.clone());
        record
    }
}

/// `fetchAndCacheGeminiModels` up to the catalog merge: filter, normalize and
/// mark the newest model of each family (`markLatest`).
pub fn gemini_records(models: &[Value]) -> Vec<ModelRecord> {
    let mut rows: Vec<GeminiRow> = models.iter().filter_map(GeminiRow::of).collect();
    let mut newest: Vec<(&'static str, usize)> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        match newest.iter_mut().find(|(family, _)| *family == row.family) {
            Some((_, best)) if newer(&row.id, &rows[*best].id) => *best = at,
            Some(_) => {}
            None => newest.push((row.family, at)),
        }
    }
    for (_, at) in newest {
        rows[at].latest = true;
    }
    rows.iter().map(GeminiRow::record).collect()
}

// Vertex AI

/// `VERTEX_MODELS` (`vertex-ai-models.mjs`): id, name, context window, Claude
/// family. The open models are the ids with a `publisher/` prefix; their
/// availability is the serving table's.
const VERTEX_MODELS: [(&str, &str, Option<u64>, Option<&str>); 52] = [
    ("gemini-4-argon", "Gemini 4 Argon", Some(1_048_576), None),
    ("gemini-4-carbon", "Gemini 4 Carbon", Some(1_048_576), None),
    ("gemini-4-argon-cyber-permissive", "Gemini 4 Argon Cyber Permissive", None, None),
    ("gemini-3.8-flash", "Gemini 3.8 Flash", Some(1_048_576), None),
    ("gemini-3.8-flash-cyber", "Gemini 3.8 Flash Cyber", None, None),
    ("gemini-3.7-flash", "Gemini 3.7 Flash", None, None),
    ("gemini-3.6-flash", "Gemini 3.6 Flash", None, None),
    ("gemini-3.5-flash", "Gemini 3.5 Flash", None, None),
    ("gemini-3.5-flash-lite", "Gemini 3.5 Flash Lite", Some(1_048_576), None),
    ("gemini-3.1-flash-lite", "Gemini 3.1 Flash Lite", None, None),
    ("gemini-3.1-pro-preview", "Gemini 3.1 Pro Preview", Some(1_048_576), None),
    ("gemini-3-flash-preview", "Gemini 3 Flash Preview", None, None),
    ("claude-opus-5-5", "Claude Opus 5.5", Some(1_000_000), Some("opus")),
    ("claude-fable-5-1", "Claude Fable 5.1", Some(1_000_000), Some("fable")),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5", Some(1_000_000), Some("sonnet")),
    ("claude-haiku-5-5", "Claude Haiku 5.5", None, Some("haiku")),
    ("claude-opus-5", "Claude Opus 5", None, Some("opus")),
    ("claude-fable-5", "Claude Fable 5", None, Some("fable")),
    ("claude-sonnet-5", "Claude Sonnet 5", None, Some("sonnet")),
    ("claude-opus-4-8", "Claude Opus 4.8", None, Some("opus")),
    ("claude-opus-4-7", "Claude Opus 4.7", None, Some("opus")),
    ("claude-opus-4-6", "Claude Opus 4.6", None, Some("opus")),
    ("claude-sonnet-4-6", "Claude Sonnet 4.6", None, Some("sonnet")),
    ("claude-opus-4-5", "Claude Opus 4.5", None, Some("opus")),
    ("claude-sonnet-4-5", "Claude Sonnet 4.5", None, Some("sonnet")),
    ("claude-haiku-4-5", "Claude Haiku 4.5", None, Some("haiku")),
    ("claude-3-7-sonnet", "Claude 3.7 Sonnet", None, Some("sonnet")),
    ("claude-3-5-sonnet-v2", "Claude 3.5 Sonnet v2", None, Some("sonnet")),
    ("claude-3-5-sonnet", "Claude 3.5 Sonnet", None, Some("sonnet")),
    ("claude-3-5-haiku", "Claude 3.5 Haiku", None, Some("haiku")),
    ("deepseek-ai/deepseek-v4.1-flash-maas", "DeepSeek V4.1 Flash", None, None),
    ("deepseek-ai/deepseek-v3.2-maas", "DeepSeek V3.2", None, None),
    ("deepseek-ai/deepseek-v3.1-maas", "DeepSeek V3.1", None, None),
    ("deepseek-ai/deepseek-r1-0528-maas", "DeepSeek R1 (0528)", None, None),
    ("qwen/qwen3-coder-480b-a35b-instruct-maas", "Qwen3 Coder", None, None),
    ("qwen/qwen3-next-80b-a3b-instruct-maas", "Qwen3-Next 80B Instruct", None, None),
    ("qwen/qwen3-next-80b-a3b-thinking-maas", "Qwen3-Next 80B Thinking", None, None),
    ("zai-org/glm-5.2-maas", "GLM 5.2", None, None),
    ("zai-org/glm-5-maas", "GLM 5", None, None),
    ("zai-org/glm-4.7-maas", "GLM 4.7", None, None),
    ("moonshotai/kimi-k2-thinking-maas", "Kimi K2 Thinking", None, None),
    ("minimaxai/minimax-m2-maas", "MiniMax M2", None, None),
    ("openai/gpt-oss-120b-maas", "gpt-oss 120B", None, None),
    ("openai/gpt-oss-20b-maas", "gpt-oss 20B", None, None),
    ("meta/llama-4-maverick-17b-128e-instruct-maas", "Llama 4 Maverick 17B-128E", None, None),
    ("meta/llama-4-scout-17b-16e-instruct-maas", "Llama 4 Scout 17B-16E", None, None),
    ("google/gemma-4-26b-a4b-it-maas", "Gemma 4 26B A4B IT", None, None),
    ("xai/grok-4.7", "Grok 4.7", None, None),
    ("xai/grok-4.6", "Grok 4.6", None, None),
    ("xai/grok-4.3", "Grok 4.3", None, None),
    ("xai/grok-4.20-reasoning", "Grok 4.20 (Reasoning)", None, None),
    ("xai/grok-4.20-non-reasoning", "Grok 4.20 (Non-reasoning)", None, None),
];

/// `geminiDocumentedThinkingLevels`: models whose ladder differs from the
/// generic wire vocabulary. On Vertex AI `streamGenerateContent` (PR #369) `gemini-4-hydrogen` answered
/// `thinkingLevel: xhigh` with HTTP 200 and `gemini-4-argon` refused it (HTTP 400 `Thinking level is unsupported:
/// THINKING_LEVEL_XHIGH`).
fn documented_levels(id: &str) -> Option<Vec<String>> {
    let bare = id.strip_prefix("models/").unwrap_or(id).to_lowercase();
    let levels: &[&str] = match bare.as_str() {
        "gemini-4-argon" | "gemini-3.8-flash" => &["low", "medium", "high"],
        "gemini-4-hydrogen" => &["low", "medium", "high", "xhigh"],
        _ => return None,
    };
    Some(levels.iter().map(|level| (*level).to_owned()).collect())
}

/// Vertex AI's ladders over its own catalog's (`.0`), listed or not: a model the documented table names takes its ladder,
/// another row of [`VERTEX_MODELS`] none, as [`vertex_record`] gives the listed row; a discovered model the catalog's.
pub struct VertexLadders(pub std::sync::Arc<dyn crate::catalog::ModelTraits>);

impl crate::catalog::ModelTraits for VertexLadders {
    fn family(&self, model: &str) -> Option<String> {
        self.0.family(model)
    }

    fn thinking(&self, model: &str) -> crate::catalog::Thinking {
        let bare = model.strip_prefix("models/").unwrap_or(model).to_lowercase();
        match documented_levels(&bare) {
            Some(levels) => crate::catalog::Thinking::Levels(levels),
            None if VERTEX_MODELS.iter().any(|(id, ..)| *id == bare) => crate::catalog::Thinking::Unspecified,
            None => self.0.thinking(model),
        }
    }
}

/// `vertexTierOption`: the service-tier parameter a listed model offers.
fn tier_option(id: &str) -> Option<ParameterOption> {
    let value = |value: &str, label: &str| ParameterValue { value: value.into(), label: label.into(), context_window: None };
    let mut options = Vec::new();
    if FLEX_MODELS.contains(&id) {
        options.push(value("flex", "Flex (50% off, slower)"));
    }
    if PRIORITY_MODELS.contains(&id) {
        options.push(value("priority", "Priority (faster, higher price)"));
    }
    if options.is_empty() {
        return None;
    }
    options.insert(0, value("standard", "Standard"));
    Some(ParameterOption { id: "serviceTier".into(), label: "Service tier".into(), kind: "enum".into(), options })
}

/// The Model Garden service endpoint; the publisher listing is not scoped to a project or location.
const PUBLISHER_ORIGIN: &str = "https://aiplatform.googleapis.com";

/// One page of `publishers.models.list` (`GET /v1beta1/publishers/{publisher}/models`). The credential header is
/// the adapter's. No `pageSize` is sent so the API uses its own default rather than a client-guessed cap.
pub fn publisher_request(publisher: &str, page_token: Option<&str>) -> WireRequest {
    let base = format!("{PUBLISHER_ORIGIN}/v1beta1/publishers/{publisher}/models");
    let url = match page_token {
        Some(token) => {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("pageToken", token);
            format!("{base}?{}", query.finish())
        }
        None => base,
    };
    WireRequest { transport: TransportKind::Http1, method: "GET".into(), url, headers: Vec::new(), body: Vec::new() }
}

/// A page's `publisherModels[]` and its `nextPageToken` (absent or empty ends the listing).
#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
pub fn publisher_page(body: &[u8]) -> Result<GeminiPage, ProviderError> {
    let data: Value = serde_json::from_slice(body).map_err(|e| unreadable(format!("vertex model listing is not JSON: {e}")))?;
    Ok(GeminiPage {
        models: data.get("publisherModels").and_then(Value::as_array).cloned().unwrap_or_default(),
        next: data.get("nextPageToken").and_then(Value::as_str).filter(|token| !token.is_empty()).map(str::to_owned),
    })
}

/// A discovered model's id: `publishers/{publisher}/models/{id}` where the id is a bare `gemini-` (publisher google) or
/// `claude-` (publisher anthropic) one, as `vertex_model` routes them. Which of them are chat models is the catalog
/// sanitizer's to say, as for every listed provider.
pub fn discovered_id<'a>(publisher: &str, model: &'a Value) -> Option<&'a str> {
    let name = model.get("name").and_then(Value::as_str)?;
    let id = name.strip_prefix("publishers/")?.strip_prefix(publisher)?.strip_prefix("/models/")?;
    let prefix = if publisher == "anthropic" { "claude-" } else { "gemini-" };
    (id.starts_with(prefix) && !id.contains('/')).then_some(id)
}

/// Vertex AI's fixed table, with the hand-written facts of each row.
pub fn vertex_table() -> Vec<ModelRecord> {
    VERTEX_MODELS.iter().map(|&(id, name, window, family)| vertex_record(id, name, window, family)).collect()
}

/// The models the publisher listings found that `table` lacks, in listing order; `found` is
/// `(publisher, publisherModels[] row)`.
pub fn vertex_discovered(found: &[(&str, Value)], table: &[ModelRecord]) -> Vec<ModelRecord> {
    let mut added: Vec<ModelRecord> = Vec::new();
    for (publisher, model) in found {
        let Some(id) = discovered_id(publisher, model) else { continue };
        if table.iter().chain(&added).any(|record| record.id == id) {
            continue;
        }
        let family = ["opus", "sonnet", "haiku", "fable"].into_iter().find(|f| *publisher == "anthropic" && id.contains(f));
        let mut record = vertex_record(id, id, None, family);
        // The catalog names it when it knows the model; the id stands in when it does not.
        record.display_name = None;
        record.name = None;
        added.push(record);
    }
    added
}

fn vertex_record(id: &str, name: &str, context_window: Option<u64>, family: Option<&str>) -> ModelRecord {
    let mut record = ModelRecord::new(id);
    record.display_name = Some(name.to_owned());
    record.name = Some(name.to_owned());
    record.family = family.map(str::to_owned);
    record.context_window = context_window;
    // The picker offers effort only from a declared ladder, and a tier only where `serving_problem` allows it; both
    // are keyed by id, so a discovered model gets them only when the tables name it.
    if let Some(levels) = documented_levels(id) {
        record.supports_reasoning = Some(true);
        record.efforts_stated = true;
        record.picker.reasoning_options = vec![ReasoningOption { kind: "effort".into(), values: levels }];
    }
    if let Some(option) = tier_option(id) {
        record.picker.model_parameter_options = vec![option];
    }
    record
}

#[cfg(test)]
mod tests;

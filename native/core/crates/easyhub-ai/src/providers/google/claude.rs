use easyhub_core_api::domain::keepalive::TransportKind;
use easyhub_core_api::domain::provider::DeliveryState;
use easyhub_core_api::domain::provider::ErrorKind;
use easyhub_core_api::domain::provider::ErrorResponse;
use easyhub_core_api::domain::provider::Exposure;
use easyhub_core_api::domain::provider::ModelRequest;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::StreamEvent;
use easyhub_core_api::domain::provider::WireDecoder;
use easyhub_core_api::domain::provider::WireRequest;
use easyhub_protocol::ProviderId;
use serde_json::Value;
use serde_json::json;

use super::maas::VertexModel;
use super::serving::claude_needs_interleaved_beta;
use super::serving::claude_pricing_model;
use crate::providers::anthropic::AnthropicDecoder;
use crate::providers::anthropic::CapsLookup;
use crate::providers::anthropic::errors::classify_response;
use crate::providers::anthropic::vertex_body;

/// `VERTEX_ANTHROPIC_VERSION`.
const VERTEX_ANTHROPIC_VERSION: &str = "vertex-2023-10-16";
const INTERLEAVED_THINKING_BETA: &str = "interleaved-thinking-2025-05-14";
/// Vertex's name of Anthropic's tool-search beta (`VERTEX_CLAUDE_BETAS`).
const TOOL_SEARCH_BETA: &str = "tool-search-tool-2025-10-19";

/// `encodeURIComponent(model)` with `@` kept, over the characters a Vertex model id may hold (`MODEL_ID`).
fn path_id(id: &str) -> String {
    id.replace(':', "%3A")
}

/// The HTTP request of a Claude send to the location base `base`.
pub fn wire(caps: &CapsLookup, request: &ModelRequest, model: &VertexModel, base: &str) -> Result<WireRequest, ProviderError> {
    let (mut body, tool_search) = vertex_body(caps, request, &model.id)?;
    body.shift_remove("model");
    body.insert("anthropic_version".into(), json!(VERTEX_ANTHROPIC_VERSION));
    // Vertex AI Claude: request summarized thinking display when adaptive thinking is active and this model has
    // not rejected thinking summaries on Vertex; if Vertex refuses it, `exchange_claude` strips `thinking.display`
    // and retries once.
    if let Some(thinking) = body.get_mut("thinking").and_then(Value::as_object_mut)
        && thinking.get("type").and_then(Value::as_str) == Some("adaptive")
        && thinking.get("display").is_none()
        && request.options.model_parameters.as_ref().and_then(|p| p.get("thinkingSummary")) != Some(&Value::Bool(false))
        && crate::claude_floors::enabled(crate::claude_floors::Feature::ProgressUpdates, "vertex-ai", &model.id)
    {
        let display = request
            .options
            .model_parameters
            .as_ref()
            .and_then(|p| p.get("thinkingDisplay"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("summarized");
        thinking.insert("display".into(), json!(display));
    }
    // `vertexClaudeBetas`: interleaved thinking only for a manual budget with tools on a model that documents it.
    let mut betas = Vec::new();
    let manual = body.get("thinking").and_then(|t| t.get("type")).and_then(Value::as_str) == Some("enabled");
    let tools = body.get("tools").and_then(Value::as_array).is_some_and(|t| !t.is_empty());
    if manual && tools && claude_needs_interleaved_beta(&model.id) {
        betas.push(INTERLEAVED_THINKING_BETA);
    }
    if tool_search {
        betas.push(TOOL_SEARCH_BETA);
    }
    if !betas.is_empty() {
        body.insert("anthropic_beta".into(), json!(betas));
    }
    let body = serde_json::to_vec(&body).map_err(|e| {
        let mut err = ProviderError::new(ErrorKind::Unknown, DeliveryState::NotSent);
        err.message = e.to_string();
        err
    })?;
    Ok(WireRequest {
        transport: TransportKind::Http1,
        method: "POST".into(),
        url: format!("{base}/publishers/anthropic/models/{}:streamRawPredict", path_id(&model.id)),
        // Node's spelling (vertex-ai.mjs:483), which undici keeps on the wire.
        headers: vec![("Content-Type".into(), "application/json".into())],
        body,
    })
}

/// Whether a Vertex AI Claude refusal specifically rejects thinking summary / `thinking.display`.
pub fn is_thinking_summary_refusal(status: u16, body: &[u8]) -> bool {
    if status != 400 {
        return false;
    }
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    text.contains("thinking.display")
        || text.contains("thinking.adaptive.display")
        || text.contains("thinking_summary")
        || text.contains("thinking summary")
        || (text.contains("thinking") && (text.contains("display") || text.contains("summarized")))
}

/// Removes `thinking.display` (and any `thinking-display-*` beta) from a Vertex AI Claude wire request.
/// Returns `None` if no thinking summary/display field was present.
pub fn strip_thinking_summary(wire: &WireRequest) -> Option<WireRequest> {
    let mut body: serde_json::Map<String, Value> = serde_json::from_slice(&wire.body).ok()?;
    let mut changed = false;
    if let Some(thinking) = body.get_mut("thinking").and_then(Value::as_object_mut)
        && thinking.shift_remove("display").is_some()
    {
        changed = true;
    }
    if let Some(betas) = body.get_mut("anthropic_beta").and_then(Value::as_array_mut) {
        let before = betas.len();
        betas.retain(|b| b.as_str().is_none_or(|s| !s.starts_with("thinking-display-")));
        if betas.len() != before {
            changed = true;
        }
        if betas.is_empty() {
            body.shift_remove("anthropic_beta");
        }
    }
    changed.then(|| WireRequest { body: serde_json::to_vec(&body).unwrap_or_else(|_| wire.body.clone()), ..wire.clone() })
}

/// A refused Claude send: Vertex's error body read as Anthropic's (`applyAnthropicErrorContract` over the body text).
pub fn classify(response: &ErrorResponse) -> ProviderError {
    let mut error = classify_response(response);
    // The route words its own refusal (vertex-ai.mjs:497): the status and the first 300 UTF-16 units of the body.
    let text = String::from_utf8_lossy(&response.body);
    error.message = format!("Vertex AI Claude streamRawPredict {}: {}", response.status.unwrap_or(0), easyhub_js::slice_utf16(&text, 300));
    error
}

/// Anthropic's decoder for the model, every turn billed as the requested publisher model at its location.
pub struct ClaudeDecoder {
    inner: AnthropicDecoder,
    pricing_model: String,
}

pub fn decoder(model: &VertexModel, location: &str, known: std::collections::HashSet<String>) -> ClaudeDecoder {
    ClaudeDecoder {
        // `buildAnthropicTurnResult(parsed, { useModel: model })`; the replay is Anthropic's (`createProviderReplay('anthropic', …)`).
        inner: AnthropicDecoder::for_model(ProviderId::from("anthropic"), &model.id).with_known_tools(known),
        pricing_model: claude_pricing_model(&model.id, location),
    }
}

impl ClaudeDecoder {
    fn map(&self, events: Vec<StreamEvent>) -> Vec<StreamEvent> {
        events
            .into_iter()
            .map(|event| match event {
                StreamEvent::Completed { stop, request_ms, .. } => StreamEvent::Completed { stop, pricing_model: Some(self.pricing_model.clone()), request_ms },
                other => other,
            })
            .collect()
    }
}

impl WireDecoder for ClaudeDecoder {
    fn feed(&mut self, unit: &[u8]) -> Result<Vec<StreamEvent>, ProviderError> {
        let events = self.inner.feed(unit)?;
        Ok(self.map(events))
    }

    fn finish(&mut self) -> Result<Vec<StreamEvent>, ProviderError> {
        let events = self.inner.finish()?;
        Ok(self.map(events))
    }

    fn terminal_seen(&self) -> bool {
        self.inner.terminal_seen()
    }

    fn exposure(&self) -> Exposure {
        self.inner.exposure()
    }
}

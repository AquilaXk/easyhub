//! The [`WireCodec`] of the Google family: pure translation between a
//! [`ModelRequest`] and the three Gemini-shaped endpoints. Credentials are
//! the adapter's; the codec writes none.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::SystemTime;

use easyhub_core_api::domain::keepalive::TransportKind;
use easyhub_core_api::domain::provider::DeliveryState;
use easyhub_core_api::domain::provider::ErrorKind;
use easyhub_core_api::domain::provider::ErrorResponse;
use easyhub_core_api::domain::provider::ModelRequest;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::WireCodec;
use easyhub_core_api::domain::provider::WireDecoder;
use easyhub_core_api::domain::provider::WireRequest;
use easyhub_protocol::ProviderId;
use serde_json::Value;

use easyhub_core_api::domain::provider::GeminiCacheState;

use super::cache::policy::cached_body;
use super::claude;
use super::decode::DecodeDialect;
use super::decode::GeminiDecoder;
use super::decode::UsageStyle;
use super::error::ErrorDialect;
use super::error::classify;
use super::error::vertex_gcloud_access;
use super::error::vertex_model_access;
use super::maas;
use super::maas::VertexModel;
use super::maas::vertex_model;
use super::request::Dialect;
use super::request::build_request;
use super::request::invalid;
use super::serving::Route;
use super::serving::Tier;
use super::serving::VertexAccount;
use super::serving::VertexPlace;
use super::serving::Wire;
use super::serving::env_location;
use super::traits::ModelTraits;
use crate::providers::anthropic::CapsLookup;
use crate::providers::leak::ToolNames;
use crate::providers::leak::body_tool_names;
use crate::providers::leak::request_tool_names;
use crate::registry::keys::Environment;

pub const GEMINI_ORIGIN: &str = "https://generativelanguage.googleapis.com";

/// Where requests go. Vertex AI is bound to the account and project it was created for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Gemini {
        origin: String,
    },
    /// The account and the location rules; each request's base (a project
    /// and location base, or the express-mode base) is chosen from them.
    Vertex {
        place: VertexPlace,
    },
}

pub struct GoogleCodec {
    target: Target,
    traits: Arc<dyn ModelTraits>,
    provider: ProviderId,
    /// The Anthropic catalog's model capabilities, for Claude on Vertex AI ([`Self::with_claude_caps`]).
    claude_caps: CapsLookup,
    /// The environment for Vertex's model-specific regions.
    env: Option<Arc<dyn Environment>>,
    /// The label a gateway engine's errors carry in place of the Gemini REST one ([`Self::with_error_label`]).
    error_label: Option<&'static str>,
}

/// `encodeURIComponent` with `@` kept: a version suffix (`claude-…@default`)
/// is a literal `@` in the path.
fn path_segment(id: &str) -> String {
    let mut out = String::new();
    for byte in id.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' | b'@' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

impl GoogleCodec {
    pub fn gemini(origin: impl Into<String>, traits: Arc<dyn ModelTraits>) -> Self {
        Self {
            target: Target::Gemini { origin: origin.into() },
            traits,
            provider: ProviderId::from("gemini"),
            claude_caps: Arc::new(|_| None),
            env: None,
            error_label: None,
        }
    }

    /// The Gemini wire of a gateway: its refusals and stream errors name the gateway's route
    /// (`OpenCode Go Gemini streamGenerateContent`, opencode-go-gemini.mjs:104).
    pub fn with_error_label(mut self, label: &'static str) -> Self {
        self.error_label = Some(label);
        self
    }

    pub fn vertex(place: VertexPlace, traits: Arc<dyn ModelTraits>) -> Self {
        Self {
            target: Target::Vertex { place },
            traits,
            provider: ProviderId::from("vertex-ai"),
            claude_caps: Arc::new(|_| None),
            env: None,
            error_label: None,
        }
    }

    /// The Anthropic catalog's capabilities, which a Claude request on Vertex AI is built from
    /// (`buildAnthropicApiRequest({ capabilityModel })`).
    pub fn with_claude_caps(mut self, caps: CapsLookup) -> Self {
        self.claude_caps = caps;
        self
    }

    /// Binds provider settings that depend on the selected request model or dialect.
    pub fn with_env(mut self, env: Arc<dyn Environment>) -> Self {
        self.env = Some(env);
        self
    }

    fn vertex_place_for<'a>(&self, place: &'a VertexPlace, route: &Route<'_>) -> Cow<'a, VertexPlace> {
        if place.account == VertexAccount::Express || place.configured.as_deref().is_some_and(|location| !location.trim().is_empty()) {
            return Cow::Borrowed(place);
        }
        let claude_id = if route.wire == Wire::Claude { route.id } else { "" };
        if let Some(region) = self.env.as_ref().and_then(|env| env_location(|name| env.var(name), claude_id)) {
            let mut place = place.clone();
            place.environment = Some(region);
            Cow::Owned(place)
        } else {
            Cow::Borrowed(place)
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn provider(&self) -> &ProviderId {
        &self.provider
    }

    /// The owner of this wire's replay envelopes: Vertex AI's Gemini turns are tagged `gemini` as the Gemini API's are
    /// (`geminiSendResult` names no other provider), so either replays the other's.
    fn replay_owner(&self) -> ProviderId {
        match self.target {
            Target::Vertex { .. } => ProviderId::from("gemini"),
            _ => self.provider.clone(),
        }
    }

    pub fn traits(&self) -> &dyn ModelTraits {
        self.traits.as_ref()
    }

    fn dialect(&self) -> Dialect {
        let base = Dialect { owner: self.replay_owner(), system_role: Some("system"), function_ids: true, omit_ignored_sampling: false };
        match self.target {
            Target::Gemini { .. } => Dialect { omit_ignored_sampling: true, ..base },
            Target::Vertex { .. } => Dialect { system_role: None, function_ids: false, ..base },
        }
    }

    /// A rejected `request`: Vertex rewrites a model-not-enabled answer, the
    /// project and location read from the base it was sent to.
    /// `global` is true when the request was resent there after a 404.
    pub fn classify_for(&self, response: &ErrorResponse, request: &ModelRequest, global: bool) -> ProviderError {
        let maas = self.maas_model(&request.model);
        let claude = self.claude_model(&request.model);
        let mut error = match (&maas, &claude) {
            (Some(_), _) => maas::classify(response),
            (_, Some(_)) => claude::classify(response),
            _ => classify(response, &self.error_dialect(), SystemTime::now()),
        };
        // `rejectedToolSchema`: a 400 that names one of the request's function declarations, which go out in the
        // request's own order.
        let declared: Vec<Option<String>> = request.tools.iter().map(|tool| Some(tool.name.clone())).collect();
        crate::providers::rejections::mark_tool_schema(&mut error, &response.body, &declared);
        let vertex = match maas.or(claude) {
            Some(model) => Some(model),
            None => self.model_id(&request.model).ok().map(|id| VertexModel { publisher: "google".into(), id: id.to_owned(), wire: Wire::Gemini }),
        };
        if let (Target::Vertex { place }, Some(model)) = (&self.target, vertex) {
            let tier = Tier::requested(request.options.model_parameters.as_ref());
            let route = model.route();
            let chosen = if global { Ok("global".to_owned()) } else { self.vertex_place_for(place, &route).choose(&route, tier) };
            if let Ok(location) = chosen {
                let project = place.project_id().unwrap_or("(unknown project)");
                vertex_model_access(&mut error, response, &model.publisher, &model.id, project, &location);
            }
        }
        if let Target::Vertex { place } = &self.target
            && let Some(principal) = &place.gcloud_principal
        {
            let project = place.project_id().unwrap_or("(unknown project)");
            vertex_gcloud_access(&mut error, response, principal, project);
        }
        error
    }

    /// The open model `model` names on Vertex AI, when it names one (`vertexRoute(model).wire === 'maas'`).
    pub fn maas_model(&self, model: &str) -> Option<VertexModel> {
        if !matches!(self.target, Target::Vertex { .. }) {
            return None;
        }
        vertex_model(model).ok().filter(|m| m.wire == Wire::Maas)
    }

    /// Whether a send of `model` at the standard tier would be accepted before it leaves: its route and the location
    /// this account would send it to (`serving_problem`), as the send path chooses them.
    pub(super) fn standard_send_accepted(&self, model: &str) -> bool {
        let Target::Vertex { place } = &self.target else { return false };
        let Ok(model) = vertex_model(model) else { return false };
        let route = model.route();
        self.vertex_place_for(place, &route).choose(&route, Tier::Standard).is_ok()
    }

    /// The Claude model `model` names on Vertex AI, when it names one (`vertexRoute(model).wire === 'claude'`).
    pub fn claude_model(&self, model: &str) -> Option<VertexModel> {
        if !matches!(self.target, Target::Vertex { .. }) {
            return None;
        }
        vertex_model(model).ok().filter(|m| m.wire == Wire::Claude)
    }

    /// The location a send of a model that is not Google's Gemini goes to: an express key serves Gemini models only.
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    fn partner_location(&self, request: &ModelRequest, model: &VertexModel, global: bool) -> Result<(String, String), ProviderError> {
        let Target::Vertex { place } = &self.target else {
            return Err(invalid(format!("{} is not a Google-published Vertex AI model", model.qualified())));
        };
        if place.account == VertexAccount::Express {
            return Err(invalid(format!(
                "The Vertex AI model {} needs a service-account key or the gcloud login: a Vertex AI express mode API key serves Gemini models only",
                model.qualified()
            )));
        }
        let tier = Tier::requested(request.options.model_parameters.as_ref());
        let route = model.route();
        let location = if global { "global".to_owned() } else { self.vertex_place_for(place, &route).choose(&route, tier)? };
        let base = place.base(&location)?;
        Ok((location, base))
    }

    /// The HTTP request of an open-model send (`_sendMaas`); `global` sends it to `global`.
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    pub fn maas_wire(&self, request: &ModelRequest, model: &VertexModel, global: bool) -> Result<WireRequest, ProviderError> {
        let (_, base) = self.partner_location(request, model, global)?;
        maas::wire(request, model, &base)
    }

    /// The HTTP request of a Claude send (`_sendClaude`); `global` sends it to `global`.
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    pub fn claude_wire(&self, request: &ModelRequest, model: &VertexModel, global: bool) -> Result<WireRequest, ProviderError> {
        let (_, base) = self.partner_location(request, model, global)?;
        claude::wire(&self.claude_caps, request, model, &base)
    }

    /// The labels Node's senders give `geminiRestError` and the stream consumer (`gemini.mjs`, `vertex-ai.mjs`).
    fn error_dialect(&self) -> ErrorDialect {
        match &self.target {
            Target::Gemini { .. } => ErrorDialect::gemini(self.error_label.unwrap_or("Gemini REST streamGenerateContent")),
            Target::Vertex { .. } => ErrorDialect::gemini("Vertex AI Gemini streamGenerateContent"),
        }
    }

    /// The `label` the route hands its stream consumer.
    pub(crate) fn stream_label(&self) -> &'static str {
        self.error_dialect().label
    }

    /// The model id as the endpoint's path names it. Vertex routes the id ([`vertex_model`]); only Google's Gemini
    /// models are sent here, open models through [`Self::maas_wire`].
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    fn model_id<'a>(&self, model: &'a str) -> Result<&'a str, ProviderError> {
        if !matches!(self.target, Target::Vertex { .. }) {
            return Ok(model.strip_prefix("models/").unwrap_or(model));
        }
        if vertex_model(model)?.wire != Wire::Gemini {
            return Err(invalid(format!("{model} is not a Google-published Vertex AI model")));
        }
        // The id is the last path segment of the trimmed model.
        let trimmed = easyhub_js::js_trim(model);
        Ok(trimmed.rsplit('/').next().unwrap_or(trimmed))
    }
}

impl WireCodec for GoogleCodec {
    fn transport(&self) -> TransportKind {
        TransportKind::Http1
    }
    /// The branch the model resolves to: on Vertex AI an open model and Claude each take their own wire (and so their own
    /// image form) inside the same adapter; everything else is Gemini's inline data.
    fn image_branch(&self, request: &ModelRequest) -> easyhub_image_egress::route::WireBranch {
        use easyhub_image_egress::route::WireBranch;
        match &self.target {
            Target::Gemini { .. } => WireBranch::GeminiNative,
            Target::Vertex { .. } if self.maas_model(&request.model).is_some() => WireBranch::VertexMaas,
            Target::Vertex { .. } if self.claude_model(&request.model).is_some() => WireBranch::VertexClaude,
            Target::Vertex { .. } => WireBranch::VertexGemini,
        }
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest, ProviderError> {
        if let Some(model) = self.maas_model(&request.model) {
            return self.maas_wire(request, &model, false);
        }
        if let Some(model) = self.claude_model(&request.model) {
            return self.claude_wire(request, &model, false);
        }
        let inner = self.build_inner(request)?;
        self.wire(request, &inner, None)
    }

    fn decoder(&self, request: &ModelRequest) -> Box<dyn WireDecoder> {
        self.decoder_at(request, false)
    }

    fn classify(&self, response: &ErrorResponse) -> ProviderError {
        classify(response, &self.error_dialect(), SystemTime::now())
    }
}

/// A live explicit cache attached to a Gemini API request.
#[derive(Clone, Copy)]
pub struct Attach<'a> {
    pub name: &'a str,
    pub state: &'a GeminiCacheState,
}

impl GoogleCodec {
    /// The Gemini-shaped request object, before any endpoint envelope.
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    pub fn build_inner(&self, request: &ModelRequest) -> Result<Value, ProviderError> {
        self.model_id(&request.model)?;
        let mut inner = build_request(request, &self.dialect(), self.traits.as_ref())?;
        if let Some(settings) = request.options.model_parameters.as_ref().and_then(|p| p.get("safetySettings")).filter(|v| !v.is_null()) {
            let entries = settings.as_array().ok_or_else(|| invalid("safetySettings must be an array of { category, threshold } entries."))?;
            if !entries.is_empty() {
                inner["safetySettings"] = settings.clone();
            }
        }
        Ok(inner)
    }

    /// The HTTP request for `inner`; with `cache` the body carries only the
    /// uncached tail and `cachedContent` (the cache holds the rest).
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    pub fn wire(&self, request: &ModelRequest, inner: &Value, cache: Option<Attach<'_>>) -> Result<WireRequest, ProviderError> {
        self.wire_at(request, inner, cache, false)
    }

    /// Whether a 404 for `request` is resent once on Vertex's `global` location.
    pub fn falls_back_to_global(&self, request: &ModelRequest) -> bool {
        let (Target::Vertex { place }, Ok(model)) = (&self.target, vertex_model(&request.model)) else {
            return false;
        };
        let route = model.route();
        self.vertex_place_for(place, &route).falls_back_to_global(&route, Tier::requested(request.options.model_parameters.as_ref()))
    }

    /// [`Self::wire`]; `global` sends a Vertex request to `global`.
    #[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
    pub fn wire_at(&self, request: &ModelRequest, inner: &Value, cache: Option<Attach<'_>>, global: bool) -> Result<WireRequest, ProviderError> {
        let id = self.model_id(&request.model)?;
        let inner = match cache {
            Some(attach) => {
                let contents = inner["contents"].as_array().map(Vec::as_slice).unwrap_or_default();
                let mut body = cached_body(attach.name, attach.state, contents, inner.get("generationConfig"));
                if let Some(settings) = inner.get("safetySettings") {
                    body["safetySettings"] = settings.clone();
                }
                body
            }
            None => inner.clone(),
        };
        let content_type = "Content-Type";
        let mut headers = vec![(content_type.to_owned(), "application/json".to_owned())];
        let (url, body) = match &self.target {
            Target::Gemini { origin } => (format!("{origin}/v1beta/models/{}:streamGenerateContent?alt=sse", path_segment(id)), inner),
            Target::Vertex { place } => {
                let route = Route { publisher: "google", id, wire: Wire::Gemini };
                let tier = Tier::requested(request.options.model_parameters.as_ref());
                let location = if global { "global".to_owned() } else { self.vertex_place_for(place, &route).choose(&route, tier)? };
                let base = place.base(&location)?;
                if let Some(value) = tier.header_value() {
                    headers.push(("X-Vertex-AI-LLM-Shared-Request-Type".into(), value.into()));
                }
                (format!("{base}/publishers/google/models/{}:streamGenerateContent?alt=sse", path_segment(id)), inner)
            }
        };
        let body = serde_json::to_vec(&body).map_err(|e| {
            let mut err = ProviderError::new(ErrorKind::Unknown, DeliveryState::NotSent);
            err.message = e.to_string();
            err
        })?;
        Ok(WireRequest { transport: TransportKind::Http1, method: "POST".into(), url, headers, body })
    }

    /// The decoder of an answer to `request`; `global`: the request was resent to Vertex's `global` location.
    pub fn decoder_at(&self, request: &ModelRequest, global: bool) -> Box<dyn WireDecoder> {
        if let Some(model) = self.maas_model(&request.model) {
            return Box::new(maas::decoder(request, &model));
        }
        if let Some(model) = self.claude_model(&request.model) {
            // The location only prices the answer; a request that cannot be placed was never sent.
            let location = self.partner_location(request, &model, global).map(|(location, _)| location).unwrap_or_default();
            return Box::new(claude::decoder(&model, &location, body_tool_names(self, request, ToolNames::Named)));
        }
        Box::new(self.gemini_decoder(request))
    }

    pub(super) fn gemini_decoder(&self, request: &ModelRequest) -> GeminiDecoder {
        GeminiDecoder::new(DecodeDialect {
            owner: self.replay_owner(),
            usage: match self.target {
                Target::Gemini { .. } => UsageStyle::Inclusive,
                Target::Vertex { .. } => UsageStyle::CacheExclusive,
            },
            errors: self.error_dialect(),
        })
        .with_known_tools(request_tool_names(request))
        .for_model(&request.model)
    }
}

#[cfg(test)]
mod tests {}

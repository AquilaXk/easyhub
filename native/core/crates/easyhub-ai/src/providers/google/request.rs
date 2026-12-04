use std::collections::HashMap;
use std::sync::LazyLock;

use easyhub_core_api::domain::provider::Content;
use easyhub_core_api::domain::provider::ContentPart;
use easyhub_core_api::domain::provider::DeliveryState;
use easyhub_core_api::domain::provider::DocumentSource;
use easyhub_core_api::domain::provider::ErrorKind;
use easyhub_core_api::domain::provider::ImageSource;
use easyhub_core_api::domain::provider::Message;
use easyhub_core_api::domain::provider::ModelRequest;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::ProviderReplay;
use easyhub_core_api::domain::provider::RequestOptions;
use easyhub_core_api::domain::provider::Role;
use easyhub_core_api::domain::provider::Temperature;
use easyhub_protocol::ProviderId;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use crate::providers::file_text::{FileKind, file_fallback_text, file_kind};

use super::redirect::ignores_sampling;
use super::tool_accept;
use super::traits::ModelTraits;
use super::traits::ThinkingControl;
use crate::providers::compat::schema::report_exclusion;

/// A synthetic signature Google documents as the escape hatch for a history
/// that has no real one for the active turn's first call.
const SIGNATURE_SENTINEL: &str = "skip_thought_signature_validator";
const THINKING_LEVELS: [&str; 4] = ["minimal", "low", "medium", "high"];

/// What differs between the Gemini-shaped endpoints.
#[derive(Clone, Debug)]
pub struct Dialect {
    /// Owner of the replay envelopes this provider writes and reads.
    pub owner: ProviderId,
    /// `systemInstruction.role`; Vertex accepts only a bare `parts` object.
    pub system_role: Option<&'static str>,
    /// Vertex rejects `functionCall.id` / `functionResponse.id`.
    pub function_ids: bool,
    /// The direct Gemini API drops `temperature` for the models that ignore it (`omitIgnoredSampling`).
    pub omit_ignored_sampling: bool,
}

pub(super) fn invalid(message: impl Into<String>) -> ProviderError {
    let mut err = ProviderError::new(ErrorKind::InvalidRequest, DeliveryState::NotSent);
    err.message = message.into();
    err
}

fn text_of(content: &Content) -> String {
    match content {
        Content::Text(text) => text.to_string(),
        Content::Parts(parts) => parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::Text(t, _) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn file_part(filename: Option<&str>, mime_type: &str, data: &str) -> Value {
    match file_kind(mime_type, data, filename) {
        FileKind::Pdf => json!({ "inlineData": { "mimeType": "application/pdf", "data": data } }),
        _ => json!({ "text": file_fallback_text(filename, mime_type, data) }),
    }
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn media_part(part: &ContentPart) -> Result<Option<Value>, ProviderError> {
    Ok(Some(match part {
        ContentPart::Text(text, _) => json!({ "text": text }),
        // The media type is the one the image's bytes have (`prepare_images`, before the request is built).
        ContentPart::Image(ImageSource::Base64 { data, mime_type, .. }) => {
            json!({ "inlineData": { "mimeType": mime_type, "data": data } })
        }
        ContentPart::Image(ImageSource::Url(uri)) | ContentPart::Image(ImageSource::FileId(uri)) => {
            json!({ "fileData": { "fileUri": uri } })
        }
        // Only a PDF rides as `inlineData`; any other file is its text or its description (`normalizeContentForGeminiParts`).
        ContentPart::File { source: easyhub_core_api::domain::provider::BinarySource::Base64(data), mime_type, filename, .. } => {
            file_part(filename.as_deref(), mime_type, data)
        }
        ContentPart::File { source: easyhub_core_api::domain::provider::BinarySource::AttachmentRef(_), .. } => {
            return Err(invalid("an attachment reference must be resolved before the request is encoded"));
        }
        ContentPart::Document { source, title } => match source {
            DocumentSource::Base64 { media_type, data } => file_part(title.as_deref(), media_type, data),
            DocumentSource::Text { data, .. } => json!({ "text": data }),
            DocumentSource::Content(value) => json!({ "text": value.to_string() }),
        },
    }))
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn content_parts(content: &Content) -> Result<Vec<Value>, ProviderError> {
    match content {
        Content::Text(text) if text.is_empty() => Ok(Vec::new()),
        Content::Text(text) => Ok(vec![json!({ "text": text })]),
        Content::Parts(parts) => {
            let mut out = Vec::new();
            for part in parts {
                if let ContentPart::Text(t, _) = part
                    && t.is_empty()
                {
                    continue;
                }
                out.extend(media_part(part)?);
            }
            Ok(out)
        }
    }
}

fn strip_ids(parts: &mut [Value]) {
    for part in parts {
        for key in ["functionCall", "functionResponse"] {
            if let Some(map) = part.get_mut(key).and_then(Value::as_object_mut) {
                map.shift_remove("id");
            }
        }
    }
}

static GEMINI_OWNER: LazyLock<ProviderId> = LazyLock::new(|| ProviderId::from("gemini"));
/// The owner of the envelopes the retired direct Google sign-in provider recorded, which stored sessions may still hold.
static ANTIGRAVITY_OWNER: LazyLock<ProviderId> = LazyLock::new(|| ProviderId::from("antigravity"));

/// The Gemini-wire replay envelope of a turn, whichever Google route recorded it
/// (`providerReplayItems(message, ['gemini', 'antigravity'])`, gemini-schema.mjs `toGeminiContent`).
fn gemini_wire_replay(message: &Message) -> Option<&ProviderReplay> {
    message.replay_for(&GEMINI_OWNER).chain(message.replay_for(&ANTIGRAVITY_OWNER)).next()
}

/// `hasForeignReplay`: the turn's envelope was recorded by a model outside the Gemini family, or, for a Gemini API
/// envelope, by another model; neither it nor the signed metadata of the same response may reach the request.
fn foreign_replay(message: &Message, model: &str, traits: &dyn ModelTraits) -> bool {
    let Some(replay) = gemini_wire_replay(message) else { return false };
    replay
        .items
        .get("model")
        .and_then(Value::as_str)
        .filter(|recorded| !recorded.is_empty())
        .is_some_and(|recorded| !traits.is_gemini_family(recorded) || (replay.owner == *GEMINI_OWNER && !model.is_empty() && recorded != model))
}

/// The recorded model parts of an assistant turn (`orderedReplay`), unless the envelope is foreign.
fn replayed_parts(message: &Message, model: &str, traits: &dyn ModelTraits) -> Option<Vec<Value>> {
    if foreign_replay(message, model, traits) {
        return None;
    }
    let parts = gemini_wire_replay(message)?.items.get("parts")?.as_array()?.clone();
    (!parts.is_empty()).then_some(parts)
}

/// `MAX_THOUGHT_SIGNATURE_CHARS`, `MAX_REPLAY_TEXT_CHARS`, `MAX_REPLAY_PARTS` (gemini-schema.mjs:34-36), in UTF-16 units.
const MAX_THOUGHT_SIGNATURE_CHARS: usize = 16_384;
const MAX_REPLAY_TEXT_CHARS: usize = 1_000_000;
const MAX_REPLAY_PARTS: usize = 128;

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The stored `providerMetadata.gemini.<key>` list, when it holds 1 to [`MAX_REPLAY_PARTS`] parts.
fn metadata_parts<'a>(message: &'a Message, key: &str) -> Option<&'a Vec<Value>> {
    message.gemini_metadata.as_ref()?.get(key)?.as_array().filter(|parts| !parts.is_empty() && parts.len() <= MAX_REPLAY_PARTS)
}

/// A signature Gemini would accept back: a non-empty string within [`MAX_THOUGHT_SIGNATURE_CHARS`].
fn valid_signature(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty() && js_len(s) <= MAX_THOUGHT_SIGNATURE_CHARS)
}

/// `geminiThoughtPartsFromMetadata`: every stored thought part, signed and within the limits, or none at all.
fn metadata_thought_parts(message: &Message) -> Vec<Value> {
    let Some(parts) = metadata_parts(message, "thoughtParts") else { return Vec::new() };
    let mut out = Vec::new();
    for part in parts {
        let text = part.get("text").and_then(Value::as_str).filter(|t| js_len(t) <= MAX_REPLAY_TEXT_CHARS);
        let signature = part.get("thoughtSignature").and_then(valid_signature);
        let (Some(text), Some(signature)) = (text, signature) else { return Vec::new() };
        out.push(json!({ "text": text, "thought": true, "thoughtSignature": signature }));
    }
    out
}

/// `geminiTextPartsFromMetadata`: the stored text parts, when every one is valid and they spell the content.
fn metadata_text_parts(message: &Message) -> Option<Vec<Value>> {
    let parts = metadata_parts(message, "textParts")?;
    let mut out = Vec::new();
    let mut joined = String::new();
    for part in parts {
        let text = part.get("text").and_then(Value::as_str).filter(|t| js_len(t) <= MAX_REPLAY_TEXT_CHARS)?;
        let mut next = json!({ "text": text });
        if let Some(signature) = part.get("thoughtSignature") {
            next["thoughtSignature"] = json!(valid_signature(signature)?);
        }
        joined.push_str(text);
        out.push(next);
    }
    let expected = match &message.content {
        Content::Text(text) => text.as_str(),
        Content::Parts(_) => "",
    };
    (joined == expected).then_some(out)
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn rebuilt_model_parts(message: &Message, model: &str, traits: &dyn ModelTraits) -> Result<Vec<Value>, ProviderError> {
    let metadata = !foreign_replay(message, model, traits);
    let text_parts = || if metadata { metadata_text_parts(message) } else { None };
    let mut parts = if message.tool_calls.is_empty() {
        match text_parts() {
            Some(parts) => parts,
            None => content_parts(&message.content)?,
        }
    } else {
        let mut parts = if metadata { metadata_thought_parts(message) } else { Vec::new() };
        if !matches!(&message.content, Content::Text(text) if text.is_empty()) {
            match text_parts() {
                Some(text) => parts.extend(text),
                None => parts.extend(content_parts(&message.content)?),
            }
        }
        parts
    };
    for call in &message.tool_calls {
        let mut function_call = json!({ "name": call.name, "args": call.arguments });
        if !call.id.is_empty() {
            function_call["id"] = json!(call.id);
        }
        parts.push(json!({ "functionCall": function_call }));
    }
    Ok(parts)
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn model_content(message: &Message, dialect: &Dialect, model: &str, traits: &dyn ModelTraits) -> Result<Option<Value>, ProviderError> {
    let mut parts = match replayed_parts(message, model, traits) {
        Some(parts) => parts,
        None => rebuilt_model_parts(message, model, traits)?,
    };
    if !dialect.function_ids {
        strip_ids(&mut parts);
    }
    Ok((!parts.is_empty()).then(|| json!({ "role": "model", "parts": parts })))
}

/// The `functionCall` object the request replays for each tool-call id, so
/// the matching result names exactly that call (and carries no id when the
/// recorded part had none).
fn replayed_calls(parts: &[Value], message: &Message, stamp_ids: bool) -> HashMap<String, Value> {
    let calls: Vec<&Value> = parts.iter().filter_map(|p| p.get("functionCall")).collect();
    let mut out = HashMap::new();
    for (index, tc) in message.tool_calls.iter().enumerate() {
        if tc.id.is_empty() {
            continue;
        }
        let found = if calls.len() == message.tool_calls.len() {
            calls.get(index).copied()
        } else {
            calls.iter().copied().find(|c| c.get("id").and_then(Value::as_str) == Some(tc.id.as_str()))
        };
        if let Some(call) = found {
            let mut call = call.clone();
            if stamp_ids {
                call["id"] = json!(tc.id);
            }
            out.insert(tc.id.clone(), call);
        }
    }
    out
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn tool_result_parts(
    message: &Message,
    names: &HashMap<String, String>,
    calls: &HashMap<String, Value>,
    function_ids: bool,
) -> Result<Vec<Value>, ProviderError> {
    let call_id = message.tool_call_id.clone().unwrap_or_default();
    let replayed = calls.get(&call_id);
    let name = replayed
        .and_then(|c| c.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .or_else(|| names.get(&call_id).cloned())
        .unwrap_or_else(|| call_id.clone());
    let media: Vec<Value> = match &message.content {
        Content::Parts(parts) => {
            let mut out = Vec::new();
            for part in parts.iter().filter(|p| !matches!(p, ContentPart::Text(_, _))) {
                out.extend(media_part(part)?);
            }
            out
        }
        Content::Text(_) => Vec::new(),
    };
    let text = text_of(&message.content);
    let text = if text.is_empty() && !media.is_empty() { "[tool result included media content]".to_owned() } else { text };
    let key = if message.is_error { "error" } else { "result" };
    let mut response = json!({ "name": name, "response": { key: text } });
    let id = match replayed {
        Some(call) => call.get("id").and_then(Value::as_str).map(str::to_owned),
        None => (!call_id.is_empty()).then_some(call_id),
    };
    if function_ids && let Some(id) = id {
        response["id"] = json!(id);
    }
    let mut out = vec![json!({ "functionResponse": response })];
    out.extend(media);
    Ok(out)
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn contents(request: &ModelRequest, dialect: &Dialect, traits: &dyn ModelTraits) -> Result<Vec<Value>, ProviderError> {
    let family = traits.is_gemini_family(&request.model);
    let messages = crate::providers::own_call_ids::own_call_ids(&request.messages);
    let messages = easyhub_core_api::domain::provider::close_open_calls(&messages);
    let chat: Vec<&Message> = messages.iter().filter(|m| m.role != Role::System).collect();
    let mut names: HashMap<String, String> = HashMap::new();
    let mut calls: HashMap<String, Value> = HashMap::new();
    let mut assistant: HashMap<usize, Option<Value>> = HashMap::new();
    for (i, message) in chat.iter().enumerate() {
        if message.role != Role::Assistant || message.tool_calls.is_empty() {
            continue;
        }
        for tc in &message.tool_calls {
            if !tc.id.is_empty() {
                names.insert(tc.id.clone(), tc.name.clone());
            }
        }
        let content = model_content(message, dialect, &request.model, traits)?;
        if let Some(content) = &content {
            let parts = content["parts"].as_array().cloned().unwrap_or_default();
            calls.extend(replayed_calls(&parts, message, !family));
        }
        assistant.insert(i, content);
    }
    let mut out: Vec<Value> = Vec::new();
    let mut tool_turn: Option<usize> = None;
    for (i, message) in chat.iter().enumerate() {
        if message.role == Role::Tool {
            let parts = tool_result_parts(message, &names, &calls, dialect.function_ids)?;
            let turn = *tool_turn.get_or_insert_with(|| {
                out.push(json!({ "role": "user", "parts": [] }));
                out.len() - 1
            });
            // Every functionResponse first, then the media the results carried.
            let slots = out[turn]["parts"].as_array_mut().expect("parts array");
            let at = slots.iter().take_while(|p| p.get("functionResponse").is_some()).count();
            let mut parts = parts.into_iter();
            if let Some(response) = parts.next() {
                slots.insert(at, response);
            }
            slots.extend(parts);
            continue;
        }
        tool_turn = None;
        let content = match message.role {
            Role::Assistant => match assistant.remove(&i) {
                Some(content) => content,
                None => model_content(message, dialect, &request.model, traits)?,
            },
            _ => {
                let parts = content_parts(&message.content)?;
                (!parts.is_empty()).then(|| json!({ "role": "user", "parts": parts }))
            }
        };
        out.extend(content);
    }
    // `ensureGeminiToolCallSignatures`: the validator-bypass token is a Gemini wire token, fabricated for the Gemini
    // family only on every route.
    if family {
        ensure_signatures(&mut out);
    }
    Ok(out)
}

/// Every model step of the active turn must open its first call with a
/// signature; a history without a real one gets the documented sentinel.
///
/// The provider validates the active turn alone, but the sentinel is written on every step of the history: a step is
/// lowered to the same bytes in each request that carries it, so the turn that follows does not rewrite the rows the
/// prefix cache holds of this one.
fn ensure_signatures(contents: &mut [Value]) {
    for content in contents.iter_mut() {
        if content["role"] != "model" {
            continue;
        }
        let Some(parts) = content["parts"].as_array_mut() else {
            continue;
        };
        let Some(first) = parts.iter_mut().find(|p| p.get("functionCall").is_some()) else {
            continue;
        };
        let signed = ["thoughtSignature", "thought_signature"].iter().any(|k| first.get(*k).and_then(Value::as_str).is_some_and(|s| !s.is_empty()));
        if !signed {
            first["thoughtSignature"] = json!(SIGNATURE_SENTINEL);
        }
    }
}

fn param<'a>(options: &'a RequestOptions, key: &str) -> Option<&'a Value> {
    options.model_parameters.as_ref()?.get(key).filter(|v| !v.is_null())
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn thinking_config(request: &ModelRequest, traits: &dyn ModelTraits) -> Result<Option<Value>, ProviderError> {
    let options = &request.options;
    let model = &request.model;
    let budget = match param(options, "thinkingBudget") {
        None => None,
        Some(v) => Some(v.as_i64().filter(|b| *b >= -1).ok_or_else(|| invalid("thinkingBudget must be -1 (dynamic), 0, or a positive integer."))?),
    };
    let norm = |s: &str| s.trim().to_lowercase();
    let explicit = param(options, "thinkingLevel").and_then(Value::as_str).map(norm).filter(|s| !s.is_empty());
    let level = explicit.clone().or_else(|| if budget.is_none() { options.effort.as_deref().map(norm) } else { None }).filter(|s| !s.is_empty());
    // Only a level or a budget is checked against the model's ladder.
    let control = if level.is_some() || budget.is_some() { traits.thinking(model) } else { ThinkingControl::Unspecified };
    let mut config = Map::new();
    let thoughts = param(options, "includeThoughts").and_then(Value::as_bool).unwrap_or(true);
    config.insert("includeThoughts".into(), json!(thoughts));
    if level.is_some() && budget.is_some() {
        return Err(invalid("Choose thinkingLevel/effort or thinkingBudget, not both."));
    }
    match (&control, &level) {
        (ThinkingControl::Budget(spec), Some(level)) => {
            if explicit.is_some() {
                return Err(invalid(format!("{model} ({}) does not support thinkingLevel; use thinkingBudget.", spec.name)));
            }
            let Some((_, value)) = spec.efforts.iter().find(|(name, _)| name == level) else {
                let known: Vec<&str> = spec.efforts.iter().map(|(n, _)| n.as_str()).collect();
                return Err(invalid(format!("{model} supports thinking levels {}; received {level}.", known.join(", "))));
            };
            config.insert("thinkingBudget".into(), json!(value));
        }
        (_, Some(level)) => {
            let supported: Vec<String> = match &control {
                ThinkingControl::Levels(levels) => levels.clone(),
                _ => THINKING_LEVELS.iter().map(|s| (*s).to_owned()).collect(),
            };
            if !supported.contains(level) {
                return Err(invalid(format!("{model} supports thinking levels {}; received {level}.", supported.join(", "))));
            }
            config.insert("thinkingLevel".into(), json!(level));
        }
        _ => {}
    }
    if let Some(budget) = budget {
        check_budget_range(model, &control, budget)?;
        config.insert("thinkingBudget".into(), json!(budget));
    }
    Ok((!config.is_empty()).then_some(Value::Object(config)))
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn check_budget_range(model: &str, control: &ThinkingControl, budget: i64) -> Result<(), ProviderError> {
    if let ThinkingControl::Budget(spec) = control
        && budget != -1
    {
        if budget == 0 && !spec.can_disable {
            return Err(invalid(format!("{model} ({}) cannot disable thinking; thinkingBudget 0 is not allowed.", spec.name)));
        }
        if budget != 0 && (budget < spec.min || budget > spec.max) {
            return Err(invalid(format!(
                "{model} ({}) thinkingBudget must be -1, {}{}–{}; received {budget}.",
                spec.name,
                if spec.can_disable { "0, or " } else { "" },
                spec.min,
                spec.max
            )));
        }
    }
    Ok(())
}

fn max_output_tokens(options: &RequestOptions) -> Option<u32> {
    match (options.max_output_tokens_override, options.model_max_output_tokens) {
        (Some(requested), Some(ceiling)) => Some(requested.min(ceiling)),
        (requested, ceiling) => requested.or(ceiling),
    }
}

fn tool_config(options: &RequestOptions) -> Option<Value> {
    let config = |mode: &str| json!({ "functionCallingConfig": { "mode": mode } });
    match options.tool_choice.as_deref() {
        Some("auto") => Some(config("AUTO")),
        Some("required") => Some(config("ANY")),
        Some("none") => Some(config("NONE")),
        Some(name) if !name.is_empty() => Some(json!({
            "functionCallingConfig": { "mode": "ANY", "allowedFunctionNames": [name] }
        })),
        _ => None,
    }
}

/// The Gemini-shaped request object for `request`.
#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
pub fn build_request(request: &ModelRequest, dialect: &Dialect, traits: &dyn ModelTraits) -> Result<Value, ProviderError> {
    let contents = contents(request, dialect, traits)?;
    if contents.is_empty() {
        return Err(invalid("No messages to send"));
    }
    let system: Vec<String> = request.messages.iter().filter(|m| m.role == Role::System).map(|m| text_of(&m.content)).collect();
    let system = system.join("\n\n");
    let mut body = Map::new();
    body.insert("contents".into(), Value::Array(contents));
    if !system.is_empty() {
        // `role` first, as Node writes it: the body's bytes are compared.
        let mut instruction = Map::new();
        if let Some(role) = dialect.system_role {
            instruction.insert("role".into(), json!(role));
        }
        instruction.insert("parts".into(), json!([{ "text": system }]));
        body.insert("systemInstruction".into(), Value::Object(instruction));
    }
    let declarations = tool_accept::function_declarations(&request.tools, &mut |excluded| report_exclusion(&request.options, excluded));
    // Hosted tools ahead of the one function-declaration entry (`toGeminiRequestTools`, gemini-schema.mjs:805-810); the
    // tool config only accompanies kept declarations.
    let mut tools = crate::providers::hosted::gemini_tools(&request.options);
    if !declarations.is_empty() {
        tools.push(json!({ "functionDeclarations": declarations }));
    }
    if !tools.is_empty() {
        body.insert("tools".into(), Value::Array(tools));
    }
    if !declarations.is_empty()
        && let Some(config) = tool_config(&request.options)
    {
        body.insert("toolConfig".into(), config);
    }
    let generation = generation_config(request, dialect, traits)?;
    if !generation.is_empty() {
        body.insert("generationConfig".into(), Value::Object(generation));
    }
    Ok(Value::Object(body))
}

#[allow(clippy::result_large_err, reason = "Keep the canonical structured failure by value and preserve this contract without an extra boxing allocation")]
fn generation_config(request: &ModelRequest, dialect: &Dialect, traits: &dyn ModelTraits) -> Result<Map<String, Value>, ProviderError> {
    let mut generation = Map::new();
    if let Some(thinking) = thinking_config(request, traits)? {
        generation.insert("thinkingConfig".into(), thinking);
    }
    if let Some(max) = max_output_tokens(&request.options) {
        generation.insert("maxOutputTokens".into(), json!(max));
    }
    if let Some(temperature) = request.options.temperature.map(Temperature::get) {
        if !(0.0..=2.0).contains(&temperature) {
            return Err(invalid("temperature must be a number between 0 and 2."));
        }
        if !(dialect.omit_ignored_sampling && ignores_sampling(&request.model)) {
            generation.insert("temperature".into(), json!(temperature));
        }
    }
    Ok(generation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyhub_core_api::domain::provider::ToolCall;
    use easyhub_core_api::domain::provider::ToolDefinition;

    struct AllGemini;
    impl ModelTraits for AllGemini {
        fn is_gemini_family(&self, _: &str) -> bool {
            true
        }
        fn thinking(&self, _: &str) -> ThinkingControl {
            ThinkingControl::Unspecified
        }
    }

    fn dialect() -> Dialect {
        Dialect { owner: ProviderId::from("gemini"), system_role: Some("system"), function_ids: true, omit_ignored_sampling: false }
    }

    fn msg(role: Role, text: &str) -> Message {
        Message::new(role, Content::Text(text.into()))
    }

    #[test]
    fn tool_loop_pairs_calls_results_and_signs_the_active_turn() {
        let mut call = msg(Role::Assistant, "");
        call.tool_calls.push(ToolCall { id: "gemini_abc".into(), name: "lookup".into(), arguments: json!({"key": "answer"}), native_type: None });
        let mut result = msg(Role::Tool, "42");
        result.tool_call_id = Some("gemini_abc".into());
        let request = ModelRequest {
            model: "gemini-2.5-pro".into(),
            messages: vec![msg(Role::User, "Look up the answer."), call, result],
            tools: vec![ToolDefinition {
                name: "lookup".into(),
                description: "Read a value".into(),
                input_schema: json!({"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}),
                defer_loading: false,
                freeform: None,
            }],
            options: RequestOptions::default(),
        };
        let body = build_request(&request, &dialect(), &AllGemini).unwrap();
        assert_eq!(
            body["contents"][1]["parts"][0],
            json!({
                "functionCall": {"name": "lookup", "args": {"key": "answer"}, "id": "gemini_abc"},
                "thoughtSignature": SIGNATURE_SENTINEL
            })
        );
        assert_eq!(
            body["contents"][2],
            json!({"role": "user", "parts": [{"functionResponse": {
                "name": "lookup", "response": {"result": "42"}, "id": "gemini_abc"
            }}]})
        );
        let mut vertex = dialect();
        vertex.function_ids = false;
        let body = build_request(&request, &vertex, &AllGemini).unwrap();
        assert!(body["contents"][1]["parts"][0]["functionCall"].get("id").is_none());
        assert!(body["contents"][2]["parts"][0]["functionResponse"].get("id").is_none());
    }

    /// One bad declaration rejects the whole request: a tool whose schema cannot be made valid is left out
    /// (the others and the tool config stay).
    #[test]
    fn a_tool_gemini_would_reject_is_left_out_of_the_request() {
        let tool = |name: &str, schema: Value| ToolDefinition {
            name: name.into(),
            description: String::new(),
            input_schema: schema,
            defer_loading: false,
            freeform: None,
        };
        let good = json!({"type":"object","properties":{"key":{"type":"string"}},"required":["key"]});
        let dangling = json!({"type":"object","properties":{"x":{"$ref":"#/$defs/missing"}}});
        let request = |tools: Vec<ToolDefinition>| ModelRequest {
            model: "some-model".into(),
            messages: vec![msg(Role::User, "hi")],
            tools,
            options: RequestOptions::default(),
        };
        let both = request(vec![tool("good", good.clone()), tool("dangling", dangling.clone())]);
        let body = build_request(&both, &dialect(), &AllGemini).unwrap();
        let names: Vec<&str> = body["tools"][0]["functionDeclarations"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["good"]);

        let only_bad = request(vec![tool("dangling", dangling.clone())]);
        let body = build_request(&only_bad, &dialect(), &AllGemini).unwrap();
        assert!(body.get("tools").is_none() && body.get("toolConfig").is_none(), "no tool is left");
    }

    /// A bridge session's request on the Gemini wire: every tool of the offer, the bridge's two among them, is a function
    /// declaration with its name and its parameters, and the system text that lists the bridged tools is sent whole.
    #[test]
    fn a_bridge_surface_is_sent_as_function_declarations_with_the_prompts_roster() {
        let tool = |name: &str, property: &str| ToolDefinition {
            name: name.into(),
            description: format!("{name} does."),
            input_schema: json!({"type": "object", "properties": {property: {"type": "string"}}}),
            defer_loading: false,
            freeform: None,
        };
        let offered = [("read", "file_path"), ("load_tool", "names"), ("call_tool", "arguments")];
        let system = "rules\n\n---\n\n<available-deferred-tools>\n- git: Git.\n</available-deferred-tools>\n\n<tool-bridge>\nRun one with call_tool {name, arguments}.\n</tool-bridge>";
        let request = ModelRequest {
            model: "gemini-2.5-pro".into(),
            messages: vec![msg(Role::System, system), msg(Role::User, "review")],
            tools: offered.iter().map(|(name, property)| tool(name, property)).collect(),
            options: RequestOptions::default(),
        };
        let body = build_request(&request, &dialect(), &AllGemini).unwrap();
        let declared = body["tools"][0]["functionDeclarations"].as_array().expect("declarations");
        assert_eq!(declared.len(), offered.len());
        for (declaration, (name, property)) in declared.iter().zip(offered) {
            assert_eq!(declaration["name"], name);
            assert!(declaration.to_string().contains(&format!("\"{property}\"")), "{name} with its parameters: {declaration}");
        }
        let escaped = serde_json::to_string(system).unwrap();
        assert!(body.to_string().contains(&escaped[1..escaped.len() - 1]), "the roster and the guidance: {body}");
    }

    #[test]
    fn thinking_and_output_cap() {
        let mut request = ModelRequest {
            model: "gemini-3-pro".into(),
            messages: vec![msg(Role::User, "hi")],
            tools: vec![],
            options: RequestOptions {
                effort: Some("High".into()),
                model_max_output_tokens: Some(8192),
                max_output_tokens_override: Some(100_000),
                ..RequestOptions::default()
            },
        };
        let body = build_request(&request, &dialect(), &AllGemini).unwrap();
        assert_eq!(body["generationConfig"], json!({"thinkingConfig": {"includeThoughts": true, "thinkingLevel": "high"}, "maxOutputTokens": 8192}));
        request.options.effort = Some("extreme".into());
        assert_eq!(build_request(&request, &dialect(), &AllGemini).unwrap_err().kind, ErrorKind::InvalidRequest);
    }
}

//! Custom providers flagged for image generation (`custom-<uuid>` lanes): the read-only view the
//! media catalog advertises and the adapter resolves. Every read re-normalizes the stored entry.

use easyhub_ai::providers::custom::config::{MediaEndpoints, PUBLIC_MEDIA_HTTPS_MESSAGE, is_public_media_https_error, media_endpoints, normalize};
use easyhub_js::js_trim;
use serde_json::{Map, Value, json};

use super::edits;
use super::lanes::openai_image_controls;

pub const CUSTOM_UNAVAILABLE_REASON: &str = "Add an API key for this custom provider in Settings → Providers.";
pub const CUSTOM_CONFIG_INVALID: &str = "MEDIA_CONFIG_INVALID";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomImageModel {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct CustomMediaLane {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub endpoints: MediaEndpoints,
    pub headers: Vec<(String, String)>,
    pub models: Vec<CustomImageModel>,
    pub keyless: bool,
    pub api_key_env: String,
    pub raw_api_key: String,
    pub authenticated: bool,
    /// Why a stored config is not usable (the public plain-HTTP media rule fails closed).
    pub config_error: Option<String>,
}

impl CustomMediaLane {
    pub fn image_controls() -> Value {
        openai_image_controls()
    }

    pub fn lane_view(&self, authenticated: bool) -> Value {
        let controls = Self::image_controls();
        let mut view = json!({
            "id": self.id,
            "label": self.label,
            "authType": "custom",
            "authProvider": self.id,
            "authenticated": authenticated,
            "supportedKinds": ["image"],
            "kinds": [],
            "image": Value::Null,
            "video": Value::Null,
        });
        if let Some(reason) = &self.config_error {
            view["unavailableReason"] = json!(reason);
            return view;
        }
        if !authenticated {
            view["unavailableReason"] = json!(CUSTOM_UNAVAILABLE_REASON);
            return view;
        }
        let models: Vec<Value> = self
            .models
            .iter()
            .map(|model| {
                let mut row = Map::new();
                row.insert("id".into(), json!(model.id));
                row.insert("label".into(), json!(model.label));
                row.insert("edits".into(), edits::offered(&self.id, &controls));
                row.insert("controls".into(), controls.clone());
                Value::Object(row)
            })
            .collect();
        view["image"] = json!({
            "models": models,
            "defaultModel": self.models[0].id,
            "controls": controls,
        });
        view["kinds"] = json!(["image"]);
        view
    }
}

/// The image-capable custom provider an entry describes, or `None` when it is not a media lane
/// (disabled, invalid, no `media` object, or no visible flagged model). A stored config with a
/// public plain-HTTP media endpoint is kept as an unavailable lane carrying the same clear error,
/// so media reads fail closed instead of silently dropping or sending it.
pub fn parse_custom_media(id: &str, entry: &Value) -> Option<CustomMediaLane> {
    if !id.starts_with("custom-") || entry.get("type").and_then(Value::as_str) != Some("custom") {
        return None;
    }
    if entry.get("enabled") == Some(&Value::Bool(false)) {
        return None;
    }
    let visible_models = |overrides: &Map<String, Value>| -> Vec<CustomImageModel> {
        let mut models = Vec::new();
        for (model_id, raw) in overrides {
            let Some(override_row) = raw.as_object() else { continue };
            if override_row.get("supportsImageGeneration") != Some(&Value::Bool(true)) {
                continue;
            }
            if override_row.get("hidden") == Some(&Value::Bool(true)) {
                continue;
            }
            let label = override_row.get("name").and_then(Value::as_str).map(js_trim).filter(|name| !name.is_empty()).unwrap_or(model_id.as_str());
            models.push(CustomImageModel { id: model_id.clone(), label: label.to_owned() });
        }
        models
    };
    let stored = |config: &Value, endpoints: MediaEndpoints, headers: Vec<(String, String)>, models: Vec<CustomImageModel>, config_error: Option<String>| {
        let base_url = config.get("baseURL").and_then(Value::as_str).unwrap_or_default().to_owned();
        let label = config.get("name").and_then(Value::as_str).map(js_trim).filter(|name| !name.is_empty()).unwrap_or(id).to_owned();
        let auth = config.get("auth").and_then(Value::as_str).unwrap_or("key");
        let api_key_env = config.get("apiKeyEnv").and_then(Value::as_str).unwrap_or_default().to_owned();
        let raw_api_key = entry.get("apiKey").and_then(Value::as_str).unwrap_or_default().to_owned();
        CustomMediaLane {
            id: id.to_owned(),
            label,
            base_url,
            endpoints,
            headers,
            models,
            keyless: auth == "none",
            api_key_env,
            raw_api_key,
            authenticated: false,
            config_error,
        }
    };
    let config = match normalize(entry) {
        Ok(config) => config,
        Err(error) if is_public_media_https_error(&error) => {
            let overrides = entry.get("modelOverrides").and_then(Value::as_object)?;
            let models = visible_models(overrides);
            if models.is_empty() {
                return None;
            }
            let endpoints = MediaEndpoints { image_generation: String::new(), image_edit: String::new() };
            return Some(stored(entry, endpoints, Vec::new(), models, Some(PUBLIC_MEDIA_HTTPS_MESSAGE.to_owned())));
        }
        Err(_) => return None,
    };
    let endpoints = media_endpoints(&config).ok()??;
    let models = visible_models(config.get("modelOverrides").and_then(Value::as_object)?);
    if models.is_empty() {
        return None;
    }
    let headers = config
        .get("headers")
        .and_then(Value::as_object)
        .map(|map| map.iter().filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned()))).collect())
        .unwrap_or_default();
    Some(stored(&config, endpoints, headers, models, None))
}

/// Configured provider headers are sent only to the chat base URL's own origin.
pub fn headers_for_target(lane: &CustomMediaLane, target_url: &str) -> Vec<(String, String)> {
    if super::codex_image::same_origin(target_url, &lane.base_url) { lane.headers.clone() } else { Vec::new() }
}

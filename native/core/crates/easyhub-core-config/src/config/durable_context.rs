//! Opt-in durable context planner enablement (`durableContext.enabled` + env override).
//!
//! Disabled by default so requests stay unchanged unless explicitly turned on.

use serde_json::{Map, Value};

use super::pii_redaction::parse_bool_flag;

/// Resolves whether durable context planning is enabled for model runs.
///
/// Precedence:
/// 1. `EASYHUB_DURABLE_CONTEXT_ENABLED` env var when non-empty and valid boolean.
/// 2. Private top-level `durableContext.enabled` boolean in config (default `false`).
pub fn resolve_durable_context_enabled(doc: &Map<String, Value>, env: &dyn Fn(&str) -> Option<String>) -> bool {
    if let Some(raw) = env("EASYHUB_DURABLE_CONTEXT_ENABLED") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return parse_bool_flag(trimmed).unwrap_or(false);
        }
    }
    doc.get("durableContext").and_then(Value::as_object).and_then(|obj| obj.get("enabled")).and_then(Value::as_bool).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map_of(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn default_disabled_without_config_or_env() {
        assert!(!resolve_durable_context_enabled(&Map::new(), &|_| None));
    }

    #[test]
    fn config_enabled_and_env_override() {
        let disabled = map_of(json!({ "durableContext": { "enabled": false } }));
        let enabled = map_of(json!({ "durableContext": { "enabled": true } }));
        assert!(!resolve_durable_context_enabled(&disabled, &|_| None));
        assert!(resolve_durable_context_enabled(&enabled, &|_| None));
        assert!(resolve_durable_context_enabled(&disabled, &|k| (k == "EASYHUB_DURABLE_CONTEXT_ENABLED").then(|| "true".to_owned())));
        assert!(!resolve_durable_context_enabled(&enabled, &|k| (k == "EASYHUB_DURABLE_CONTEXT_ENABLED").then(|| "0".to_owned())));
        assert!(!resolve_durable_context_enabled(&enabled, &|k| (k == "EASYHUB_DURABLE_CONTEXT_ENABLED").then(|| "bogus".to_owned())));
    }
}

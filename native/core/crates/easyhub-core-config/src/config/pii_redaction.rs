//! Private opt-in PII redaction config resolution (`piiRedaction` + env overrides).
//!
//! Kept outside [`super::PUBLISHED_SUBTREES`] so `tokenSecret` is never broadcast to UI/remote
//! clients. Disabled by default; when enabled with a blank/short/invalid secret, returns an enabled
//! [`PiiRedactionConfig`] with the raw secret intact so [`PiiRedactor::new`](easyhub_agent::compact::pii::PiiRedactor::new)
//! fails closed instead of silently disabling redaction.

use easyhub_agent::compact::pii::PiiRedactionConfig;
use serde_json::{Map, Value};

pub(crate) fn parse_bool_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn category_flag(section: Option<&Map<String, Value>>, json_key: &str, env_key: &str, env: &dyn Fn(&str) -> Option<String>) -> bool {
    if let Some(raw) = env(env_key) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            // Fail safe: unrecognized non-empty value preserves detector protection.
            return parse_bool_flag(trimmed).unwrap_or(true);
        }
    }
    section.and_then(|obj| obj.get(json_key)).and_then(Value::as_bool).unwrap_or(true)
}

/// Resolves opt-in PII redaction settings from private `piiRedaction` config and `EASYHUB_PII_*`
/// environment overrides. Returns `None` when disabled by default or explicitly set to `false`.
pub fn resolve_pii_redaction(doc: &Map<String, Value>, env: &dyn Fn(&str) -> Option<String>) -> Option<PiiRedactionConfig> {
    let raw_section = doc.get("piiRedaction");

    let env_enabled = env("EASYHUB_PII_REDACTION_ENABLED").and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() { None } else { Some(parse_bool_flag(trimmed)) }
    });

    let enabled = match env_enabled {
        Some(Some(flag)) => flag,
        Some(None) => {
            // Invalid non-empty enabled flag: fail closed rather than silently disabling.
            return Some(PiiRedactionConfig { enabled: true, token_secret: String::new(), ..PiiRedactionConfig::default() });
        }
        None => match raw_section {
            None | Some(Value::Null) => false,
            Some(Value::Object(obj)) => match obj.get("enabled") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Some(PiiRedactionConfig { enabled: true, token_secret: String::new(), ..PiiRedactionConfig::default() });
                }
            },
            Some(_) => {
                return Some(PiiRedactionConfig { enabled: true, token_secret: String::new(), ..PiiRedactionConfig::default() });
            }
        },
    };

    if !enabled {
        return None;
    }

    let section = raw_section.and_then(Value::as_object);
    let token_secret = match env("EASYHUB_PII_TOKEN_SECRET") {
        // Explicit env var (even if empty/short) overrides stored secret so misconfigured overrides fail closed.
        Some(secret) => secret,
        None => section.and_then(|obj| obj.get("tokenSecret")).and_then(Value::as_str).unwrap_or_default().to_owned(),
    };

    Some(PiiRedactionConfig {
        enabled: true,
        token_secret,
        redact_email: category_flag(section, "redactEmail", "EASYHUB_PII_REDACT_EMAIL", env),
        redact_api_key: category_flag(section, "redactApiKey", "EASYHUB_PII_REDACT_API_KEY", env),
        redact_national_id: category_flag(section, "redactNationalId", "EASYHUB_PII_REDACT_NATIONAL_ID", env),
        redact_credit_card: category_flag(section, "redactCreditCard", "EASYHUB_PII_REDACT_CREDIT_CARD", env),
        redact_phone: category_flag(section, "redactPhone", "EASYHUB_PII_REDACT_PHONE", env),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyhub_agent::compact::pii::{PiiError, PiiRedactor};
    use serde_json::json;

    fn map_of(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn default_disabled_without_config_or_env() {
        let doc = Map::new();
        assert_eq!(resolve_pii_redaction(&doc, &|_| None), None);
    }

    #[test]
    fn enabled_config_with_env_secret_and_category_flags_resolves_and_redacts_debug() {
        let doc = map_of(json!({
            "piiRedaction": {
                "enabled": true,
                "tokenSecret": "config-secret-key",
                "redactEmail": true,
                "redactPhone": false
            }
        }));
        let cfg = resolve_pii_redaction(&doc, &|k| match k {
            "EASYHUB_PII_TOKEN_SECRET" => Some("env-override-secret".to_owned()),
            "EASYHUB_PII_REDACT_CREDIT_CARD" => Some("false".to_owned()),
            _ => None,
        })
        .expect("enabled config");
        assert!(cfg.enabled);
        assert_eq!(cfg.token_secret, "env-override-secret");
        assert!(cfg.redact_email);
        assert!(!cfg.redact_phone);
        assert!(!cfg.redact_credit_card);
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("env-override-secret"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn enabled_with_empty_or_short_secret_fails_closed_via_redactor() {
        let doc = map_of(json!({
            "piiRedaction": {
                "enabled": true,
                "tokenSecret": "valid-stored-secret"
            }
        }));
        // Empty env secret must override stored secret and fail closed rather than silently disabling.
        let empty_cfg = resolve_pii_redaction(&doc, &|k| (k == "EASYHUB_PII_TOKEN_SECRET").then(String::new)).expect("enabled cfg preserved");
        assert_eq!(PiiRedactor::new(empty_cfg).unwrap_err(), PiiError::EmptySecret);

        let short_doc = map_of(json!({
            "piiRedaction": {
                "enabled": true,
                "tokenSecret": "tiny"
            }
        }));
        let short_cfg = resolve_pii_redaction(&short_doc, &|_| None).expect("enabled cfg preserved");
        assert!(matches!(PiiRedactor::new(short_cfg).unwrap_err(), PiiError::SecretTooShort { .. }));
    }

    #[test]
    fn invalid_enabled_value_fails_closed() {
        let doc = map_of(json!({ "piiRedaction": { "enabled": "not-a-bool" } }));
        let cfg = resolve_pii_redaction(&doc, &|_| None).expect("must fail closed");
        assert!(cfg.enabled);
        assert!(PiiRedactor::new(cfg).is_err());

        let env_bad = resolve_pii_redaction(&Map::new(), &|k| (k == "EASYHUB_PII_REDACTION_ENABLED").then(|| "garbage".to_owned())).expect("must fail closed");
        assert!(PiiRedactor::new(env_bad).is_err());
    }
}

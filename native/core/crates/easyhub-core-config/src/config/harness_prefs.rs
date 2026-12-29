//! Revision-checked reads and edits of Harness configuration rules and desktop user preferences
//! (notifications, dictation vocabulary, startup view, session tabs, next-message suggestions,
//! terminal scrollback, auto cleanup, and session retention).

use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use super::Config;
use super::ConfigError;
use super::Doc;
use super::notifications;
use super::schema::NOTIFICATION_VOLUME_DEFAULT;
use super::schema::NOTIFICATION_VOLUME_MAX;
use super::schema::SESSION_AUTO_ARCHIVE_DAY_CHOICES;
use super::schema::SESSION_AUTO_ARCHIVE_DAYS_DEFAULT;
use super::schema::SESSION_AUTO_DELETE_DAY_CHOICES;
use super::schema::SESSION_AUTO_DELETE_DAYS_DEFAULT;

// WHY: cap dictation vocabulary size and individual term length to prevent unbounded config growth.
pub const MAX_DICTATION_VOCABULARY_ITEMS: usize = 500;
const MAX_DICTATION_TERM_CHARS: usize = 128;
// WHY: cap serialized harness rules document size so untrusted edits stay bounded.
const MAX_HARNESS_RULES_BYTES: usize = 256 * 1024;
// WHY: terminal scrollback lines bounded to prevent runaway renderer memory usage.
pub const TERMINAL_SCROLLBACK_MIN: i64 = 100;
pub const TERMINAL_SCROLLBACK_MAX: i64 = 100_000;
pub const TERMINAL_SCROLLBACK_DEFAULT: i64 = 5_000;

pub const STARTUP_VIEW_CHOICES: [&str; 4] = ["last", "sessions", "new_task", "home"];
pub const SESSION_TABS_CHOICES: [&str; 2] = ["single", "multi"];

fn invalid(path: &str, expected: impl Into<String>) -> ConfigError {
    ConfigError::InvalidParams { path: path.to_owned(), expected: expected.into() }
}

fn desktop_obj(doc: &Doc) -> Map<String, Value> {
    doc.get("desktop").and_then(Value::as_object).cloned().unwrap_or_default()
}

fn normalize_dictation_vocabulary(raw: Option<&Value>) -> Result<Vec<String>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let Some(items) = raw.as_array() else {
        return Err(invalid("preferences.dictationVocabulary", "array of strings"));
    };
    if items.len() > MAX_DICTATION_VOCABULARY_ITEMS {
        return Err(invalid("preferences.dictationVocabulary", format!("at most {MAX_DICTATION_VOCABULARY_ITEMS} terms")));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(invalid("preferences.dictationVocabulary", "array of strings"));
        };
        let trimmed = easyhub_js::js_trim(text);
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains('\0') || trimmed.chars().count() > MAX_DICTATION_TERM_CHARS {
            return Err(invalid("preferences.dictationVocabulary", format!("non-NUL terms up to {MAX_DICTATION_TERM_CHARS} chars")));
        }
        if !out.iter().any(|seen: &String| seen == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

fn read_preferences_from_doc(doc: &Doc) -> Value {
    let desktop = desktop_obj(doc);
    let bool_or = |key: &str, default: bool| desktop.get(key).and_then(Value::as_bool).unwrap_or(default);
    let notification_volume = desktop
        .get("notificationVolume")
        .and_then(notifications::safe_integer)
        .filter(|n| (0..=NOTIFICATION_VOLUME_MAX).contains(n))
        .unwrap_or(NOTIFICATION_VOLUME_DEFAULT);
    let dictation_vocabulary = normalize_dictation_vocabulary(desktop.get("dictationVocabulary")).unwrap_or_default();
    let startup_view = desktop.get("startupView").and_then(Value::as_str).filter(|v| STARTUP_VIEW_CHOICES.contains(v)).unwrap_or("last");
    let session_tabs = desktop.get("sessionTabs").and_then(Value::as_str).filter(|v| SESSION_TABS_CHOICES.contains(v)).unwrap_or("multi");
    let terminal_scrollback = desktop
        .get("terminalScrollback")
        .and_then(notifications::safe_integer)
        .filter(|n| (TERMINAL_SCROLLBACK_MIN..=TERMINAL_SCROLLBACK_MAX).contains(n))
        .unwrap_or(TERMINAL_SCROLLBACK_DEFAULT);
    let auto_archive_days = desktop
        .get("sessionAutoArchiveDays")
        .and_then(Value::as_i64)
        .filter(|d| SESSION_AUTO_ARCHIVE_DAY_CHOICES.contains(d))
        .unwrap_or(SESSION_AUTO_ARCHIVE_DAYS_DEFAULT);
    let auto_delete_days = desktop
        .get("sessionAutoDeleteDays")
        .and_then(Value::as_i64)
        .filter(|d| SESSION_AUTO_DELETE_DAY_CHOICES.contains(d))
        .unwrap_or(SESSION_AUTO_DELETE_DAYS_DEFAULT);
    let stored_notifications = doc.get("notifications").cloned().unwrap_or(Value::Null);

    json!({
        "notifications": stored_notifications,
        "notificationVolume": notification_volume,
        "dictationVocabulary": dictation_vocabulary,
        "startupView": startup_view,
        "sessionTabs": session_tabs,
        "nextMessageSuggestions": bool_or("nextMessageSuggestions", true),
        "terminalScrollback": terminal_scrollback,
        "autoCleanup": bool_or("autoCleanup", true),
        "sessionAutoArchiveDays": auto_archive_days,
        "sessionAutoDeleteDays": auto_delete_days,
    })
}

fn validate_harness_rules(rules: &Value) -> Result<Value, ConfigError> {
    if !matches!(rules, Value::Object(_) | Value::Array(_)) {
        return Err(invalid("rules", "JSON object or array of Harness rules"));
    }
    let serialized = serde_json::to_vec(rules).map_err(|_| invalid("rules", "valid JSON"))?;
    if serialized.len() > MAX_HARNESS_RULES_BYTES || serialized.contains(&0) {
        return Err(invalid("rules", format!("Harness rules payload up to {MAX_HARNESS_RULES_BYTES} bytes without NUL bytes")));
    }
    Ok(rules.clone())
}

impl Config {
    /// Reads the stored Harness configuration rules alongside the current config revision.
    pub fn read_harness_rules(&self) -> Value {
        let doc = self.full();
        let revision = self.revision();
        let rules = doc.get("harness").and_then(Value::as_object).and_then(|h| h.get("rules")).cloned().unwrap_or_else(|| json!([]));
        json!({ "revision": revision, "rules": rules })
    }

    /// Revision-checked edit of Harness configuration rules (`harness.rules`). Fails closed when
    /// `expected_revision` does not match the current revision.
    pub async fn edit_harness_rules(&self, expected_revision: u64, rules: Value) -> Result<Value, ConfigError> {
        let validated = validate_harness_rules(&rules)?;
        let current = self.revision();
        if current != expected_revision {
            return Err(invalid("expectedRevision", format!("current revision {current} (stale revision {expected_revision})")));
        }
        let revision_handle = self.clone();
        let next_rules = validated.clone();
        self.update(move |doc| {
            let live = revision_handle.revision();
            if live != expected_revision {
                return Err(invalid("expectedRevision", format!("current revision {live} (stale revision {expected_revision})")));
            }
            let mut harness = doc.get("harness").and_then(Value::as_object).cloned().unwrap_or_default();
            harness.insert("rules".to_owned(), next_rules);
            doc.insert("harness".to_owned(), Value::Object(harness));
            Ok(())
        })
        .await?;
        Ok(json!({ "revision": self.revision(), "rules": validated }))
    }

    /// Reads the desktop/user preference view alongside the current config revision.
    pub fn read_user_preferences(&self) -> Value {
        let doc = self.full();
        let revision = self.revision();
        json!({ "revision": revision, "preferences": read_preferences_from_doc(&doc) })
    }

    /// Revision-checked edit of supported user preferences (notifications, dictation vocabulary,
    /// startup view, session tabs, next-message suggestions, terminal scrollback, auto cleanup,
    /// and session retention days). Fails closed when `expected_revision` is stale or any field is
    /// invalid.
    pub async fn edit_user_preferences(&self, expected_revision: u64, patch: &Map<String, Value>) -> Result<Value, ConfigError> {
        if patch.is_empty() {
            return Err(invalid("preferences", "at least one preference setting"));
        }
        let current = self.revision();
        if current != expected_revision {
            return Err(invalid("expectedRevision", format!("current revision {current} (stale revision {expected_revision})")));
        }

        // Validate every field before entering the write transaction.
        let mut validated_desktop: Vec<(String, Value)> = Vec::new();
        let mut validated_notifications: Option<Value> = None;

        for (key, value) in patch {
            match key.as_str() {
                "notifications" => {
                    let stored = notifications::doc(value).ok_or_else(|| invalid("preferences.notifications", "{migratedAt, devices, overrides}"))?;
                    validated_notifications = Some(stored);
                }
                "notificationVolume" => {
                    let vol = notifications::safe_integer(value)
                        .filter(|n| (0..=NOTIFICATION_VOLUME_MAX).contains(n))
                        .ok_or_else(|| invalid("preferences.notificationVolume", format!("integer 0..={NOTIFICATION_VOLUME_MAX}")))?;
                    validated_desktop.push((key.clone(), Value::from(vol)));
                }
                "dictationVocabulary" => {
                    let vocab = normalize_dictation_vocabulary(Some(value))?;
                    validated_desktop.push((key.clone(), json!(vocab)));
                }
                "startupView" => {
                    let view = value
                        .as_str()
                        .filter(|v| STARTUP_VIEW_CHOICES.contains(v))
                        .ok_or_else(|| invalid("preferences.startupView", format!("one of {}", STARTUP_VIEW_CHOICES.join(", "))))?;
                    validated_desktop.push((key.clone(), Value::String(view.to_owned())));
                }
                "sessionTabs" => {
                    let tabs = value
                        .as_str()
                        .filter(|v| SESSION_TABS_CHOICES.contains(v))
                        .ok_or_else(|| invalid("preferences.sessionTabs", format!("one of {}", SESSION_TABS_CHOICES.join(", "))))?;
                    validated_desktop.push((key.clone(), Value::String(tabs.to_owned())));
                }
                "nextMessageSuggestions" | "autoCleanup" => {
                    let flag = value.as_bool().ok_or_else(|| invalid(&format!("preferences.{key}"), "boolean"))?;
                    validated_desktop.push((key.clone(), Value::Bool(flag)));
                }
                "terminalScrollback" => {
                    let lines = notifications::safe_integer(value)
                        .filter(|n| (TERMINAL_SCROLLBACK_MIN..=TERMINAL_SCROLLBACK_MAX).contains(n))
                        .ok_or_else(|| invalid("preferences.terminalScrollback", format!("integer {TERMINAL_SCROLLBACK_MIN}..={TERMINAL_SCROLLBACK_MAX}")))?;
                    validated_desktop.push((key.clone(), Value::from(lines)));
                }
                "sessionAutoArchiveDays" => {
                    let days = value
                        .as_i64()
                        .filter(|d| SESSION_AUTO_ARCHIVE_DAY_CHOICES.contains(d))
                        .ok_or_else(|| invalid("preferences.sessionAutoArchiveDays", format!("one of {SESSION_AUTO_ARCHIVE_DAY_CHOICES:?}")))?;
                    validated_desktop.push((key.clone(), Value::from(days)));
                }
                "sessionAutoDeleteDays" => {
                    let days = value
                        .as_i64()
                        .filter(|d| SESSION_AUTO_DELETE_DAY_CHOICES.contains(d))
                        .ok_or_else(|| invalid("preferences.sessionAutoDeleteDays", format!("one of {SESSION_AUTO_DELETE_DAY_CHOICES:?}")))?;
                    validated_desktop.push((key.clone(), Value::from(days)));
                }
                other => {
                    return Err(invalid(&format!("preferences.{other}"), "supported preference field"));
                }
            }
        }

        let revision_handle = self.clone();
        self.update(move |doc| {
            let live = revision_handle.revision();
            if live != expected_revision {
                return Err(invalid("expectedRevision", format!("current revision {live} (stale revision {expected_revision})")));
            }
            if !validated_desktop.is_empty() {
                let mut desktop = desktop_obj(doc);
                for (k, v) in validated_desktop {
                    desktop.insert(k, v);
                }
                doc.insert("desktop".to_owned(), Value::Object(desktop));
            }
            if let Some(notif) = validated_notifications {
                doc.insert("notifications".to_owned(), notif);
            }
            Ok(())
        })
        .await?;

        Ok(self.read_user_preferences())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use easyhub_core_api::mock::MockStatePublisher;

    use super::*;
    use crate::config::ConfigLanes;

    async fn open_test_config() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let tokens = easyhub_rt::testing::tokens();
        let lanes = ConfigLanes { read: tokens.interactive_io, write: tokens.durability_io };
        let (config, _) = Config::open(dir.path().join("easyhub-config.json"), Arc::new(MockStatePublisher::default()), lanes).await.unwrap();
        (dir, config)
    }

    #[tokio::test]
    async fn harness_rules_and_user_preferences_enforce_revision_checks_and_validation() {
        let (_dir, config) = open_test_config().await;

        let initial = config.read_harness_rules();
        let rev0 = initial["revision"].as_u64().unwrap();
        assert_eq!(initial["rules"], json!([]));

        // Stale revision fails closed.
        let stale = config.edit_harness_rules(rev0 + 99, json!([{"id": "r1"}])).await;
        assert!(matches!(stale, Err(ConfigError::InvalidParams { ref path, .. }) if path == "expectedRevision"));

        // Matching revision succeeds and advances revision.
        let saved = config.edit_harness_rules(rev0, json!([{"id": "r1", "action": "ask"}])).await.unwrap();
        let rev1 = saved["revision"].as_u64().unwrap();
        assert!(rev1 > rev0);
        assert_eq!(config.read_harness_rules()["rules"], json!([{"id": "r1", "action": "ask"}]));

        // Edit user preferences with matching revision.
        let prefs_patch = json!({
            "notificationVolume": 150,
            "dictationVocabulary": ["EasyHub", "Antigravity", "EasyHub"],
            "startupView": "sessions",
            "sessionTabs": "single",
            "nextMessageSuggestions": false,
            "terminalScrollback": 10000,
            "autoCleanup": false,
            "sessionAutoArchiveDays": 14,
            "sessionAutoDeleteDays": 30
        });
        let updated = config.edit_user_preferences(rev1, prefs_patch.as_object().unwrap()).await.unwrap();
        let rev2 = updated["revision"].as_u64().unwrap();
        assert!(rev2 > rev1);
        assert_eq!(updated["preferences"]["notificationVolume"], 150);
        assert_eq!(updated["preferences"]["dictationVocabulary"], json!(["EasyHub", "Antigravity"]));
        assert_eq!(updated["preferences"]["startupView"], "sessions");
        assert_eq!(updated["preferences"]["sessionTabs"], "single");
        assert_eq!(updated["preferences"]["nextMessageSuggestions"], false);
        assert_eq!(updated["preferences"]["terminalScrollback"], 10000);
        assert_eq!(updated["preferences"]["autoCleanup"], false);

        // Stale revision on preferences fails closed.
        let stale_prefs = config.edit_user_preferences(rev1, json!({"autoCleanup": true}).as_object().unwrap()).await;
        assert!(matches!(stale_prefs, Err(ConfigError::InvalidParams { ref path, .. }) if path == "expectedRevision"));

        // Invalid scrollback fails closed.
        let bad = config.edit_user_preferences(rev2, json!({"terminalScrollback": 5}).as_object().unwrap()).await;
        assert!(matches!(bad, Err(ConfigError::InvalidParams { ref path, .. }) if path == "preferences.terminalScrollback"));
    }
}

//! The canonical document: the retired discord channel key and the retired cookie import setting are dropped.

use serde_json::Value;

use super::super::Doc;
use super::canonicalize;

fn doc_of(value: &Value) -> Doc {
    value.as_object().cloned().unwrap_or_default()
}

/// `readConfig()`: the canonical document without the root generated marker.
fn read_config(raw: &Value) -> Value {
    let mut doc = canonicalize(doc_of(raw));
    doc.shift_remove("_generated");
    Value::Object(doc)
}

/// The Discord channel no longer exists: an old file's `channels.discord` (token included) is dropped on read, so the next
/// save does not write it back and nothing reads it.
#[test]
fn the_retired_discord_channel_key_is_dropped() {
    let raw = serde_json::json!({ "channels": { "discord": { "token": "x" }, "webhook": { "port": 3333 } } });
    assert_eq!(read_config(&raw), serde_json::json!({ "channels": { "webhook": { "port": 3333 } } }));
}

/// The cookie import is gone: an old file's `desktop.browserCookieAutoImport` loads, is dropped on read and is not written
/// back; the other desktop settings stay, and a `desktop` section it alone filled goes too.
#[test]
fn the_retired_cookie_auto_import_setting_is_dropped() {
    let stale = serde_json::json!({ "desktop": { "keepAwake": false, "browserCookieAutoImport": { "enabled": true, "profileId": "Default" } } });
    assert_eq!(read_config(&stale), serde_json::json!({ "desktop": { "keepAwake": false } }));
    let only = serde_json::json!({ "desktop": { "browserCookieAutoImport": { "enabled": false, "profileId": "" } } });
    assert_eq!(read_config(&only), serde_json::json!({}));
    // A second pass changes nothing, and an unrelated empty `desktop` section is left as it was.
    assert_eq!(read_config(&read_config(&stale)), read_config(&stale));
    assert_eq!(read_config(&serde_json::json!({ "desktop": {} })), serde_json::json!({ "desktop": {} }));
}

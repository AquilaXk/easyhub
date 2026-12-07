//! "Use this PC from other devices": the on/off switch and the PC's own name, persisted next to
//! the activation file (`main/remote-access-settings.ts`, `remote-activation.ts`). Turning access
//! off keeps every pairing; it only stops the relay leg. Without a saved switch an install follows
//! its activation, so existing installs keep working. The scope stays device-wide
//! (`global("remoteAccess")`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use easyhub_fsio::{ReadProof, WriteProof};
use easyhub_store::fsio::{Access, IoError, publish_file_with};
use serde::{Deserialize, Serialize};

// The names the migration gives 1.4.5's files in `<data>/remote` (`desktop_profile/plan.rs` FILE_KINDS): 1.4.5's
// `remote-access-settings.json` is `settings.json` there, and so on for every file of this crate.
const SETTINGS_FILE: &str = "settings.json";
const ACTIVATION_FILE: &str = "remote-activated.json";
/// Evidence of an earlier install: such an install counts as activated.
const LEGACY_EVIDENCE_FILES: [&str; 2] = ["device.json", "remote-client-trust.json"];
pub const MAX_REMOTE_PC_NAME_LENGTH: usize = 64;
pub const MAX_DEVICE_ALIAS_LENGTH: usize = 80;

/// What the settings page and the `remote` section show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub enabled: bool,
    pub name: String,
    pub default_name: String,
}

/// One coherent read of the settings file: the view, the explicit-off switch and the device aliases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsSnapshot {
    pub view: SettingsView,
    pub disabled: bool,
    pub aliases: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Local nicknames for paired devices, keyed by credential id.
    #[serde(skip_serializing_if = "Option::is_none")]
    device_aliases: Option<BTreeMap<String, String>>,
}

pub struct AccessSettings {
    dir: PathBuf,
    default_name: Arc<dyn Fn() -> String + Send + Sync>,
    migrated_activation: bool,
    /// One write at a time, and a read never sees half of one; also holds the last coherent
    /// snapshot observed under this lock so synchronous callers never overwrite or read out of order.
    writes: Mutex<Option<SettingsSnapshot>>,
}

fn clip(text: &str, max: usize) -> String {
    easyhub_js::slice_utf16(easyhub_js::js_trim(text), max)
}

impl AccessSettings {
    /// `default_name` is the OS host name; it is clipped to the name limit.
    pub fn new(dir: impl Into<PathBuf>, default_name: Arc<dyn Fn() -> String + Send + Sync>) -> Self {
        Self { dir: dir.into(), default_name, migrated_activation: false, writes: Mutex::new(None) }
    }

    /// The profile migration puts the activation stamp in the core config, not in `dir`.
    pub fn with_migrated_activation(mut self, activated: bool) -> Self {
        self.migrated_activation = activated;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn default_name(&self) -> String {
        easyhub_js::slice_utf16(&(self.default_name)(), MAX_REMOTE_PC_NAME_LENGTH)
    }

    /// Conservative fallback used only for UI/display paths before any lane read has succeeded:
    /// assumes remote access is off and disabled so an unread disk state can never appear active.
    pub fn fallback_snapshot(&self) -> SettingsSnapshot {
        let name = self.default_name();
        SettingsSnapshot { view: SettingsView { enabled: false, name: name.clone(), default_name: name }, disabled: true, aliases: BTreeMap::new() }
    }

    /// The last coherent snapshot observed on a lane, or [`Self::fallback_snapshot`] before any lane
    /// read/write has run. Restricted to UI/display and synchronous hold paths; control boundaries
    /// must read through the durability lane and fail closed on error.
    pub fn cached_snapshot(&self) -> SettingsSnapshot {
        let cached = self.writes.lock().unwrap_or_else(PoisonError::into_inner).clone();
        cached.unwrap_or_else(|| self.fallback_snapshot())
    }

    fn load<P: ReadProof>(&self, lane: &P) -> Stored {
        let Ok(bytes) = easyhub_fsio::read(lane, self.dir.join(SETTINGS_FILE)) else { return Stored::default() };
        // Node cuts the name and the aliases by UTF-16 units, so its file can hold half an emoji (U+FFFD here).
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&easyhub_js::json_well_formed(&bytes)) else { return Stored::default() };
        Stored {
            enabled: value.get("enabled").and_then(serde_json::Value::as_bool),
            name: value.get("name").and_then(serde_json::Value::as_str).map(str::to_owned),
            device_aliases: value
                .get("deviceAliases")
                .and_then(serde_json::Value::as_object)
                .map(|map| map.iter().filter_map(|(id, alias)| alias.as_str().filter(|a| !a.is_empty()).map(|a| (id.clone(), a.to_owned()))).collect()),
        }
    }

    fn save(&self, stored: &Stored) -> Result<(), IoError> {
        publish_file_with(&self.dir.join(SETTINGS_FILE), &serde_json::to_vec(stored).unwrap_or_default(), Access::OwnerOnly)
    }

    fn view_unlocked<P: WriteProof>(&self, lane: &P, stored: &Stored) -> SettingsView {
        SettingsView {
            enabled: stored.enabled.unwrap_or_else(|| self.is_activated_unlocked(lane)),
            name: stored.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| self.default_name()),
            default_name: self.default_name(),
        }
    }

    fn build_snapshot_unlocked<P: WriteProof>(&self, lane: &P, stored: Stored) -> SettingsSnapshot {
        let view = self.view_unlocked(lane, &stored);
        let disabled = stored.enabled == Some(false);
        let aliases = stored.device_aliases.unwrap_or_default();
        SettingsSnapshot { view, disabled, aliases }
    }

    fn update_snapshot<P: WriteProof>(&self, lane: &P, patch: impl FnOnce(&mut Stored)) -> Result<SettingsSnapshot, IoError> {
        let mut cache = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = self.load(lane);
        patch(&mut next);
        if next.name.as_deref() == Some("") {
            next.name = None;
        }
        self.save(&next)?;
        let snap = self.build_snapshot_unlocked(lane, next);
        *cache = Some(snap.clone());
        Ok(snap)
    }

    pub fn read<P: WriteProof>(&self, lane: &P) -> SettingsView {
        self.snapshot(lane).view
    }

    pub fn snapshot<P: WriteProof>(&self, lane: &P) -> SettingsSnapshot {
        let mut cache = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let stored = self.load(lane);
        let snap = self.build_snapshot_unlocked(lane, stored);
        *cache = Some(snap.clone());
        snap
    }

    /// True only when the user switched access off; an install that never chose is not "off", so
    /// its first explicit remote action can still activate it.
    pub fn disabled<P: ReadProof>(&self, lane: &P) -> bool {
        self.load(lane).enabled == Some(false)
    }

    pub fn set_enabled<P: WriteProof>(&self, lane: &P, enabled: bool) -> Result<SettingsView, IoError> {
        Ok(self.update_snapshot(lane, |stored| stored.enabled = Some(enabled))?.view)
    }

    /// Trims to 64 characters; empty resets to the OS host name.
    pub fn set_name<P: WriteProof>(&self, lane: &P, name: &str) -> Result<SettingsView, IoError> {
        Ok(self.set_name_snapshot(lane, name)?.view)
    }

    /// Like [`Self::set_name`], returning the full coherent snapshot captured under the write lock.
    pub fn set_name_snapshot<P: WriteProof>(&self, lane: &P, name: &str) -> Result<SettingsSnapshot, IoError> {
        let name = clip(name, MAX_REMOTE_PC_NAME_LENGTH);
        self.update_snapshot(lane, |stored| stored.name = Some(name))
    }

    /// Local nicknames of paired devices by credential id.
    pub fn device_aliases<P: ReadProof>(&self, lane: &P) -> BTreeMap<String, String> {
        self.load(lane).device_aliases.unwrap_or_default()
    }

    /// Trims to 80 characters; empty clears the alias. Returns the full map.
    pub fn set_device_alias<P: WriteProof>(&self, lane: &P, client_id: &str, alias: &str) -> Result<BTreeMap<String, String>, IoError> {
        Ok(self.set_device_alias_snapshot(lane, client_id, alias)?.aliases)
    }

    /// Like [`Self::set_device_alias`], returning the full coherent snapshot captured under the write lock.
    pub fn set_device_alias_snapshot<P: WriteProof>(&self, lane: &P, client_id: &str, alias: &str) -> Result<SettingsSnapshot, IoError> {
        let alias = clip(alias, MAX_DEVICE_ALIAS_LENGTH);
        self.update_snapshot(lane, |stored| {
            let aliases = stored.device_aliases.get_or_insert_with(BTreeMap::new);
            if alias.is_empty() {
                aliases.remove(client_id);
            } else {
                aliases.insert(client_id.to_owned(), alias);
            }
        })
    }

    fn is_activated_unlocked<P: WriteProof>(&self, lane: &P) -> bool {
        if self.migrated_activation || easyhub_fsio::exists(lane, self.dir.join(ACTIVATION_FILE)).unwrap_or(false) {
            return true;
        }
        if LEGACY_EVIDENCE_FILES.iter().any(|name| easyhub_fsio::exists(lane, self.dir.join(name)).unwrap_or(false)) {
            let _ = self.activate_unlocked(lane);
            return true;
        }
        false
    }

    /// Whether this install has ever used remote access. A fresh install must not register on the
    /// relay (trust-on-first-use) until the user asks for it; an install that already holds a
    /// relay identity or the legacy client-trust file counts as activated.
    pub fn is_activated<P: WriteProof>(&self, lane: &P) -> bool {
        let _guard = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        self.is_activated_unlocked(lane)
    }

    fn activate_unlocked<P: WriteProof>(&self, lane: &P) -> Result<(), IoError> {
        let path = self.dir.join(ACTIVATION_FILE);
        if easyhub_fsio::exists(lane, &path).unwrap_or(false) {
            return Ok(());
        }
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        publish_file_with(&path, format!("{{\"activatedAt\":{at}}}").as_bytes(), Access::OwnerOnly)
    }

    /// Only presence is ever read: an activated install is not rewritten.
    pub fn activate<P: WriteProof>(&self, lane: &P) -> Result<(), IoError> {
        let mut cache = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        self.activate_unlocked(lane)?;
        let stored = self.load(lane);
        *cache = Some(self.build_snapshot_unlocked(lane, stored));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_file_cut_inside_an_emoji_keeps_every_field_and_survives_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        // A name and an alias cut by UTF-16 units leave half an emoji: a lone surrogate escape in the file.
        let name = format!("{}\\ud83d", "n".repeat(63));
        let alias = format!("{}\\ud83d", "a".repeat(79));
        let body = format!("{{\"enabled\":false,\"name\":\"{name}\",\"deviceAliases\":{{\"c1\":\"{alias}\"}}}}");
        easyhub_testkit::write(dir.path().join(SETTINGS_FILE), body);
        let settings = AccessSettings::new(dir.path(), Arc::new(|| "HOST".to_owned()));
        let lane = &easyhub_fsio::Unlaned;
        let view = settings.read(lane);
        assert!(!view.enabled);
        assert_eq!(view.name, format!("{}\u{fffd}", "n".repeat(63)));
        assert_eq!(settings.device_aliases(lane).get("c1"), Some(&format!("{}\u{fffd}", "a".repeat(79))));
        settings.set_device_alias(lane, "c2", "second").unwrap();
        let after = settings.device_aliases(lane);
        assert_eq!(after.get("c2").map(String::as_str), Some("second"));
        assert_eq!(after.get("c1"), Some(&format!("{}\u{fffd}", "a".repeat(79))));
        assert!(!settings.read(lane).enabled && settings.read(lane).name.starts_with("nnn"));
    }

    #[test]
    fn cached_snapshot_tracks_every_serialized_mutation_and_activation() {
        let dir = tempfile::tempdir().unwrap();
        let settings = AccessSettings::new(dir.path(), Arc::new(|| "HOST".to_owned()));
        let lane = &easyhub_fsio::Unlaned;

        // Before any lane read/write, cached_snapshot falls back conservatively (off and disabled),
        // even for a migrated install whose disk settings have not been read yet.
        let initial = settings.cached_snapshot();
        assert!(!initial.view.enabled && initial.disabled && initial.view.name == "HOST" && initial.aliases.is_empty());
        let migrated = AccessSettings::new(dir.path(), Arc::new(|| "HOST".to_owned())).with_migrated_activation(true);
        let migrated_fallback = migrated.cached_snapshot();
        assert!(!migrated_fallback.view.enabled && migrated_fallback.disabled);

        // Activation updates the cached snapshot under the write lock without deadlocking.
        settings.activate(lane).unwrap();
        assert!(settings.cached_snapshot().view.enabled);

        let named = settings.set_name_snapshot(lane, "Desk").unwrap();
        assert_eq!(named.view.name, "Desk");
        assert_eq!(settings.cached_snapshot(), named);

        let aliased = settings.set_device_alias_snapshot(lane, "c1", "Phone").unwrap();
        assert_eq!(aliased.aliases.get("c1").map(String::as_str), Some("Phone"));
        assert_eq!(settings.cached_snapshot(), aliased);

        settings.set_enabled(lane, false).unwrap();
        let disabled = settings.cached_snapshot();
        assert!(!disabled.view.enabled && disabled.disabled);
        assert_eq!(disabled.view.name, "Desk");
        assert_eq!(disabled.aliases.get("c1").map(String::as_str), Some("Phone"));
    }
}

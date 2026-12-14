//! Software SAS (`SoftwareSASGeneration`) policy decision, crash-recovery marker, and restoration.

use serde::{Deserialize, Serialize};

/// `HKLM\…\Policies\System` value that decides who may call `SendSAS`: 0 none,
/// 1 services, 2 Ease of Access (uiAccess) apps, 3 both — the "Disable or
/// enable software Secure Attention Sequence" policy that the `SendSAS` docs
/// name (https://learn.microsoft.com/windows/win32/api/sas/nf-sas-sendsas).
pub const SOFTWARE_SAS_POLICY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
pub const SOFTWARE_SAS_POLICY_VALUE: &str = "SoftwareSASGeneration";
/// The value that lets services simulate the SAS.
pub const SOFTWARE_SAS_SERVICES: u32 = 1;

/// What the service may do about the software-SAS policy before `SendSAS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SasPolicy {
    /// Services are already allowed (1 or 3): send as is.
    Allowed,
    /// Nobody set the policy: set it to services-only for the one call and
    /// delete it afterwards, leaving the machine as it was.
    EnableTemporarily,
    /// An administrator set it to exclude services (0, 2, or a value this
    /// build does not know): never overridden; reported as
    /// `sas_disabled_by_policy`.
    DisabledByPolicy,
}

/// Decide from the current `SoftwareSASGeneration` value (`None` = absent).
pub fn sas_policy(software_sas_generation: Option<u32>) -> SasPolicy {
    match software_sas_generation {
        None => SasPolicy::EnableTemporarily,
        Some(1) | Some(3) => SasPolicy::Allowed,
        Some(_) => SasPolicy::DisabledByPolicy,
    }
}

/// Schema of the [`SasPolicyMarker`] file.
const SAS_MARKER_SCHEMA: u32 = 1;

/// The service's record that **it created** `SoftwareSASGeneration`, and with
/// which value. Written durably *before* the value is set, so no crash can
/// leave a value of ours that no marker names; resolved (and removed) right
/// after the SAS, and at the next service start if the service died first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SasPolicyMarker {
    pub schema: u32,
    /// The registry key and value the marker is about.
    pub key: String,
    pub value: String,
    /// The DWORD the service wrote.
    pub wrote: u32,
}

impl SasPolicyMarker {
    pub fn new(wrote: u32) -> Self {
        SasPolicyMarker { schema: SAS_MARKER_SCHEMA, key: SOFTWARE_SAS_POLICY_KEY.into(), value: SOFTWARE_SAS_POLICY_VALUE.into(), wrote }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("the SAS marker always serializes")
    }

    /// The value the service wrote, if `text` is a marker of ours (this
    /// schema, this key and value); `None` for anything else — including a
    /// marker torn by a crash while it was being written, which, written
    /// before the value, proves the value was never set.
    pub fn ours(text: &str) -> Option<u32> {
        let marker: SasPolicyMarker = serde_json::from_str(text).ok()?;
        (marker.schema == SAS_MARKER_SCHEMA && marker.key == SOFTWARE_SAS_POLICY_KEY && marker.value == SOFTWARE_SAS_POLICY_VALUE).then_some(marker.wrote)
    }
}

/// The registry value and the service's marker, abstracted so the ownership
/// rules are tested against a fake registry.
pub trait SasPolicyStore {
    /// The current `SoftwareSASGeneration`; `None` when absent.
    fn value(&mut self) -> Result<Option<u32>, String>;
    fn set_value(&mut self, data: u32) -> Result<(), String>;
    fn delete_value(&mut self) -> Result<(), String>;
    /// The marker's text; `None` when there is none.
    fn marker(&mut self) -> Result<Option<String>, String>;
    /// Write the marker durably: it must be on disk before the value is set.
    fn write_marker(&mut self, text: &str) -> Result<(), String>;
    fn clear_marker(&mut self) -> Result<(), String>;
}

/// How a marker was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SasCleanup {
    /// No marker: nothing of ours to undo.
    Nothing,
    /// The value still held what we wrote: removed.
    Removed,
    /// The value no longer holds what we wrote — an administrator changed or
    /// removed it (current value attached): left as it is.
    LeftAlone(Option<u32>),
    /// The marker is not ours (torn or foreign): the registry is untouched.
    UnrecognizedMarker,
}

/// Resolve the marker, if any: delete the value **only** if the marker is
/// ours and the value still equals what it records; then clear the marker.
/// A failed deletion keeps the marker, so the next attempt (next SAS, next
/// service start) retries.
pub fn restore_software_sas(store: &mut impl SasPolicyStore) -> Result<SasCleanup, String> {
    let Some(text) = store.marker()? else {
        return Ok(SasCleanup::Nothing);
    };
    let outcome = match SasPolicyMarker::ours(&text) {
        None => SasCleanup::UnrecognizedMarker,
        Some(wrote) => match store.value()? {
            Some(current) if current == wrote => {
                store.delete_value()?;
                SasCleanup::Removed
            }
            other => SasCleanup::LeftAlone(other),
        },
    };
    store.clear_marker()?;
    Ok(outcome)
}

/// How a SAS was sent by [`send_sas_under_policy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SasSent {
    /// Services were already allowed: the policy was not touched.
    AsConfigured,
    /// Sent under a value the service created; how it was cleaned up.
    Temporarily(Result<SasCleanup, String>),
}

/// Send a SAS (`send`) under the software-SAS policy, owning any change:
///
/// 1. A marker an earlier attempt left is resolved first, so the decision
///    reads the administrator's value, not a leftover of ours.
/// 2. Services allowed (1 or 3): send, touching nothing. Excluded (0, 2, or
///    unknown): refuse (`sas_disabled_by_policy`), touching nothing.
/// 3. Absent: record the marker, then set services-only, send, and resolve
///    the marker ([`restore_software_sas`]) — removing the value only if it
///    still holds ours. A value that existed before is never written or
///    removed.
pub fn send_sas_under_policy(store: &mut impl SasPolicyStore, send: impl FnOnce() -> Result<(), String>) -> Result<SasSent, String> {
    restore_software_sas(store)?;
    match sas_policy(store.value()?) {
        SasPolicy::DisabledByPolicy => Err("sas_disabled_by_policy: SoftwareSASGeneration excludes services; left as set".into()),
        SasPolicy::Allowed => send().map(|()| SasSent::AsConfigured),
        SasPolicy::EnableTemporarily => {
            store.write_marker(&SasPolicyMarker::new(SOFTWARE_SAS_SERVICES).to_json())?;
            let sent = store.set_value(SOFTWARE_SAS_SERVICES).and_then(|()| send());
            let cleanup = restore_software_sas(store);
            match (sent, cleanup) {
                (Ok(()), cleanup) => Ok(SasSent::Temporarily(cleanup)),
                (Err(error), Ok(_)) => Err(error),
                (Err(error), Err(cleanup)) => Err(format!("{error}; removing the temporary value failed: {cleanup} (marker kept)")),
            }
        }
    }
}

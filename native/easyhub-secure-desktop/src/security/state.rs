//! Install secret, mutual challenge-response HMAC tags, and the on-disk install state.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rand::RngCore;
use serde::{Deserialize, Serialize};

use super::grants::{CONTROLLER_KEY_BYTES, decode_controller_key};
use super::sddl::is_sid_literal;
use crate::paths::STATE_SCHEMA_VERSION;

/// 256-bit install secret. Large enough that it is never guessed; it is
/// defense-in-depth behind the pipe DACL, not the only gate.
pub const SECRET_BYTES: usize = 32;

/// The install state persisted under the ACL-protected state directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    /// On-disk schema version; a newer helper refuses an unknown schema.
    pub schema: u32,
    /// The EasyHub product/helper version that performed the install.
    pub product_version: String,
    /// SID (string form, e.g. `S-1-5-21-...`) of the user who opted in. The
    /// pipe and state-file DACLs grant exactly this SID and SYSTEM.
    pub user_sid: String,
    /// Base64 of the 32-byte install secret.
    pub secret: String,
    /// The app-facing pipe name the helper serves.
    pub pipe_name: String,
    /// Unix-epoch milliseconds the install completed.
    pub installed_at_ms: u64,
    /// The paired phones' control-grant public keys, one per paired phone,
    /// enrolled by an admin-gated `install`/`enroll` (elevated UAC, or the
    /// credential-logon path): base64url, unpadded, of the 65-byte uncompressed
    /// P-256 point. The helper accepts new input and `sas` only under a grant
    /// one of these keys signed ([`super::GrantBook`]); with none enrolled it refuses
    /// them all. The state file is writable by SYSTEM and Administrators only,
    /// so a process of the installing user can read these keys but never add or
    /// remove one — enrolling a key requires the elevated or logon path, which
    /// is the privilege-escalation guard (a same-user process must not be able
    /// to add a key and then drive its own UAC prompt).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controller_keys: Vec<String>,
    /// The app-delegation policy (the "approve once, then paired phones
    /// auto-enroll" model). Absent/`default` on installs that did not opt in,
    /// which reads as delegation disabled.
    #[serde(default, skip_serializing_if = "DelegationPolicy::is_default")]
    pub delegation: DelegationPolicy,
}

/// How the genuine signed EasyHub app may enroll/revoke phone keys **without
/// elevation** after a one-time elevated opt-in.
///
/// Stored only in the SYSTEM/Administrators-writable install state, never as a
/// bearer secret the app holds: the app asks the service and the service
/// decides. Only an elevated path ([`InstallState::enable_delegation`], reached
/// from the elevated `install`) can set `enabled`, so no unelevated process can
/// grant itself delegation — a same-user process cannot write this file. The
/// service re-reads it on every delegated request, so
/// [`InstallState::disable_delegation`] takes effect at once, across reconnect
/// and reboot; re-enabling after a disable needs elevation again (another
/// `install`).
///
/// It is an explicit, permanent delegation to the authorized app: approving it
/// trusts the app as it runs on this PC. The residual risk is documented in the
/// crate README Security section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DelegationPolicy {
    /// Whether delegated (unelevated, app-authorized) enroll/revoke is allowed.
    pub enabled: bool,
    /// The authorized app's exact Authenticode signer subject DN, captured from
    /// the release signer pin at opt-in. The service verifies the calling
    /// EXE's signer against this (plus the profile EKU) before honoring a
    /// delegated request. `None` on a never-delegated install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_subject: Option<String>,
    /// The authorized app's Artifact Signing certificate-profile EKU, captured
    /// with the subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_profile_eku: Option<String>,
}

impl DelegationPolicy {
    /// A default (never-opted-in) policy, not serialized so the on-disk state of
    /// an install that never delegated is unchanged.
    pub fn is_default(&self) -> bool {
        !self.enabled && self.app_subject.is_none() && self.app_profile_eku.is_none()
    }

    /// The authorized app signer (subject + profile EKU) when delegation is
    /// enabled and both were recorded; `None` otherwise. The service uses this
    /// to decide; `None` means no delegated request is honored.
    pub fn authorized_signer(&self) -> Option<(&str, &str)> {
        if !self.enabled {
            return None;
        }
        match (self.app_subject.as_deref(), self.app_profile_eku.as_deref()) {
            (Some(subject), Some(eku)) => Some((subject, eku)),
            _ => None,
        }
    }
}

/// The maximum number of enrolled phone keys. Reuses the relay's cap on clients
/// paired to one desktop, `MAX_PAIRED_CLIENTS_PER_DEVICE` (256) in
/// `apps/relay/lib/device-store-auth.mjs`, so the helper never holds more keys
/// than the relay would ever pair to this PC.
pub const MAX_CONTROLLER_KEYS: usize = 256;

impl InstallState {
    pub fn new(product_version: &str, user_sid: &str, pipe_name: &str, installed_at_ms: u64) -> Self {
        InstallState {
            schema: STATE_SCHEMA_VERSION,
            product_version: product_version.to_string(),
            user_sid: user_sid.to_string(),
            secret: generate_secret(),
            pipe_name: pipe_name.to_string(),
            installed_at_ms,
            controller_keys: Vec::new(),
            delegation: DelegationPolicy::default(),
        }
    }

    /// Opt in to app delegation, recording the authorized app signer (subject +
    /// Artifact Signing profile EKU). Only the elevated `install` reaches this,
    /// which is the privilege-escalation guard: the state file an unelevated
    /// process can read it cannot write.
    pub fn enable_delegation(&mut self, app_subject: &str, app_profile_eku: &str) {
        self.delegation = DelegationPolicy { enabled: true, app_subject: Some(app_subject.to_string()), app_profile_eku: Some(app_profile_eku.to_string()) };
    }

    /// Disable delegation (a security disable). The recorded app identity is
    /// kept for audit, but no delegated request is honored until an elevated
    /// `install` enables it again.
    pub fn disable_delegation(&mut self) {
        self.delegation.enabled = false;
    }

    /// Enroll each of `keys` (see [`Self::enroll_key`]). Used when `install`
    /// is given zero or more `--controller-key` values.
    pub fn with_controller_keys(mut self, keys: &[String]) -> Result<Self, String> {
        for key in keys {
            self.enroll_key(key)?;
        }
        Ok(self)
    }

    /// Add one phone's control-grant key, if not already enrolled and the cap
    /// is not reached. Returns whether it was newly added. Refuses anything
    /// that is not an uncompressed P-256 point, and refuses once
    /// [`MAX_CONTROLLER_KEYS`] keys are enrolled.
    pub fn enroll_key(&mut self, key: &str) -> Result<bool, String> {
        let point = decode_controller_key(key).ok_or("controller key is not an uncompressed P-256 point")?;
        if self.controller_keys.iter().any(|enrolled| decode_controller_key(enrolled) == Some(point)) {
            return Ok(false);
        }
        if self.controller_keys.len() >= MAX_CONTROLLER_KEYS {
            return Err(format!("the helper already has the maximum of {MAX_CONTROLLER_KEYS} enrolled phone keys"));
        }
        self.controller_keys.push(key.trim().to_string());
        Ok(true)
    }

    /// Remove one phone's key (matched as a decoded point, so padding or case
    /// of the base64url does not matter). Returns whether a key was removed.
    /// The others are kept.
    pub fn revoke_key(&mut self, key: &str) -> bool {
        let Some(point) = decode_controller_key(key) else {
            return false;
        };
        let before = self.controller_keys.len();
        self.controller_keys.retain(|enrolled| decode_controller_key(enrolled) != Some(point));
        self.controller_keys.len() != before
    }

    /// Whether `key` is one of the enrolled keys (compared as decoded points).
    pub fn is_key_enrolled(&self, key: &str) -> bool {
        match decode_controller_key(key) {
            Some(point) => self.controller_keys.iter().any(|enrolled| decode_controller_key(enrolled) == Some(point)),
            None => false,
        }
    }

    /// The enrolled controller keys, decoded; empty when none is enrolled. The
    /// helper verifies a grant against every one of these.
    pub fn controller_keys_bytes(&self) -> Vec<[u8; CONTROLLER_KEY_BYTES]> {
        self.controller_keys.iter().filter_map(|key| decode_controller_key(key)).collect()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("install state always serializes")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let state: InstallState = serde_json::from_str(text).map_err(|error| format!("invalid install state: {error}"))?;
        if state.schema != STATE_SCHEMA_VERSION {
            return Err(format!("install state schema {} is not supported (expected {STATE_SCHEMA_VERSION})", state.schema));
        }
        if BASE64.decode(state.secret.trim()).map(|s| s.len()) != Ok(SECRET_BYTES) {
            return Err("install state secret is malformed".into());
        }
        if !is_sid_literal(&state.user_sid) {
            return Err("install state user SID is malformed".into());
        }
        if state.controller_keys.iter().any(|key| decode_controller_key(key).is_none()) {
            return Err("install state controller key is malformed".into());
        }
        if state.controller_keys.len() > MAX_CONTROLLER_KEYS {
            return Err(format!("install state has more than the maximum of {MAX_CONTROLLER_KEYS} controller keys"));
        }
        Ok(state)
    }
}

/// A fresh base64-encoded 256-bit secret from the OS CSPRNG.
pub fn generate_secret() -> String {
    let mut bytes = [0u8; SECRET_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    BASE64.encode(bytes)
}

/// Constant-time comparison of two secret strings. Length differences short
/// out, but the byte comparison over the shared prefix does not branch on
/// content, so a same-length guess cannot be timed character by character.
pub fn secret_matches(expected: &str, candidate: &str) -> bool {
    let a = expected.as_bytes();
    let b = candidate.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Length of each handshake nonce, in bytes. 128 bits is ample to make nonce
/// reuse (and therefore a replayed tag) negligible across the lifetime of an
/// install.
pub const NONCE_BYTES: usize = 16;

/// Domain-separation labels for the two directions of the challenge-response.
/// The server's tag and the client's tag cover different labels so one can
/// never be replayed as the other. These are the literal ASCII bytes named in
/// the IPC spec's handshake section.
pub const SERVER_LABEL: &[u8] = b"server";
pub const CLIENT_LABEL: &[u8] = b"client";

/// A fresh base64 nonce for the challenge-response handshake.
pub fn generate_nonce() -> String {
    let mut bytes = [0u8; NONCE_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    BASE64.encode(bytes)
}

/// Decode a base64 nonce, accepting only the exact nonce length so a peer
/// cannot steer the HMAC input with an over- or under-sized value.
pub fn decode_nonce(encoded: &str) -> Option<Vec<u8>> {
    let bytes = BASE64.decode(encoded.trim()).ok()?;
    (bytes.len() == NONCE_BYTES).then_some(bytes)
}

/// The raw HMAC key: the 32 secret bytes (the stored secret is their base64).
/// An unparseable secret yields an empty key, which simply never matches a
/// legitimate peer; `InstallState::from_json` already rejects a malformed
/// secret before the helper runs.
pub fn secret_key(secret_b64: &str) -> Vec<u8> {
    BASE64.decode(secret_b64.trim()).unwrap_or_default()
}

/// `HMAC-SHA256(key, label ‖ first ‖ second)`, base64-encoded. The fixed-length
/// nonces make the concatenation unambiguous.
pub fn auth_tag(secret_b64: &str, label: &[u8], first: &[u8], second: &[u8]) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&secret_key(secret_b64)).expect("HMAC accepts a key of any length");
    mac.update(label);
    mac.update(first);
    mac.update(second);
    BASE64.encode(mac.finalize().into_bytes())
}

/// The server's proof it knows the secret: `HMAC(secret, "server" ‖ client ‖
/// server)`. Sent before the client proves anything, so the client aborts
/// without ever revealing its own tag if this fails.
pub fn server_auth_tag(secret_b64: &str, client_nonce: &[u8], server_nonce: &[u8]) -> String {
    auth_tag(secret_b64, SERVER_LABEL, client_nonce, server_nonce)
}

/// The client's proof it knows the secret: `HMAC(secret, "client" ‖ server ‖
/// client)`. A different label and nonce order than the server's tag, so
/// neither can be replayed as the other.
pub fn client_auth_tag(secret_b64: &str, server_nonce: &[u8], client_nonce: &[u8]) -> String {
    auth_tag(secret_b64, CLIENT_LABEL, server_nonce, client_nonce)
}

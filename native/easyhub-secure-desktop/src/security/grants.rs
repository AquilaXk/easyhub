//! Control grants: challenge cadence, payload construction, `GrantBook`, and CNG P-256 verification.

use std::time::{Duration, Instant};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD},
};
use rand::RngCore;

use super::state::{NONCE_BYTES, decode_nonce};

/// An enrolled controller key: the uncompressed P-256 point `0x04 ‖ X ‖ Y`
/// that Web Crypto's `exportKey('raw', …)` produces.
pub const CONTROLLER_KEY_BYTES: usize = 65;

/// A grant signature: ECDSA P-256 over SHA-256 in IEEE P1363 form (`r ‖ s`),
/// which is what Web Crypto's `sign({name: 'ECDSA', hash: 'SHA-256'}, …)`
/// returns and what CNG's `BCryptVerifySignature` takes.
pub const GRANT_SIGNATURE_BYTES: usize = 64;

/// Domain-separation prefix of the signed grant payload, so a signature made
/// for anything else can never verify as a grant.
pub const GRANT_CONTEXT: &[u8] = b"easyhub-secure-desktop-grant-v1";

/// How often the helper issues a fresh challenge while control is active: the
/// relay's liveness probe, `DESKTOP_LIVENESS_PROBE_MS` (2 s,
/// `apps/relay/lib/relay-legs.mjs`) — the time a silent leg gets to answer a
/// ping. Grants ride the path that carries the phone's input, so the phone
/// proves it is still signing at the rate the relay proves a leg is alive.
pub const GRANT_REFRESH: Duration = Duration::from_secs(2);

/// The relay's `DESKTOP_HANDSHAKE_STALL_MS` (4 s, same file): how long a leg
/// may miss a turn before it is probed.
const RELAY_HANDSHAKE_STALL: Duration = Duration::from_secs(4);

/// How long a grant stays live, measured on the helper's monotonic clock from
/// when the helper **issued** the challenge it answers — never from a phone
/// timestamp, so clock skew cannot stretch it and an app that sits on a signed
/// grant only burns its life. It is the relay's bound on a silent leg,
/// `DESKTOP_HANDSHAKE_STALL_MS` + `DESKTOP_LIVENESS_PROBE_MS` = 6 s: the
/// longest a missed turn is tolerated before the relay closes the leg. So a
/// grant outlives a missed refresh exactly as long as the path itself would
/// stay up, and stops authorizing input once the path would be dropped. It is
/// also the longest a same-user process could keep injecting after the phone
/// stops signing. `secure-desktop-grant.test.mjs` pins both values to the
/// relay constants.
pub const GRANT_LIFETIME: Duration = Duration::from_secs(RELAY_HANDSHAKE_STALL.as_secs() + GRANT_REFRESH.as_secs());

/// Base64 (standard alphabet, padded) of raw bytes — the wire form of nonces
/// and challenges.
pub fn encode_nonce(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

/// A fresh random challenge of [`NONCE_BYTES`].
pub fn generate_challenge() -> Vec<u8> {
    let mut bytes = vec![0u8; NONCE_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

/// Decode an enrolled controller key (base64url, unpadded), accepting only an
/// uncompressed 65-byte point.
pub fn decode_controller_key(encoded: &str) -> Option<[u8; CONTROLLER_KEY_BYTES]> {
    let bytes = URL_SAFE_NO_PAD.decode(encoded.trim()).ok()?;
    let key: [u8; CONTROLLER_KEY_BYTES] = bytes.try_into().ok()?;
    (key[0] == 0x04).then_some(key)
}

/// The exact bytes the phone signs:
/// `"easyhub-secure-desktop-grant-v1" ‖ 0x00 ‖ connectionNonce(16) ‖
/// challenge(16) ‖ epoch (u64 big-endian)`. Fixed-length fields keep it
/// unambiguous.
pub fn grant_payload(connection_nonce: &[u8], challenge: &[u8], epoch: u64) -> Vec<u8> {
    let mut payload = Vec::with_capacity(GRANT_CONTEXT.len() + 1 + 2 * NONCE_BYTES + 8);
    payload.extend_from_slice(GRANT_CONTEXT);
    payload.push(0);
    payload.extend_from_slice(connection_nonce);
    payload.extend_from_slice(challenge);
    payload.extend_from_slice(&epoch.to_be_bytes());
    payload
}

/// Why a grant was refused. Each maps to a stable `error` code for the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantRefusal {
    /// The challenge or signature is not well-formed base64 of the right size.
    Malformed,
    /// The challenge was never issued on this connection, or was already used
    /// (one shot: replays land here).
    UnknownChallenge,
    /// The challenge is older than [`GRANT_LIFETIME`].
    Expired,
    /// No video run has been declared yet.
    NoEpoch,
    /// Signed for a different video run than the current one.
    WrongEpoch,
    /// The signature does not verify under the enrolled key.
    BadSignature,
}

impl GrantRefusal {
    pub fn code(self) -> &'static str {
        match self {
            GrantRefusal::Malformed => "grant_malformed",
            GrantRefusal::UnknownChallenge => "grant_unknown_challenge",
            GrantRefusal::Expired => "grant_expired_challenge",
            GrantRefusal::NoEpoch => "grant_no_video_run",
            GrantRefusal::WrongEpoch => "grant_wrong_video_run",
            GrantRefusal::BadSignature => "grant_bad_signature",
        }
    }
}

pub(super) struct OpenChallenge {
    bytes: Vec<u8>,
    issued: Instant,
}

/// One connection's grant state: its handshake nonce, the challenges it has
/// issued and not yet seen answered, when it last issued one, the current
/// video run, and until when the latest accepted grant keeps control live.
/// Pure; the clock is passed in.
pub struct GrantBook {
    connection_nonce: Vec<u8>,
    pub(super) open: Vec<OpenChallenge>,
    /// When the latest challenge was issued: the refresh cadence runs from
    /// here, independent of which challenges are still open (an accepted
    /// grant consumes its challenge, and must not make the next one due).
    last_issued: Option<Instant>,
    epoch: Option<u64>,
    live_until: Option<Instant>,
}

impl GrantBook {
    pub fn new(connection_nonce: Vec<u8>) -> Self {
        GrantBook { connection_nonce, open: Vec::new(), last_issued: None, epoch: None, live_until: None }
    }

    pub fn connection_nonce(&self) -> &[u8] {
        &self.connection_nonce
    }

    /// Declare the current video run. A different run ends the live grant (it
    /// was signed for what the phone saw before) and makes a fresh challenge
    /// due at once, so control resumes after one round trip rather than at
    /// the next refresh — a run changes exactly when a secure-desktop prompt
    /// appears. Returns whether it changed.
    pub fn set_epoch(&mut self, epoch: u64) -> bool {
        if self.epoch == Some(epoch) {
            return false;
        }
        self.epoch = Some(epoch);
        self.live_until = None;
        self.restart_cadence();
        true
    }

    /// Whether a grant is live at `now`.
    pub fn live(&self, now: Instant) -> bool {
        self.live_until.is_some_and(|until| now < until)
    }

    /// End the live grant and forget every open challenge.
    pub fn revoke(&mut self) {
        self.open.clear();
        self.live_until = None;
    }

    fn prune(&mut self, now: Instant) {
        self.open.retain(|open| now.saturating_duration_since(open.issued) <= GRANT_LIFETIME);
    }

    /// Whether a fresh challenge is due: none was issued since control was
    /// activated or the video run changed
    /// ([`restart_cadence`](Self::restart_cadence)), or the last one
    /// was issued at least [`GRANT_REFRESH`] ago — whether or not it has been
    /// answered. Expired challenges are dropped, so at most
    /// `GRANT_LIFETIME / GRANT_REFRESH + 1` are ever open.
    pub fn needs_challenge(&mut self, now: Instant) -> bool {
        self.prune(now);
        self.last_issued.is_none_or(|last| now.saturating_duration_since(last) >= GRANT_REFRESH)
    }

    /// Record `challenge` as issued at `now`; the next is due
    /// [`GRANT_REFRESH`] later.
    pub fn issue(&mut self, now: Instant, challenge: Vec<u8>) {
        self.prune(now);
        self.open.push(OpenChallenge { bytes: challenge, issued: now });
        self.last_issued = Some(now);
    }

    /// Control was activated (or, via [`set_epoch`](Self::set_epoch), the
    /// video run changed): the next challenge is due at once. Nothing else
    /// restarts the cadence.
    pub fn restart_cadence(&mut self) {
        self.last_issued = None;
    }

    /// Check a grant. The named challenge is consumed by this attempt whatever
    /// its outcome, so each challenge yields at most one verification and a
    /// grant can never be replayed. `verify(payload, signature)` checks the
    /// signature against the enrolled key. On success the grant is live until
    /// its challenge's issue time plus [`GRANT_LIFETIME`].
    pub fn accept(
        &mut self,
        now: Instant,
        challenge_b64: &str,
        epoch: u64,
        signature_b64: &str,
        verify: impl FnOnce(&[u8], &[u8]) -> bool,
    ) -> Result<(), GrantRefusal> {
        let challenge = decode_nonce(challenge_b64).ok_or(GrantRefusal::Malformed)?;
        let index = self.open.iter().position(|open| open.bytes == challenge).ok_or(GrantRefusal::UnknownChallenge)?;
        let issued = self.open.remove(index).issued;
        if now.saturating_duration_since(issued) > GRANT_LIFETIME {
            return Err(GrantRefusal::Expired);
        }
        match self.epoch {
            None => return Err(GrantRefusal::NoEpoch),
            Some(current) if current != epoch => return Err(GrantRefusal::WrongEpoch),
            Some(_) => {}
        }
        let signature = BASE64.decode(signature_b64.trim()).ok().filter(|bytes| bytes.len() == GRANT_SIGNATURE_BYTES).ok_or(GrantRefusal::Malformed)?;
        if !verify(&grant_payload(&self.connection_nonce, &challenge, epoch), &signature) {
            return Err(GrantRefusal::BadSignature);
        }
        let until = issued + GRANT_LIFETIME;
        self.live_until = Some(self.live_until.map_or(until, |current| current.max(until)));
        Ok(())
    }
}

/// Verify an ECDSA P-256 / SHA-256 signature (`r ‖ s`) with CNG: the payload
/// is hashed with SHA-256 and `BCryptVerifySignature` checks the signature
/// over that hash (https://learn.microsoft.com/windows/win32/api/bcrypt/nf-bcrypt-bcryptverifysignature).
/// The key is imported as a `BCRYPT_ECCPUBLIC_BLOB` — a `BCRYPT_ECCKEY_BLOB`
/// header (`BCRYPT_ECDSA_PUBLIC_P256_MAGIC`, 32-byte coordinates) followed by
/// X and Y (https://learn.microsoft.com/windows/win32/api/bcrypt/ns-bcrypt-bcrypt_ecckey_blob)
/// — through the ECDSA P-256 algorithm pseudo-handle, available from
/// Windows 10 (https://learn.microsoft.com/windows/win32/seccng/cng-algorithm-pseudo-handles).
#[cfg(windows)]
pub fn ecdsa_p256_verify(public_key: &[u8; CONTROLLER_KEY_BYTES], message: &[u8], signature: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    use windows::Win32::Security::Cryptography::{
        BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE, BCryptDestroyKey,
        BCryptImportKeyPair, BCryptVerifySignature,
    };
    if signature.len() != GRANT_SIGNATURE_BYTES || public_key[0] != 0x04 {
        return false;
    }
    let mut blob = Vec::with_capacity(8 + CONTROLLER_KEY_BYTES - 1);
    blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(&public_key[1..]);
    let digest = Sha256::digest(message);
    // SAFETY: `blob` is a valid `BCRYPT_ECCKEY_BLOB` + 64-byte P-256 public point, `digest` is 32 bytes, `signature` was checked to be 64 bytes, and `key` is destroyed before returning.
    unsafe {
        let mut key = BCRYPT_KEY_HANDLE(std::ptr::null_mut());
        if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0).is_err() {
            return false;
        }
        let status = BCryptVerifySignature(key, None, &digest, signature, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(key);
        status.is_ok()
    }
}

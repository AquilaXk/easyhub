//! Semantic daemon access policy store: separates durable `Principal` identities from
//! revocable `Credential`s (paired devices and service tokens), issues one-time expiring
//! `InviteRecord` tokens, and resolves attenuation-only `SessionGrant`s.
//!
//! Persisted as owner-only `access-policy.json` in the remote state directory through
//! `easyhub_fsio` and `easyhub_store::fsio::publish_file_with`.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::PoisonError;

use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use easyhub_protocol::DaemonPermission;
use easyhub_protocol::Origin;
use easyhub_protocol::PermissionEscalationError;
use easyhub_protocol::PermissionSet;
use easyhub_protocol::SessionPermissions;
use easyhub_store::fsio::Access;
use easyhub_store::fsio::publish_file_with;
use rand::RngCore;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

const POLICY_FILE: &str = "access-policy.json";
const POLICY_SCHEMA_VERSION: u32 = 1;

// WHY: caps persisted access-policy.json size to prevent memory exhaustion on corrupt/hostile files.
pub const MAX_POLICY_FILE_BYTES: usize = 2 * 1024 * 1024;
// WHY: bounds stored principals, credentials, and invites so unbounded growth cannot degrade auth lookup.
pub const MAX_PRINCIPALS: usize = 512;
pub const MAX_CREDENTIALS: usize = 2048;
pub const MAX_INVITES: usize = 256;
// WHY: bounds identifier, label, and presented bearer token lengths fail-closed at input boundaries.
pub const MAX_ID_LEN: usize = 96;
pub const MAX_LABEL_LEN: usize = 80;
pub const MAX_TOKEN_LEN: usize = 256;
// WHY: caps invite lifetime to 24 hours so leaked invitation links expire deterministically.
pub const MAX_INVITE_TTL_MS: u64 = 24 * 60 * 60 * 1000;

const SERVICE_TOKEN_PREFIX: &str = "ehst_";
const INVITE_TOKEN_PREFIX: &str = "ehinv_";
const SHA256_HEX_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrincipalKind {
    LocalOwner,
    Device,
    Service,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialKind {
    PairedDevice,
    ServiceToken,
}

/// Persistent subject holding an additive allowlist of semantic permissions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    pub id: String,
    pub kind: PrincipalKind,
    pub label: String,
    pub permissions: PermissionSet,
    pub revoked: bool,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Revocable device pairing or bearer service token bound to a [`Principal`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    pub id: String,
    pub principal_id: String,
    pub kind: CredentialKind,
    pub label: String,
    /// Hex-encoded SHA-256 digest of the bearer secret for `ServiceToken` credentials (plaintext is never stored).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_hash: Option<String>,
    /// Optional per-credential attenuation ceiling; effective ceiling is `principal.permissions & credential.permissions`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PermissionSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub revoked: bool,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at_ms: Option<u64>,
}

/// One-time expiring invitation token metadata persisted without its plaintext secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteRecord {
    pub id: String,
    pub token_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<String>,
    pub principal_kind: PrincipalKind,
    pub label: String,
    pub permissions: PermissionSet,
    pub expires_at_ms: u64,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_at_ms: Option<u64>,
    pub revoked: bool,
}

/// Request payload for binding a paired-device credential to a durable principal.
#[derive(Clone, Debug)]
pub struct IssueDeviceCredentialRequest {
    pub credential_id: String,
    pub principal_id: String,
    pub label: String,
    pub permissions: Option<PermissionSet>,
    pub expires_at_ms: Option<u64>,
}

/// Request payload for minting a one-time expiring invite token.
#[derive(Clone, Debug)]
pub struct MintInviteRequest {
    /// Existing principal to attach the redeemed credential to, or `None` to create a new principal on redeem.
    pub principal_id: Option<String>,
    pub principal_kind: PrincipalKind,
    pub label: String,
    pub permissions: PermissionSet,
    pub ttl_ms: u64,
}

/// Result of redeeming a one-time invite token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedeemedInvite {
    pub principal: Principal,
    pub credential: Credential,
    /// Shown once when `credential.kind == CredentialKind::ServiceToken`.
    pub service_token: Option<String>,
}

/// Authenticated grant resolved from a principal + credential pair (or legacy paired-device fallback).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedGrant {
    pub principal_id: String,
    pub credential_id: String,
    pub kind: CredentialKind,
    pub ceiling: PermissionSet,
    pub legacy_fallback: bool,
}

impl ResolvedGrant {
    /// Starts an attenuation-only session grant optionally narrowed to `requested`.
    /// Fails closed if `requested` exceeds `self.ceiling`.
    pub fn open_session(&self, requested: Option<PermissionSet>) -> Result<SessionGrant, AccessError> {
        let mut session = SessionPermissions::new(self.ceiling);
        if let Some(req) = requested {
            session.attenuate(req).map_err(AccessError::EscalationDenied)?;
        }
        Ok(SessionGrant { principal_id: self.principal_id.clone(), credential_id: self.credential_id.clone(), session })
    }
}

/// Active connection session grant whose effective permissions can only narrow over time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionGrant {
    pub principal_id: String,
    pub credential_id: String,
    session: SessionPermissions,
}

impl SessionGrant {
    pub fn ceiling(&self) -> PermissionSet {
        self.session.ceiling()
    }

    pub fn effective(&self) -> PermissionSet {
        self.session.effective()
    }

    pub fn allows(&self, permission: DaemonPermission) -> bool {
        self.session.effective().contains(permission)
    }

    /// Attenuation-only narrowing of this session's effective permissions.
    pub fn attenuate(&mut self, requested: PermissionSet) -> Result<PermissionSet, AccessError> {
        self.session.attenuate(requested).map_err(AccessError::EscalationDenied)
    }

    /// Clamps this session against a freshly resolved ceiling (e.g. after live principal narrowing).
    pub fn clamp_ceiling(&mut self, updated_ceiling: PermissionSet) {
        self.session.clamp_ceiling(updated_ceiling);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccessError {
    #[error("invalid identifier")]
    InvalidId,
    #[error("invalid label")]
    InvalidLabel,
    #[error("invalid token")]
    InvalidToken,
    #[error("invalid ttl (must be between 1 ms and {MAX_INVITE_TTL_MS} ms)")]
    InvalidTtl,
    #[error("access policy store limit exceeded: {0}")]
    LimitExceeded(&'static str),
    #[error("principal already exists")]
    PrincipalAlreadyExists,
    #[error("principal not found")]
    PrincipalNotFound,
    #[error("principal revoked")]
    PrincipalRevoked,
    #[error("credential already exists")]
    CredentialAlreadyExists,
    #[error("credential not found")]
    CredentialNotFound,
    #[error("credential revoked")]
    CredentialRevoked,
    #[error("credential expired")]
    CredentialExpired,
    #[error("invite not found")]
    InviteNotFound,
    #[error("invite expired")]
    InviteExpired,
    #[error("invite already used")]
    InviteAlreadyUsed,
    #[error("invite revoked")]
    InviteRevoked,
    #[error("{0}")]
    EscalationDenied(#[from] PermissionEscalationError),
    #[error("corrupt access policy store: {0}")]
    CorruptStore(String),
    #[error("access policy I/O error: {0}")]
    Io(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPolicy {
    version: u32,
    principals: BTreeMap<String, Principal>,
    credentials: BTreeMap<String, Credential>,
    invites: BTreeMap<String, InviteRecord>,
}

impl Default for StoredPolicy {
    fn default() -> Self {
        Self { version: POLICY_SCHEMA_VERSION, principals: BTreeMap::new(), credentials: BTreeMap::new(), invites: BTreeMap::new() }
    }
}

/// Persistent fail-closed store for principals, credentials, and one-time invites.
pub struct AccessPolicyStore {
    dir: PathBuf,
    /// Serializes read-modify-write mutations and caches the latest loaded policy for fast synchronous reads.
    state: Mutex<Option<StoredPolicy>>,
}

impl AccessPolicyStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), state: Mutex::new(None) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self) -> PathBuf {
        self.dir.join(POLICY_FILE)
    }

    fn load_disk<P: ReadProof>(&self, lane: &P) -> Result<StoredPolicy, AccessError> {
        let path = self.path();
        if !easyhub_fsio::exists(lane, &path).map_err(|e| AccessError::Io(e.to_string()))? {
            return Ok(StoredPolicy::default());
        }
        let file = easyhub_fsio::File::open(lane, &path).map_err(|e| AccessError::Io(e.to_string()))?;
        let mut bytes = Vec::new();
        let mut limited = file.take((MAX_POLICY_FILE_BYTES + 1) as u64);
        limited.read_to_end(&mut bytes).map_err(|e| AccessError::Io(e.to_string()))?;
        if bytes.len() > MAX_POLICY_FILE_BYTES {
            return Err(AccessError::CorruptStore("policy file exceeds maximum byte limit".to_owned()));
        }
        let policy: StoredPolicy = serde_json::from_slice(&bytes).map_err(|e| AccessError::CorruptStore(e.to_string()))?;
        if policy.version != POLICY_SCHEMA_VERSION {
            return Err(AccessError::CorruptStore(format!("unsupported policy schema version {}", policy.version)));
        }
        if policy.principals.len() > MAX_PRINCIPALS || policy.credentials.len() > MAX_CREDENTIALS || policy.invites.len() > MAX_INVITES {
            return Err(AccessError::CorruptStore("policy store entry count exceeds limits".to_owned()));
        }
        validate_loaded_policy(&policy)?;
        Ok(policy)
    }

    fn save_disk(&self, policy: &StoredPolicy) -> Result<(), AccessError> {
        let bytes = serde_json::to_vec(policy).map_err(|e| AccessError::Io(e.to_string()))?;
        if bytes.len() > MAX_POLICY_FILE_BYTES {
            return Err(AccessError::LimitExceeded("policy file bytes"));
        }
        publish_file_with(&self.path(), &bytes, Access::OwnerOnly).map_err(|e| AccessError::Io(e.to_string()))
    }

    fn mutate<P: WriteProof, T>(&self, lane: &P, f: impl FnOnce(&mut StoredPolicy) -> Result<T, AccessError>) -> Result<T, AccessError> {
        let mut cache = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut policy = match cache.as_ref() {
            Some(existing) => existing.clone(),
            None => self.load_disk(lane)?,
        };
        let out = f(&mut policy)?;
        self.save_disk(&policy)?;
        *cache = Some(policy);
        Ok(out)
    }

    fn read_policy<P: ReadProof>(&self, lane: &P) -> Result<StoredPolicy, AccessError> {
        let mut cache = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = cache.as_ref() {
            return Ok(existing.clone());
        }
        let loaded = self.load_disk(lane)?;
        *cache = Some(loaded.clone());
        Ok(loaded)
    }

    /// Forces a fresh reload from disk (useful on daemon boot or after external recovery).
    pub fn reload<P: ReadProof>(&self, lane: &P) -> Result<(), AccessError> {
        let mut cache = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.load_disk(lane)?;
        *cache = Some(loaded);
        Ok(())
    }

    // ---- Principal management --------------------------------------------------------------

    pub fn create_principal<P: WriteProof>(
        &self,
        lane: &P,
        id: Option<String>,
        kind: PrincipalKind,
        label: &str,
        permissions: PermissionSet,
        now_ms: u64,
    ) -> Result<Principal, AccessError> {
        let label = validate_label(label)?;
        let id = match id {
            Some(explicit) => {
                validate_id(&explicit)?;
                explicit
            }
            None => random_id("prn"),
        };
        self.mutate(lane, |policy| {
            if policy.principals.contains_key(&id) {
                return Err(AccessError::PrincipalAlreadyExists);
            }
            if policy.principals.len() >= MAX_PRINCIPALS {
                return Err(AccessError::LimitExceeded("principals"));
            }
            let principal = Principal { id: id.clone(), kind, label, permissions, revoked: false, created_at_ms: now_ms, updated_at_ms: now_ms };
            policy.principals.insert(id, principal.clone());
            Ok(principal)
        })
    }

    pub fn set_principal_permissions<P: WriteProof>(
        &self,
        lane: &P,
        principal_id: &str,
        permissions: PermissionSet,
        now_ms: u64,
    ) -> Result<Principal, AccessError> {
        validate_id(principal_id)?;
        self.mutate(lane, |policy| {
            let principal = policy.principals.get_mut(principal_id).ok_or(AccessError::PrincipalNotFound)?;
            if principal.revoked {
                return Err(AccessError::PrincipalRevoked);
            }
            principal.permissions = permissions;
            principal.updated_at_ms = now_ms;
            Ok(principal.clone())
        })
    }

    pub fn revoke_principal<P: WriteProof>(&self, lane: &P, principal_id: &str, now_ms: u64) -> Result<(), AccessError> {
        validate_id(principal_id)?;
        self.mutate(lane, |policy| {
            let principal = policy.principals.get_mut(principal_id).ok_or(AccessError::PrincipalNotFound)?;
            principal.revoked = true;
            principal.updated_at_ms = now_ms;
            for cred in policy.credentials.values_mut().filter(|c| c.principal_id == principal_id) {
                cred.revoked = true;
            }
            for invite in policy.invites.values_mut().filter(|i| i.principal_id.as_deref() == Some(principal_id)) {
                invite.revoked = true;
            }
            Ok(())
        })
    }

    pub fn list_principals<P: ReadProof>(&self, lane: &P) -> Result<Vec<Principal>, AccessError> {
        Ok(self.read_policy(lane)?.principals.into_values().collect())
    }

    // ---- Credential management -------------------------------------------------------------

    /// Binds a paired device credential id to a durable principal with optional per-credential attenuation.
    pub fn issue_device_credential<P: WriteProof>(&self, lane: &P, request: IssueDeviceCredentialRequest, now_ms: u64) -> Result<Credential, AccessError> {
        validate_id(&request.credential_id)?;
        validate_id(&request.principal_id)?;
        let label = validate_label(&request.label)?;
        self.mutate(lane, |policy| {
            let principal = policy.principals.get(&request.principal_id).ok_or(AccessError::PrincipalNotFound)?;
            if principal.revoked {
                return Err(AccessError::PrincipalRevoked);
            }
            if let Some(req) = request.permissions {
                principal.permissions.attenuate(req)?;
            }
            if policy.credentials.contains_key(&request.credential_id) {
                return Err(AccessError::CredentialAlreadyExists);
            }
            if policy.credentials.len() >= MAX_CREDENTIALS {
                return Err(AccessError::LimitExceeded("credentials"));
            }
            let cred = Credential {
                id: request.credential_id.clone(),
                principal_id: request.principal_id,
                kind: CredentialKind::PairedDevice,
                label,
                token_hash: None,
                permissions: request.permissions,
                expires_at_ms: request.expires_at_ms,
                revoked: false,
                created_at_ms: now_ms,
                last_used_at_ms: None,
            };
            policy.credentials.insert(request.credential_id, cred.clone());
            Ok(cred)
        })
    }

    /// Issues a bearer service token bound to a durable principal; returns the credential metadata
    /// and the one-time plaintext token (only its SHA-256 digest is persisted).
    pub fn issue_service_token<P: WriteProof>(
        &self,
        lane: &P,
        principal_id: &str,
        label: &str,
        permissions: Option<PermissionSet>,
        expires_at_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<(Credential, String), AccessError> {
        validate_id(principal_id)?;
        let label = validate_label(label)?;
        let token = generate_secret_token(SERVICE_TOKEN_PREFIX);
        let token_hash = sha256_hex(token.as_bytes());
        let credential_id = random_id("cred");
        let cred = self.mutate(lane, |policy| {
            let principal = policy.principals.get(principal_id).ok_or(AccessError::PrincipalNotFound)?;
            if principal.revoked {
                return Err(AccessError::PrincipalRevoked);
            }
            if let Some(req) = permissions {
                principal.permissions.attenuate(req)?;
            }
            if policy.credentials.len() >= MAX_CREDENTIALS {
                return Err(AccessError::LimitExceeded("credentials"));
            }
            let cred = Credential {
                id: credential_id.clone(),
                principal_id: principal_id.to_owned(),
                kind: CredentialKind::ServiceToken,
                label,
                token_hash: Some(token_hash),
                permissions,
                expires_at_ms,
                revoked: false,
                created_at_ms: now_ms,
                last_used_at_ms: None,
            };
            policy.credentials.insert(credential_id, cred.clone());
            Ok(cred)
        })?;
        Ok((cred, token))
    }

    pub fn set_credential_permissions<P: WriteProof>(
        &self,
        lane: &P,
        credential_id: &str,
        permissions: Option<PermissionSet>,
    ) -> Result<Credential, AccessError> {
        validate_id(credential_id)?;
        self.mutate(lane, |policy| {
            let principal_id = policy.credentials.get(credential_id).ok_or(AccessError::CredentialNotFound)?.principal_id.clone();
            let principal = policy.principals.get(&principal_id).ok_or(AccessError::PrincipalNotFound)?;
            if principal.revoked {
                return Err(AccessError::PrincipalRevoked);
            }
            if let Some(req) = permissions {
                principal.permissions.attenuate(req)?;
            }
            let cred = policy.credentials.get_mut(credential_id).ok_or(AccessError::CredentialNotFound)?;
            if cred.revoked {
                return Err(AccessError::CredentialRevoked);
            }
            cred.permissions = permissions;
            Ok(cred.clone())
        })
    }

    pub fn revoke_credential<P: WriteProof>(&self, lane: &P, credential_id: &str) -> Result<(), AccessError> {
        validate_id(credential_id)?;
        self.mutate(lane, |policy| {
            let cred = policy.credentials.get_mut(credential_id).ok_or(AccessError::CredentialNotFound)?;
            cred.revoked = true;
            Ok(())
        })
    }

    pub fn list_credentials<P: ReadProof>(&self, lane: &P) -> Result<Vec<Credential>, AccessError> {
        Ok(self.read_policy(lane)?.credentials.into_values().collect())
    }

    // ---- One-time expiring invite tokens ---------------------------------------------------

    /// Mints a one-time expiring invite token. Fails closed if `request.permissions` exceeds
    /// `issuer_permissions` or the target principal's current permissions.
    pub fn mint_invite<P: WriteProof>(
        &self,
        lane: &P,
        issuer_permissions: PermissionSet,
        request: MintInviteRequest,
        now_ms: u64,
    ) -> Result<(InviteRecord, String), AccessError> {
        let label = validate_label(&request.label)?;
        if request.ttl_ms == 0 || request.ttl_ms > MAX_INVITE_TTL_MS {
            return Err(AccessError::InvalidTtl);
        }
        if !issuer_permissions.contains(DaemonPermission::AccessManage) {
            return Err(AccessError::EscalationDenied(PermissionEscalationError {
                ceiling: issuer_permissions,
                requested: PermissionSet::singleton(DaemonPermission::AccessManage),
                denied: PermissionSet::singleton(DaemonPermission::AccessManage),
            }));
        }
        // Issuer can never mint an invite granting permissions beyond its own effective ceiling.
        issuer_permissions.attenuate(request.permissions)?;
        if let Some(pid) = &request.principal_id {
            validate_id(pid)?;
        }
        let expires_at_ms = now_ms.checked_add(request.ttl_ms).ok_or(AccessError::InvalidTtl)?;
        let plaintext = generate_secret_token(INVITE_TOKEN_PREFIX);
        let token_hash = sha256_hex(plaintext.as_bytes());
        let invite_id = random_id("inv");

        let record = self.mutate(lane, |policy| {
            if let Some(pid) = &request.principal_id {
                let principal = policy.principals.get(pid).ok_or(AccessError::PrincipalNotFound)?;
                if principal.revoked {
                    return Err(AccessError::PrincipalRevoked);
                }
                principal.permissions.attenuate(request.permissions)?;
            }
            // Prune long-expired or consumed invites only if at capacity; fail closed if active invites saturate cap.
            if policy.invites.len() >= MAX_INVITES {
                policy.invites.retain(|_, inv| inv.consumed_at_ms.is_none() && !inv.revoked && inv.expires_at_ms > now_ms);
            }
            if policy.invites.len() >= MAX_INVITES {
                return Err(AccessError::LimitExceeded("invites"));
            }
            let record = InviteRecord {
                id: invite_id.clone(),
                token_hash,
                principal_id: request.principal_id,
                principal_kind: request.principal_kind,
                label,
                permissions: request.permissions,
                expires_at_ms,
                created_at_ms: now_ms,
                consumed_at_ms: None,
                revoked: false,
            };
            policy.invites.insert(invite_id, record.clone());
            Ok(record)
        })?;
        Ok((record, plaintext))
    }

    pub fn revoke_invite<P: WriteProof>(&self, lane: &P, invite_id: &str) -> Result<(), AccessError> {
        validate_id(invite_id)?;
        self.mutate(lane, |policy| {
            let invite = policy.invites.get_mut(invite_id).ok_or(AccessError::InviteNotFound)?;
            invite.revoked = true;
            Ok(())
        })
    }

    /// Atomically redeems a one-time invite token, marking it consumed and issuing a credential
    /// (and durable principal if the invite was not pre-bound to one).
    pub fn redeem_invite<P: WriteProof>(
        &self,
        lane: &P,
        plaintext_token: &str,
        now_ms: u64,
        credential_kind: CredentialKind,
        credential_id: Option<String>,
        credential_expires_at_ms: Option<u64>,
    ) -> Result<RedeemedInvite, AccessError> {
        validate_token(plaintext_token)?;
        if let Some(cid) = &credential_id {
            validate_id(cid)?;
        }
        if credential_expires_at_ms.is_some_and(|exp| exp <= now_ms) {
            return Err(AccessError::InvalidTtl);
        }
        let presented_hash = sha256_hex(plaintext_token.as_bytes());
        let generated_service_token = (credential_kind == CredentialKind::ServiceToken).then(|| generate_secret_token(SERVICE_TOKEN_PREFIX));
        let generated_service_hash = generated_service_token.as_ref().map(|tok| sha256_hex(tok.as_bytes()));

        self.mutate(lane, |policy| {
            let matched_id = policy
                .invites
                .iter()
                .find(|(_, inv)| ct_eq(inv.token_hash.as_bytes(), presented_hash.as_bytes()))
                .map(|(id, _)| id.clone())
                .ok_or(AccessError::InviteNotFound)?;

            let invite_snapshot = policy.invites.get(&matched_id).expect("matched invite exists").clone();
            if invite_snapshot.revoked {
                return Err(AccessError::InviteRevoked);
            }
            if invite_snapshot.consumed_at_ms.is_some() {
                return Err(AccessError::InviteAlreadyUsed);
            }
            if now_ms >= invite_snapshot.expires_at_ms {
                return Err(AccessError::InviteExpired);
            }

            let cred_id = credential_id.unwrap_or_else(|| random_id("cred"));
            if policy.credentials.contains_key(&cred_id) {
                return Err(AccessError::CredentialAlreadyExists);
            }
            if policy.credentials.len() >= MAX_CREDENTIALS {
                return Err(AccessError::LimitExceeded("credentials"));
            }

            let principal = match &invite_snapshot.principal_id {
                Some(existing_pid) => {
                    let principal = policy.principals.get(existing_pid).ok_or(AccessError::PrincipalNotFound)?;
                    if principal.revoked {
                        return Err(AccessError::PrincipalRevoked);
                    }
                    // Fail closed if the bound principal's permissions were narrowed below the invite since minting.
                    principal.permissions.attenuate(invite_snapshot.permissions)?;
                    principal.clone()
                }
                None => {
                    if policy.principals.len() >= MAX_PRINCIPALS {
                        return Err(AccessError::LimitExceeded("principals"));
                    }
                    let pid = random_id("prn");
                    let principal = Principal {
                        id: pid.clone(),
                        kind: invite_snapshot.principal_kind,
                        label: invite_snapshot.label.clone(),
                        permissions: invite_snapshot.permissions,
                        revoked: false,
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    };
                    policy.principals.insert(pid, principal.clone());
                    principal
                }
            };

            // Bound-principal invites always pin the credential ceiling to the invite's permissions so
            // later widening of the principal cannot escalate an invite-issued credential.
            let cred_permissions = if invite_snapshot.principal_id.is_some() {
                Some(invite_snapshot.permissions)
            } else {
                (invite_snapshot.permissions != principal.permissions).then_some(invite_snapshot.permissions)
            };
            let credential = Credential {
                id: cred_id.clone(),
                principal_id: principal.id.clone(),
                kind: credential_kind,
                label: invite_snapshot.label.clone(),
                token_hash: generated_service_hash,
                permissions: cred_permissions,
                expires_at_ms: credential_expires_at_ms,
                revoked: false,
                created_at_ms: now_ms,
                last_used_at_ms: None,
            };
            policy.credentials.insert(cred_id, credential.clone());
            policy.invites.get_mut(&matched_id).expect("matched invite exists").consumed_at_ms = Some(now_ms);

            Ok(RedeemedInvite { principal, credential, service_token: generated_service_token })
        })
    }

    // ---- Resolution & authentication -------------------------------------------------------

    /// Authenticates a bearer service token (always fail-closed; never falls back to legacy `ALL`).
    pub fn authenticate_service_token<P: ReadProof>(&self, lane: &P, plaintext_token: &str, now_ms: u64) -> Result<ResolvedGrant, AccessError> {
        validate_token(plaintext_token)?;
        let presented_hash = sha256_hex(plaintext_token.as_bytes());
        let policy = self.read_policy(lane)?;
        let cred = policy
            .credentials
            .values()
            .find(|c| c.kind == CredentialKind::ServiceToken && c.token_hash.as_deref().is_some_and(|h| ct_eq(h.as_bytes(), presented_hash.as_bytes())))
            .ok_or(AccessError::CredentialNotFound)?;
        resolve_registered_credential(&policy, cred, now_ms)
    }

    /// Resolves a registered credential by id (always fail-closed for unknown ids).
    pub fn resolve_registered_credential<P: ReadProof>(&self, lane: &P, credential_id: &str, now_ms: u64) -> Result<ResolvedGrant, AccessError> {
        validate_id(credential_id)?;
        let policy = self.read_policy(lane)?;
        let cred = policy.credentials.get(credential_id).ok_or(AccessError::CredentialNotFound)?;
        resolve_registered_credential(&policy, cred, now_ms)
    }

    /// Resolves an authenticated paired-device credential id.
    ///
    /// - If the credential id is registered in `access-policy.json`, strictly enforces its
    ///   principal/credential allowlist intersection, revocation, and expiration (fail-closed).
    /// - If the credential id predates `access-policy.json` (not registered), preserves backward
    ///   compatibility for existing paired devices by returning `PermissionSet::ALL` with
    ///   `legacy_fallback = true`.
    pub fn resolve_paired_device<P: ReadProof>(&self, lane: &P, credential_id: &str, now_ms: u64) -> Result<ResolvedGrant, AccessError> {
        validate_id(credential_id)?;
        let policy = self.read_policy(lane)?;
        if let Some(cred) = policy.credentials.get(credential_id) {
            if cred.kind != CredentialKind::PairedDevice {
                return Err(AccessError::CredentialNotFound);
            }
            return resolve_registered_credential(&policy, cred, now_ms);
        }
        Ok(ResolvedGrant {
            principal_id: format!("legacy:{credential_id}"),
            credential_id: credential_id.to_owned(),
            kind: CredentialKind::PairedDevice,
            ceiling: PermissionSet::ALL,
            legacy_fallback: true,
        })
    }

    /// Resolves effective connection permissions from transport origin and optional credential id.
    ///
    /// - Local/SSH connections without a scoped credential keep full backward-compatible access.
    /// - Local/SSH connections carrying a scoped credential id are resolved strictly (fail-closed).
    /// - Relay connections resolve via [`Self::resolve_paired_device`] (backward-compatible for
    ///   legacy paired devices, fail-closed for missing/revoked/expired/restricted credentials).
    pub fn resolve_connection_permissions<P: ReadProof>(&self, lane: &P, origin: Origin, credential_id: Option<&str>, now_ms: u64) -> Option<PermissionSet> {
        match origin {
            Origin::Local | Origin::Ssh => match credential_id {
                None => Some(PermissionSet::ALL),
                Some(cid) => self.resolve_registered_credential(lane, cid, now_ms).ok().map(|g| g.ceiling),
            },
            Origin::Relay => {
                let cid = credential_id?;
                self.resolve_paired_device(lane, cid, now_ms).ok().map(|g| g.ceiling)
            }
        }
    }

    /// Fast synchronous resolution from the in-memory cached policy snapshot (used by `AppServer`'s
    /// synchronous `PermissionsOf` callback on the hot RPC dispatch path).
    ///
    /// Fail-closed if the store has not been loaded yet for scoped credentials; local/SSH without a
    /// scoped credential still resolves to `PermissionSet::ALL`.
    pub fn resolve_cached_connection_permissions(&self, origin: Origin, credential_id: Option<&str>, now_ms: u64) -> Option<PermissionSet> {
        let cache = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match origin {
            Origin::Local | Origin::Ssh => match credential_id {
                None => Some(PermissionSet::ALL),
                Some(cid) => {
                    let policy = cache.as_ref()?;
                    let cred = policy.credentials.get(cid)?;
                    resolve_registered_credential(policy, cred, now_ms).ok().map(|g| g.ceiling)
                }
            },
            Origin::Relay => {
                let cid = credential_id?;
                if validate_id(cid).is_err() {
                    return None;
                }
                // Fail closed until the persisted policy has been loaded from disk at least once.
                let policy = cache.as_ref()?;
                match policy.credentials.get(cid) {
                    Some(cred) if cred.kind == CredentialKind::PairedDevice => resolve_registered_credential(policy, cred, now_ms).ok().map(|g| g.ceiling),
                    Some(_) => None,
                    None => Some(PermissionSet::ALL),
                }
            }
        }
    }

    /// Authenticates a bearer service token strictly from the in-memory cached policy snapshot
    /// without blocking disk I/O (used on async request paths such as inbound orchestration MCP).
    /// Fails closed if the cache has not been loaded or the token is invalid, revoked, or expired.
    pub fn authenticate_cached_service_token(&self, plaintext_token: &str, now_ms: u64) -> Result<ResolvedGrant, AccessError> {
        validate_token(plaintext_token)?;
        let presented_hash = sha256_hex(plaintext_token.as_bytes());
        let cache = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let policy = cache.as_ref().ok_or(AccessError::CredentialNotFound)?;
        let cred = policy
            .credentials
            .values()
            .find(|c| c.kind == CredentialKind::ServiceToken && c.token_hash.as_deref().is_some_and(|h| ct_eq(h.as_bytes(), presented_hash.as_bytes())))
            .ok_or(AccessError::CredentialNotFound)?;
        resolve_registered_credential(policy, cred, now_ms)
    }
}

fn resolve_registered_credential(policy: &StoredPolicy, cred: &Credential, now_ms: u64) -> Result<ResolvedGrant, AccessError> {
    if cred.revoked {
        return Err(AccessError::CredentialRevoked);
    }
    if cred.expires_at_ms.is_some_and(|exp| now_ms >= exp) {
        return Err(AccessError::CredentialExpired);
    }
    let principal = policy.principals.get(&cred.principal_id).ok_or(AccessError::PrincipalNotFound)?;
    if principal.revoked {
        return Err(AccessError::PrincipalRevoked);
    }
    let ceiling = match cred.permissions {
        Some(limit) => principal.permissions.intersection(limit),
        None => principal.permissions,
    };
    Ok(ResolvedGrant { principal_id: principal.id.clone(), credential_id: cred.id.clone(), kind: cred.kind, ceiling, legacy_fallback: false })
}

fn validate_loaded_policy(policy: &StoredPolicy) -> Result<(), AccessError> {
    for (key, principal) in &policy.principals {
        if key != &principal.id || validate_id(key).is_err() {
            return Err(AccessError::CorruptStore("principal key/id mismatch or invalid id".to_owned()));
        }
        validate_label(&principal.label).map_err(|_| AccessError::CorruptStore("invalid principal label".to_owned()))?;
    }
    for (key, cred) in &policy.credentials {
        if key != &cred.id || validate_id(key).is_err() || validate_id(&cred.principal_id).is_err() {
            return Err(AccessError::CorruptStore("credential key/id mismatch or invalid id".to_owned()));
        }
        validate_label(&cred.label).map_err(|_| AccessError::CorruptStore("invalid credential label".to_owned()))?;
        if cred.kind == CredentialKind::ServiceToken {
            let valid_hash = cred.token_hash.as_deref().is_some_and(is_sha256_hex);
            if !valid_hash {
                return Err(AccessError::CorruptStore("service token missing valid sha256 hash".to_owned()));
            }
        }
    }
    for (key, invite) in &policy.invites {
        if key != &invite.id || validate_id(key).is_err() || !is_sha256_hex(&invite.token_hash) {
            return Err(AccessError::CorruptStore("invite key/id mismatch or invalid hash".to_owned()));
        }
        if let Some(pid) = &invite.principal_id
            && validate_id(pid).is_err()
        {
            return Err(AccessError::CorruptStore("invalid invite principal_id".to_owned()));
        }
        validate_label(&invite.label).map_err(|_| AccessError::CorruptStore("invalid invite label".to_owned()))?;
    }
    Ok(())
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == SHA256_HEX_LEN && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_id(id: &str) -> Result<(), AccessError> {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return Err(AccessError::InvalidId);
    }
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.')) {
        return Err(AccessError::InvalidId);
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<String, AccessError> {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_LABEL_LEN {
        return Err(AccessError::InvalidLabel);
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AccessError::InvalidLabel);
    }
    Ok(trimmed.to_owned())
}

fn validate_token(token: &str) -> Result<(), AccessError> {
    if token.is_empty() || token.len() > MAX_TOKEN_LEN || !token.is_ascii() {
        return Err(AccessError::InvalidToken);
    }
    Ok(())
}

fn random_id(prefix: &str) -> String {
    let mut raw = [0u8; 12];
    rand::rng().fill_bytes(&mut raw);
    format!("{prefix}_{}", hex_encode(&raw))
}

fn generate_secret_token(prefix: &str) -> String {
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    format!("{prefix}{}", hex_encode(&raw))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let out = hex_encode(&digest);
    debug_assert_eq!(out.len(), SHA256_HEX_LEN);
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(perms: &[DaemonPermission]) -> PermissionSet {
        perms.iter().copied().collect()
    }

    #[test]
    fn principal_credential_separation_and_effective_intersection() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccessPolicyStore::new(dir.path());
        let lane = &easyhub_fsio::Unlaned;

        let principal_perms = set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead, DaemonPermission::WorkspaceWrite]);
        let principal = store.create_principal(lane, Some("prn_ci".into()), PrincipalKind::Service, "CI Bot", principal_perms, 1_000).unwrap();

        // Issuing a credential requesting a permission outside the principal fails closed.
        let err = store.issue_service_token(lane, &principal.id, "Escalating Token", Some(set(&[DaemonPermission::HubExecute])), None, 1_001).unwrap_err();
        assert!(matches!(err, AccessError::EscalationDenied(_)));

        // Issuing a narrowed read-only service token succeeds.
        let ro = set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead]);
        let (cred, token) = store.issue_service_token(lane, &principal.id, "ReadOnly Token", Some(ro), Some(5_000), 1_002).unwrap();
        assert_ne!(cred.token_hash.as_deref(), Some(token.as_str()));

        // Persisted file never stores plaintext secret.
        let disk = String::from_utf8(easyhub_fsio::read(lane, dir.path().join(POLICY_FILE)).unwrap()).unwrap();
        assert!(!disk.contains(&token));

        // Authenticates cleanly before expiry and resolves narrowed ceiling.
        let grant = store.authenticate_service_token(lane, &token, 2_000).unwrap();
        assert_eq!(grant.principal_id, "prn_ci");
        assert_eq!(grant.ceiling, ro);
        assert!(!grant.legacy_fallback);

        // Live narrowing of the principal immediately narrows existing credentials.
        store.set_principal_permissions(lane, &principal.id, set(&[DaemonPermission::DaemonRead]), 2_500).unwrap();
        let narrowed = store.authenticate_service_token(lane, &token, 2_600).unwrap();
        assert_eq!(narrowed.ceiling, set(&[DaemonPermission::DaemonRead]));

        // Expiry is strictly enforced (at and after expires_at_ms).
        assert_eq!(store.authenticate_service_token(lane, &token, 5_000).unwrap_err(), AccessError::CredentialExpired);

        // Revoking the principal revokes all its credentials.
        store.revoke_principal(lane, &principal.id, 3_000).unwrap();
        assert_eq!(store.authenticate_service_token(lane, &token, 3_001).unwrap_err(), AccessError::CredentialRevoked);
    }

    #[test]
    fn one_time_invite_blocks_escalation_expiry_and_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccessPolicyStore::new(dir.path());
        let lane = &easyhub_fsio::Unlaned;

        let issuer = set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead, DaemonPermission::AccessManage]);

        // Issuer cannot mint an invite with permissions outside its own set.
        let escalate = store.mint_invite(
            lane,
            issuer,
            MintInviteRequest {
                principal_id: None,
                principal_kind: PrincipalKind::Device,
                label: "Rogue Phone".into(),
                permissions: set(&[DaemonPermission::HubExecute]),
                ttl_ms: 60_000,
            },
            10_000,
        );
        assert!(matches!(escalate, Err(AccessError::EscalationDenied(_))));

        // Zero and oversize TTLs fail closed.
        assert_eq!(
            store
                .mint_invite(
                    lane,
                    issuer,
                    MintInviteRequest {
                        principal_id: None,
                        principal_kind: PrincipalKind::Device,
                        label: "Bad TTL".into(),
                        permissions: set(&[DaemonPermission::DaemonRead]),
                        ttl_ms: 0,
                    },
                    10_000,
                )
                .unwrap_err(),
            AccessError::InvalidTtl
        );
        assert_eq!(
            store
                .mint_invite(
                    lane,
                    issuer,
                    MintInviteRequest {
                        principal_id: None,
                        principal_kind: PrincipalKind::Device,
                        label: "Huge TTL".into(),
                        permissions: set(&[DaemonPermission::DaemonRead]),
                        ttl_ms: MAX_INVITE_TTL_MS + 1,
                    },
                    10_000,
                )
                .unwrap_err(),
            AccessError::InvalidTtl
        );

        // Mint valid invite for read-only device.
        let invited_perms = set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead]);
        let (invite, token) = store
            .mint_invite(
                lane,
                issuer,
                MintInviteRequest {
                    principal_id: None,
                    principal_kind: PrincipalKind::Device,
                    label: "Guest Tablet".into(),
                    permissions: invited_perms,
                    ttl_ms: 5_000,
                },
                10_000,
            )
            .unwrap();
        assert_eq!(invite.expires_at_ms, 15_000);

        // Expired invite fails closed without consuming.
        assert_eq!(
            store.redeem_invite(lane, &token, 15_000, CredentialKind::PairedDevice, Some("dev-expired".into()), None).unwrap_err(),
            AccessError::InviteExpired
        );

        // Valid redemption before expiry succeeds once.
        let redeemed = store.redeem_invite(lane, &token, 12_000, CredentialKind::PairedDevice, Some("dev-tablet".into()), None).unwrap();
        assert_eq!(redeemed.principal.permissions, invited_perms);
        assert_eq!(redeemed.credential.id, "dev-tablet");

        // Second redemption of the exact same one-time invite fails with InviteAlreadyUsed!
        assert_eq!(
            store.redeem_invite(lane, &token, 12_001, CredentialKind::PairedDevice, Some("dev-replay".into()), None).unwrap_err(),
            AccessError::InviteAlreadyUsed
        );

        // Reload from disk confirms consumed state and scoped device permissions persist.
        let reloaded = AccessPolicyStore::new(dir.path());
        assert_eq!(
            reloaded.redeem_invite(lane, &token, 12_002, CredentialKind::PairedDevice, Some("dev-replay-2".into()), None).unwrap_err(),
            AccessError::InviteAlreadyUsed
        );
        let resolved = reloaded.resolve_paired_device(lane, "dev-tablet", 12_500).unwrap();
        assert_eq!(resolved.ceiling, invited_perms);
        assert!(!resolved.legacy_fallback);
    }

    #[test]
    fn session_attenuation_and_backward_compatibility() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccessPolicyStore::new(dir.path());
        let lane = &easyhub_fsio::Unlaned;

        // Local desktop/CLI without scoped credential keeps full access.
        assert_eq!(store.resolve_connection_permissions(lane, Origin::Local, None, 1_000), Some(PermissionSet::ALL));
        assert_eq!(store.resolve_connection_permissions(lane, Origin::Ssh, None, 1_000), Some(PermissionSet::ALL));

        // Legacy paired device not yet in access-policy.json keeps full backward-compatible access.
        let legacy = store.resolve_paired_device(lane, "legacy-phone-1", 1_000).unwrap();
        assert_eq!(legacy.ceiling, PermissionSet::ALL);
        assert!(legacy.legacy_fallback);
        assert_eq!(store.resolve_connection_permissions(lane, Origin::Relay, Some("legacy-phone-1"), 1_000), Some(PermissionSet::ALL));

        // Relay without credential id ALWAYS fails closed.
        assert_eq!(store.resolve_connection_permissions(lane, Origin::Relay, None, 1_000), None);
        // Unknown service token ALWAYS fails closed.
        assert_eq!(store.authenticate_service_token(lane, "ehst_nonexistent", 1_000).unwrap_err(), AccessError::CredentialNotFound);
        // Local connection with unknown scoped credential id fails closed.
        assert_eq!(store.resolve_connection_permissions(lane, Origin::Local, Some("cred_missing"), 1_000), None);

        // Session attenuation can only narrow and never widen.
        let mut session = legacy.open_session(Some(set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead]))).unwrap();
        assert!(session.allows(DaemonPermission::WorkspaceRead));
        assert!(!session.allows(DaemonPermission::WorkspaceWrite));
        assert!(matches!(session.attenuate(PermissionSet::ALL), Err(AccessError::EscalationDenied(_))));
        assert_eq!(session.attenuate(set(&[DaemonPermission::DaemonRead])).unwrap(), set(&[DaemonPermission::DaemonRead]));
        assert!(!session.allows(DaemonPermission::WorkspaceRead));
    }

    #[test]
    fn revoked_invite_and_narrowed_bound_principal_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccessPolicyStore::new(dir.path());
        let lane = &easyhub_fsio::Unlaned;

        let p = store
            .create_principal(
                lane,
                Some("prn_bound".into()),
                PrincipalKind::Service,
                "Bound",
                set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceWrite]),
                100,
            )
            .unwrap();
        let (inv1, tok1) = store
            .mint_invite(
                lane,
                PermissionSet::ALL,
                MintInviteRequest {
                    principal_id: Some(p.id.clone()),
                    principal_kind: PrincipalKind::Service,
                    label: "Revoked".into(),
                    permissions: set(&[DaemonPermission::DaemonRead]),
                    ttl_ms: 10_000,
                },
                100,
            )
            .unwrap();
        store.revoke_invite(lane, &inv1.id).unwrap();
        assert_eq!(store.redeem_invite(lane, &tok1, 200, CredentialKind::ServiceToken, None, None).unwrap_err(), AccessError::InviteRevoked);

        // Mint invite for WorkspaceWrite, then narrow bound principal before redemption -> must fail closed!
        let (_, tok2) = store
            .mint_invite(
                lane,
                PermissionSet::ALL,
                MintInviteRequest {
                    principal_id: Some(p.id.clone()),
                    principal_kind: PrincipalKind::Service,
                    label: "Narrowed".into(),
                    permissions: set(&[DaemonPermission::WorkspaceWrite]),
                    ttl_ms: 10_000,
                },
                100,
            )
            .unwrap();
        store.set_principal_permissions(lane, &p.id, set(&[DaemonPermission::DaemonRead]), 150).unwrap();
        assert!(matches!(store.redeem_invite(lane, &tok2, 200, CredentialKind::ServiceToken, None, None), Err(AccessError::EscalationDenied(_))));
    }

    #[test]
    fn unread_cached_store_fails_closed_for_relay_and_scoped_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccessPolicyStore::new(dir.path());
        // Before reload/read, relay and scoped local credentials fail closed; local unscoped keeps full access.
        assert_eq!(store.resolve_cached_connection_permissions(Origin::Local, None, 1_000), Some(PermissionSet::ALL));
        assert_eq!(store.resolve_cached_connection_permissions(Origin::Local, Some("cred_1"), 1_000), None);
        assert_eq!(store.resolve_cached_connection_permissions(Origin::Relay, Some("legacy-1"), 1_000), None);

        // After reload on an empty store, unregistered legacy paired devices fall back to ALL.
        let lane = &easyhub_fsio::Unlaned;
        store.reload(lane).unwrap();
        assert_eq!(store.resolve_cached_connection_permissions(Origin::Relay, Some("legacy-1"), 1_000), Some(PermissionSet::ALL));
        assert_eq!(store.resolve_cached_connection_permissions(Origin::Local, Some("cred_1"), 1_000), None);
    }

    #[test]
    fn mint_invite_requires_access_manage_and_redeem_rejects_expired_cred_and_pins_bound_principal() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccessPolicyStore::new(dir.path());
        let lane = &easyhub_fsio::Unlaned;

        // Issuer without AccessManage cannot mint even a DaemonRead invite.
        let err = store
            .mint_invite(
                lane,
                set(&[DaemonPermission::DaemonRead]),
                MintInviteRequest {
                    principal_id: None,
                    principal_kind: PrincipalKind::Device,
                    label: "No AccessManage".into(),
                    permissions: set(&[DaemonPermission::DaemonRead]),
                    ttl_ms: 5_000,
                },
                100,
            )
            .unwrap_err();
        assert!(matches!(err, AccessError::EscalationDenied(e) if e.denied == PermissionSet::singleton(DaemonPermission::AccessManage)));

        // Bound principal invite pins credential permissions even if principal is later widened.
        let p = store.create_principal(lane, Some("prn_pin".into()), PrincipalKind::Service, "Pinned", set(&[DaemonPermission::DaemonRead]), 100).unwrap();
        let (_, tok) = store
            .mint_invite(
                lane,
                PermissionSet::ALL,
                MintInviteRequest {
                    principal_id: Some(p.id.clone()),
                    principal_kind: PrincipalKind::Service,
                    label: "ReadOnly Invite".into(),
                    permissions: set(&[DaemonPermission::DaemonRead]),
                    ttl_ms: 5_000,
                },
                100,
            )
            .unwrap();

        // Already-expired credential_expires_at_ms fails closed WITHOUT consuming the invite.
        assert_eq!(store.redeem_invite(lane, &tok, 200, CredentialKind::ServiceToken, None, Some(200)).unwrap_err(), AccessError::InvalidTtl);

        let redeemed = store.redeem_invite(lane, &tok, 200, CredentialKind::ServiceToken, None, Some(10_000)).unwrap();
        assert_eq!(redeemed.credential.permissions, Some(set(&[DaemonPermission::DaemonRead])));

        // ServiceToken credential id MUST NOT resolve as a PairedDevice on Relay.
        assert_eq!(store.resolve_paired_device(lane, &redeemed.credential.id, 300).unwrap_err(), AccessError::CredentialNotFound);
        assert_eq!(store.resolve_cached_connection_permissions(Origin::Relay, Some(&redeemed.credential.id), 300), None);

        // Widening the principal later must NOT escalate the invite-pinned credential.
        store.set_principal_permissions(lane, &p.id, set(&[DaemonPermission::DaemonRead, DaemonPermission::HubExecute]), 300).unwrap();
        let resolved = store.resolve_registered_credential(lane, &redeemed.credential.id, 350).unwrap();
        assert_eq!(resolved.ceiling, set(&[DaemonPermission::DaemonRead]));
    }

    #[test]
    fn oversize_and_corrupt_policy_files_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let lane = &easyhub_fsio::Unlaned;
        let path = dir.path().join(POLICY_FILE);

        // Oversize file (> MAX_POLICY_FILE_BYTES) is rejected by bounded read.
        let huge = vec![b' '; MAX_POLICY_FILE_BYTES + 64];
        easyhub_fsio::write(lane, &path, &huge).unwrap();
        let store = AccessPolicyStore::new(dir.path());
        assert!(matches!(store.reload(lane), Err(AccessError::CorruptStore(_))));

        // Map key != principal.id fails structural validation.
        let bad_keys = serde_json::json!({
            "version": 1,
            "principals": {
                "prn_key": {
                    "id": "prn_other",
                    "kind": "device",
                    "label": "Mismatch",
                    "permissions": ["daemon.read"],
                    "revoked": false,
                    "createdAtMs": 1,
                    "updatedAtMs": 1
                }
            },
            "credentials": {},
            "invites": {}
        });
        easyhub_fsio::write(lane, &path, bad_keys.to_string().as_bytes()).unwrap();
        assert!(matches!(store.reload(lane), Err(AccessError::CorruptStore(_))));
    }

    #[test]
    fn authenticate_cached_service_token_fails_closed_when_unprimed_and_succeeds_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let lane = &easyhub_fsio::Unlaned;
        let writer = AccessPolicyStore::new(dir.path());
        writer.create_principal(lane, Some("svc-cache".to_owned()), PrincipalKind::Service, "CacheSvc", set(&[DaemonPermission::DaemonRead]), 100).unwrap();
        let (cred, token) = writer.issue_service_token(lane, "svc-cache", "tok-1", None, Some(500), 100).unwrap();

        // Fresh store pointing at the same directory has an empty in-memory cache -> must fail closed.
        let fresh = AccessPolicyStore::new(dir.path());
        assert_eq!(fresh.authenticate_cached_service_token(&token, 200).unwrap_err(), AccessError::CredentialNotFound);

        // Priming the cache via reload loads the persisted service token cleanly.
        fresh.reload(lane).unwrap();
        let grant = fresh.authenticate_cached_service_token(&token, 200).unwrap();
        assert_eq!(grant.principal_id, "svc-cache");
        assert_eq!(grant.credential_id, cred.id);
        assert_eq!(grant.ceiling, set(&[DaemonPermission::DaemonRead]));

        // Expiry and revocation are enforced strictly from cache.
        assert_eq!(fresh.authenticate_cached_service_token(&token, 500).unwrap_err(), AccessError::CredentialExpired);
        fresh.revoke_credential(lane, &cred.id).unwrap();
        assert_eq!(fresh.authenticate_cached_service_token(&token, 200).unwrap_err(), AccessError::CredentialRevoked);
    }
}

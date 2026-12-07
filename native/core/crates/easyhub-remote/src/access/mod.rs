//! Remote access as the core serves it: the device-wide settings, the live relay runtime, and the
//! `remoteAccess` domain service over both (`desktop-service.ts` `createRemoteAccess`).

pub mod legacy_revokes;
pub mod permissions;
pub mod runtime;
pub mod settings;

pub use easyhub_protocol::{DaemonPermission, PermissionEscalationError, PermissionSet, SessionPermissions};
pub use permissions::{
    AccessError, AccessPolicyStore, Credential, CredentialKind, InviteRecord, IssueDeviceCredentialRequest, MAX_CREDENTIALS, MAX_ID_LEN, MAX_INVITE_TTL_MS,
    MAX_INVITES, MAX_LABEL_LEN, MAX_POLICY_FILE_BYTES, MAX_PRINCIPALS, MAX_TOKEN_LEN, MintInviteRequest, Principal, PrincipalKind, RedeemedInvite,
    ResolvedGrant, SessionGrant,
};
pub use runtime::{
    LegLink, LegSend, OnTick, PairCodeSink, PairEffectsFactory, PairWiring, RemoteError, RemoteEvents, RemoteRuntime, RuntimeConfig, RuntimeSink,
};
pub use settings::{AccessSettings, SettingsView};

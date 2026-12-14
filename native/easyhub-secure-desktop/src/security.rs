//! Install secret, security-descriptor (SDDL) strings, constant-time secret
//! comparison, and the on-disk install state. The pure parts (SDDL building,
//! secret handling, state (de)serialization) carry the security-critical logic
//! and are unit-tested here; the current-user SID lookup lives in the Windows
//! layer and is injected as a string.

mod grants;
mod sas;
mod sddl;
mod state;
#[cfg(test)]
mod tests;

#[cfg(windows)]
pub use self::grants::ecdsa_p256_verify;
pub use self::grants::{
    CONTROLLER_KEY_BYTES, GRANT_CONTEXT, GRANT_LIFETIME, GRANT_REFRESH, GRANT_SIGNATURE_BYTES, GrantBook, GrantRefusal, decode_controller_key, encode_nonce,
    generate_challenge, grant_payload,
};
pub use self::sas::{
    SOFTWARE_SAS_POLICY_KEY, SOFTWARE_SAS_POLICY_VALUE, SOFTWARE_SAS_SERVICES, SasCleanup, SasPolicy, SasPolicyMarker, SasPolicyStore, SasSent,
    restore_software_sas, sas_policy, send_sas_under_policy,
};
pub use self::sddl::{
    AceClass, INHERIT_ONLY_ACE, PATH_MODIFY_MASK_DIR, PATH_MODIFY_MASK_FILE, PathKind, SHUTDOWN_EVENT_SDDL, SHUTDOWN_TOKEN_HEX, SYSTEM_SID, TRUSTED_PATH_SIDS,
    USER_READ_EXECUTE, ace_controls_access, binary_sddl, classify_ace_type, generate_shutdown_token, is_shutdown_token, is_sid_literal, is_system_sid,
    is_trusted_path_sid, mask_can_modify_path, pipe_sddl, service_sddl, state_dir_sddl, state_file_sddl,
};
pub use self::state::{
    CLIENT_LABEL, DelegationPolicy, InstallState, MAX_CONTROLLER_KEYS, NONCE_BYTES, SECRET_BYTES, SERVER_LABEL, auth_tag, client_auth_tag, decode_nonce,
    generate_nonce, generate_secret, secret_key, secret_matches, server_auth_tag,
};

//! SDDL builders, SID validation, shutdown tokens, and DACL/ACE classification predicates.

use rand::RngCore;

use super::state::NONCE_BYTES;

/// Reject anything that is not a plain SID string. The SID is interpolated into
/// an SDDL string, so a non-SID value (spaces, parentheses, semicolons) must
/// never reach [`pipe_sddl`] or [`state_file_sddl`].
pub fn is_sid_literal(sid: &str) -> bool {
    let mut parts = sid.split('-');
    parts.next() == Some("S") && parts.next() == Some("1") && {
        let rest: Vec<&str> = parts.collect();
        !rest.is_empty() && rest.len() <= 16 && rest.iter().all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    }
}

/// `FILE_GENERIC_READ | FILE_GENERIC_EXECUTE` as a hex access mask: the only
/// rights the installing user is granted on the install directory and the
/// copied binary. Read + execute, never write/delete/change-permissions, so the
/// user who opted in cannot replace the SYSTEM-launched binary.
pub const USER_READ_EXECUTE: &str = "0x1200a9";

/// SDDL for the app-facing named pipe. SYSTEM and Administrators get full
/// control (the helper runs as SYSTEM); the installing user gets read+write
/// (connect, read frames, send input). `P` blocks inherited ACEs; no `A` entry
/// for anyone else denies every other principal — including other standard
/// users on the box — by the absence of a grant. The `S:` mandatory-label ACE
/// pins the object at Medium integrity with no-write/read/execute-up, so a
/// low-integrity or AppContainer client (e.g. a sandboxed renderer) is denied
/// access outright, before the secret is ever evaluated.
pub fn pipe_sddl(user_sid: &str) -> Option<String> {
    is_sid_literal(user_sid).then(|| format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{user_sid})S:(ML;;NWNRNX;;;ME)"))
}

/// SDDL for the service <-> helper shutdown events: SYSTEM only, protected.
/// Both ends run as SYSTEM; no user process may signal (forge a stop) or wait
/// on (spoof an acknowledgement for) them.
pub const SHUTDOWN_EVENT_SDDL: &str = "D:P(A;;GA;;;SY)";

/// Length in hex characters of the per-launch shutdown-channel token.
pub const SHUTDOWN_TOKEN_HEX: usize = 2 * NONCE_BYTES;

/// A fresh, unguessable per-launch token naming one helper's shutdown events.
/// Unguessable names mean nothing can pre-create (squat) them, and the service
/// additionally refuses an event that already exists.
pub fn generate_shutdown_token() -> String {
    let mut bytes = [0u8; NONCE_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `token` is a well-formed shutdown token (lowercase hex, exact
/// length) — the helper validates its command-line argument with this before
/// building object names from it.
pub fn is_shutdown_token(token: &str) -> bool {
    token.len() == SHUTDOWN_TOKEN_HEX && token.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// SDDL for the state file: SYSTEM and Administrators full, installing user
/// read-only, nobody else. The file holds public material (enrolled phones'
/// public keys, delegation policy, SID, versions) **and** the pipe secret; the
/// secret is shared by design with the installing user's app, which must read
/// it for the pipe's mutual HMAC handshake, so that user keeps read access and
/// every other principal is excluded. The user never writes it.
pub fn state_file_sddl(user_sid: &str) -> Option<String> {
    is_sid_literal(user_sid).then(|| format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;{user_sid})"))
}

/// SDDL for the install directory (`%ProgramData%\EasyHub\SecureDesktop`), used
/// as the security descriptor the directory is *created* with so it is
/// protected atomically, before the secret is ever written. Owner
/// Administrators, primary group SYSTEM, a protected (`P`) DACL that grants
/// SYSTEM and Administrators full control and the installing user only
/// read+execute, inherited (`OICI`) by the binary and state file beneath it.
/// `P` strips every inherited ACE, so no user-writable ACE can leak in from
/// `%ProgramData%`.
pub fn state_dir_sddl(user_sid: &str) -> Option<String> {
    is_sid_literal(user_sid).then(|| format!("O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;{USER_READ_EXECUTE};;;{user_sid})"))
}

/// SDDL for the copied service binary: owner Administrators, SYSTEM and
/// Administrators full, installing user read+execute only. Protected so no
/// inherited user-write ACE applies; this is what stops the user who installed
/// from overwriting the file the service runs as SYSTEM.
pub fn binary_sddl(user_sid: &str) -> Option<String> {
    is_sid_literal(user_sid).then(|| format!("O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;{USER_READ_EXECUTE};;;{user_sid})"))
}

/// The well-known SID of `NT AUTHORITY\SYSTEM`.
pub const SYSTEM_SID: &str = "S-1-5-18";

/// SIDs allowed to own or hold modify rights on the install path and its
/// ancestors: SYSTEM, the Administrators group, CREATOR OWNER (resolves to the
/// Administrators owner we set), and TrustedInstaller. Any other principal with
/// a path-modifying grant means the path is attacker-controllable.
pub const TRUSTED_PATH_SIDS: [&str; 4] = [SYSTEM_SID, "S-1-5-32-544", "S-1-3-0", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"];

/// `true` for `NT AUTHORITY\SYSTEM`. Used by the client to confirm the pipe
/// server it connected to is the SYSTEM helper, not a same-name squatter.
pub fn is_system_sid(sid: &str) -> bool {
    sid.eq_ignore_ascii_case(SYSTEM_SID)
}

/// `true` if `sid` may own or modify a trusted install path.
pub fn is_trusted_path_sid(sid: &str) -> bool {
    TRUSTED_PATH_SIDS.iter().any(|trusted| sid.eq_ignore_ascii_case(trusted))
}

/// Whether a path element is a file or a directory. The raw access bits `0x02`
/// and `0x04` mean *write / append file content* on a file but *create child
/// file / subdirectory* on a directory, so the two kinds need different
/// "modify" masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    File,
    Directory,
}

/// Bits that let a principal replace, redirect, or re-permission a **directory**
/// element: `DELETE`, `FILE_DELETE_CHILD`, `WRITE_DAC`, `WRITE_OWNER`,
/// `GENERIC_WRITE`, `GENERIC_ALL`. The create-child bits (`FILE_ADD_FILE` =
/// `0x02`, `FILE_ADD_SUBDIRECTORY` = `0x04`) are excluded on purpose: standard
/// Windows roots (`C:\`, `%ProgramData%`) grant users "create" there by
/// default, and creating a sibling cannot overwrite or redirect our
/// already-created, protected elements, so flagging them would be a false
/// positive.
pub const PATH_MODIFY_MASK_DIR: u32 = 0x0001_0000 // DELETE
    | 0x0000_0040 // FILE_DELETE_CHILD
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x4000_0000 // GENERIC_WRITE
    | 0x1000_0000; // GENERIC_ALL

/// Bits that let a principal modify a **file** element — i.e. overwrite the
/// SYSTEM-launched binary. Unlike the directory mask this **includes**
/// `FILE_WRITE_DATA` (`0x02`) and `FILE_APPEND_DATA` (`0x04`), which on a file
/// are the content-write rights: an admin-owned exe that ordinary users can
/// write must be rejected. `FILE_DELETE_CHILD` is meaningless on a file and
/// omitted.
pub const PATH_MODIFY_MASK_FILE: u32 = 0x0001_0000 // DELETE
    | 0x0000_0002 // FILE_WRITE_DATA
    | 0x0000_0004 // FILE_APPEND_DATA
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x4000_0000 // GENERIC_WRITE
    | 0x1000_0000; // GENERIC_ALL

/// `true` if an allow-ACE with this mask would let its holder modify a path
/// element of the given kind.
pub fn mask_can_modify_path(mask: u32, kind: PathKind) -> bool {
    let modify = match kind {
        PathKind::File => PATH_MODIFY_MASK_FILE,
        PathKind::Directory => PATH_MODIFY_MASK_DIR,
    };
    mask & modify != 0
}

/// Classification of a DACL ACE by its header `AceType`, for trusted-path
/// verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AceClass {
    /// A plain `ACCESS_ALLOWED` ACE: a mask followed by a single SID, which the
    /// verifier can read and check.
    Allow,
    /// A deny-family ACE: it only removes access, so it is safe to skip.
    Deny,
    /// Any other grant (object / callback allow ACEs) or an unknown type. Its
    /// in-memory layout differs from a plain allow ACE — an object ACE carries
    /// flags and a GUID before the SID — so the SID cannot be read at the plain
    /// offset. The verifier must **fail closed** rather than silently ignore a
    /// possible untrusted grant.
    Unsupported,
}

/// Classify a DACL ACE header type. Deny-family types are skipped; only the
/// plain allow type is parsed; every other (including object/callback *allow*)
/// type fails closed.
pub fn classify_ace_type(ace_type: u8) -> AceClass {
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0x00;
    const ACCESS_DENIED_ACE_TYPE: u8 = 0x01;
    const ACCESS_DENIED_OBJECT_ACE_TYPE: u8 = 0x06;
    const ACCESS_DENIED_CALLBACK_ACE_TYPE: u8 = 0x0A;
    const ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE: u8 = 0x0C;
    match ace_type {
        ACCESS_ALLOWED_ACE_TYPE => AceClass::Allow,
        ACCESS_DENIED_ACE_TYPE | ACCESS_DENIED_OBJECT_ACE_TYPE | ACCESS_DENIED_CALLBACK_ACE_TYPE | ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE => AceClass::Deny,
        _ => AceClass::Unsupported,
    }
}

/// `INHERIT_ONLY_ACE` in an ACE header's `AceFlags` (`winnt.h` `0x08`; SDDL `IO`).
pub const INHERIT_ONLY_ACE: u8 = 0x08;

/// `true` if an ACE with these header flags controls access to the object
/// whose DACL holds it.
///
/// An inherit-only ACE does not: "an inherit-only ACE which does not control
/// access to the object to which it is attached" (`ACE_HEADER`, Microsoft
/// Learn), and the kernel's access check skips it (`acl`'s on-disk test shows
/// an `IO` grant to the running user does not let it create anything). It is
/// only a template. A child created below (or re-propagated) receives it as an
/// *effective* ACE of the child's own DACL — flagged `INHERITED_ACE`,
/// `INHERIT_ONLY_ACE` cleared — and that copy is judged when the child itself
/// is verified. Stock Windows roots carry exactly such an ACE
/// (`C:\`: `(A;OICIIO;SDGXGWGR;;;AU)`, Authenticated Users "modify" for new
/// children only); counting it against `C:\` itself refused every install on
/// those machines. `INHERITED_ACE` alone changes nothing here: an inherited
/// ACE without `INHERIT_ONLY_ACE` is effective and still counts.
pub fn ace_controls_access(ace_flags: u8) -> bool {
    ace_flags & INHERIT_ONLY_ACE == 0
}

/// SDDL for the Windows service object. SYSTEM and Administrators get full
/// control; Authenticated Users keep the default read set; the installing user
/// is additionally granted start/stop/query so the app can control the service
/// after the single install-time UAC prompt without prompting again. Service
/// access letters: RP=start, WP=stop, LC=query-status, CC=query-config,
/// SW=enumerate-dependents, LO=interrogate, CR=user-defined-control,
/// RC=read-control, DT=pause/continue.
pub fn service_sddl(user_sid: &str) -> Option<String> {
    is_sid_literal(user_sid).then(|| {
        format!(
            "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)\
             (A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)\
             (A;;CCLCSWLOCRRC;;;AU)\
             (A;;RPWPLCRC;;;{user_sid})"
        )
    })
}

//! Controller-key enrollment, revocation, CLI flag parsing, and delegation-policy changes.

use serde_json::json;

use super::lock::{InstallLock, PrivateNamespace, acquire_install_lock, lock_refused};
use super::scm::service_registered;
use super::staging::{load_install_state, owned_by_other_user, recorded_owner, write_protected_state};
use super::{emit, fail, refuse_other_user};
use crate::security::{InstallState, decode_controller_key};
use crate::winutil::current_user_sid;
use crate::{log, paths, signature};

pub(super) fn controller_key_arg(args: &[String]) -> Result<Option<String>, String> {
    let Some(position) = args.iter().position(|arg| arg == "--controller-key") else {
        return Ok(None);
    };
    let key = args.get(position + 1).ok_or("--controller-key needs a value")?;
    decode_controller_key(key).ok_or("the controller key is not an uncompressed P-256 point (base64url)")?;
    Ok(Some(key.trim().to_string()))
}

/// Every `flag <value>` on the command line, each value validated as an
/// uncompressed P-256 point; `noun` names the key in the error. Zero is allowed.
/// Pure; unit-tested.
fn collect_flag_keys(args: &[String], flag: &str, noun: &str) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == flag {
            let key = args.get(index + 1).ok_or_else(|| format!("{flag} needs a value"))?;
            decode_controller_key(key).ok_or_else(|| format!("the {noun} is not an uncompressed P-256 point (base64url)"))?;
            keys.push(key.trim().to_string());
            index += 2;
        } else {
            index += 1;
        }
    }
    Ok(keys)
}

/// Every `--controller-key <value>`. Zero is allowed (`install` may install the
/// helper with no key yet). Pure; unit-tested.
pub(super) fn collect_controller_keys(args: &[String]) -> Result<Vec<String>, String> {
    collect_flag_keys(args, "--controller-key", "controller key")
}

/// Every `--revoke-key <value>`. Used by `enroll` to apply pending revokes in
/// the same elevation. Pure; unit-tested.
pub(super) fn collect_revoke_keys(args: &[String]) -> Result<Vec<String>, String> {
    collect_flag_keys(args, "--revoke-key", "revoke key")
}

/// Whether the command line asked for the credential-logon path (`--logon`):
/// the unelevated app runs the operation under an administrator token obtained
/// from a password on stdin, instead of a UAC elevation.
pub(super) fn wants_logon(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--logon")
}

/// The install state an install writes: freshly built and enrolling `keys`
/// (zero or more). Pure; unit-tested.
pub(super) fn install_state_for(user_sid: &str, keys: &[String], now_ms: u64) -> Result<InstallState, String> {
    InstallState::new(env!("CARGO_PKG_VERSION"), user_sid, paths::PIPE_NAME, now_ms).with_controller_keys(keys)
}

/// `enroll --controller-key k [--controller-key k2 …] [--revoke-key r …]`: add
/// each phone's key to an installed helper (and apply pending revokes in the
/// same step), keeping the rest. Three authorization sources:
/// - a UAC elevation (default),
/// - `--logon`: an administrator token logged on from a password on stdin
///   (the remote password fallback),
/// - `--delegated`: the unelevated, app-authorized path, honored only when the
///   SYSTEM service's stored delegation policy allows this signed app. The
///   delegated pipe op carries exactly one key and no revokes.
pub fn enroll(args: &[String]) -> i32 {
    let add = match collect_controller_keys(args) {
        Ok(add) => add,
        Err(error) => return fail(&error),
    };
    let remove = match collect_revoke_keys(args) {
        Ok(remove) => remove,
        Err(error) => return fail(&error),
    };
    if add.is_empty() && remove.is_empty() {
        return fail("enroll needs at least one --controller-key or --revoke-key");
    }
    if wants_delegated(args) {
        if !remove.is_empty() {
            return fail("the delegated enroll takes no --revoke-key");
        }
        return perform_delegated("enroll", &add);
    }
    if wants_logon(args) {
        return crate::logon::with_credential_logon(move || perform_key_change(&add, &remove));
    }
    perform_key_change(&add, &remove)
}

/// `revoke --controller-key k [--controller-key k2 …]`: remove each phone's
/// key, keeping the rest. Same three authorization sources as [`enroll`]; the
/// delegated pipe op carries exactly one key.
pub fn revoke(args: &[String]) -> i32 {
    let remove = match collect_controller_keys(args) {
        Ok(remove) => remove,
        Err(error) => return fail(&error),
    };
    if remove.is_empty() {
        return fail("revoke needs at least one --controller-key");
    }
    if wants_delegated(args) {
        return perform_delegated("revoke", &remove);
    }
    if wants_logon(args) {
        return crate::logon::with_credential_logon(move || perform_key_change(&[], &remove));
    }
    perform_key_change(&[], &remove)
}

/// Apply the adds and removes under one authorization (one UAC prompt, or one
/// logon). Takes the install lock, then the shared mutation.
fn perform_key_change(add: &[String], remove: &[String]) -> i32 {
    let _auth = match authorize_key_change() {
        Ok(auth) => auth,
        Err(code) => return code,
    };
    apply_key_change(add, remove)
}

/// Run one delegated op (exactly one key) through the service's delegation
/// pipe, unelevated. The client authenticates the service is SYSTEM and the
/// service authenticates this app; see [`crate::delegation`].
fn perform_delegated(op: &str, keys: &[String]) -> i32 {
    match keys {
        [key] => crate::delegation::request_key_change(op, key),
        _ => fail("the delegated path takes exactly one --controller-key"),
    }
}

/// Whether the command line asked for the delegated (unelevated, app-authorized)
/// path (`--delegated`).
fn wants_delegated(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--delegated")
}

/// `disable-delegation`: an elevated (UAC or `--logon`) security disable. Turns
/// off app-delegated enroll/revoke at once — the service re-reads the policy on
/// every request — while keeping the recorded app identity for audit.
/// Re-enabling needs an elevated `install`.
pub fn disable_delegation(args: &[String]) -> i32 {
    if wants_logon(args) {
        return crate::logon::with_credential_logon(perform_disable_delegation);
    }
    perform_disable_delegation()
}

fn perform_disable_delegation() -> i32 {
    let _auth = match authorize_key_change() {
        Ok(auth) => auth,
        Err(code) => return code,
    };
    if let Err(code) = confirm_installed_and_ours() {
        return code;
    }
    let mut state = match load_install_state() {
        Ok(state) => state,
        Err(error) => return fail(&error),
    };
    state.disable_delegation();
    if let Err(error) = write_protected_state(&state) {
        return fail(&error);
    }
    log::event("disable-delegation", "app delegation disabled");
    emit(json!({ "ok": true, "delegationEnabled": false }));
    0
}

/// How an enroll/revoke was authorized to change the key set. Authorization is
/// kept separate from the mutation ([`mutate_key_set`]) so each source is one
/// isolated arm.
enum KeyChangeAuth {
    Elevated(#[allow(dead_code)] PrivateNamespace),
}

fn authorize_key_change() -> Result<KeyChangeAuth, i32> {
    match acquire_install_lock() {
        InstallLock::Held(lock) => Ok(KeyChangeAuth::Elevated(lock)),
        refused => Err(lock_refused(refused)),
    }
}

/// The authorized mutation for the CLI paths (elevated UAC or logon): confirm
/// the install is ours, then apply the adds and removes and report. The caller
/// already holds a [`KeyChangeAuth`].
fn apply_key_change(add: &[String], remove: &[String]) -> i32 {
    if let Err(code) = confirm_installed_and_ours() {
        return code;
    }
    match mutate_key_set(add, remove) {
        Ok(changed) => {
            emit(json!({ "ok": true, "installed": true, "changed": changed }));
            0
        }
        Err(error) => fail(&error),
    }
}

fn confirm_installed_and_ours() -> Result<(), i32> {
    let sid = current_user_sid().map_err(|error| fail(&format!("cannot resolve user SID: {error}")))?;
    let registered = service_registered().map_err(|error| fail(&error))?;
    if !registered {
        return Err(fail("the secure-desktop helper is not installed; install it before enrolling a key"));
    }
    // SYSTEM is the service applying a delegated change for the verified
    // installing user; the owner check only guards against a *different user*
    // taking over, which SYSTEM is not.
    if !crate::security::is_system_sid(&sid) && owned_by_other_user(registered, recorded_owner().as_deref(), &sid) {
        return Err(refuse_other_user("enroll"));
    }
    Ok(())
}

fn mutate_key_set(add: &[String], remove: &[String]) -> Result<bool, String> {
    let mut state = load_install_state()?;
    let mut changed = false;
    for key in remove {
        changed |= state.revoke_key(key);
    }
    for key in add {
        changed |= state.enroll_key(key)?;
    }
    if changed {
        write_protected_state(&state)?;
        log::event("key-change", &format!("controller key set updated (+{} -{})", add.len(), remove.len()));
    }
    Ok(changed)
}

/// The delegated (unelevated, app-authorized) mutation the service runs after
/// it has authenticated the calling app: take the install lock as SYSTEM, then
/// apply exactly one add or one remove through the shared [`mutate_key_set`].
/// Returns whether the set changed, or an error string for the pipe reply. It
/// never emits to stdout (the service has no console peer).
pub(crate) fn apply_delegated_key_change(op: &str, key: &str, expected: &signature::SignerPolicy) -> Result<bool, String> {
    let _auth = match authorize_key_change() {
        Ok(auth) => auth,
        Err(_) => return Err("the install lock is held or unavailable".into()),
    };
    confirm_installed_and_ours().map_err(|_| "the helper is not installed for this account".to_string())?;
    let state = load_install_state()?;
    if !delegation_still_authorized(&state, expected) {
        return Err("app delegation was disabled or changed before the request was applied".into());
    }
    match op {
        "enroll" => mutate_key_set(std::slice::from_ref(&key.to_string()), &[]),
        "revoke" => mutate_key_set(&[], std::slice::from_ref(&key.to_string())),
        other => Err(format!("unknown delegated operation {other:?}")),
    }
}

/// Whether the stored delegation policy still authorizes `expected` — enabled,
/// and the same app signer. The under-lock guard against a disable racing an
/// in-flight delegated request. Pure; unit-tested.
pub(super) fn delegation_still_authorized(state: &InstallState, expected: &signature::SignerPolicy) -> bool {
    state.delegation.authorized_signer() == Some((expected.subject.as_str(), expected.profile_eku.as_str()))
}

//! Install / uninstall / status, plus service start/stop.
//!
//! `install` is the single elevated step: it is launched by the app with the
//! `runas` verb (one UAC prompt). It generates the per-install secret, writes
//! the ACL-protected state, creates the demand-start LocalSystem service,
//! widens the service's DACL so the installing user can start/stop/query it
//! without another prompt, and starts it. `uninstall` stops and deletes the
//! service and removes every file. `status` needs no elevation: the default
//! service DACL already lets a normal user query it, and the state file grants
//! the installing user read access. All results are printed as JSON for the
//! main-process client to parse.
//!
//! Install is on demand: the app runs `install` elevated only when the paired
//! phone asks for the helper or the person approves PC access in Computer Use
//! setup (never on app install or update), and `check` (no elevation) reports
//! its state for those and for the app uninstaller, which runs `uninstall`
//! elevated only when something is installed. `install` over an existing
//! registration upgrades it in place, so a helper left outdated by an app
//! update is fixed by the next request or approval.

mod apps_entry;
mod check;
mod keys;
mod lock;
mod removal;
mod scm;
mod staging;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use serde_json::json;
use windows::Win32::System::Services::{SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, StartServiceW};

pub use self::check::check;
pub(crate) use self::keys::apply_delegated_key_change;
pub use self::keys::{disable_delegation, enroll, revoke};
pub(crate) use self::lock::well_known_sid;

use self::apps_entry::{FROM_APPS_ARG, process_is_elevated, uninstall_elevated_from_apps};
use self::keys::{collect_controller_keys, install_state_for, wants_logon};
use self::lock::{InstallLock, acquire_install_lock, lock_refused};
use self::removal::{ThisMachine, fail_and_roll_back, uninstall_from};
use self::scm::{
    ServiceProgress, StartWait, open_manager, open_service, query_process_status, register_service, service_registered, start_failure, stop_existing_service,
    wait_until_running,
};
use self::staging::{load_install_state, owned_by_other_user, recorded_owner, stage_protected_binary, write_protected_state};
use crate::winutil::{current_user_sid, is_win32_error, now_ms};
use crate::{log, signature};

/// Exit code when the per-machine install lock is already held: another
/// elevated install/uninstall is running, so this one did nothing. The app
/// maps it to an "in progress" outcome, not a failure.
const EXIT_BUSY: i32 = 75;
/// Exit code when the service is already installed for a different Windows
/// account (the same code `check` uses for that state). Nothing was changed;
/// transferring ownership is not supported.
const EXIT_OTHER_USER: i32 = 4;
/// Exit code when the image to stage was refused: an unpinned (local/dev)
/// build, an invalid signature, a signer other than the pinned release
/// publisher, or an image that moved while it was being opened.
const EXIT_UNTRUSTED_IMAGE: i32 = 5;
/// Exit code when the image's certificate revocation status could not be
/// determined (no CRL/OCSP answer within the bounded retrieval time).
const EXIT_REVOCATION_UNKNOWN: i32 = 6;
/// Exit code of `check --controller-key k` when the helper is installed and
/// current but that phone's key is not enrolled: the phone is offered an
/// `enroll` (add its key) rather than a reinstall.
const EXIT_NOT_ENROLLED: i32 = 7;
// Exit codes of the credential-logon path (`--logon`): the typed password did
// not authenticate, the account is not an unfiltered administrator, or the
// account/policy refused this logon. The app maps each to a phone outcome.
pub(crate) const EXIT_BAD_CREDENTIALS: i32 = 10;
pub(crate) const EXIT_NOT_ADMIN: i32 = 11;
pub(crate) const EXIT_LOGON_TYPE_DENIED: i32 = 12;
pub(crate) const EXIT_ACCOUNT_LOCKED: i32 = 13;
pub(crate) const EXIT_ACCOUNT_DISABLED: i32 = 14;
pub(crate) const EXIT_POLICY_BLOCKED: i32 = 15;
// Exit codes of the delegated (unelevated, app-authorized) path (`--delegated`):
// delegation is off (never opted in, or disabled), or the service refused this
// caller / was unreachable. The app maps each to a phone outcome.
pub(crate) const EXIT_DELEGATION_DISABLED: i32 = 20;
pub(crate) const EXIT_DELEGATION_DENIED: i32 = 21;
pub(crate) const EXIT_DELEGATION_UNAVAILABLE: i32 = 22;

pub(crate) fn emit(value: serde_json::Value) {
    let text = value.to_string();
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{text}");
}

pub(crate) fn fail(message: &str) -> i32 {
    emit(json!({ "ok": false, "error": message }));
    1
}

/// Refuse to act on another Windows account's install: nothing was changed.
fn refuse_other_user(operation: &str) -> i32 {
    log::event(operation, "refused: the service is installed for another Windows account");
    emit(json!({
        "ok": false,
        "otherUser": true,
        "error": "the secure-desktop service is installed for another Windows account",
    }));
    EXIT_OTHER_USER
}

/// Report a refused source image with its exit code (5 untrusted, 6 revocation
/// status unknown).
fn refuse_image(refusal: &signature::Refusal) -> i32 {
    emit(json!({ "ok": false, "error": refusal.message() }));
    match refusal {
        signature::Refusal::Untrusted(_) => EXIT_UNTRUSTED_IMAGE,
        signature::Refusal::RevocationUnknown(_) => EXIT_REVOCATION_UNKNOWN,
    }
}

/// `install [--controller-key k]...` (zero or more keys) under one UAC
/// elevation, or — with `--logon` — under an administrator token logged on
/// from a password on stdin (the unelevated app's remote fallback).
pub fn install(args: &[String]) -> i32 {
    // Collected (and validated) before the lock. Zero keys is allowed: the
    // helper installs but refuses all input until a key is enrolled.
    let keys = match collect_controller_keys(args) {
        Ok(keys) => keys,
        Err(error) => return fail(&error),
    };
    if wants_logon(args) {
        return crate::logon::with_credential_logon(move || perform_install(&keys));
    }
    perform_install(&keys)
}

fn perform_install(keys: &[String]) -> i32 {
    let _lock = match acquire_install_lock() {
        InstallLock::Held(lock) => lock,
        refused => return lock_refused(refused),
    };

    let sid = match current_user_sid() {
        Ok(sid) => sid,
        Err(error) => return fail(&format!("cannot resolve user SID: {error}")),
    };

    let registered = match service_registered() {
        Ok(registered) => registered,
        Err(error) => return fail(&error),
    };
    if owned_by_other_user(registered, recorded_owner().as_deref(), &sid) {
        return refuse_other_user("install");
    }

    let verified = match signature::verify_own_image() {
        Ok(verified) => verified,
        Err(refusal) => {
            log::event("install", &format!("refused the source image: {}", refusal.message()));
            return refuse_image(&refusal);
        }
    };
    log::event("install", &format!("source image verified (signer {:?})", verified.subject));

    // An existing registration is upgraded in place: the running service holds
    // its binary open, so stop it before the protected copy is replaced. If it
    // will not stop, the old install is left exactly as it was.
    if let Err(error) = stop_existing_service() {
        return fail(&error);
    }

    // Stage the verified bytes into a protected machine directory first (this
    // also creates and verifies the directory the secret will live in), then
    // write the secret into that protected directory.
    let bin_path = match stage_protected_binary(&sid, &verified.bytes) {
        Ok(path) => path,
        Err(error) => return fail_and_roll_back(&error),
    };

    let mut state = match install_state_for(&sid, keys, now_ms()) {
        Ok(state) => state,
        Err(error) => return fail_and_roll_back(&error),
    };
    match signature::release_signer_policy() {
        Ok(policy) => state.enable_delegation(&policy.subject, &policy.profile_eku),
        Err(error) => return fail_and_roll_back(&format!("record the delegation signer: {error}")),
    }
    if let Err(error) = write_protected_state(&state) {
        return fail_and_roll_back(&error);
    }

    let service = match register_service(&sid, &bin_path) {
        Ok(service) => service,
        Err(error) => return fail_and_roll_back(&error),
    };
    let started = wait_until_running(|| query_process_status(&service).map(|status| ServiceProgress::of(&status)), std::thread::sleep, Instant::now);
    let mut report = json!({
        "ok": true,
        "installed": true,
        "running": started == StartWait::Running,
        "version": state.product_version,
    });
    if let Some(reason) = start_failure(started) {
        log::event("install", &format!("service installed; not confirmed running: {reason}"));
        report["warning"] = json!(reason);
    } else {
        log::event("install", "service installed and running");
    }
    emit(report);
    0
}

pub fn uninstall(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == FROM_APPS_ARG) {
        match process_is_elevated() {
            Ok(true) => {}
            Ok(false) => return uninstall_elevated_from_apps(),
            Err(error) => return fail(&error),
        }
    }
    uninstall_elevated()
}

fn uninstall_elevated() -> i32 {
    log::event("uninstall", "requested");
    let _lock = match acquire_install_lock() {
        InstallLock::Held(lock) => lock,
        refused => return lock_refused(refused),
    };
    uninstall_from(&mut ThisMachine)
}

/// Open the service read-only and report installed / running / version.
pub fn status() -> i32 {
    let version = load_install_state().ok().map(|state| state.product_version);

    let manager = match open_manager(SC_MANAGER_CONNECT) {
        Ok(manager) => manager,
        Err(error) => return fail(&error),
    };
    let service = match open_service(&manager, SERVICE_QUERY_STATUS) {
        Ok(Some(service)) => service,
        Ok(None) => {
            emit(json!({ "ok": true, "installed": false, "running": false, "version": version }));
            return 0;
        }
        Err(error) => return fail(&error),
    };

    let running = query_process_status(&service).is_some_and(|status| status.dwCurrentState == SERVICE_RUNNING);

    emit(json!({ "ok": true, "installed": true, "running": running, "version": version }));
    0
}

/// Start the already-installed service without elevation. The install granted
/// the installing user start/stop/query on the service, so this needs no UAC —
/// it is how the app brings a demand-start service back up after a reboot when
/// a remote session needs it. A normal start passes through START_PENDING, so
/// this follows it to RUNNING or a terminal state (bounded) before answering.
/// Prints `{installed, running}` and exits 0 when the service is running,
/// non-zero (with the reason) otherwise.
pub fn start() -> i32 {
    let manager = match open_manager(SC_MANAGER_CONNECT) {
        Ok(manager) => manager,
        Err(error) => return fail(&error),
    };
    let service = match open_service(&manager, SERVICE_START | SERVICE_QUERY_STATUS) {
        Ok(Some(service)) => service,
        Ok(None) => {
            emit(json!({ "ok": true, "installed": false, "running": false }));
            return 1;
        }
        Err(error) => return fail(&error),
    };

    let already_running = query_process_status(&service).is_some_and(|s| s.dwCurrentState == SERVICE_RUNNING);
    if !already_running {
        // SAFETY: `service` is a valid service handle opened with `SERVICE_START` access.
        if let Err(error) = unsafe { StartServiceW(service.0, None) } {
            // ERROR_SERVICE_ALREADY_RUNNING (1056) is success: another caller
            // won the race. Anything else is a real failure.
            const ERROR_SERVICE_ALREADY_RUNNING: u32 = 1056;
            if !is_win32_error(&error, ERROR_SERVICE_ALREADY_RUNNING) {
                return fail(&format!("start service: {error}"));
            }
        }
    }

    let outcome = wait_until_running(|| query_process_status(&service).map(|status| ServiceProgress::of(&status)), std::thread::sleep, Instant::now);
    match start_failure(outcome) {
        None => {
            emit(json!({ "ok": true, "installed": true, "running": true }));
            0
        }
        Some(error) => {
            emit(json!({ "ok": false, "installed": true, "running": false, "error": error }));
            1
        }
    }
}

/// Unelevated: run the verification `install` applies to its source image —
/// without a path, to this running image (the release workflow runs it on the
/// packaged, signed helper; the app runs it before asking for elevation);
/// with a path, to that file. Read-only; exits 0 when it would be accepted,
/// [`EXIT_UNTRUSTED_IMAGE`] / [`EXIT_REVOCATION_UNKNOWN`] with the reason
/// otherwise.
pub fn verify_image(args: &[String]) -> i32 {
    let result = match args.first() {
        Some(path) => signature::verify_file(Path::new(path)),
        None => signature::verify_own_image(),
    };
    match result {
        Ok(verified) => {
            emit(json!({ "ok": true, "signer": verified.subject }));
            0
        }
        Err(refusal) => refuse_image(&refusal),
    }
}

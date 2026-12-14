//! Unelevated installation state inspection (`check`).

use serde_json::json;
use windows::Win32::System::Services::{SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS};

use super::keys::controller_key_arg;
use super::scm::{open_manager, open_service};
use super::{EXIT_NOT_ENROLLED, emit, fail};
use crate::paths;
use crate::security::InstallState;

/// How the on-disk install state reads for the *current* user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StateStatus {
    /// Present, parseable, and enrolls the requesting phone's key (any key
    /// when the check names none).
    Valid,
    /// Present and parseable, but enrolls no controller key (an install from
    /// before control grants) or a different phone's key than the one asking:
    /// the helper would refuse that phone's input, so it needs an update.
    Unenrolled,
    /// Present but not parseable (corruption, wrong schema).
    Invalid,
    /// No state file.
    Missing,
    /// Present but this user is denied read — the hallmark of an install owned
    /// by a different Windows account (the state DACL grants only the
    /// installing user read).
    AccessDenied,
}

/// What `check` found, as the installer's decision input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InstallCheck {
    /// Registered, state readable, and the protected copy is this binary.
    Current,
    /// Neither a registration nor any state: nothing to install over or remove.
    Missing,
    /// Anything in between for *this* user: an older binary, unreadable/invalid
    /// state, or a partial install. `install` repairs it; `uninstall` removes it.
    Stale,
    /// Registered, but owned by a different Windows account (its state is
    /// readable only by that user). A request must not silently take it over.
    OtherUser,
    /// Installed and current, but the requesting phone's key is not enrolled:
    /// an `enroll` adds it (no reinstall). Only ever returned when `check` was
    /// given `--controller-key`.
    NotEnrolled,
}

impl InstallCheck {
    /// Exit codes the installer branches on: 0 current, 1 missing, 2 stale,
    /// 4 other-user, 7 not-enrolled (3 is reserved for "could not determine",
    /// see [`check`]).
    pub(super) fn exit_code(self) -> i32 {
        match self {
            InstallCheck::Current => 0,
            InstallCheck::Missing => 1,
            InstallCheck::Stale => 2,
            InstallCheck::OtherUser => 4,
            InstallCheck::NotEnrolled => EXIT_NOT_ENROLLED,
        }
    }

    fn label(self) -> &'static str {
        match self {
            InstallCheck::Current => "current",
            InstallCheck::Missing => "missing",
            InstallCheck::Stale => "stale",
            InstallCheck::OtherUser => "other-user",
            InstallCheck::NotEnrolled => "not-enrolled",
        }
    }
}

pub(super) fn install_check(service_registered: bool, state: StateStatus, state_dir_present: bool, binary_matches: bool) -> InstallCheck {
    match state {
        StateStatus::AccessDenied if service_registered => InstallCheck::OtherUser,
        _ if !service_registered && !state_dir_present => InstallCheck::Missing,
        StateStatus::Valid if service_registered && binary_matches => InstallCheck::Current,
        // Installed and current, but this phone's key is not enrolled: the
        // helper only needs that one key added, not a reinstall.
        StateStatus::Unenrolled if service_registered && binary_matches => InstallCheck::NotEnrolled,
        _ => InstallCheck::Stale,
    }
}

/// Whether a parsed state enrolls a controller key, and the requesting phone's
/// key when one is named (compared as decoded points). Pure; unit-tested.
pub(super) fn enrollment_status(state: &InstallState, requested: Option<&str>) -> StateStatus {
    match requested {
        Some(key) if state.is_key_enrolled(key) => StateStatus::Valid,
        Some(_) => StateStatus::Unenrolled,
        None if state.controller_keys_bytes().is_empty() => StateStatus::Unenrolled,
        None => StateStatus::Valid,
    }
}

/// Read the install state's status for this user (present/parseable, invalid,
/// missing, or denied).
fn read_state_status(requested_key: Option<&str>) -> StateStatus {
    match std::fs::read_to_string(paths::state_file()) {
        Ok(text) => match InstallState::from_json(&text) {
            Ok(state) => enrollment_status(&state, requested_key),
            Err(_) => StateStatus::Invalid,
        },
        Err(error) => match error.kind() {
            std::io::ErrorKind::NotFound => StateStatus::Missing,
            std::io::ErrorKind::PermissionDenied => StateStatus::AccessDenied,
            _ => StateStatus::Invalid,
        },
    }
}

/// Unelevated check of whether the installed service matches this binary.
/// Prints `{"ok":true,"check":"current|missing|stale|other-user|not-enrolled"}`
/// and exits 0/1/2/4/7; any failure to determine it prints an error and exits 3, which the
/// installer treats like "not current".
pub fn check(args: &[String]) -> i32 {
    const UNDETERMINED: i32 = 3;
    let requested_key = match controller_key_arg(args) {
        Ok(key) => key,
        Err(error) => {
            fail(&error);
            return UNDETERMINED;
        }
    };
    let registered = match open_manager(SC_MANAGER_CONNECT).and_then(|manager| open_service(&manager, SERVICE_QUERY_STATUS)) {
        Ok(service) => service.is_some(),
        Err(error) => {
            fail(&error);
            return UNDETERMINED;
        }
    };
    let state = read_state_status(requested_key.as_deref());
    let binary_matches = match (std::env::current_exe(), std::fs::read(paths::bin_exe())) {
        (Ok(current), Ok(installed)) => std::fs::read(current).is_ok_and(|bytes| bytes == installed),
        _ => false,
    };
    let outcome = install_check(registered, state, paths::state_dir().exists(), binary_matches);
    emit(json!({ "ok": true, "check": outcome.label() }));
    outcome.exit_code()
}

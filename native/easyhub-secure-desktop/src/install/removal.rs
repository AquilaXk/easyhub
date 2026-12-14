//! Rollback, uninstall ordering, and self-parking removal of the protected install tree.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde_json::json;
use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows::Win32::Storage::FileSystem::{CreateDirectoryW, MOVE_FILE_FLAGS, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::core::PCWSTR;

use super::apps_entry::remove_apps_entry;
use super::scm::{remove_service, service_registered};
use super::staging::{owned_by_other_user, recorded_owner};
use super::{emit, fail, refuse_other_user};
use crate::winutil::{SecurityDescriptor, current_user_sid, now_ms, wide};
use crate::{log, paths};

fn recover_software_sas() -> Result<(), String> {
    match crate::service::recover_software_sas() {
        Ok(outcome) => {
            log::event("uninstall", &format!("software SAS marker resolved: {outcome:?}"));
            Ok(())
        }
        Err(error) => Err(format!("the software SAS policy could not be restored ({error}); the state folder and its marker are kept for a retry")),
    }
}

/// The cleanup state after a removal/rollback: everything gone, or something
/// left behind. "Incomplete" is deliberately distinct from "not installed" so
/// the caller never reports a half-removed install as clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cleanup {
    Clean,
    Incomplete,
}

impl Cleanup {
    fn label(self) -> &'static str {
        match self {
            Cleanup::Clean => "clean",
            Cleanup::Incomplete => "incomplete",
        }
    }
}

/// The files may be deleted only when the service is confirmed stopped and its
/// registration is gone, so a still-registered or still-running service never
/// loses the binary it runs as SYSTEM.
pub(super) fn may_remove_files(service_removed: &Result<(), String>) -> bool {
    service_removed.is_ok()
}

/// Decide the cleanup state from the two removal results and collect every
/// problem into `problems` (pure; unit-tested). Either failure is incomplete.
pub(super) fn cleanup_outcome(service_removed: &Result<(), String>, files_removed: &Result<(), String>, problems: &mut Vec<String>) -> Cleanup {
    let mut clean = true;
    if let Err(error) = service_removed {
        problems.push(format!("service removal failed: {error}"));
        clean = false;
    }
    if let Err(error) = files_removed {
        problems.push(format!("state removal failed: {error}"));
        clean = false;
    }
    if clean { Cleanup::Clean } else { Cleanup::Incomplete }
}

pub(super) fn fail_and_roll_back(error: &str) -> i32 {
    let (cleanup, problems) = roll_back(&mut ThisMachine);
    for problem in &problems {
        log::event("install", problem);
    }
    emit(json!({
        "ok": false,
        "error": error,
        "cleanup": cleanup.label(),
        "warnings": problems,
    }));
    1
}

/// The removal steps of [`fail_and_roll_back`], over an [`UninstallTarget`] so
/// the unconfirmed-stop path is testable without the SCM.
pub(super) fn roll_back(target: &mut impl UninstallTarget) -> (Cleanup, Vec<String>) {
    let mut problems = Vec::new();
    let service_removed = target.remove_service();
    let files_removed = if may_remove_files(&service_removed) {
        target.recover_software_sas().and_then(|()| target.remove_state_dir(&mut problems)).and_then(|()| target.remove_apps_entry())
    } else {
        Err(FILES_KEPT_FOR_SERVICE.into())
    };
    let cleanup = cleanup_outcome(&service_removed, &files_removed, &mut problems);
    (cleanup, problems)
}

/// Why a rollback removed no files.
pub(super) const FILES_KEPT_FOR_SERVICE: &str =
    "left in place (with the software SAS marker and the uninstall entry) because the service was not confirmed stopped and removed";

/// What `uninstall` reads and removes, so its order — ownership before any
/// removal — is testable without the SCM.
pub(super) trait UninstallTarget {
    /// The elevated caller's SID.
    fn caller_sid(&self) -> Result<String, String>;
    fn service_registered(&self) -> Result<bool, String>;
    /// The SID an existing install recorded.
    fn recorded_owner(&self) -> Option<String>;
    /// Stop and delete the service; an error (nothing else may be removed
    /// then) unless it is confirmed stopped and deleted, or absent.
    fn remove_service(&mut self) -> Result<(), String>;
    fn recover_software_sas(&mut self) -> Result<(), String>;
    fn remove_state_dir(&mut self, warnings: &mut Vec<String>) -> Result<(), String>;
    fn remove_apps_entry(&mut self) -> Result<(), String>;
}

/// The real service and state on this machine.
pub(super) struct ThisMachine;

impl UninstallTarget for ThisMachine {
    fn caller_sid(&self) -> Result<String, String> {
        current_user_sid().map_err(|error| format!("cannot resolve user SID: {error}"))
    }
    fn service_registered(&self) -> Result<bool, String> {
        service_registered()
    }
    fn recorded_owner(&self) -> Option<String> {
        recorded_owner()
    }
    fn remove_service(&mut self) -> Result<(), String> {
        remove_service()
    }
    fn recover_software_sas(&mut self) -> Result<(), String> {
        recover_software_sas()
    }
    fn remove_state_dir(&mut self, warnings: &mut Vec<String>) -> Result<(), String> {
        let state = paths::state_dir();
        let unique = format!("{}-{}", std::process::id(), now_ms());
        let parking = parking_dir_for(&state, &unique).ok_or_else(|| format!("{} has no parent directory", state.display()))?;
        let image = std::env::current_exe().ok();
        remove_tree_around_image(&mut RealRemovalFs, &state, image.as_deref(), &parking, warnings).map(|parked| {
            if let Some(parked) = parked {
                warnings.push(format!("the running uninstaller was moved to {} and is deleted at the next restart", parked.display()));
            }
        })
    }
    fn remove_apps_entry(&mut self) -> Result<(), String> {
        remove_apps_entry()
    }
}

/// The filesystem steps of removing the state tree, behind a trait so the
/// parking, cross-volume and failure paths are testable with a fake.
pub(super) trait RemovalFs {
    /// Create a new, empty, admin-only directory; an existing one is an error.
    fn create_parking_dir(&mut self, dir: &Path) -> Result<(), String>;
    /// Rename on the same volume; never copies, so it fails across volumes.
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String>;
    /// Remove a directory tree; a missing tree is success.
    fn remove_tree(&mut self, dir: &Path) -> Result<(), String>;
    fn remove_empty_dir(&mut self, dir: &Path) -> Result<(), String>;
    /// Register `path` for deletion at the next restart.
    fn delete_at_restart(&mut self, path: &Path) -> Result<(), String>;
}

/// SYSTEM and Administrators only, owner Administrators, nothing inherited
/// from the parent: the parking directory is created with it atomically.
const PARKING_DIR_SDDL: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

struct RealRemovalFs;

impl RemovalFs for RealRemovalFs {
    fn create_parking_dir(&mut self, dir: &Path) -> Result<(), String> {
        let descriptor = SecurityDescriptor::from_sddl(PARKING_DIR_SDDL).map_err(|error| error.to_string())?;
        let attributes = descriptor.attributes();
        let wide_dir = wide(&dir.to_string_lossy());
        // No "already exists" acceptance: the name is unique, so an existing
        // directory is someone else's and is never reused.
        // SAFETY: `wide_dir` is NUL-terminated UTF-16 and `descriptor` outlives `attributes` across `CreateDirectoryW`.
        unsafe { CreateDirectoryW(PCWSTR(wide_dir.as_ptr()), Some(&attributes)) }.map_err(|error| error.to_string())
    }
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let (wide_from, wide_to) = (wide(&from.to_string_lossy()), wide(&to.to_string_lossy()));
        // No MOVEFILE_COPY_ALLOWED: a move to another volume fails instead of
        // copying (and the running image could not be deleted after a copy).
        // SAFETY: Both `wide_from` and `wide_to` are NUL-terminated UTF-16 paths.
        unsafe { MoveFileExW(PCWSTR(wide_from.as_ptr()), PCWSTR(wide_to.as_ptr()), MOVE_FILE_FLAGS(0)) }.map_err(|error| error.to_string())
    }
    fn remove_tree(&mut self, dir: &Path) -> Result<(), String> {
        remove_tree(dir)
    }
    fn remove_empty_dir(&mut self, dir: &Path) -> Result<(), String> {
        std::fs::remove_dir(dir).map_err(|error| error.to_string())
    }
    fn delete_at_restart(&mut self, path: &Path) -> Result<(), String> {
        let wide_path = wide(&path.to_string_lossy());
        // SAFETY: `wide_path` is NUL-terminated UTF-16 and passing null destination with `MOVEFILE_DELAY_UNTIL_REBOOT` schedules deletion.
        unsafe { MoveFileExW(PCWSTR(wide_path.as_ptr()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) }.map_err(|error| error.to_string())
    }
}

pub(super) fn parking_dir_for(state: &Path, unique: &str) -> Option<PathBuf> {
    let name = state.file_name()?.to_string_lossy();
    Some(state.parent()?.join(format!("{name}.uninstalled-{unique}")))
}

/// Join a primary error with the errors of its recovery steps.
fn with_recovery(error: String, recovery: impl IntoIterator<Item = Result<(), String>>) -> String {
    recovery.into_iter().filter_map(Result::err).fold(error, |message, problem| format!("{message}; {problem}"))
}

/// Remove the state tree, parking the running image (which cannot be deleted
/// while it runs, but can be renamed) when it lives inside it. `MoveFileExW` with
/// `MOVEFILE_DELAY_UNTIL_REBOOT` removes a directory at restart "only if the
/// directory is empty", and pending operations run in registration order, so the
/// parked file is registered before its directory. Returns the parked path when used.
pub(super) fn remove_tree_around_image(
    fs: &mut impl RemovalFs,
    state: &Path,
    image: Option<&Path>,
    parking: &Path,
    warnings: &mut Vec<String>,
) -> Result<Option<PathBuf>, String> {
    let Some(image) = image.filter(|image| is_within(state, image)) else {
        return fs.remove_tree(state).map(|()| None);
    };
    let file_name = image.file_name().ok_or("the running uninstaller has no file name")?;
    let parked = parking.join(file_name);
    let left_in_place = |error: String| format!("{error}; the install files were left in place");

    fs.create_parking_dir(parking).map_err(|error| left_in_place(format!("create the parking directory {}: {error}", parking.display())))?;
    if let Err(error) = fs.rename(image, &parked) {
        let primary = format!("move the running uninstaller to {}: {error}", parked.display());
        return Err(left_in_place(with_recovery(primary, [remove_parking(fs, parking)])));
    }
    if let Err(error) = fs.delete_at_restart(&parked) {
        let primary = format!("schedule {} for deletion at restart: {error}", parked.display());
        let restored = restore_image(fs, &parked, image);
        let parking_removed = if restored.is_ok() { remove_parking(fs, parking) } else { Ok(()) };
        return Err(left_in_place(with_recovery(primary, [restored, parking_removed])));
    }
    if let Err(error) = fs.delete_at_restart(parking) {
        warnings.push(format!("the empty admin-only directory {} is not deleted at restart: {error}", parking.display()));
    }
    if let Err(error) = fs.remove_tree(state) {
        let primary = format!("remove {}: {error}", state.display());
        return Err(with_recovery(primary, [restore_image(fs, &parked, image)]));
    }
    Ok(Some(parked))
}

/// Whether `path` is `tree` or lies below it, compared the way Windows
/// compares file names.
///
/// Both are first canonicalized with `std::fs::canonicalize`, which on Windows
/// opens the file and returns `GetFinalPathNameByHandleW`'s final path, so 8.3
/// short names, `.`/`..` and links resolve the same way for both. Only when
/// both resolve are the canonical forms used (mixing a `\\?\` canonical form
/// with a plain one would never match); otherwise the given paths are
/// compared. Components are then compared on component boundaries with
/// `CompareStringOrdinal(..., bIgnoreCase = TRUE)` (Microsoft Learn, "Handling
/// Sorting in Your Applications": ordinal, case-insensitive comparison is the
/// one for file names, which NTFS matches with its upcase table, not a
/// linguistic or locale-dependent comparison).
pub(super) fn is_within(tree: &Path, path: &Path) -> bool {
    let (tree, path) = match (std::fs::canonicalize(tree), std::fs::canonicalize(path)) {
        (Ok(tree), Ok(path)) => (tree, path),
        _ => (tree.to_path_buf(), path.to_path_buf()),
    };
    let mut path_components = path.components();
    tree.components().all(|component| {
        path_components.next().is_some_and(|other| {
            let left: Vec<u16> = component.as_os_str().encode_wide().collect();
            let right: Vec<u16> = other.as_os_str().encode_wide().collect();
            // SAFETY: `left` and `right` are valid UTF-16 slices passed with their lengths by the `windows` crate binding.
            let result = unsafe { CompareStringOrdinal(&left, &right, true) };
            result == CSTR_EQUAL
        })
    })
}

/// Move a parked image back to where it ran from.
fn restore_image(fs: &mut impl RemovalFs, parked: &Path, image: &Path) -> Result<(), String> {
    fs.rename(parked, image).map_err(|error| format!("the running uninstaller stays at {} and could not be moved back: {error}", parked.display()))
}

/// Remove the (empty) parking directory after a step failed.
fn remove_parking(fs: &mut impl RemovalFs, parking: &Path) -> Result<(), String> {
    fs.remove_empty_dir(parking).map_err(|error| format!("remove the empty parking directory {}: {error}", parking.display()))
}

/// Remove a directory tree; a missing tree is success.
fn remove_tree(path: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn uninstall_from(target: &mut impl UninstallTarget) -> i32 {
    let sid = match target.caller_sid() {
        Ok(sid) => sid,
        Err(error) => return fail(&error),
    };
    let registered = match target.service_registered() {
        Ok(registered) => registered,
        Err(error) => return fail(&error),
    };
    if owned_by_other_user(registered, target.recorded_owner().as_deref(), &sid) {
        return refuse_other_user("uninstall");
    }

    let mut problems: Vec<String> = Vec::new();
    let service_removed = target.remove_service();

    if let Err(ref error) = service_removed {
        log::event("uninstall", error);
        emit(json!({
            "ok": false,
            "error": error,
            "cleanup": Cleanup::Incomplete.label(),
            "warnings": problems,
        }));
        return 1;
    }

    let leftovers = target.recover_software_sas().and_then(|()| target.remove_state_dir(&mut problems)).and_then(|()| target.remove_apps_entry());
    let cleanup = cleanup_outcome(&service_removed, &leftovers, &mut problems);
    for problem in &problems {
        log::event("uninstall", problem);
    }
    match cleanup {
        Cleanup::Clean => emit(json!({ "ok": true, "installed": false, "running": false, "warnings": problems })),
        // The service is gone, but some files remain; distinct from a clean
        // not-installed so the leftover is never hidden.
        Cleanup::Incomplete => emit(json!({
            "ok": true,
            "installed": false,
            "running": false,
            "cleanup": Cleanup::Incomplete.label(),
            "warnings": problems,
        })),
    }
    0
}

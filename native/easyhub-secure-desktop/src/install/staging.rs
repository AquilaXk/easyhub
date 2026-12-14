//! ACL-protected directory/binary staging and atomic state-file persistence.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GENERIC_WRITE};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SetFileSecurityW,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::PCWSTR;

use crate::security::{InstallState, binary_sddl, state_dir_sddl, state_file_sddl};
use crate::winutil::{SecurityDescriptor, is_win32_error, wide};
use crate::{acl, paths};

/// Owner + group + protected DACL, applied together so the file ends up owned by
/// Administrators with no inherited user-writable ACE.
fn owner_group_dacl() -> OBJECT_SECURITY_INFORMATION {
    OBJECT_SECURITY_INFORMATION(OWNER_SECURITY_INFORMATION.0 | GROUP_SECURITY_INFORMATION.0 | DACL_SECURITY_INFORMATION.0)
}

/// Apply an SDDL-derived security descriptor (owner + group + protected DACL)
/// to an existing path.
fn apply_security(path: &Path, sddl: &str, info: OBJECT_SECURITY_INFORMATION) -> Result<(), String> {
    let descriptor = SecurityDescriptor::from_sddl(sddl).map_err(|e| e.to_string())?;
    let wide_path = wide(&path.to_string_lossy());
    // SAFETY: `wide_path` is NUL-terminated UTF-16 and `descriptor` outlives `SetFileSecurityW`.
    unsafe { SetFileSecurityW(PCWSTR(wide_path.as_ptr()), info, descriptor.raw()).ok().map_err(|error| format!("set security on {}: {error}", path.display())) }
}

pub(super) fn protected_dir_chain(base: &Path, leaf: &Path) -> Result<Vec<PathBuf>, String> {
    let relative = leaf.strip_prefix(base).map_err(|_| format!("{} is not under {}", leaf.display(), base.display()))?;
    let mut chain = Vec::new();
    let mut current = base.to_path_buf();
    for component in relative.components() {
        current = current.join(component);
        chain.push(current.clone());
    }
    Ok(chain)
}

fn create_protected_dir(path: &Path, sddl: &str) -> Result<(), String> {
    let descriptor = SecurityDescriptor::from_sddl(sddl).map_err(|e| e.to_string())?;
    let attributes = descriptor.attributes();
    let wide_path = wide(&path.to_string_lossy());
    // SAFETY: `wide_path` is NUL-terminated UTF-16 and `descriptor` outlives `attributes` across `CreateDirectoryW`.
    match unsafe { CreateDirectoryW(PCWSTR(wide_path.as_ptr()), Some(&attributes)) } {
        Ok(()) => Ok(()),
        Err(error) if is_win32_error(&error, ERROR_ALREADY_EXISTS.0) => {
            // Reject an existing directory that is a reparse point or is owned /
            // writable by an untrusted principal, then re-assert our descriptor.
            acl::verify_trusted_ancestry(path).map_err(|reason| format!("existing {} is not trusted: {reason}", path.display()))?;
            apply_security(path, sddl, owner_group_dacl())
        }
        Err(error) => Err(format!("create {}: {error}", path.display())),
    }
}

pub(super) fn stage_protected_binary(user_sid: &str, image: &[u8]) -> Result<String, String> {
    let dir_sddl = state_dir_sddl(user_sid).ok_or("invalid user SID")?;

    let base = paths::program_data_root();
    for dir in protected_dir_chain(&base, &paths::bin_dir())? {
        create_protected_dir(&dir, &dir_sddl)?;
    }

    acl::verify_trusted_ancestry(&paths::state_dir())?;
    acl::verify_trusted_ancestry(&paths::bin_dir())?;

    std::fs::write(paths::bin_exe(), image).map_err(|e| format!("write binary to {}: {e}", paths::bin_exe().display()))?;
    let bin_sddl = binary_sddl(user_sid).ok_or("invalid user SID")?;
    apply_security(&paths::bin_exe(), &bin_sddl, owner_group_dacl())?;

    acl::verify_trusted_ancestry(&paths::bin_exe())?;

    // Quoted so a space in the path cannot split the ImagePath into an
    // unquoted-service-path hijack.
    Ok(format!("\"{}\" service", paths::bin_exe().to_string_lossy()))
}

pub(super) fn owned_by_other_user(service_registered: bool, recorded_owner: Option<&str>, installer_sid: &str) -> bool {
    service_registered && recorded_owner.is_some_and(|owner| !owner.eq_ignore_ascii_case(installer_sid))
}

/// The SID an existing install recorded (readable elevated: the state DACL
/// grants Administrators), or `None` without a valid state file.
pub(super) fn recorded_owner() -> Option<String> {
    load_install_state().ok().map(|state| state.user_sid)
}

pub(super) fn load_install_state() -> Result<InstallState, String> {
    let text = std::fs::read_to_string(paths::state_file()).map_err(|error| format!("read install state: {error}"))?;
    InstallState::from_json(&text)
}

/// The temp sibling [`write_protected_state`] writes before the atomic replace.
pub(super) const STATE_TEMP_NAME: &str = "state.json.tmp";

/// Whether `name` is a state temp file a crashed write may have left behind:
/// [`STATE_TEMP_NAME`], or an earlier build's `state.<pid>.tmp`. Pure.
pub(super) fn is_state_temp_name(name: &str) -> bool {
    name.starts_with("state.") && name.ends_with(".tmp")
}

/// Remove every leftover state temp file in `dir` (a crash between create and
/// replace leaves one). Called under the install lock before each write, so it
/// never races a live write.
pub(super) fn remove_leftover_state_temps(dir: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|error| format!("list {}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        if entry.file_name().to_str().is_some_and(is_state_temp_name) {
            std::fs::remove_file(entry.path()).map_err(|error| format!("remove leftover {}: {error}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Create `path` as a **new** file (`CREATE_NEW`: never reuse a pre-planted
/// one) carrying `sddl` as its security descriptor from the moment it exists
/// (`CreateFileW` with `SECURITY_ATTRIBUTES`, so the parent's inheritable ACEs
/// never apply to it, not even briefly), then write `bytes` through that same
/// handle and flush them to disk (`FlushFileBuffers` via `sync_all`).
pub(super) fn create_protected_file(path: &Path, bytes: &[u8], sddl: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::windows::io::FromRawHandle as _;
    let descriptor = SecurityDescriptor::from_sddl(sddl).map_err(|error| error.to_string())?;
    let attributes = descriptor.attributes();
    let wide_path = wide(&path.to_string_lossy());
    // SAFETY: `wide_path` is NUL-terminated UTF-16 and `descriptor` outlives `attributes` across `CreateFileW`.
    let handle =
        unsafe { CreateFileW(PCWSTR(wide_path.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_MODE(0), Some(&attributes), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) }
            .map_err(|error| format!("create {}: {error}", path.display()))?;
    // The File owns (and closes) the handle from here.
    // SAFETY: `CreateFileW` succeeded and returned an exclusively owned valid file handle transferred immediately to `std::fs::File`.
    let mut file = unsafe { std::fs::File::from_raw_handle(handle.0) };
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|error| format!("write {}: {error}", path.display()))
}

pub(super) fn write_protected_state(state: &InstallState) -> Result<(), String> {
    let final_path = paths::state_file();
    let dir = final_path.parent().ok_or("the state file has no parent directory")?;
    let sddl = state_file_sddl(&state.user_sid).ok_or("invalid user SID")?;
    remove_leftover_state_temps(dir)?;
    let temp = dir.join(STATE_TEMP_NAME);
    let result = create_protected_file(&temp, state.to_json().as_bytes(), &sddl).and_then(|()| atomic_replace(&temp, &final_path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Atomically replace `to` with `from` (create `to` if absent), flushed to disk:
/// `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`.
pub(super) fn atomic_replace(from: &Path, to: &Path) -> Result<(), String> {
    let wide_from = wide(&from.to_string_lossy());
    let wide_to = wide(&to.to_string_lossy());
    // SAFETY: Both `wide_from` and `wide_to` are NUL-terminated UTF-16 paths.
    unsafe { MoveFileExW(PCWSTR(wide_from.as_ptr()), PCWSTR(wide_to.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }
        .map_err(|error| format!("atomically replace the state file: {error}"))
}

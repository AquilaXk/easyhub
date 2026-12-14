//! Machine-wide elevated install lock backed by a High-integrity private object namespace.

use serde_json::json;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::Security::{CreateWellKnownSid, PSID, SECURITY_MAX_SID_SIZE, WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid, WinHighLabelSid};
use windows::Win32::System::Threading::{
    AddIntegrityLabelToBoundaryDescriptor, AddSIDToBoundaryDescriptor, ClosePrivateNamespace, CreateBoundaryDescriptorW, CreatePrivateNamespaceW,
    DeleteBoundaryDescriptor,
};
use windows::core::PCWSTR;

use super::{EXIT_BUSY, emit, fail};
use crate::winutil::{SecurityDescriptor, wide};

/// Hold on the per-machine install lock while an elevated operation runs.
pub(super) enum InstallLock {
    /// This process created the lock; it is released when dropped (or when the
    /// process exits).
    Held(#[allow(dead_code)] PrivateNamespace),
    /// Another elevated install/uninstall holds it right now.
    Busy,
    /// The boundary refused this caller: it is not an elevated administrator.
    Denied,
    /// The lock could not be set up.
    Error(String),
}

/// A private object namespace this process created; closing it destroys it.
pub(super) struct PrivateNamespace(HANDLE);

impl Drop for PrivateNamespace {
    fn drop(&mut self) {
        const PRIVATE_NAMESPACE_FLAG_DESTROY: u32 = 1;
        // SAFETY: `PrivateNamespace` exclusively owns a valid private namespace handle created by `CreatePrivateNamespaceW`.
        unsafe {
            let _ = ClosePrivateNamespace(self.0, PRIVATE_NAMESPACE_FLAG_DESTROY);
        }
    }
}

/// A boundary descriptor, deleted on drop.
struct Boundary(HANDLE);

impl Drop for Boundary {
    fn drop(&mut self) {
        // SAFETY: `Boundary` exclusively owns a valid boundary descriptor allocated by `CreateBoundaryDescriptorW`.
        unsafe { DeleteBoundaryDescriptor(self.0) }
    }
}

/// A well-known SID in a buffer of the documented maximum size.
pub(crate) fn well_known_sid(kind: WELL_KNOWN_SID_TYPE) -> Result<[u8; SECURITY_MAX_SID_SIZE as usize], String> {
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut size = sid.len() as u32;
    // SAFETY: `sid` has capacity `SECURITY_MAX_SID_SIZE` and `size` matches its exact byte length.
    unsafe { CreateWellKnownSid(kind, None, Some(PSID(sid.as_mut_ptr().cast())), &mut size) }
        .map_err(|error| format!("build the install lock boundary SID: {error}"))?;
    Ok(sid)
}

/// The install lock's name (boundary and namespace alias).
const INSTALL_LOCK_NAME: &str = "EasyHubSecureDesktopInstall";
/// Only SYSTEM and Administrators may open the namespace.
const INSTALL_LOCK_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)";

/// Acquire the machine-wide install lock so two elevated installs can never
/// overlap: **creating** a private object namespace is the lock. Its boundary
/// requires the Administrators SID and the High mandatory label, and "the
/// caller must be within the specified boundary for the create operation to
/// succeed" (Microsoft Learn, *Object Namespaces*; `CreatePrivateNamespaceW`);
/// a process "can create a private namespace only with an integrity level that
/// is equal to or lower than" its own, which is the documented protection
/// "against squatting attacks by lower integrity-level processes"
/// (`AddIntegrityLabelToBoundaryDescriptor`). So a standard user — or an
/// administrator's unelevated, medium-integrity process, whose Administrators
/// SID is deny-only — cannot pre-create it to block installs, unlike a `Global`
/// named mutex. Only the creator holds it (nothing ever opens it), and it goes
/// away when the creator closes it or exits, so `ERROR_ALREADY_EXISTS` means
/// another elevated install is running right now.
pub(super) fn acquire_install_lock() -> InstallLock {
    let name = wide(INSTALL_LOCK_NAME);
    // SAFETY: `name` is NUL-terminated UTF-16 passed to `CreateBoundaryDescriptorW`.
    let raw = unsafe { CreateBoundaryDescriptorW(PCWSTR(name.as_ptr()), 0) };
    if raw.is_invalid() {
        // SAFETY: `GetLastError` reads thread-local Win32 error state set by `CreateBoundaryDescriptorW`.
        return InstallLock::Error(format!("create the install lock boundary (error {})", unsafe { GetLastError() }.0));
    }
    let mut boundary = Boundary(raw);
    let (mut admins, mut high) = match (well_known_sid(WinBuiltinAdministratorsSid), well_known_sid(WinHighLabelSid)) {
        (Ok(admins), Ok(high)) => (admins, high),
        (Err(error), _) | (_, Err(error)) => return InstallLock::Error(error),
    };
    // SAFETY: `boundary` is valid and `admins` holds a well-formed SID produced by `CreateWellKnownSid`.
    if let Err(error) = unsafe { AddSIDToBoundaryDescriptor(&mut boundary.0, PSID(admins.as_mut_ptr().cast())) } {
        return InstallLock::Error(format!("add Administrators to the install lock boundary: {error}"));
    }
    // SAFETY: `boundary` is valid and `high` holds a well-formed integrity-level SID produced by `CreateWellKnownSid`.
    if let Err(error) = unsafe { AddIntegrityLabelToBoundaryDescriptor(&mut boundary.0, PSID(high.as_mut_ptr().cast())) } {
        return InstallLock::Error(format!("add the High label to the install lock boundary: {error}"));
    }
    let descriptor = match SecurityDescriptor::from_sddl(INSTALL_LOCK_SDDL) {
        Ok(descriptor) => descriptor,
        Err(error) => return InstallLock::Error(format!("install lock security: {error}")),
    };
    let attributes = descriptor.attributes();
    // SAFETY: `descriptor` outlives `attributes`, `boundary` is valid, and `name` is NUL-terminated UTF-16.
    let handle = unsafe { CreatePrivateNamespaceW(Some(&attributes), boundary.0.0 as *const _, PCWSTR(name.as_ptr())) };
    if !handle.is_invalid() {
        return InstallLock::Held(PrivateNamespace(handle));
    }
    // SAFETY: `GetLastError` reads thread-local Win32 error state set by `CreatePrivateNamespaceW`.
    match unsafe { GetLastError() } {
        ERROR_ALREADY_EXISTS => InstallLock::Busy,
        ERROR_ACCESS_DENIED => InstallLock::Denied,
        other => InstallLock::Error(format!("create the install lock (error {})", other.0)),
    }
}

/// Map a lock that was not acquired to this command's exit.
pub(super) fn lock_refused(lock: InstallLock) -> i32 {
    match lock {
        InstallLock::Busy => {
            emit(json!({ "ok": false, "error": "another secure-desktop install is already running" }));
            EXIT_BUSY
        }
        InstallLock::Denied => fail("the install lock requires an elevated administrator"),
        InstallLock::Error(error) => fail(&error),
        InstallLock::Held(_) => unreachable!("a held lock is not a refusal"),
    }
}

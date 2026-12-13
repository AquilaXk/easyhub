//! Windows AppContainer + Job Object child-process confinement.
//!
//! Enforces three defense layers before the child's first instruction executes:
//! 1. AppContainer profile SID + `SECURITY_CAPABILITIES` attached via
//!    `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` (zero capabilities deny network by default;
//!    `WinCapabilityInternetClientSid` is added only when `allow_network_capability` is true);
//! 2. Explicit NTFS DACL grants on declared `read_only_roots` and `writable_roots` without
//!    `WRITE_DAC` or `WRITE_OWNER`;
//! 3. Windows Job Object resource and process-tree limits (`KILL_ON_JOB_CLOSE`, no breakaway,
//!    `ACTIVE_PROCESS`, and `JOB_MEMORY`).

use std::io;
use std::path::Path;

use easyhub_core_api::domain::process::WindowsJobLimitsSpec;
use easyhub_core_api::domain::process::WindowsProcessSandbox;

// WHY: Matches `easyhub-sandboxing::windows::MAX_WINDOWS_ACL_ROOTS` to bound NTFS ACL updates per launch.
const MAX_WINDOWS_ACL_ROOTS: usize = 64;

// WHY: Windows `CreateAppContainerProfile` limits profile names to 64 characters.
const MAX_APPCONTAINER_PROFILE_NAME_LEN: usize = 64;

// COUPLING: Win32 `JOB_OBJECT_LIMIT_*` flags from `winnt.h` / `windows-sys::Win32::System::JobObjects`.
const JOB_LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
const JOB_LIMIT_JOB_MEMORY: u32 = 0x0000_0200;
const JOB_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
const JOB_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

// WHY: Standard NTFS access masks granting read/execute or read/write/delete without `WRITE_DAC` or `WRITE_OWNER`.
const NTFS_READ_EXECUTE_MASK: u32 = 0x0012_00A9;
const NTFS_READ_WRITE_EXECUTE_DELETE_MASK: u32 = 0x0013_01FF;

// COUPLING: Win32 `winnt.h` generic-to-file access mappings and ACE inheritance flags.
const FILE_GENERIC_READ_MASK: u32 = 0x0012_0089;
const FILE_GENERIC_WRITE_MASK: u32 = 0x0012_0116;
const FILE_GENERIC_EXECUTE_MASK: u32 = 0x0012_00A0;
const FILE_ALL_ACCESS_MASK: u32 = 0x001F_01FF;
const GENERIC_READ_BIT: u32 = 0x8000_0000;
const GENERIC_WRITE_BIT: u32 = 0x4000_0000;
const GENERIC_EXECUTE_BIT: u32 = 0x2000_0000;
const GENERIC_ALL_BIT: u32 = 0x1000_0000;
const ACE_FLAG_OBJECT_INHERIT: u8 = 0x01;
const ACE_FLAG_CONTAINER_INHERIT: u8 = 0x02;
const ACE_FLAG_NO_PROPAGATE_INHERIT: u8 = 0x04;
const ACE_FLAG_INHERIT_ONLY: u8 = 0x08;
const ACE_FLAG_DIR_INHERIT: u8 = ACE_FLAG_OBJECT_INHERIT | ACE_FLAG_CONTAINER_INHERIT;
const WIN32_NO_INHERITANCE: u32 = 0;
const WIN32_SUB_CONTAINERS_AND_OBJECTS_INHERIT: u32 = 3;

/// Computes Win32 `EXPLICIT_ACCESS.grfInheritance`: directories propagate to child containers and
/// objects; regular files must use `NO_INHERITANCE` (`0`).
pub(crate) const fn ntfs_inheritance_flags(is_dir: bool) -> u32 {
    if is_dir { WIN32_SUB_CONTAINERS_AND_OBJECTS_INHERIT } else { WIN32_NO_INHERITANCE }
}

/// Maps Win32 `GENERIC_*` file access bits onto their specific+standard NTFS file rights.
pub(crate) const fn expand_generic_file_rights(mask: u32) -> u32 {
    let mut expanded = mask & 0x0FFF_FFFF;
    if (mask & GENERIC_ALL_BIT) != 0 {
        expanded |= FILE_ALL_ACCESS_MASK;
    }
    if (mask & GENERIC_READ_BIT) != 0 {
        expanded |= FILE_GENERIC_READ_MASK;
    }
    if (mask & GENERIC_WRITE_BIT) != 0 {
        expanded |= FILE_GENERIC_WRITE_MASK;
    }
    if (mask & GENERIC_EXECUTE_BIT) != 0 {
        expanded |= FILE_GENERIC_EXECUTE_MASK;
    }
    expanded
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AceKind {
    Allow,
    Deny,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct AceEvalEntry {
    pub kind: AceKind,
    pub flags: u8,
    pub mask: u32,
    pub matches_allow: bool,
    pub matches_deny: bool,
}

/// Zero-allocation streaming evaluator over an NTFS DACL's ACEs in canonical order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DaclGrantEvaluator {
    is_dir: bool,
    remaining_self: u32,
    remaining_inherit: u32,
}

impl DaclGrantEvaluator {
    pub(crate) const fn new(required_mask: u32, is_dir: bool) -> Self {
        Self { is_dir, remaining_self: required_mask, remaining_inherit: if is_dir { required_mask } else { 0 } }
    }

    /// Processes one ACE. Returns `Some(true)` once all required rights are granted, `Some(false)`
    /// on a matching deny of any still-needed right, or `None` to keep scanning.
    pub(crate) fn step(&mut self, entry: AceEvalEntry) -> Option<bool> {
        if self.remaining_self == 0 && self.remaining_inherit == 0 {
            return Some(true);
        }
        let applies_to_self = (entry.flags & ACE_FLAG_INHERIT_ONLY) == 0;
        let applies_to_all_children =
            self.is_dir && (entry.flags & ACE_FLAG_DIR_INHERIT) == ACE_FLAG_DIR_INHERIT && (entry.flags & ACE_FLAG_NO_PROPAGATE_INHERIT) == 0;
        let applies_to_any_child = self.is_dir && (entry.flags & ACE_FLAG_DIR_INHERIT) != 0;
        let expanded = expand_generic_file_rights(entry.mask);
        match entry.kind {
            AceKind::Deny => {
                if entry.matches_deny
                    && ((applies_to_self && (expanded & self.remaining_self) != 0) || (applies_to_any_child && (expanded & self.remaining_inherit) != 0))
                {
                    return Some(false);
                }
            }
            AceKind::Allow => {
                if !entry.matches_allow {
                    return None;
                }
                if applies_to_self {
                    self.remaining_self &= !expanded;
                }
                if applies_to_all_children {
                    self.remaining_inherit &= !expanded;
                }
                if self.remaining_self == 0 && self.remaining_inherit == 0 {
                    return Some(true);
                }
            }
        }
        None
    }

    pub(crate) const fn finish(self) -> bool {
        self.remaining_self == 0 && self.remaining_inherit == 0
    }
}

/// Evaluates an NTFS DACL's ACEs in canonical order to determine whether `required_mask` is
/// already granted (without a preceding matching deny ACE) for the object itself and—when
/// `is_dir` is true—for recursively inherited child containers and objects.
#[cfg(test)]
pub(crate) fn dacl_already_grants(entries: &[AceEvalEntry], required_mask: u32, is_dir: bool) -> bool {
    let mut eval = DaclGrantEvaluator::new(required_mask, is_dir);
    for &entry in entries {
        if let Some(decision) = eval.step(entry) {
            return decision;
        }
    }
    eval.finish()
}

/// Resolved Win32 Job Object limit flags and numeric ceilings for `Containment::create`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ResolvedJobLimits {
    pub limit_flags: u32,
    pub active_process_limit: Option<u32>,
    pub job_memory_limit: Option<usize>,
    pub breakaway_ok: bool,
}

/// Combines EasyHub's base containment flags with optional sandbox Job Object limits.
/// Sandbox limits always enforce the stricter ceiling (disallowing breakaway, taking the minimum
/// non-zero active-process cap, and enabling `JOB_OBJECT_LIMIT_JOB_MEMORY` when requested).
pub(crate) fn resolve_job_limits(breakaway_ok: bool, no_child_processes: bool, sandbox_limits: Option<&WindowsJobLimitsSpec>) -> ResolvedJobLimits {
    let disallow_breakaway = sandbox_limits.is_some_and(|l| l.disallow_breakaway);
    let effective_breakaway = breakaway_ok && !no_child_processes && !disallow_breakaway;

    let sandbox_proc_cap = sandbox_limits.and_then(|l| (l.active_process_limit > 0).then_some(l.active_process_limit));
    let active_process_limit = match (no_child_processes, sandbox_proc_cap) {
        (true, Some(cap)) => Some(cap.min(1)),
        (true, None) => Some(1),
        (false, Some(cap)) => Some(cap),
        (false, None) => None,
    };

    let job_memory_limit =
        sandbox_limits.and_then(|l| if l.memory_limit_bytes > 0 { Some(usize::try_from(l.memory_limit_bytes).unwrap_or(usize::MAX)) } else { None });

    let mut limit_flags = JOB_LIMIT_KILL_ON_JOB_CLOSE;
    if active_process_limit.is_some() {
        limit_flags |= JOB_LIMIT_ACTIVE_PROCESS;
    }
    if effective_breakaway {
        limit_flags |= JOB_LIMIT_BREAKAWAY_OK;
    }
    if job_memory_limit.is_some() {
        limit_flags |= JOB_LIMIT_JOB_MEMORY;
    }

    ResolvedJobLimits { limit_flags, active_process_limit, job_memory_limit, breakaway_ok: effective_breakaway }
}

fn has_windows_drive_root(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/')
}

fn is_windows_root(text: &str) -> bool {
    let rest = if has_windows_drive_root(text) { &text[3..] } else { text };
    rest.split(['\\', '/']).all(|seg| seg.is_empty() || seg == ".")
}

fn validate_windows_path(path: &Path) -> io::Result<()> {
    let text = path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox path is not valid UTF-8"))?;
    if text.is_empty() || text.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox path contains NUL or control characters"));
    }
    if !has_windows_drive_root(text) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox path must start with a drive root"));
    }
    if text.split(['\\', '/']).any(|seg| seg == "..") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox path must not contain parent traversal"));
    }
    if text[2..].contains(':') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox path must not contain NTFS ADS colons"));
    }
    if is_windows_root(text) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox ACL root must not be a drive root"));
    }
    Ok(())
}

pub(crate) fn validate_windows_policy(policy: &WindowsProcessSandbox) -> io::Result<()> {
    if policy.profile_name.is_empty()
        || policy.profile_name.len() > MAX_APPCONTAINER_PROFILE_NAME_LEN
        || !policy.profile_name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid Windows AppContainer profile name"));
    }
    if !policy.job_limits.kill_on_job_close || !policy.job_limits.disallow_breakaway {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Windows sandbox policy must enforce kill_on_job_close and disallow_breakaway"));
    }
    if policy.job_limits.active_process_limit == 0 || policy.job_limits.memory_limit_bytes == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Windows sandbox policy must specify non-zero active_process_limit and memory_limit_bytes"));
    }
    let total_roots = policy.read_only_roots.len().saturating_add(policy.writable_roots.len());
    if total_roots == 0 || total_roots > MAX_WINDOWS_ACL_ROOTS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Windows sandbox ACL root count {total_roots} is out of bounds (1..={MAX_WINDOWS_ACL_ROOTS})"),
        ));
    }
    for root in &policy.read_only_roots {
        validate_windows_path(root)?;
    }
    for root in &policy.writable_roots {
        validate_windows_path(root)?;
    }
    Ok(())
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use easyhub_core_api::domain::process::WindowsJobLimitsSpec;
    use easyhub_core_api::domain::process::WindowsProcessSandbox;
    use windows_sys::Win32::Foundation::HLOCAL;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::ACCESS_ALLOWED_ACE;
    use windows_sys::Win32::Security::ACCESS_DENIED_ACE;
    use windows_sys::Win32::Security::ACE_HEADER;
    use windows_sys::Win32::Security::ACL;
    use windows_sys::Win32::Security::ACL_SIZE_INFORMATION;
    use windows_sys::Win32::Security::AclSizeInformation;
    use windows_sys::Win32::Security::CreateWellKnownSid;
    use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
    use windows_sys::Win32::Security::EqualSid;
    use windows_sys::Win32::Security::FreeSid;
    use windows_sys::Win32::Security::GetAce;
    use windows_sys::Win32::Security::GetAclInformation;
    use windows_sys::Win32::Security::IsValidSid;
    use windows_sys::Win32::Security::PSECURITY_DESCRIPTOR;
    use windows_sys::Win32::Security::PSID;
    use windows_sys::Win32::Security::SECURITY_CAPABILITIES;
    use windows_sys::Win32::Security::SID_AND_ATTRIBUTES;
    use windows_sys::Win32::Security::WinBuiltinAnyPackageSid;
    use windows_sys::Win32::Security::WinCapabilityInternetClientSid;
    use windows_sys::Win32::Security::WinWorldSid;

    use super::AceEvalEntry;
    use super::AceKind;
    use super::DaclGrantEvaluator;
    use super::NTFS_READ_EXECUTE_MASK;
    use super::NTFS_READ_WRITE_EXECUTE_DELETE_MASK;
    use super::ntfs_inheritance_flags;
    use super::validate_windows_policy;

    // COUPLING: Win32 `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)` (`0x800700B7`) returned by `CreateAppContainerProfile`.
    const HRESULT_ERROR_ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;

    // COUPLING: Win32 `SE_GROUP_ENABLED` from `winnt.h`.
    const SE_GROUP_ENABLED: u32 = 0x0000_0004;

    // COUPLING: Win32 `winnt.h` ACE type tags (`ACCESS_ALLOWED_ACE_TYPE`, `ACCESS_DENIED_ACE_TYPE`).
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;

    // COUPLING: Win32 `accctrl.h` constants for `GetNamedSecurityInfoW` / `SetEntriesInAclW` / `SetNamedSecurityInfoW`.
    const SE_FILE_OBJECT: i32 = 1;
    const GRANT_ACCESS: i32 = 1;
    const NO_MULTIPLE_TRUSTEE: i32 = 0;
    const TRUSTEE_IS_SID: i32 = 0;
    const TRUSTEE_IS_UNKNOWN: i32 = 0;

    // COUPLING: `SECURITY_MAX_SID_SIZE` (68 bytes = 17 `u32` words) from `winnt.h`.
    const MAX_SID_WORDS: usize = 17;

    #[repr(C)]
    struct TrusteeW {
        p_multiple_trustee: *mut TrusteeW,
        multiple_trustee_operation: i32,
        trustee_form: i32,
        trustee_type: i32,
        ptstr_name: *mut u16,
    }

    #[repr(C)]
    struct ExplicitAccessW {
        grf_access_permissions: u32,
        grf_access_mode: i32,
        grf_inheritance: u32,
        trustee: TrusteeW,
    }

    // SAFETY: Standard Windows UserEnv.dll AppContainer profile APIs (`userenv.h`) matching `windows-sys` signatures.
    #[link(name = "userenv")]
    unsafe extern "system" {
        fn CreateAppContainerProfile(
            psz_app_container_name: *const u16,
            psz_display_name: *const u16,
            psz_description: *const u16,
            p_capabilities: *const SID_AND_ATTRIBUTES,
            dw_capability_count: u32,
            pp_sid_app_container_sid: *mut PSID,
        ) -> i32;

        fn DeriveAppContainerSidFromAppContainerName(psz_app_container_name: *const u16, pp_sid_app_container_sid: *mut PSID) -> i32;
    }

    // SAFETY: Standard Windows Advapi32.dll NTFS security descriptor / ACL APIs (`aclapi.h`) matching `windows-sys` signatures.
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetNamedSecurityInfoW(
            p_object_name: *const u16,
            object_type: i32,
            security_info: u32,
            pp_sid_owner: *mut PSID,
            pp_sid_group: *mut PSID,
            pp_dacl: *mut *mut ACL,
            pp_sacl: *mut *mut ACL,
            pp_security_descriptor: *mut PSECURITY_DESCRIPTOR,
        ) -> u32;

        fn SetEntriesInAclW(
            c_count_of_explicit_entries: u32,
            p_list_of_explicit_entries: *const ExplicitAccessW,
            old_acl: *const ACL,
            new_acl: *mut *mut ACL,
        ) -> u32;

        fn SetNamedSecurityInfoW(
            p_object_name: *const u16,
            object_type: i32,
            security_info: u32,
            p_sid_owner: PSID,
            p_sid_group: PSID,
            p_dacl: *const ACL,
            p_sacl: *const ACL,
        ) -> u32;
    }

    struct OwnedSid(PSID);

    impl Drop for OwnedSid {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `CreateAppContainerProfile` or `DeriveAppContainerSidFromAppContainerName` and is freed once here.
                unsafe { FreeSid(self.0) };
            }
        }
    }

    struct OwnedLocalAlloc(HLOCAL);

    impl Drop for OwnedLocalAlloc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by Win32 (`GetNamedSecurityInfoW` or `SetEntriesInAclW`) and is freed once via `LocalFree`.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    struct OwnedRawBox<T>(*mut T);

    impl<T> OwnedRawBox<T> {
        fn new(value: T) -> Self {
            Self(Box::into_raw(Box::new(value)))
        }

        fn as_ptr(&self) -> *mut T {
            self.0
        }
    }

    impl<T> Drop for OwnedRawBox<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was created by `Box::into_raw` in `OwnedRawBox::new` and is reclaimed once on drop after all structs referencing it have dropped.
                drop(unsafe { Box::from_raw(self.0) });
            }
        }
    }

    /// Prepared Windows AppContainer security descriptor and Job Object limits.
    /// Raw heap allocations (`OwnedRawBox`) keep Win32 pointer provenance valid across moves without `Box` `noalias` invalidation.
    pub(crate) struct PreparedWindowsSandbox {
        // Declaration order ensures `capabilities` drops before the backing buffers it points to.
        capabilities: SECURITY_CAPABILITIES,
        _capability_attr: Option<OwnedRawBox<SID_AND_ATTRIBUTES>>,
        _capability_sid_storage: Option<OwnedRawBox<[u32; MAX_SID_WORDS]>>,
        _appcontainer_sid: OwnedSid,
        job_limits: WindowsJobLimitsSpec,
    }

    // SAFETY: All owned SIDs and boxed Win32 security structs are immutable after construction and exclusively owned by `PreparedWindowsSandbox`.
    unsafe impl Send for PreparedWindowsSandbox {}
    // SAFETY: Shared references only read immutable Win32 `SECURITY_CAPABILITIES` descriptors passed to `UpdateProcThreadAttribute`.
    unsafe impl Sync for PreparedWindowsSandbox {}

    fn encode_wide_nul(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn hresult_to_io_error(hr: i32, context: &str) -> io::Error {
        // Win32 HRESULTs carry facility 7 (`0x8007_xxxx`); map others fail-closed to `PermissionDenied`.
        if ((hr as u32) & 0xFFFF_0000) == 0x8007_0000 {
            let win32_code = (hr as u32 & 0xFFFF) as i32;
            io::Error::new(io::ErrorKind::PermissionDenied, format!("{context}: {}", io::Error::from_raw_os_error(win32_code)))
        } else {
            io::Error::new(io::ErrorKind::PermissionDenied, format!("{context} (HRESULT {hr:#010x})"))
        }
    }

    fn ensure_appcontainer_sid(profile_name: &str) -> io::Result<OwnedSid> {
        let name_w = encode_wide_nul(profile_name);
        let display_w = encode_wide_nul(format!("EasyHub Sandbox ({profile_name})"));
        let desc_w = encode_wide_nul("EasyHub isolated AppContainer sandbox profile");
        let mut sid: PSID = std::ptr::null_mut();
        // SAFETY: All wide string pointers are NUL-terminated and live across `CreateAppContainerProfile`; `&mut sid` is a valid out-pointer.
        let hr = unsafe { CreateAppContainerProfile(name_w.as_ptr(), display_w.as_ptr(), desc_w.as_ptr(), std::ptr::null(), 0, &mut sid) };
        if hr == HRESULT_ERROR_ALREADY_EXISTS {
            // SAFETY: `name_w` is NUL-terminated and `&mut sid` receives the derived AppContainer SID.
            let derive_hr = unsafe { DeriveAppContainerSidFromAppContainerName(name_w.as_ptr(), &mut sid) };
            if derive_hr < 0 {
                return Err(hresult_to_io_error(derive_hr, "DeriveAppContainerSidFromAppContainerName failed"));
            }
        } else if hr < 0 {
            return Err(hresult_to_io_error(hr, "CreateAppContainerProfile failed"));
        }
        if sid.is_null() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "AppContainer SID derivation returned null"));
        }
        let owned = OwnedSid(sid);
        // SAFETY: `owned.0` is non-null and was just returned by `userenv.dll`.
        if unsafe { IsValidSid(owned.0) } == 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "derived AppContainer SID is invalid"));
        }
        Ok(owned)
    }

    fn dacl_grants_access(
        dacl: *const ACL,
        appcontainer_sid: PSID,
        all_app_packages_sid: PSID,
        world_sid: PSID,
        writable: bool,
        required_mask: u32,
        is_dir: bool,
    ) -> bool {
        // WHY: `ACCESS_*_ACE` has a 4-byte `SidStart` placeholder while every valid Win32 SID header is at least 8 bytes.
        const MIN_SID_BYTES: usize = 8;
        let min_allowed_size = std::mem::size_of::<ACCESS_ALLOWED_ACE>() - std::mem::size_of::<u32>() + MIN_SID_BYTES;
        let min_denied_size = std::mem::size_of::<ACCESS_DENIED_ACE>() - std::mem::size_of::<u32>() + MIN_SID_BYTES;

        let mut info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
        // SAFETY: `dacl` is a valid non-null ACL returned by `GetNamedSecurityInfoW`; `&mut info` matches `ACL_SIZE_INFORMATION`.
        let ok = unsafe {
            GetAclInformation(dacl, std::ptr::addr_of_mut!(info).cast::<c_void>(), std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation)
        };
        if ok == 0 {
            return false;
        }
        let mut eval = DaclGrantEvaluator::new(required_mask, is_dir);
        for index in 0..info.AceCount {
            let mut ace_ptr: *mut c_void = std::ptr::null_mut();
            // SAFETY: `index < info.AceCount` and `dacl` is a valid ACL; `&mut ace_ptr` receives a pointer inside `dacl`.
            if unsafe { GetAce(dacl, index, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
                return false;
            }
            // SAFETY: Every ACE returned by `GetAce` begins with an `ACE_HEADER`.
            let header = unsafe { *(ace_ptr.cast::<ACE_HEADER>()) };
            let (kind, mask, sid_ptr) = match header.AceType {
                ACCESS_ALLOWED_ACE_TYPE => {
                    if usize::from(header.AceSize) < min_allowed_size {
                        continue;
                    }
                    // SAFETY: `header.AceType == ACCESS_ALLOWED_ACE_TYPE` and `AceSize >= min_allowed_size`.
                    let ace = ace_ptr.cast::<ACCESS_ALLOWED_ACE>();
                    let mask = unsafe { (*ace).Mask };
                    let sid = unsafe { std::ptr::addr_of!((*ace).SidStart) }.cast_mut().cast::<c_void>();
                    (AceKind::Allow, mask, sid)
                }
                ACCESS_DENIED_ACE_TYPE => {
                    if usize::from(header.AceSize) < min_denied_size {
                        return false;
                    }
                    // SAFETY: `header.AceType == ACCESS_DENIED_ACE_TYPE` and `AceSize >= min_denied_size`.
                    let ace = ace_ptr.cast::<ACCESS_DENIED_ACE>();
                    let mask = unsafe { (*ace).Mask };
                    let sid = unsafe { std::ptr::addr_of!((*ace).SidStart) }.cast_mut().cast::<c_void>();
                    (AceKind::Deny, mask, sid)
                }
                _ => continue,
            };
            // SAFETY: `sid_ptr` points to the ACE's embedded SID; all comparison SIDs are validated when non-null.
            let (matches_allow, matches_deny) = unsafe {
                if IsValidSid(sid_ptr) == 0 {
                    (false, kind == AceKind::Deny)
                } else {
                    let is_ac = EqualSid(sid_ptr, appcontainer_sid) != 0;
                    let is_shared = (!all_app_packages_sid.is_null() && EqualSid(sid_ptr, all_app_packages_sid) != 0)
                        || (!world_sid.is_null() && EqualSid(sid_ptr, world_sid) != 0);
                    // A DENY for AppContainer, `ALL APPLICATION PACKAGES`, or `Everyone` blocks the
                    // AppContainer even on writable roots; shared ALLOW only satisfies read-only roots.
                    (if writable { is_ac } else { is_ac || is_shared }, is_ac || is_shared)
                }
            };
            if let Some(decision) = eval.step(AceEvalEntry { kind, flags: header.AceFlags, mask, matches_allow, matches_deny }) {
                return decision;
            }
        }
        eval.finish()
    }

    fn grant_ntfs_dacl_access(path: &Path, sid: PSID, all_app_packages_sid: PSID, world_sid: PSID, writable: bool) -> io::Result<()> {
        let meta = std::fs::metadata(path).map_err(|e| io::Error::new(e.kind(), format!("failed to inspect Windows sandbox path {}: {e}", path.display())))?;
        let is_dir = meta.is_dir();

        let path_w = encode_wide_nul(path);
        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `path_w` is NUL-terminated; `&mut old_dacl` and `&mut sd` are valid out-pointers; `sd` is wrapped in `OwnedLocalAlloc`.
        let get_err = unsafe {
            GetNamedSecurityInfoW(
                path_w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut old_dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        let _sd_guard = OwnedLocalAlloc(sd);
        if get_err != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("GetNamedSecurityInfoW failed for {}: {}", path.display(), io::Error::from_raw_os_error(get_err as i32)),
            ));
        }
        if old_dacl.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("GetNamedSecurityInfoW returned null DACL for {}; refusing to replace missing ACL", path.display()),
            ));
        }

        let required_mask = if writable { NTFS_READ_WRITE_EXECUTE_DELETE_MASK } else { NTFS_READ_EXECUTE_MASK };
        // Skip DACL mutation when the existing ACL already grants the required access (for read-only
        // paths such as `C:\Program Files\EasyHub\easyhubd.exe`, `ALL APPLICATION PACKAGES` or
        // `Everyone` already carries RX and standard users lack `WRITE_DAC`).
        if dacl_grants_access(old_dacl, sid, all_app_packages_sid, world_sid, writable, required_mask, is_dir) {
            return Ok(());
        }

        let access = ExplicitAccessW {
            grf_access_permissions: required_mask,
            grf_access_mode: GRANT_ACCESS,
            grf_inheritance: ntfs_inheritance_flags(is_dir),
            trustee: TrusteeW {
                p_multiple_trustee: std::ptr::null_mut(),
                multiple_trustee_operation: NO_MULTIPLE_TRUSTEE,
                trustee_form: TRUSTEE_IS_SID,
                trustee_type: TRUSTEE_IS_UNKNOWN,
                ptstr_name: sid.cast::<u16>(),
            },
        };
        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: `&access` points to a valid `ExplicitAccessW` whose `ptstr_name` holds a validated `PSID`; `old_dacl` lives while `_sd_guard` lives.
        let merge_err = unsafe { SetEntriesInAclW(1, std::ptr::addr_of!(access), old_dacl, &mut new_dacl) };
        let _dacl_guard = OwnedLocalAlloc(new_dacl.cast());
        if merge_err != 0 || new_dacl.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("SetEntriesInAclW failed for {}: {}", path.display(), io::Error::from_raw_os_error(merge_err as i32)),
            ));
        }

        // SAFETY: `path_w` is NUL-terminated and `new_dacl` is a valid ACL owned by `_dacl_guard`.
        let set_err = unsafe {
            SetNamedSecurityInfoW(
                path_w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                new_dacl,
                std::ptr::null(),
            )
        };
        if set_err != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("SetNamedSecurityInfoW failed for {}: {}", path.display(), io::Error::from_raw_os_error(set_err as i32)),
            ));
        }
        Ok(())
    }

    impl PreparedWindowsSandbox {
        pub(crate) fn prepare(policy: &WindowsProcessSandbox) -> io::Result<Self> {
            validate_windows_policy(policy)?;
            let appcontainer_sid = ensure_appcontainer_sid(&policy.profile_name)?;

            let mut all_app_packages_storage = [0u32; MAX_SID_WORDS];
            let mut all_app_packages_bytes = std::mem::size_of_val(&all_app_packages_storage) as u32;
            // SAFETY: `all_app_packages_storage` is 68-byte (`SECURITY_MAX_SID_SIZE`) `u32`-aligned storage.
            let all_app_packages_ok = unsafe {
                CreateWellKnownSid(
                    WinBuiltinAnyPackageSid,
                    std::ptr::null_mut(),
                    all_app_packages_storage.as_mut_ptr().cast::<c_void>(),
                    &mut all_app_packages_bytes,
                )
            };
            let all_app_packages_sid: PSID =
                if all_app_packages_ok != 0 { all_app_packages_storage.as_mut_ptr().cast::<c_void>() } else { std::ptr::null_mut() };

            let mut world_storage = [0u32; MAX_SID_WORDS];
            let mut world_bytes = std::mem::size_of_val(&world_storage) as u32;
            // SAFETY: `world_storage` is 68-byte (`SECURITY_MAX_SID_SIZE`) `u32`-aligned storage.
            let world_ok = unsafe { CreateWellKnownSid(WinWorldSid, std::ptr::null_mut(), world_storage.as_mut_ptr().cast::<c_void>(), &mut world_bytes) };
            let world_sid: PSID = if world_ok != 0 { world_storage.as_mut_ptr().cast::<c_void>() } else { std::ptr::null_mut() };

            for root in &policy.read_only_roots {
                grant_ntfs_dacl_access(root, appcontainer_sid.0, all_app_packages_sid, world_sid, false)?;
            }
            for root in &policy.writable_roots {
                grant_ntfs_dacl_access(root, appcontainer_sid.0, all_app_packages_sid, world_sid, true)?;
            }

            let (cap_sid_storage, cap_attr, cap_ptr, cap_count) = if policy.allow_network_capability {
                let storage = OwnedRawBox::new([0u32; MAX_SID_WORDS]);
                let mut sid_bytes = std::mem::size_of::<[u32; MAX_SID_WORDS]>() as u32;
                // SAFETY: `storage.as_ptr()` is a 68-byte (`SECURITY_MAX_SID_SIZE`) `u32`-aligned heap allocation and `&mut sid_bytes` holds its byte capacity.
                let ok = unsafe { CreateWellKnownSid(WinCapabilityInternetClientSid, std::ptr::null_mut(), storage.as_ptr().cast::<c_void>(), &mut sid_bytes) };
                if ok == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("CreateWellKnownSid(WinCapabilityInternetClientSid) failed: {}", io::Error::last_os_error()),
                    ));
                }
                let attr = OwnedRawBox::new(SID_AND_ATTRIBUTES { Sid: storage.as_ptr().cast::<c_void>(), Attributes: SE_GROUP_ENABLED });
                let ptr = attr.as_ptr();
                (Some(storage), Some(attr), ptr, 1u32)
            } else {
                (None, None, std::ptr::null_mut(), 0u32)
            };

            let capabilities = SECURITY_CAPABILITIES { AppContainerSid: appcontainer_sid.0, Capabilities: cap_ptr, CapabilityCount: cap_count, Reserved: 0 };

            Ok(Self {
                capabilities,
                _capability_attr: cap_attr,
                _capability_sid_storage: cap_sid_storage,
                _appcontainer_sid: appcontainer_sid,
                job_limits: policy.job_limits,
            })
        }

        pub(crate) fn job_limits(&self) -> &WindowsJobLimitsSpec {
            &self.job_limits
        }

        pub(crate) fn security_capabilities(&self) -> &SECURITY_CAPABILITIES {
            &self.capabilities
        }
    }
}

#[cfg(windows)]
pub(crate) use imp::PreparedWindowsSandbox;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn job_limits_combine_breakaway_active_process_and_memory_ceilings() {
        let base = resolve_job_limits(false, false, None);
        assert_eq!(base.limit_flags, JOB_LIMIT_KILL_ON_JOB_CLOSE);
        assert_eq!(base.active_process_limit, None);
        assert_eq!(base.job_memory_limit, None);
        assert!(!base.breakaway_ok);

        let helper = resolve_job_limits(true, false, None);
        assert_eq!(helper.limit_flags, JOB_LIMIT_KILL_ON_JOB_CLOSE | JOB_LIMIT_BREAKAWAY_OK);
        assert!(helper.breakaway_ok);

        let sb = WindowsJobLimitsSpec { kill_on_job_close: true, disallow_breakaway: true, active_process_limit: 64, memory_limit_bytes: 512 * 1024 * 1024 };
        // Sandbox overrides breakaway even when caller requested it, and attaches process + memory limits.
        let confined = resolve_job_limits(true, false, Some(&sb));
        assert_eq!(confined.limit_flags, JOB_LIMIT_KILL_ON_JOB_CLOSE | JOB_LIMIT_ACTIVE_PROCESS | JOB_LIMIT_JOB_MEMORY);
        assert_eq!(confined.active_process_limit, Some(64));
        assert_eq!(confined.job_memory_limit, Some(512 * 1024 * 1024));
        assert!(!confined.breakaway_ok);

        // Combining `no_child_processes` with sandbox picks the stricter ceiling (1).
        let strict = resolve_job_limits(true, true, Some(&sb));
        assert_eq!(strict.active_process_limit, Some(1));
        assert_eq!(strict.limit_flags & JOB_LIMIT_BREAKAWAY_OK, 0);
    }

    #[test]
    fn windows_policy_validation_fails_closed_on_invalid_inputs() {
        let base = WindowsProcessSandbox {
            profile_name: "easyhub.sandbox.workspace".to_owned(),
            allow_network_capability: false,
            read_only_roots: Vec::new(),
            writable_roots: vec![PathBuf::from(r"C:\workspace\project")],
            job_limits: WindowsJobLimitsSpec {
                kill_on_job_close: true,
                disallow_breakaway: true,
                active_process_limit: 64,
                memory_limit_bytes: 2 * 1024 * 1024 * 1024,
            },
        };
        assert!(validate_windows_policy(&base).is_ok());

        // Allowing breakaway or disabling kill-on-close fails closed; zero process/memory caps fail closed.
        let mut bad_job = base.clone();
        bad_job.job_limits.disallow_breakaway = false;
        assert_eq!(validate_windows_policy(&bad_job).unwrap_err().kind(), io::ErrorKind::PermissionDenied);

        let mut bad_kill = base.clone();
        bad_kill.job_limits.kill_on_job_close = false;
        assert_eq!(validate_windows_policy(&bad_kill).unwrap_err().kind(), io::ErrorKind::PermissionDenied);

        let mut zero_procs = base.clone();
        zero_procs.job_limits.active_process_limit = 0;
        assert_eq!(validate_windows_policy(&zero_procs).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        let mut zero_mem = base.clone();
        zero_mem.job_limits.memory_limit_bytes = 0;
        assert_eq!(validate_windows_policy(&zero_mem).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        // Overlong or malicious profile names fail closed.
        let mut bad_name = base.clone();
        bad_name.profile_name = "a".repeat(MAX_APPCONTAINER_PROFILE_NAME_LEN + 1);
        assert_eq!(validate_windows_policy(&bad_name).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        let mut bad_chars = base.clone();
        bad_chars.profile_name = "easyhub/escape".to_owned();
        assert_eq!(validate_windows_policy(&bad_chars).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        // Drive root, ADS colon, POSIX path, parent traversal, and unbounded roots fail closed on both read-only and writable roots.
        for bad_root in [r"C:\", r"C:\.", r"C:\ws\evil:stream", "/tmp/ws", r"C:\ws\..\escape"] {
            let mut bad_w = base.clone();
            bad_w.writable_roots = vec![PathBuf::from(bad_root)];
            assert_eq!(validate_windows_policy(&bad_w).unwrap_err().kind(), io::ErrorKind::InvalidInput, "writable root {bad_root} must fail");

            let mut bad_ro = base.clone();
            bad_ro.writable_roots.clear();
            bad_ro.read_only_roots = vec![PathBuf::from(bad_root)];
            assert_eq!(validate_windows_policy(&bad_ro).unwrap_err().kind(), io::ErrorKind::InvalidInput, "read-only root {bad_root} must fail");
        }

        let mut too_many = base;
        too_many.writable_roots = (0..=MAX_WINDOWS_ACL_ROOTS).map(|i| PathBuf::from(format!(r"C:\ws\dir{i}"))).collect();
        assert_eq!(validate_windows_policy(&too_many).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn ntfs_inheritance_flags_separate_files_from_directories() {
        assert_eq!(ntfs_inheritance_flags(false), WIN32_NO_INHERITANCE);
        assert_eq!(ntfs_inheritance_flags(true), WIN32_SUB_CONTAINERS_AND_OBJECTS_INHERIT);
    }

    #[test]
    fn dacl_evaluation_handles_program_files_rx_generic_rights_inherit_only_and_denies() {
        let ace = |kind, flags, mask, matches| AceEvalEntry { kind, flags, mask, matches_allow: matches, matches_deny: matches };

        // File in `C:\Program Files\...` with inherited `ALL APPLICATION PACKAGES` RX ACE skips DACL mutation.
        let program_files_file = [ace(AceKind::Allow, 0x10 /* INHERITED_ACE */, NTFS_READ_EXECUTE_MASK, true)];
        assert!(dacl_already_grants(&program_files_file, NTFS_READ_EXECUTE_MASK, false));
        // Generic `GENERIC_READ | GENERIC_EXECUTE` also satisfies NTFS_READ_EXECUTE_MASK.
        let generic_rx = [ace(AceKind::Allow, 0, GENERIC_READ_BIT | GENERIC_EXECUTE_BIT, true)];
        assert!(dacl_already_grants(&generic_rx, NTFS_READ_EXECUTE_MASK, false));

        // Inherit-only ACE does NOT apply to a file itself -> must not skip DACL grant.
        let inherit_only = [ace(AceKind::Allow, ACE_FLAG_INHERIT_ONLY | ACE_FLAG_DIR_INHERIT, NTFS_READ_EXECUTE_MASK, true)];
        assert!(!dacl_already_grants(&inherit_only, NTFS_READ_EXECUTE_MASK, false));

        // Preceding DENY ACE blocks even if a subsequent ALLOW ACE exists.
        let denied_then_allowed = [ace(AceKind::Deny, 0, FILE_GENERIC_EXECUTE_MASK, true), ace(AceKind::Allow, 0, FILE_ALL_ACCESS_MASK, true)];
        assert!(!dacl_already_grants(&denied_then_allowed, NTFS_READ_EXECUTE_MASK, false));

        // Shared-SID DENY (`ALL APPLICATION PACKAGES` / `Everyone`) on a writable root blocks even when
        // `appcontainer_sid` has a later ALLOW ACE (`matches_allow: false, matches_deny: true`).
        let writable_shared_deny = [
            AceEvalEntry { kind: AceKind::Deny, flags: ACE_FLAG_DIR_INHERIT, mask: FILE_GENERIC_WRITE_MASK, matches_allow: false, matches_deny: true },
            AceEvalEntry { kind: AceKind::Allow, flags: ACE_FLAG_DIR_INHERIT, mask: GENERIC_ALL_BIT, matches_allow: true, matches_deny: true },
        ];
        assert!(!dacl_already_grants(&writable_shared_deny, NTFS_READ_WRITE_EXECUTE_DELETE_MASK, true));

        // Non-matching SIDs do not satisfy the grant.
        let other_sid = [ace(AceKind::Allow, 0, FILE_ALL_ACCESS_MASK, false)];
        assert!(!dacl_already_grants(&other_sid, NTFS_READ_EXECUTE_MASK, false));

        // Directories require BOTH self and recursive child-inheritance coverage (NO_PROPAGATE_INHERIT does not suffice).
        let dir_self_only = [ace(AceKind::Allow, 0, NTFS_READ_EXECUTE_MASK, true)];
        assert!(!dacl_already_grants(&dir_self_only, NTFS_READ_EXECUTE_MASK, true));
        let dir_no_propagate = [ace(AceKind::Allow, ACE_FLAG_DIR_INHERIT | ACE_FLAG_NO_PROPAGATE_INHERIT, NTFS_READ_EXECUTE_MASK, true)];
        assert!(!dacl_already_grants(&dir_no_propagate, NTFS_READ_EXECUTE_MASK, true));
        let dir_full_inherit = [ace(AceKind::Allow, ACE_FLAG_DIR_INHERIT, NTFS_READ_EXECUTE_MASK, true)];
        assert!(dacl_already_grants(&dir_full_inherit, NTFS_READ_EXECUTE_MASK, true));
        // Partial child deny on directory fails closed.
        let dir_partial_child_deny = [
            ace(AceKind::Deny, ACE_FLAG_OBJECT_INHERIT, FILE_GENERIC_READ_MASK, true),
            ace(AceKind::Allow, ACE_FLAG_DIR_INHERIT, NTFS_READ_EXECUTE_MASK, true),
        ];
        assert!(!dacl_already_grants(&dir_partial_child_deny, NTFS_READ_EXECUTE_MASK, true));

        // Writable root requires full RWXD mask (GENERIC_ALL satisfies it; GENERIC_READ | GENERIC_WRITE alone does not).
        assert!(dacl_already_grants(&[ace(AceKind::Allow, ACE_FLAG_DIR_INHERIT, GENERIC_ALL_BIT, true)], NTFS_READ_WRITE_EXECUTE_DELETE_MASK, true));
        assert!(!dacl_already_grants(
            &[ace(AceKind::Allow, ACE_FLAG_DIR_INHERIT, GENERIC_READ_BIT | GENERIC_WRITE_BIT, true)],
            NTFS_READ_WRITE_EXECUTE_DELETE_MASK,
            true,
        ));
    }
}

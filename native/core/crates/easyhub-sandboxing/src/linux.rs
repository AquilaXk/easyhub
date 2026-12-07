//! Linux Landlock LSM + seccomp-bpf policy builder.
//!
//! Constructs deterministic, fail-closed policy descriptors for Linux confinement:
//! - Landlock filesystem rulesets (ABI v1..v5) bounding read-only and read-write path roots,
//!   plus network TCP restrictions when `allow_network` is false (ABI v4+).
//! - Seccomp syscall deny-list blocking privilege escalation, namespace escape, and ptrace.

use std::path::Path;
use std::path::PathBuf;

use crate::SandboxError;

// WHY: Prevent unbounded Landlock rule lists from untrusted callers.
pub const MAX_LANDLOCK_RULES: usize = 128;

/// High-risk Linux syscalls denied under sandboxed execution to block kernel/container escapes.
pub const SECCOMP_DENIED_SYSCALLS: &[&str] = &[
    "bpf",
    "chroot",
    "delete_module",
    "finit_module",
    "init_module",
    "kexec_file_load",
    "kexec_load",
    "mount",
    "move_mount",
    "open_tree",
    "pivot_root",
    "ptrace",
    "reboot",
    "setns",
    "swapoff",
    "swapon",
    "umount2",
    "unshare",
    "userfaultfd",
];

const LINUX_SYSTEM_READ_PATHS: &[&str] = &["/bin", "/sbin", "/usr", "/lib", "/lib64", "/etc", "/dev/null", "/dev/zero", "/dev/urandom", "/proc/self"];

/// Landlock access right bitmask flags matching Linux UAPI (`linux/landlock.h`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LandlockAccess {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LandlockRule {
    pub path: PathBuf,
    pub access: LandlockAccess,
}

/// Complete Linux OS sandbox policy descriptor (Landlock + seccomp + `PR_SET_NO_NEW_PRIVS`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinuxSandboxPolicy {
    pub min_landlock_abi: u32,
    pub no_new_privs: bool,
    pub allow_network: bool,
    pub rules: Vec<LandlockRule>,
    pub denied_syscalls: Vec<&'static str>,
}

fn validate_linux_path(path: &Path) -> Result<PathBuf, SandboxError> {
    if !path.is_absolute() {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule paths must be absolute" });
    }
    if path.components().any(|comp| matches!(comp, std::path::Component::ParentDir)) {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule paths must not contain parent traversal (..)" });
    }
    let text = path.to_str().ok_or_else(|| SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule path is not valid UTF-8" })?;
    if text.is_empty() || text.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule path contains NUL or control characters" });
    }
    Ok(path.to_path_buf())
}

fn is_linux_root(path: &Path) -> bool {
    path.components().all(|comp| matches!(comp, std::path::Component::RootDir | std::path::Component::CurDir))
}

/// Builds a Linux Landlock + seccomp policy for `WorkspaceOnly` confinement.
pub fn build_workspace_only_policy(workspace_root: &Path, extra_writable_roots: &[PathBuf], allow_network: bool) -> Result<LinuxSandboxPolicy, SandboxError> {
    let ws = validate_linux_path(workspace_root)?;
    if is_linux_root(&ws) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable Landlock workspace root must not be '/'".to_owned() });
    }
    let mut rules = Vec::with_capacity(LINUX_SYSTEM_READ_PATHS.len() + 1 + extra_writable_roots.len());
    for sys in LINUX_SYSTEM_READ_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sys), access: LandlockAccess::ReadOnly });
    }
    rules.push(LandlockRule { path: ws, access: LandlockAccess::ReadWrite });
    for root in extra_writable_roots {
        let valid = validate_linux_path(root)?;
        if is_linux_root(&valid) {
            return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable Landlock root must not be '/'".to_owned() });
        }
        if !rules.iter().any(|r| r.path == valid && r.access == LandlockAccess::ReadWrite) {
            rules.push(LandlockRule { path: valid, access: LandlockAccess::ReadWrite });
        }
    }
    if rules.len() > MAX_LANDLOCK_RULES {
        return Err(SandboxError::PolicyBuildFailed { reason: format!("Landlock rules count {} exceeds limit {MAX_LANDLOCK_RULES}", rules.len()) });
    }
    Ok(LinuxSandboxPolicy {
        min_landlock_abi: if allow_network { 1 } else { 4 },
        no_new_privs: true,
        allow_network,
        rules,
        denied_syscalls: SECCOMP_DENIED_SYSCALLS.to_vec(),
    })
}

/// Builds a Linux Landlock + seccomp policy for `ReadOnly` confinement.
pub fn build_read_only_policy(workspace_root: &Path, allow_network: bool) -> Result<LinuxSandboxPolicy, SandboxError> {
    let ws = validate_linux_path(workspace_root)?;
    let mut rules = Vec::with_capacity(LINUX_SYSTEM_READ_PATHS.len() + 1);
    for sys in LINUX_SYSTEM_READ_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sys), access: LandlockAccess::ReadOnly });
    }
    rules.push(LandlockRule { path: ws, access: LandlockAccess::ReadOnly });
    Ok(LinuxSandboxPolicy {
        min_landlock_abi: if allow_network { 1 } else { 4 },
        no_new_privs: true,
        allow_network,
        rules,
        denied_syscalls: SECCOMP_DENIED_SYSCALLS.to_vec(),
    })
}

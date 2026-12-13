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

const LINUX_SYSTEM_READ_PATHS: &[&str] = &["/bin", "/sbin", "/usr", "/lib", "/lib64", "/etc", "/dev/urandom", "/proc/self"];
// WHY: Minimal shared-library and runtime metadata read paths for a zero-access worker binary on Linux (without exposing `/etc` as a directory or granting `FS_EXECUTE` on library trees).
const LINUX_ZERO_ACCESS_READ_PATHS: &[&str] = &["/lib", "/lib64", "/usr/lib", "/usr/lib64", "/etc/ld.so.cache", "/dev/urandom", "/proc/self"];
// COUPLING: Must match `OPTIONAL_SYSTEM_READ_PATHS` in `easyhub-spawn/src/sandbox/linux.rs`; kernel `binfmt_elf::open_exec(PT_INTERP)` requires `LANDLOCK_ACCESS_FS_EXECUTE` on the ELF dynamic linker inode alone when starting dynamically linked binaries.
pub const LINUX_ZERO_ACCESS_INTERPRETER_PATHS: &[&str] =
    &["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1", "/lib/ld-musl-x86_64.so.1", "/lib/ld-musl-aarch64.so.1"];
// WHY: Allow writes to null sinks in both WorkspaceOnly and ReadOnly modes so standard shell redirections (`>/dev/null`) keep working.
const LINUX_NULL_SINK_PATHS: &[&str] = &["/dev/null", "/dev/zero"];

/// Landlock access right bitmask flags matching Linux UAPI (`linux/landlock.h`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LandlockAccess {
    /// Read-only access including `LANDLOCK_ACCESS_FS_EXECUTE`.
    ReadOnly,
    /// Read-only access without `LANDLOCK_ACCESS_FS_EXECUTE`.
    ReadOnlyNoExec,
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
    pub no_child_processes: bool,
    pub rules: Vec<LandlockRule>,
    pub denied_syscalls: Vec<&'static str>,
}

fn validate_linux_path(path: &Path) -> Result<PathBuf, SandboxError> {
    let text = path.to_str().ok_or_else(|| SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule path is not valid UTF-8" })?;
    if text.is_empty() || text.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule path contains NUL or control characters" });
    }
    if !text.starts_with('/') {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule paths must be absolute" });
    }
    if text.split('/').any(|seg| seg == "..") {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Landlock rule paths must not contain parent traversal (..)" });
    }
    Ok(path.to_path_buf())
}

fn is_linux_root(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.starts_with('/') && text.split('/').all(|seg| seg.is_empty() || seg == "."))
}

/// Builds a Linux Landlock + seccomp policy for `WorkspaceOnly` confinement.
pub fn build_workspace_only_policy(workspace_root: &Path, extra_writable_roots: &[PathBuf], allow_network: bool) -> Result<LinuxSandboxPolicy, SandboxError> {
    let ws = validate_linux_path(workspace_root)?;
    if is_linux_root(&ws) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable Landlock workspace root must not be '/'".to_owned() });
    }
    let mut rules = Vec::with_capacity(LINUX_SYSTEM_READ_PATHS.len() + LINUX_NULL_SINK_PATHS.len() + 1 + extra_writable_roots.len());
    for sys in LINUX_SYSTEM_READ_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sys), access: LandlockAccess::ReadOnly });
    }
    for sink in LINUX_NULL_SINK_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sink), access: LandlockAccess::ReadWrite });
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
        no_child_processes: false,
        rules,
        denied_syscalls: SECCOMP_DENIED_SYSCALLS.to_vec(),
    })
}

/// Builds a Linux Landlock + seccomp policy for `ReadOnly` confinement.
pub fn build_read_only_policy(workspace_root: &Path, allow_network: bool) -> Result<LinuxSandboxPolicy, SandboxError> {
    let ws = validate_linux_path(workspace_root)?;
    if is_linux_root(&ws) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "read-only Landlock workspace root must not be '/'".to_owned() });
    }
    let mut rules = Vec::with_capacity(LINUX_SYSTEM_READ_PATHS.len() + LINUX_NULL_SINK_PATHS.len() + 1);
    for sys in LINUX_SYSTEM_READ_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sys), access: LandlockAccess::ReadOnly });
    }
    for sink in LINUX_NULL_SINK_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sink), access: LandlockAccess::ReadWrite });
    }
    rules.push(LandlockRule { path: ws, access: LandlockAccess::ReadOnly });
    if rules.len() > MAX_LANDLOCK_RULES {
        return Err(SandboxError::PolicyBuildFailed { reason: format!("Landlock rules count {} exceeds limit {MAX_LANDLOCK_RULES}", rules.len()) });
    }
    Ok(LinuxSandboxPolicy {
        min_landlock_abi: if allow_network { 1 } else { 4 },
        no_new_privs: true,
        allow_network,
        no_child_processes: false,
        rules,
        denied_syscalls: SECCOMP_DENIED_SYSCALLS.to_vec(),
    })
}

/// Builds a Linux Landlock + seccomp policy for `ZeroAccess` confinement: zero workspace/user FS
/// access, zero writable paths (except null sinks), zero network (`min_landlock_abi = 4`),
/// `no_child_processes = true`, and `FS_EXECUTE` scoped strictly to `executable` plus the single
/// ELF `PT_INTERP` dynamic linker file needed by `binfmt_elf::open_exec`.
pub fn build_zero_access_policy(executable: &Path) -> Result<LinuxSandboxPolicy, SandboxError> {
    let exe = validate_linux_path(executable)?;
    if is_linux_root(&exe) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "zero-access Landlock executable path must not be '/'".to_owned() });
    }
    let mut rules = Vec::with_capacity(LINUX_ZERO_ACCESS_READ_PATHS.len() + LINUX_ZERO_ACCESS_INTERPRETER_PATHS.len() + LINUX_NULL_SINK_PATHS.len() + 1);
    for sys in LINUX_ZERO_ACCESS_READ_PATHS {
        // Shared library trees and runtime metadata paths need read access only—never `FS_EXECUTE`—
        // so helper binaries under `/usr/lib` or `/lib` cannot be `execve`'d.
        rules.push(LandlockRule { path: PathBuf::from(sys), access: LandlockAccess::ReadOnlyNoExec });
    }
    for interp in LINUX_ZERO_ACCESS_INTERPRETER_PATHS {
        // Dynamically linked ELF binaries invoke `open_exec(PT_INTERP)` inside `execve`, which
        // checks `LANDLOCK_ACCESS_FS_EXECUTE` on the dynamic linker inode itself.
        rules.push(LandlockRule { path: PathBuf::from(interp), access: LandlockAccess::ReadOnly });
    }
    for sink in LINUX_NULL_SINK_PATHS {
        rules.push(LandlockRule { path: PathBuf::from(sink), access: LandlockAccess::ReadWrite });
    }
    rules.push(LandlockRule { path: exe, access: LandlockAccess::ReadOnly });
    Ok(LinuxSandboxPolicy {
        min_landlock_abi: 4,
        no_new_privs: true,
        allow_network: false,
        no_child_processes: true,
        rules,
        denied_syscalls: SECCOMP_DENIED_SYSCALLS.to_vec(),
    })
}

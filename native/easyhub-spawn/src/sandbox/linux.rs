//! Linux Landlock LSM + seccomp-bpf + `PR_SET_NO_NEW_PRIVS` child-process confinement.
//!
//! All kernel ABI probing, Landlock ruleset FD construction, path validation, and seccomp-bpf
//! compilation execute in the parent before `fork()`. Only async-signal-safe syscalls
//! (`prctl(PR_SET_NO_NEW_PRIVS)`, `landlock_restrict_self`, `close`, `prctl(PR_SET_SECCOMP)`)
//! execute inside `pre_exec`.

use std::io;
use std::path::Path;

use easyhub_core_api::domain::process::LinuxLandlockAccess;
use easyhub_core_api::domain::process::LinuxProcessSandbox;

// WHY: Matches `easyhub-sandboxing::linux::MAX_LANDLOCK_RULES` and bounds parent FD opens.
const MAX_LANDLOCK_RULES: usize = 128;

// WHY: Bounds seccomp deny-list so every compiled BPF forward jump offset fits inside `u8::MAX` (255).
const MAX_SECCOMP_DENIED_SYSCALLS: usize = 128;

// COUPLING: Linux UAPI syscall numbers from `include/uapi/asm-generic/unistd.h` (identical on x86_64 and aarch64).
#[cfg(target_os = "linux")]
const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
#[cfg(target_os = "linux")]
const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
#[cfg(target_os = "linux")]
const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;

// COUPLING: Linux UAPI `include/uapi/linux/landlock.h` flags and rule-type constants.
#[cfg(target_os = "linux")]
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
#[cfg(target_os = "linux")]
const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
const LANDLOCK_ACCESS_FS_REFER: u64 = 1 << 13;
const LANDLOCK_ACCESS_FS_TRUNCATE: u64 = 1 << 14;

const LANDLOCK_ACCESS_NET_BIND_TCP: u64 = 1 << 0;
const LANDLOCK_ACCESS_NET_CONNECT_TCP: u64 = 1 << 1;

const LANDLOCK_FS_ALL_V1: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_READ_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_CHAR
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_SOCK
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_BLOCK
    | LANDLOCK_ACCESS_FS_MAKE_SYM;

const LANDLOCK_FS_DIR_WRITE_V1: u64 = LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_CHAR
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_SOCK
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_BLOCK
    | LANDLOCK_ACCESS_FS_MAKE_SYM;

// COUPLING: Linux UAPI `include/uapi/linux/filter.h`, `linux/seccomp.h`, `linux/audit.h`, `linux/sched.h`, and `linux/prctl.h`.
const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JGE_K: u16 = 0x35;
const BPF_JMP_JSET_K: u16 = 0x45;
const BPF_RET_K: u16 = 0x06;

const SECCOMP_DATA_OFFSET_NR: u32 = 0;
const SECCOMP_DATA_OFFSET_ARCH: u32 = 4;
// WHY: Both supported Linux architectures (x86_64, aarch64) are little-endian; `socket(int domain, ...)` and `clone(unsigned long flags, ...)` read arg0 low 32 bits.
const SECCOMP_DATA_OFFSET_ARG0_LO: u32 = 16;

const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO_EPERM: u32 = 0x0005_0001;
// WHY: Returning `ENOSYS` (38) for `clone3` makes glibc `pthread_create` fall back to `clone(CLONE_THREAD | ...)` instead of failing thread creation.
const SECCOMP_RET_ERRNO_ENOSYS: u32 = 0x0005_0026;
const SECCOMP_RET_ALLOW: u32 = 0x7FFF_0000;

const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
// WHY: On x86_64, syscalls with bit 30 set invoke the x32 ABI using different syscall numbers; reject them fail-closed.
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

const LINUX_AF_INET: u32 = 2;
const LINUX_AF_INET6: u32 = 10;
const LINUX_CLONE_THREAD: u32 = 0x0001_0000;
const LINUX_X86_64_SYS_FORK: u32 = 57;
const LINUX_X86_64_SYS_VFORK: u32 = 58;

#[cfg(target_os = "linux")]
const PR_SET_NO_NEW_PRIVS: libc::c_int = 38;
#[cfg(target_os = "linux")]
const PR_SET_SECCOMP: libc::c_int = 22;
#[cfg(target_os = "linux")]
const SECCOMP_MODE_FILTER: libc::c_ulong = 2;

// WHY: System read-only paths and ELF PT_INTERP dynamic linkers whose presence varies by distro/architecture/libc (e.g. `/lib64` and `/usr/lib64` are absent on some distros, `/etc/ld.so.cache` is absent on musl/Alpine, and only the host arch/libc loader exists).
const OPTIONAL_SYSTEM_READ_PATHS: &[&str] = &[
    "/bin",
    "/sbin",
    "/usr",
    "/lib",
    "/lib64",
    "/usr/lib",
    "/usr/lib64",
    "/etc",
    "/etc/ld.so.cache",
    "/dev/urandom",
    "/proc/self",
    "/lib64/ld-linux-x86-64.so.2",
    "/lib/ld-linux-aarch64.so.1",
    "/lib/ld-musl-x86_64.so.1",
    "/lib/ld-musl-aarch64.so.1",
];

/// Classic BPF instruction (`struct sock_filter` from `linux/filter.h`).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct LandlockRulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
}

// COUPLING: `struct landlock_path_beneath_attr` in `include/uapi/linux/landlock.h` is `__attribute__((packed))` (12 bytes).
#[cfg(target_os = "linux")]
#[repr(C, packed)]
struct LandlockPathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LinuxArch {
    X86_64,
    Aarch64,
}

impl LinuxArch {
    pub(crate) fn from_arch_str(arch: &str) -> Option<Self> {
        match arch {
            "x86_64" => Some(Self::X86_64),
            "aarch64" => Some(Self::Aarch64),
            _ => None,
        }
    }

    const fn audit_arch(self) -> u32 {
        match self {
            Self::X86_64 => AUDIT_ARCH_X86_64,
            Self::Aarch64 => AUDIT_ARCH_AARCH64,
        }
    }

    const fn socket_syscall(self) -> u32 {
        match self {
            Self::X86_64 => 41,
            Self::Aarch64 => 198,
        }
    }

    const fn clone_syscall(self) -> u32 {
        match self {
            Self::X86_64 => 56,
            Self::Aarch64 => 220,
        }
    }

    const fn clone3_syscall(self) -> u32 {
        // COUPLING: `__NR_clone3` is 435 on both x86_64 and aarch64 (`include/uapi/asm-generic/unistd.h`).
        match self {
            Self::X86_64 | Self::Aarch64 => 435,
        }
    }
}

/// Maps a Linux syscall name from the seccomp deny-list to its architecture-specific syscall number.
pub(crate) fn syscall_number(arch: LinuxArch, name: &str) -> Option<u32> {
    match arch {
        LinuxArch::X86_64 => match name {
            "bpf" => Some(321),
            "chroot" => Some(161),
            "delete_module" => Some(176),
            "finit_module" => Some(313),
            "init_module" => Some(175),
            "kexec_file_load" => Some(320),
            "kexec_load" => Some(246),
            "mount" => Some(165),
            "move_mount" => Some(429),
            "open_tree" => Some(428),
            "pivot_root" => Some(155),
            "ptrace" => Some(101),
            "reboot" => Some(169),
            "setns" => Some(308),
            "socket" => Some(41),
            "swapoff" => Some(168),
            "swapon" => Some(167),
            "umount2" => Some(166),
            "unshare" => Some(272),
            "userfaultfd" => Some(323),
            _ => None,
        },
        LinuxArch::Aarch64 => match name {
            "bpf" => Some(280),
            "chroot" => Some(51),
            "delete_module" => Some(106),
            "finit_module" => Some(273),
            "init_module" => Some(105),
            "kexec_file_load" => Some(294),
            "kexec_load" => Some(104),
            "mount" => Some(40),
            "move_mount" => Some(429),
            "open_tree" => Some(428),
            "pivot_root" => Some(41),
            "ptrace" => Some(117),
            "reboot" => Some(142),
            "setns" => Some(268),
            "socket" => Some(198),
            "swapoff" => Some(225),
            "swapon" => Some(224),
            "umount2" => Some(39),
            "unshare" => Some(97),
            "userfaultfd" => Some(282),
            _ => None,
        },
    }
}

pub(crate) fn handled_access_fs(abi: u32) -> u64 {
    let mut mask = LANDLOCK_FS_ALL_V1;
    if abi >= 2 {
        mask |= LANDLOCK_ACCESS_FS_REFER;
    }
    if abi >= 3 {
        mask |= LANDLOCK_ACCESS_FS_TRUNCATE;
    }
    mask
}

pub(crate) fn handled_access_net(abi: u32, allow_network: bool) -> u64 {
    if !allow_network && abi >= 4 { LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP } else { 0 }
}

/// Computes the valid Landlock `allowed_access` mask for an opened inode.
/// The Linux kernel rejects directory-only bits on non-directory inodes with `EINVAL`.
pub(crate) fn rule_allowed_access(access: LinuxLandlockAccess, is_dir: bool, is_regular_file: bool, handled_fs: u64) -> u64 {
    let file_read = if is_dir || is_regular_file { LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_EXECUTE } else { LANDLOCK_ACCESS_FS_READ_FILE };
    let raw = match access {
        LinuxLandlockAccess::ReadOnly => {
            if is_dir {
                file_read | LANDLOCK_ACCESS_FS_READ_DIR
            } else {
                file_read
            }
        }
        LinuxLandlockAccess::ReadOnlyNoExec => {
            if is_dir {
                LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR
            } else {
                LANDLOCK_ACCESS_FS_READ_FILE
            }
        }
        LinuxLandlockAccess::ReadWrite => {
            let file_rw = file_read | LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE;
            if is_dir { file_rw | LANDLOCK_ACCESS_FS_READ_DIR | LANDLOCK_FS_DIR_WRITE_V1 | LANDLOCK_ACCESS_FS_REFER } else { file_rw }
        }
    };
    raw & handled_fs
}

pub(crate) fn is_optional_system_read_path(path: &Path) -> bool {
    path.to_str().is_some_and(|text| OPTIONAL_SYSTEM_READ_PATHS.contains(&text))
}

/// Returns true when `path` lexically names `/proc/self` (ignoring redundant `.` or trailing `/`).
/// `/proc/self` must never be opened in the parent process before `fork()`, because the kernel
/// resolves it to `/proc/<parent_pid>` and would expose the parent's procfs entry to the child.
pub(crate) fn is_proc_self_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let mut segs = text.split('/').filter(|seg| !seg.is_empty() && *seg != ".");
    matches!((segs.next(), segs.next(), segs.next()), (Some("proc"), Some("self"), None))
}

fn validate_linux_path(path: &Path) -> io::Result<()> {
    let text = path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule path is not valid UTF-8"))?;
    if text.is_empty() || text.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule path contains NUL or control characters"));
    }
    if !text.starts_with('/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule path must be absolute"));
    }
    if text.split('/').any(|seg| seg == "..") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule path must not contain parent traversal"));
    }
    let mut segs = text.split('/').filter(|seg| !seg.is_empty() && *seg != ".");
    match (segs.next(), segs.next(), segs.next()) {
        (Some("proc"), Some("self"), Some(_)) => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule subpaths under /proc/self are not permitted"));
        }
        (Some("proc"), Some("thread-self"), _) => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule paths under /proc/thread-self are not permitted"));
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn validate_linux_policy(policy: &LinuxProcessSandbox) -> io::Result<()> {
    if !policy.no_new_privs {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Linux sandbox requires PR_SET_NO_NEW_PRIVS to enforce Landlock and seccomp-bpf"));
    }
    if policy.min_landlock_abi == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Linux sandbox min_landlock_abi must be >= 1"));
    }
    if !policy.allow_network && policy.min_landlock_abi < 4 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Linux network-restricted sandbox requires min_landlock_abi >= 4"));
    }
    if policy.rules.is_empty() || policy.rules.len() > MAX_LANDLOCK_RULES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Linux Landlock rules count {} is out of bounds (1..={MAX_LANDLOCK_RULES})", policy.rules.len()),
        ));
    }
    if policy.denied_syscalls.len() > MAX_SECCOMP_DENIED_SYSCALLS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Linux seccomp denied syscalls count {} exceeds limit {MAX_SECCOMP_DENIED_SYSCALLS}", policy.denied_syscalls.len()),
        ));
    }
    for rule in &policy.rules {
        validate_linux_path(&rule.path)?;
        if is_proc_self_path(&rule.path) && matches!(rule.access, LinuxLandlockAccess::ReadWrite) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Landlock /proc/self rule must be ReadOnly"));
        }
    }
    Ok(())
}

/// Compiles a deterministic classic BPF program enforcing:
/// 1. Architecture verification (`AUDIT_ARCH_*`; wrong arch terminates with `SECCOMP_RET_KILL_PROCESS`);
/// 2. On `x86_64`, rejection of x32 ABI syscalls (`nr >= 0x4000_0000`);
/// 3. `EPERM` on every syscall named in `denied_syscalls` (fails closed on unknown names);
/// 4. When `no_child_processes == true`, denies `fork`/`vfork` (`EPERM` on x86_64), returns `ENOSYS`
///    on `clone3` (so glibc `pthread_create` falls back cleanly to `clone(CLONE_THREAD)`), and
///    denies `clone` without `CLONE_THREAD` (`EPERM`), while keeping `CLONE_THREAD` threads and
///    the initial `pre_exec` `execve` allowed;
/// 5. When `allow_network == false`, `EPERM` on `socket(AF_INET | AF_INET6, ...)` as defense-in-depth
///    alongside Landlock TCP filtering.
pub(crate) fn compile_seccomp_bpf(arch: LinuxArch, denied_syscalls: &[String], allow_network: bool, no_child_processes: bool) -> io::Result<Vec<SockFilter>> {
    if denied_syscalls.len() > MAX_SECCOMP_DENIED_SYSCALLS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("seccomp denied_syscalls count {} exceeds limit {MAX_SECCOMP_DENIED_SYSCALLS}", denied_syscalls.len()),
        ));
    }
    let mut denied_nrs = Vec::with_capacity(denied_syscalls.len() + 2);
    for name in denied_syscalls {
        let nr =
            syscall_number(arch, name).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("unknown Linux seccomp syscall name: {name}")))?;
        if !denied_nrs.contains(&nr) {
            denied_nrs.push(nr);
        }
    }
    if no_child_processes && arch == LinuxArch::X86_64 {
        for nr in [LINUX_X86_64_SYS_FORK, LINUX_X86_64_SYS_VFORK] {
            if !denied_nrs.contains(&nr) {
                denied_nrs.push(nr);
            }
        }
    }

    let x32_check = usize::from(arch == LinuxArch::X86_64);
    let no_child_checks = if no_child_processes { 4 } else { 0 };
    let net_checks = if allow_network { 0 } else { 4 };
    // Layout: [arch_ld, arch_jeq, kill, nr_ld] + [x32_jge?] + denied_nrs + [no_child_checks?] + [net_checks?] + [allow, deny, enosys?].
    let prefix_len = 4 + x32_check;
    let idx_allow = prefix_len + denied_nrs.len() + no_child_checks + net_checks;
    let idx_deny = idx_allow + 1;
    let idx_enosys = idx_deny + 1;
    let total_len = idx_deny + 1 + usize::from(no_child_processes);
    if total_len > usize::from(u8::MAX) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "compiled seccomp-bpf program exceeds jump-offset ceiling"));
    }

    let jump_to = |target_idx: usize, current_idx: usize| -> io::Result<u8> {
        let delta = target_idx.checked_sub(current_idx + 1).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seccomp-bpf jump offset"))?;
        u8::try_from(delta).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seccomp-bpf jump offset exceeds u8::MAX"))
    };

    let mut prog = Vec::with_capacity(total_len);
    // [0] Load seccomp_data.arch.
    prog.push(SockFilter { code: BPF_LD_W_ABS, jt: 0, jf: 0, k: SECCOMP_DATA_OFFSET_ARCH });
    // [1] If arch matches, skip KILL; else fall through to KILL.
    prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt: 1, jf: 0, k: arch.audit_arch() });
    // [2] Wrong architecture -> terminate process immediately.
    prog.push(SockFilter { code: BPF_RET_K, jt: 0, jf: 0, k: SECCOMP_RET_KILL_PROCESS });
    // [3] Load seccomp_data.nr.
    prog.push(SockFilter { code: BPF_LD_W_ABS, jt: 0, jf: 0, k: SECCOMP_DATA_OFFSET_NR });

    if arch == LinuxArch::X86_64 {
        let jt = jump_to(idx_deny, prog.len())?;
        prog.push(SockFilter { code: BPF_JMP_JGE_K, jt, jf: 0, k: X32_SYSCALL_BIT });
    }

    for nr in denied_nrs {
        let jt = jump_to(idx_deny, prog.len())?;
        prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt, jf: 0, k: nr });
    }

    if no_child_processes {
        // `clone3` returns ENOSYS so glibc `pthread_create` falls back to `clone(CLONE_THREAD | ...)`.
        let jt_enosys = jump_to(idx_enosys, prog.len())?;
        prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt: jt_enosys, jf: 0, k: arch.clone3_syscall() });
        // If syscall != `clone`, skip the 2 flag-inspection instructions while keeping `acc == nr`.
        prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt: 0, jf: 2, k: arch.clone_syscall() });
        prog.push(SockFilter { code: BPF_LD_W_ABS, jt: 0, jf: 0, k: SECCOMP_DATA_OFFSET_ARG0_LO });
        let jt_allow = jump_to(idx_allow, prog.len())?;
        let jf_deny = jump_to(idx_deny, prog.len())?;
        prog.push(SockFilter { code: BPF_JMP_JSET_K, jt: jt_allow, jf: jf_deny, k: LINUX_CLONE_THREAD });
    }

    if !allow_network {
        // If syscall != socket, skip the 3 domain-check instructions directly to `idx_allow`.
        prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt: 0, jf: 3, k: arch.socket_syscall() });
        prog.push(SockFilter { code: BPF_LD_W_ABS, jt: 0, jf: 0, k: SECCOMP_DATA_OFFSET_ARG0_LO });
        let jt_inet = jump_to(idx_deny, prog.len())?;
        prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt: jt_inet, jf: 0, k: LINUX_AF_INET });
        let jt_inet6 = jump_to(idx_deny, prog.len())?;
        prog.push(SockFilter { code: BPF_JMP_JEQ_K, jt: jt_inet6, jf: 0, k: LINUX_AF_INET6 });
    }

    prog.push(SockFilter { code: BPF_RET_K, jt: 0, jf: 0, k: SECCOMP_RET_ALLOW });
    prog.push(SockFilter { code: BPF_RET_K, jt: 0, jf: 0, k: SECCOMP_RET_ERRNO_EPERM });
    if no_child_processes {
        prog.push(SockFilter { code: BPF_RET_K, jt: 0, jf: 0, k: SECCOMP_RET_ERRNO_ENOSYS });
    }
    Ok(prog)
}

#[cfg(target_os = "linux")]
pub(crate) struct PreparedLinuxSandbox {
    ruleset_fd: Option<std::os::fd::OwnedFd>,
    proc_self_access: u64,
    bpf: Vec<SockFilter>,
}

#[cfg(target_os = "linux")]
pub(crate) struct PreExecLinuxSandbox {
    ruleset_fd: Option<std::os::fd::OwnedFd>,
    proc_self_access: u64,
    bpf: Vec<SockFilter>,
}

#[cfg(target_os = "linux")]
impl PreparedLinuxSandbox {
    pub(crate) fn prepare_no_child_processes() -> io::Result<Self> {
        let arch = current_linux_arch()?;
        let bpf = compile_seccomp_bpf(arch, &[], true, true)?;
        Ok(Self { ruleset_fd: None, proc_self_access: 0, bpf })
    }

    pub(crate) fn prepare(policy: &LinuxProcessSandbox, no_child_processes: bool) -> io::Result<Self> {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        use std::os::fd::FromRawFd;
        use std::os::fd::OwnedFd;
        use std::os::unix::ffi::OsStrExt;

        let arch = current_linux_arch()?;
        validate_linux_policy(policy)?;
        let bpf = compile_seccomp_bpf(arch, &policy.denied_syscalls, policy.allow_network, policy.no_child_processes || no_child_processes)?;

        // SAFETY: `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)` is a read-only ABI query taking null pointer and zero length.
        let abi_raw = unsafe { libc::syscall(SYS_LANDLOCK_CREATE_RULESET, std::ptr::null::<libc::c_void>(), 0usize, LANDLOCK_CREATE_RULESET_VERSION) };
        if abi_raw < 0 {
            let err = io::Error::last_os_error();
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("Linux kernel Landlock LSM is unavailable ({err})")));
        }
        let abi = u32::try_from(abi_raw).map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "invalid Linux Landlock ABI version"))?;
        if abi < policy.min_landlock_abi {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Linux kernel Landlock ABI v{abi} is below required ABI v{}", policy.min_landlock_abi),
            ));
        }

        let handled_fs = handled_access_fs(abi);
        let handled_net = handled_access_net(abi, policy.allow_network);
        let attr = LandlockRulesetAttr { handled_access_fs: handled_fs, handled_access_net: handled_net };
        let attr_size = if abi >= 4 && handled_net != 0 { std::mem::size_of::<LandlockRulesetAttr>() } else { std::mem::size_of::<u64>() };
        // SAFETY: `&attr` is a valid initialized `LandlockRulesetAttr` whose first `attr_size` bytes match the negotiated kernel Landlock ABI.
        let raw_ruleset = unsafe { libc::syscall(SYS_LANDLOCK_CREATE_RULESET, std::ptr::addr_of!(attr), attr_size, 0u32) };
        if raw_ruleset < 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("landlock_create_ruleset failed: {}", io::Error::last_os_error())));
        }
        let ruleset_raw_fd =
            i32::try_from(raw_ruleset).map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "invalid Linux Landlock ruleset descriptor"))?;
        // SAFETY: `landlock_create_ruleset` returned a newly allocated file descriptor owned exclusively here.
        let ruleset_fd = unsafe { OwnedFd::from_raw_fd(ruleset_raw_fd) };
        // SAFETY: `ruleset_fd` is a valid open FD and `F_SETFD`/`FD_CLOEXEC` takes scalar arguments only.
        if unsafe { libc::fcntl(ruleset_fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut added_rules = 0usize;
        let mut proc_self_access = 0u64;
        for rule in &policy.rules {
            if is_proc_self_path(&rule.path) {
                // Defer `/proc/self` to `pre_exec` so it resolves to `/proc/<child_pid>` instead of `/proc/<parent_pid>`.
                proc_self_access |= rule_allowed_access(rule.access, true, false, handled_fs);
                continue;
            }
            let cpath = CString::new(rule.path.as_os_str().as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Landlock rule path contains interior NUL"))?;
            // SAFETY: `cpath` is NUL-terminated and `O_PATH | O_CLOEXEC` opens a path descriptor without leaking across exec.
            let raw_path_fd = unsafe { libc::open(cpath.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if raw_path_fd < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ENOENT)
                    && matches!(rule.access, LinuxLandlockAccess::ReadOnly | LinuxLandlockAccess::ReadOnlyNoExec)
                    && is_optional_system_read_path(&rule.path)
                {
                    continue;
                }
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("failed to open Landlock rule path {}: {err}", rule.path.display())));
            }
            // SAFETY: `libc::open` succeeded and returned a newly opened FD owned exclusively until end of iteration.
            let path_fd = unsafe { OwnedFd::from_raw_fd(raw_path_fd) };
            // SAFETY: `libc::stat` is a C POD struct where all-zero bits are valid before `fstat`.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: `path_fd` is a valid open FD and `&mut st` is a valid aligned `libc::stat` out-pointer.
            if unsafe { libc::fstat(path_fd.as_raw_fd(), &mut st) } < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("fstat failed for Landlock path {}: {}", rule.path.display(), io::Error::last_os_error()),
                ));
            }
            let file_type = st.st_mode & libc::S_IFMT;
            let is_dir = file_type == libc::S_IFDIR;
            let is_regular_file = file_type == libc::S_IFREG;
            let allowed_access = rule_allowed_access(rule.access, is_dir, is_regular_file, handled_fs);
            if allowed_access == 0 {
                continue;
            }
            let beneath = LandlockPathBeneathAttr { allowed_access, parent_fd: path_fd.as_raw_fd() };
            // SAFETY: `ruleset_fd` and `beneath.parent_fd` are live FDs and `&beneath` matches the packed UAPI `landlock_path_beneath_attr`.
            let added = unsafe { libc::syscall(SYS_LANDLOCK_ADD_RULE, ruleset_fd.as_raw_fd(), LANDLOCK_RULE_PATH_BENEATH, std::ptr::addr_of!(beneath), 0u32) };
            if added < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("landlock_add_rule failed for {}: {}", rule.path.display(), io::Error::last_os_error()),
                ));
            }
            added_rules += 1;
        }

        if added_rules == 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Landlock ruleset contains zero enforceable rules"));
        }

        Ok(Self { ruleset_fd: Some(ruleset_fd), proc_self_access, bpf })
    }

    pub(crate) fn clone_for_exec(&self) -> io::Result<PreExecLinuxSandbox> {
        let ruleset_fd = self.ruleset_fd.as_ref().map(std::os::fd::OwnedFd::try_clone).transpose()?;
        Ok(PreExecLinuxSandbox { ruleset_fd, proc_self_access: self.proc_self_access, bpf: self.bpf.clone() })
    }
}

#[cfg(target_os = "linux")]
impl PreExecLinuxSandbox {
    /// Applies child-scoped `/proc/self` Landlock rule, `PR_SET_NO_NEW_PRIVS`,
    /// `landlock_restrict_self` (when Landlock is attached), and `PR_SET_SECCOMP` inside `pre_exec`.
    /// Strictly async-signal-safe: performs zero heap allocations and only invokes raw kernel syscalls.
    pub(crate) fn apply_in_child(&self) -> io::Result<()> {
        use std::os::fd::AsRawFd;

        if let Some(ruleset_fd) = &self.ruleset_fd {
            let fd = ruleset_fd.as_raw_fd();
            if self.proc_self_access != 0 {
                // SAFETY: Static NUL-terminated path `c"/proc/self"` opened in the child after `fork()` resolves to `/proc/<child_pid>`, never `/proc/<parent_pid>`.
                let proc_fd = unsafe { libc::open(c"/proc/self".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
                if proc_fd < 0 {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::ENOENT) {
                        return Err(err);
                    }
                } else {
                    let beneath = LandlockPathBeneathAttr { allowed_access: self.proc_self_access, parent_fd: proc_fd };
                    // SAFETY: `fd` and `proc_fd` are live open FDs and `&beneath` matches packed UAPI `landlock_path_beneath_attr`.
                    let added = unsafe { libc::syscall(SYS_LANDLOCK_ADD_RULE, fd, LANDLOCK_RULE_PATH_BENEATH, std::ptr::addr_of!(beneath), 0u32) };
                    let add_err = (added < 0).then(io::Error::last_os_error);
                    // SAFETY: `proc_fd` was returned by `libc::open` above and is not owned by any RAII wrapper.
                    let _ = unsafe { libc::close(proc_fd) };
                    if let Some(err) = add_err {
                        return Err(err);
                    }
                }
            }
        }

        // SAFETY: `prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)` is an async-signal-safe kernel call taking scalar arguments only.
        if unsafe { libc::prctl(PR_SET_NO_NEW_PRIVS, 1 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if let Some(ruleset_fd) = &self.ruleset_fd {
            let fd = ruleset_fd.as_raw_fd();
            // SAFETY: `fd` is the prepared `FD_CLOEXEC` Landlock ruleset descriptor inherited across `fork()` and closed automatically on `execve`.
            if unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, fd, 0u32) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }

        let len = u16::try_from(self.bpf.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        let prog = SockFprog { len, filter: self.bpf.as_ptr() };
        // SAFETY: `prog` points to the immutable pre-compiled BPF slice alive for the duration of `prctl(PR_SET_SECCOMP)` and `PR_SET_NO_NEW_PRIVS` was set above.
        if unsafe { libc::prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, std::ptr::addr_of!(prog) as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn current_linux_arch() -> io::Result<LinuxArch> {
    LinuxArch::from_arch_str(std::env::consts::ARCH)
        .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "Linux seccomp-bpf sandbox is not supported on this CPU architecture"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use easyhub_core_api::domain::process::LinuxLandlockRule;

    use super::*;

    struct SyntheticSeccompData {
        nr: u32,
        arch: u32,
        arg0: u64,
    }

    /// Minimal deterministic classic BPF VM covering every opcode emitted by `compile_seccomp_bpf`.
    fn eval_bpf(prog: &[SockFilter], data: &SyntheticSeccompData) -> u32 {
        let mut pc = 0usize;
        let mut acc = 0u32;
        while pc < prog.len() {
            let insn = prog[pc];
            match insn.code {
                BPF_LD_W_ABS => {
                    acc = match insn.k {
                        SECCOMP_DATA_OFFSET_NR => data.nr,
                        SECCOMP_DATA_OFFSET_ARCH => data.arch,
                        SECCOMP_DATA_OFFSET_ARG0_LO => data.arg0 as u32,
                        other => panic!("unexpected seccomp_data offset {other}"),
                    };
                    pc += 1;
                }
                BPF_JMP_JEQ_K => {
                    let skip = if acc == insn.k { usize::from(insn.jt) } else { usize::from(insn.jf) };
                    pc += 1 + skip;
                }
                BPF_JMP_JGE_K => {
                    let skip = if acc >= insn.k { usize::from(insn.jt) } else { usize::from(insn.jf) };
                    pc += 1 + skip;
                }
                BPF_JMP_JSET_K => {
                    let skip = if (acc & insn.k) != 0 { usize::from(insn.jt) } else { usize::from(insn.jf) };
                    pc += 1 + skip;
                }
                BPF_RET_K => return insn.k,
                other => panic!("unexpected BPF opcode {other:#x}"),
            }
        }
        panic!("BPF program terminated without RET instruction");
    }

    #[test]
    fn seccomp_bpf_enforces_arch_x32_denied_syscalls_and_network_families() {
        let denied = vec![
            "bpf".to_owned(),
            "chroot".to_owned(),
            "delete_module".to_owned(),
            "finit_module".to_owned(),
            "init_module".to_owned(),
            "kexec_file_load".to_owned(),
            "kexec_load".to_owned(),
            "mount".to_owned(),
            "move_mount".to_owned(),
            "open_tree".to_owned(),
            "pivot_root".to_owned(),
            "ptrace".to_owned(),
            "reboot".to_owned(),
            "setns".to_owned(),
            "swapoff".to_owned(),
            "swapon".to_owned(),
            "umount2".to_owned(),
            "unshare".to_owned(),
            "userfaultfd".to_owned(),
        ];

        for arch in [LinuxArch::X86_64, LinuxArch::Aarch64] {
            let prog = compile_seccomp_bpf(arch, &denied, false, false).expect("compile bpf");
            // Wrong architecture kills process immediately.
            let wrong_arch = match arch {
                LinuxArch::X86_64 => AUDIT_ARCH_AARCH64,
                LinuxArch::Aarch64 => AUDIT_ARCH_X86_64,
            };
            assert_eq!(eval_bpf(&prog, &SyntheticSeccompData { nr: 0, arch: wrong_arch, arg0: 0 }), SECCOMP_RET_KILL_PROCESS);

            // Every denied syscall returns EPERM.
            for name in &denied {
                let nr = syscall_number(arch, name).expect("known syscall");
                assert_eq!(
                    eval_bpf(&prog, &SyntheticSeccompData { nr, arch: arch.audit_arch(), arg0: 0 }),
                    SECCOMP_RET_ERRNO_EPERM,
                    "syscall {name} must be denied on {arch:?}"
                );
            }

            // Normal syscalls (read/write/execve) are allowed.
            let safe_nr = match arch {
                LinuxArch::X86_64 => 59,   // execve
                LinuxArch::Aarch64 => 221, // execve
            };
            assert_eq!(eval_bpf(&prog, &SyntheticSeccompData { nr: safe_nr, arch: arch.audit_arch(), arg0: 0 }), SECCOMP_RET_ALLOW);

            // Network disabled: AF_INET and AF_INET6 sockets denied (even with non-zero upper 32 bits); AF_UNIX allowed.
            let sock_nr = arch.socket_syscall();
            assert_eq!(
                eval_bpf(&prog, &SyntheticSeccompData { nr: sock_nr, arch: arch.audit_arch(), arg0: u64::from(LINUX_AF_INET) }),
                SECCOMP_RET_ERRNO_EPERM
            );
            assert_eq!(
                eval_bpf(&prog, &SyntheticSeccompData { nr: sock_nr, arch: arch.audit_arch(), arg0: 0x0000_0001_0000_0000 | u64::from(LINUX_AF_INET) }),
                SECCOMP_RET_ERRNO_EPERM
            );
            assert_eq!(
                eval_bpf(&prog, &SyntheticSeccompData { nr: sock_nr, arch: arch.audit_arch(), arg0: u64::from(LINUX_AF_INET6) }),
                SECCOMP_RET_ERRNO_EPERM
            );
            assert_eq!(eval_bpf(&prog, &SyntheticSeccompData { nr: sock_nr, arch: arch.audit_arch(), arg0: 1 /* AF_UNIX */ }), SECCOMP_RET_ALLOW);

            // Network enabled: AF_INET/AF_INET6 sockets allowed while denied syscalls remain blocked.
            let prog_net = compile_seccomp_bpf(arch, &denied, true, false).expect("compile net bpf");
            assert_eq!(eval_bpf(&prog_net, &SyntheticSeccompData { nr: sock_nr, arch: arch.audit_arch(), arg0: u64::from(LINUX_AF_INET) }), SECCOMP_RET_ALLOW);
            let ptrace_nr = syscall_number(arch, "ptrace").unwrap();
            assert_eq!(eval_bpf(&prog_net, &SyntheticSeccompData { nr: ptrace_nr, arch: arch.audit_arch(), arg0: 0 }), SECCOMP_RET_ERRNO_EPERM);
        }

        // x86_64 x32 ABI bypass attempt (`X32_SYSCALL_BIT | 521`) must be rejected.
        let x86_prog = compile_seccomp_bpf(LinuxArch::X86_64, &denied, true, false).expect("x86 bpf");
        assert_eq!(eval_bpf(&x86_prog, &SyntheticSeccompData { nr: X32_SYSCALL_BIT | 521, arch: AUDIT_ARCH_X86_64, arg0: 0 }), SECCOMP_RET_ERRNO_EPERM);
    }

    #[test]
    fn seccomp_bpf_enforces_no_child_processes_while_permitting_threads_and_execve() {
        let denied = vec!["ptrace".to_owned(), "unshare".to_owned()];
        const CLONE_VM: u64 = 0x0000_0100;
        const CLONE_VFORK: u64 = 0x0000_4000;
        const CLONE_SIGHAND: u64 = 0x0000_0800;
        const SIGCHLD: u64 = 17;

        for arch in [LinuxArch::X86_64, LinuxArch::Aarch64] {
            for allow_network in [false, true] {
                let prog = compile_seccomp_bpf(arch, &denied, allow_network, true).expect("compile no-child bpf");

                // `clone3` returns ENOSYS so glibc pthread_create falls back to `clone(CLONE_THREAD | ...)`.
                assert_eq!(
                    eval_bpf(&prog, &SyntheticSeccompData { nr: arch.clone3_syscall(), arch: arch.audit_arch(), arg0: 0 }),
                    SECCOMP_RET_ERRNO_ENOSYS,
                    "clone3 must return ENOSYS on {arch:?} (allow_network={allow_network})"
                );

                // `clone` without CLONE_THREAD (fork/posix_spawn) returns EPERM.
                assert_eq!(
                    eval_bpf(&prog, &SyntheticSeccompData { nr: arch.clone_syscall(), arch: arch.audit_arch(), arg0: SIGCHLD }),
                    SECCOMP_RET_ERRNO_EPERM
                );
                assert_eq!(
                    eval_bpf(&prog, &SyntheticSeccompData { nr: arch.clone_syscall(), arch: arch.audit_arch(), arg0: CLONE_VM | CLONE_VFORK | SIGCHLD }),
                    SECCOMP_RET_ERRNO_EPERM
                );

                // `clone` with CLONE_THREAD (`std::thread::spawn` for `codemode-stdin`) is allowed.
                assert_eq!(
                    eval_bpf(
                        &prog,
                        &SyntheticSeccompData {
                            nr: arch.clone_syscall(),
                            arch: arch.audit_arch(),
                            arg0: CLONE_VM | CLONE_SIGHAND | u64::from(LINUX_CLONE_THREAD),
                        },
                    ),
                    SECCOMP_RET_ALLOW
                );

                // Initial `execve` after `pre_exec` remains allowed.
                let execve_nr = match arch {
                    LinuxArch::X86_64 => 59,
                    LinuxArch::Aarch64 => 221,
                };
                assert_eq!(eval_bpf(&prog, &SyntheticSeccompData { nr: execve_nr, arch: arch.audit_arch(), arg0: 0 }), SECCOMP_RET_ALLOW);

                // Network rules still evaluate cleanly after `clone` check skips.
                let expected_inet = if allow_network { SECCOMP_RET_ALLOW } else { SECCOMP_RET_ERRNO_EPERM };
                assert_eq!(
                    eval_bpf(&prog, &SyntheticSeccompData { nr: arch.socket_syscall(), arch: arch.audit_arch(), arg0: u64::from(LINUX_AF_INET) }),
                    expected_inet
                );
                assert_eq!(eval_bpf(&prog, &SyntheticSeccompData { nr: arch.socket_syscall(), arch: arch.audit_arch(), arg0: 1 }), SECCOMP_RET_ALLOW);
            }
        }

        // On x86_64, legacy `fork` (57) and `vfork` (58) are denied with EPERM when no_child_processes is true,
        // and allowed when no_child_processes is false.
        let x86_strict = compile_seccomp_bpf(LinuxArch::X86_64, &denied, false, true).expect("x86 strict");
        assert_eq!(eval_bpf(&x86_strict, &SyntheticSeccompData { nr: LINUX_X86_64_SYS_FORK, arch: AUDIT_ARCH_X86_64, arg0: 0 }), SECCOMP_RET_ERRNO_EPERM);
        assert_eq!(eval_bpf(&x86_strict, &SyntheticSeccompData { nr: LINUX_X86_64_SYS_VFORK, arch: AUDIT_ARCH_X86_64, arg0: 0 }), SECCOMP_RET_ERRNO_EPERM);

        let x86_normal = compile_seccomp_bpf(LinuxArch::X86_64, &denied, false, false).expect("x86 normal");
        assert_eq!(eval_bpf(&x86_normal, &SyntheticSeccompData { nr: LINUX_X86_64_SYS_FORK, arch: AUDIT_ARCH_X86_64, arg0: 0 }), SECCOMP_RET_ALLOW);
        assert_eq!(eval_bpf(&x86_normal, &SyntheticSeccompData { nr: LINUX_X86_64_SYS_VFORK, arch: AUDIT_ARCH_X86_64, arg0: 0 }), SECCOMP_RET_ALLOW);
        assert_eq!(
            eval_bpf(&x86_normal, &SyntheticSeccompData { nr: LinuxArch::X86_64.clone3_syscall(), arch: AUDIT_ARCH_X86_64, arg0: 0 }),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            eval_bpf(&x86_normal, &SyntheticSeccompData { nr: LinuxArch::X86_64.clone_syscall(), arch: AUDIT_ARCH_X86_64, arg0: SIGCHLD }),
            SECCOMP_RET_ALLOW
        );
    }

    #[test]
    fn seccomp_bpf_fails_closed_on_unknown_or_unbounded_syscalls() {
        let err = compile_seccomp_bpf(LinuxArch::X86_64, &["nonexistent_syscall".to_owned()], true, false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        let too_many = vec!["ptrace".to_owned(); MAX_SECCOMP_DENIED_SYSCALLS + 1];
        let err_bound = compile_seccomp_bpf(LinuxArch::X86_64, &too_many, true, false).unwrap_err();
        assert_eq!(err_bound.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn landlock_masks_respect_abi_and_file_vs_directory_inodes() {
        let v1 = handled_access_fs(1);
        let v2 = handled_access_fs(2);
        let v3 = handled_access_fs(3);
        assert_eq!(v1 & LANDLOCK_ACCESS_FS_REFER, 0);
        assert_ne!(v2 & LANDLOCK_ACCESS_FS_REFER, 0);
        assert_eq!(v2 & LANDLOCK_ACCESS_FS_TRUNCATE, 0);
        assert_ne!(v3 & LANDLOCK_ACCESS_FS_TRUNCATE, 0);

        assert_eq!(handled_access_net(3, false), 0);
        assert_eq!(handled_access_net(4, false), LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP);
        assert_eq!(handled_access_net(4, true), 0);

        // Non-directory devices (e.g. /dev/null) must never carry directory-only bits or execute bit.
        let dev_null_rw = rule_allowed_access(LinuxLandlockAccess::ReadWrite, false, false, v3);
        assert_eq!(dev_null_rw, LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE);

        // Directory ReadOnly carries READ_DIR and EXECUTE, never WRITE_FILE.
        let dir_ro = rule_allowed_access(LinuxLandlockAccess::ReadOnly, true, false, v3);
        assert_ne!(dir_ro & LANDLOCK_ACCESS_FS_READ_DIR, 0);
        assert_ne!(dir_ro & LANDLOCK_ACCESS_FS_EXECUTE, 0);
        assert_eq!(dir_ro & LANDLOCK_ACCESS_FS_WRITE_FILE, 0);

        // ReadOnlyNoExec strips FS_EXECUTE on both directories and regular files while retaining READ_FILE / READ_DIR.
        let dir_noexec = rule_allowed_access(LinuxLandlockAccess::ReadOnlyNoExec, true, false, v3);
        assert_eq!(dir_noexec, LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR);
        assert_eq!(dir_noexec & LANDLOCK_ACCESS_FS_EXECUTE, 0);
        let file_noexec = rule_allowed_access(LinuxLandlockAccess::ReadOnlyNoExec, false, true, v3);
        assert_eq!(file_noexec, LANDLOCK_ACCESS_FS_READ_FILE);
        assert_eq!(file_noexec & LANDLOCK_ACCESS_FS_EXECUTE, 0);

        // Directory ReadWrite carries full v3 RW + REFER + TRUNCATE.
        let dir_rw = rule_allowed_access(LinuxLandlockAccess::ReadWrite, true, false, v3);
        assert_eq!(dir_rw, v3);
    }

    #[test]
    fn linux_policy_validation_fails_closed_on_malicious_inputs() {
        let base = LinuxProcessSandbox {
            min_landlock_abi: 4,
            no_new_privs: true,
            allow_network: false,
            no_child_processes: false,
            rules: vec![LinuxLandlockRule { path: PathBuf::from("/workspace/project"), access: LinuxLandlockAccess::ReadWrite }],
            denied_syscalls: vec!["ptrace".to_owned()],
        };
        assert!(validate_linux_policy(&base).is_ok());

        // Disabling no_new_privs fails closed.
        let mut bad = base.clone();
        bad.no_new_privs = false;
        assert_eq!(validate_linux_policy(&bad).unwrap_err().kind(), io::ErrorKind::PermissionDenied);

        // Network-restricted policy with ABI < 4 fails closed.
        let mut bad_abi = base.clone();
        bad_abi.min_landlock_abi = 3;
        assert_eq!(validate_linux_policy(&bad_abi).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        // Traversal path fails closed.
        let mut bad_path = base.clone();
        bad_path.rules[0].path = PathBuf::from("/workspace/../etc");
        assert_eq!(validate_linux_policy(&bad_path).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        // Empty rules fail closed.
        let mut empty = base.clone();
        empty.rules.clear();
        assert_eq!(validate_linux_policy(&empty).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        // Exceeding MAX_LANDLOCK_RULES fails closed.
        let mut too_many = base;
        too_many.rules = vec![LinuxLandlockRule { path: PathBuf::from("/tmp/x"), access: LinuxLandlockAccess::ReadOnly }; MAX_LANDLOCK_RULES + 1];
        assert_eq!(validate_linux_policy(&too_many).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn optional_system_read_paths_exclude_workspace_and_null_sinks() {
        assert!(is_optional_system_read_path(Path::new("/lib64")));
        assert!(is_optional_system_read_path(Path::new("/usr/lib")));
        assert!(is_optional_system_read_path(Path::new("/usr/lib64")));
        assert!(is_optional_system_read_path(Path::new("/etc/ld.so.cache")));
        assert!(is_optional_system_read_path(Path::new("/lib64/ld-linux-x86-64.so.2")));
        assert!(is_optional_system_read_path(Path::new("/lib/ld-linux-aarch64.so.1")));
        assert!(is_optional_system_read_path(Path::new("/lib/ld-musl-x86_64.so.1")));
        assert!(is_optional_system_read_path(Path::new("/lib/ld-musl-aarch64.so.1")));
        assert!(is_optional_system_read_path(Path::new("/sbin")));
        assert!(is_optional_system_read_path(Path::new("/usr")));
        assert!(!is_optional_system_read_path(Path::new("/workspace/project")));
        assert!(!is_optional_system_read_path(Path::new("/dev/null")));
        assert!(!is_optional_system_read_path(Path::new("/dev/zero")));
    }

    #[test]
    fn linux_arch_lookup_and_proc_self_guards_fail_closed() {
        assert_eq!(LinuxArch::from_arch_str("x86_64"), Some(LinuxArch::X86_64));
        assert_eq!(LinuxArch::from_arch_str("aarch64"), Some(LinuxArch::Aarch64));
        assert_eq!(LinuxArch::from_arch_str("riscv64"), None);
        assert_eq!(LinuxArch::from_arch_str("x86"), None);

        assert!(is_proc_self_path(Path::new("/proc/self")));
        assert!(is_proc_self_path(Path::new("/proc/self/")));
        assert!(is_proc_self_path(Path::new("/proc/./self")));
        assert!(!is_proc_self_path(Path::new("/proc/self/environ")));
        assert!(!is_proc_self_path(Path::new("/proc/1")));

        for bad_proc in ["/proc/self/environ", "/proc/self/fd", "/proc/thread-self", "/proc/thread-self/status"] {
            let policy = LinuxProcessSandbox {
                min_landlock_abi: 4,
                no_new_privs: true,
                allow_network: false,
                no_child_processes: false,
                rules: vec![LinuxLandlockRule { path: PathBuf::from(bad_proc), access: LinuxLandlockAccess::ReadOnly }],
                denied_syscalls: vec!["ptrace".to_owned()],
            };
            assert_eq!(validate_linux_policy(&policy).unwrap_err().kind(), io::ErrorKind::InvalidInput, "path {bad_proc} must fail closed");
        }
    }
}

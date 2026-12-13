//! OS-native process sandbox enforcement hooks for Linux (Landlock + seccomp-bpf +
//! `PR_SET_NO_NEW_PRIVS`) and Windows (AppContainer + Job Object).
//!
//! Enforcement is strictly fail-closed: requesting a sandbox policy on a mismatched OS, an
//! unsupported architecture or kernel, or with invalid/unbounded parameters fails the spawn
//! before any child process executes.

use std::io;

use easyhub_core_api::domain::process::ProcessSandbox;
#[cfg(windows)]
use easyhub_core_api::domain::process::WindowsJobLimitsSpec;

#[cfg(any(target_os = "linux", test))]
pub(crate) mod linux;
#[cfg(any(windows, test))]
pub(crate) mod windows;

/// Prepared, validated OS confinement ready to attach to a child process launch.
pub(crate) enum PreparedSandbox {
    None,
    #[cfg(target_os = "linux")]
    Linux(linux::PreparedLinuxSandbox),
    #[cfg(windows)]
    Windows(windows::PreparedWindowsSandbox),
}

impl PreparedSandbox {
    /// Validates and prepares OS-native confinement for `policy` on the current host platform.
    /// Fails closed whenever a restricted policy cannot be enforced on this host.
    pub(crate) fn prepare(policy: Option<&ProcessSandbox>, no_child_processes: bool) -> io::Result<Self> {
        match policy {
            None => {
                #[cfg(target_os = "linux")]
                if no_child_processes {
                    return linux::PreparedLinuxSandbox::prepare_no_child_processes().map(Self::Linux);
                }
                let _ = no_child_processes;
                Ok(Self::None)
            }
            Some(ProcessSandbox::LinuxLandlockSeccomp(linux_policy)) => {
                #[cfg(target_os = "linux")]
                {
                    linux::PreparedLinuxSandbox::prepare(linux_policy, no_child_processes).map(Self::Linux)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = (linux_policy, no_child_processes);
                    Err(io::Error::new(io::ErrorKind::PermissionDenied, "Linux Landlock/seccomp sandbox cannot be enforced on this host OS"))
                }
            }
            Some(ProcessSandbox::WindowsAppContainerJob(windows_policy)) => {
                let _ = no_child_processes;
                #[cfg(windows)]
                {
                    windows::PreparedWindowsSandbox::prepare(windows_policy).map(Self::Windows)
                }
                #[cfg(not(windows))]
                {
                    let _ = windows_policy;
                    Err(io::Error::new(io::ErrorKind::PermissionDenied, "Windows AppContainer/Job sandbox cannot be enforced on this host OS"))
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn clone_linux_exec(&self) -> io::Result<Option<linux::PreExecLinuxSandbox>> {
        match self {
            Self::None => Ok(None),
            Self::Linux(prepared) => prepared.clone_for_exec().map(Some),
        }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    pub(crate) fn ensure_unconfined_on_non_linux(&self) -> io::Result<()> {
        match self {
            Self::None => Ok(()),
        }
    }

    #[cfg(windows)]
    pub(crate) fn windows_job_limits(&self) -> Option<&WindowsJobLimitsSpec> {
        match self {
            Self::None => None,
            Self::Windows(prepared) => Some(prepared.job_limits()),
        }
    }

    #[cfg(windows)]
    pub(crate) fn windows_security_capabilities(&self) -> Option<&windows_sys::Win32::Security::SECURITY_CAPABILITIES> {
        match self {
            Self::None => None,
            Self::Windows(prepared) => Some(prepared.security_capabilities()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use easyhub_core_api::domain::process::LinuxLandlockAccess;
    use easyhub_core_api::domain::process::LinuxLandlockRule;
    use easyhub_core_api::domain::process::LinuxProcessSandbox;
    use easyhub_core_api::domain::process::ProcessSandbox;
    use easyhub_core_api::domain::process::WindowsJobLimitsSpec;
    use easyhub_core_api::domain::process::WindowsProcessSandbox;

    use super::PreparedSandbox;

    #[test]
    fn unconfined_request_prepares_as_none() {
        let prepared = PreparedSandbox::prepare(None, false).expect("unconfined");
        assert!(matches!(prepared, PreparedSandbox::None));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn linux_sandbox_fails_closed_on_non_linux_host() {
        let policy = ProcessSandbox::LinuxLandlockSeccomp(LinuxProcessSandbox {
            min_landlock_abi: 4,
            no_new_privs: true,
            allow_network: false,
            no_child_processes: false,
            rules: vec![LinuxLandlockRule { path: PathBuf::from("/tmp/ws"), access: LinuxLandlockAccess::ReadWrite }],
            denied_syscalls: vec!["ptrace".to_owned()],
        });
        let err = PreparedSandbox::prepare(Some(&policy), false).err().expect("must fail closed");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[cfg(not(windows))]
    #[test]
    fn windows_sandbox_fails_closed_on_non_windows_host() {
        let policy = ProcessSandbox::WindowsAppContainerJob(WindowsProcessSandbox {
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
        });
        let err = PreparedSandbox::prepare(Some(&policy), false).err().expect("must fail closed");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }
}

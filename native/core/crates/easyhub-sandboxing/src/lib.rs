//! Sandbox policy and the policy→transform step.
//!
//! Default policy remains [`SandboxPolicy::Unrestricted`] for backward compatibility.
//! Restricted policies ([`SandboxPolicy::WorkspaceOnly`] and [`SandboxPolicy::ReadOnly`])
//! enforce lexical workspace containment in [`SandboxPolicy::try_resolve_in_workspace`] and
//! fail-closed OS-native confinement in [`SandboxManager::try_transform`]:
//! - macOS: Seatbelt (`/usr/bin/sandbox-exec`) SBPL profile generation and command wrapping;
//! - Linux: Landlock + seccomp-bpf + `PR_SET_NO_NEW_PRIVS` policy enforced by `easyhub-spawn`;
//! - Windows: AppContainer + Job Object policy enforced by `easyhub-spawn`.

pub mod linux;
pub mod seatbelt;
pub mod windows;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

/// What a tool or spawned command may touch.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum SandboxPolicy {
    /// No OS confinement or workspace boundary (backward-compatible default).
    #[default]
    Unrestricted,
    /// Reads allowed across system + workspace; writes confined to `workspace_root` and `writable_roots`.
    WorkspaceOnly { workspace_root: PathBuf, writable_roots: Vec<PathBuf>, allow_network: bool },
    /// Read-only confinement: writes denied everywhere (except null sinks).
    ReadOnly { workspace_root: PathBuf, allow_network: bool },
    /// Zero filesystem/network access confinement for isolated compute workers (e.g. `codemode` JS VM):
    /// only the worker executable itself and OS dynamic-loader libraries may be read; zero workspace FS,
    /// zero writes, zero network, and zero child-process spawning.
    ZeroAccess { executable: PathBuf },
}

/// Fail-closed error returned when a restricted sandbox policy cannot be satisfied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SandboxError {
    InvalidWorkspaceRoot { reason: String },
    PathEscapesWorkspace { path: PathBuf, root: PathBuf },
    UnsupportedPlatform { requested: &'static str, host: &'static str },
    SeatbeltUnavailable { path: PathBuf },
    InvalidProfilePath { path: PathBuf, reason: &'static str },
    PolicyBuildFailed { reason: String },
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkspaceRoot { reason } => write!(f, "invalid sandbox workspace root: {reason}"),
            Self::PathEscapesWorkspace { path, root } => {
                write!(f, "path {} escapes sandbox workspace root {}", path.display(), root.display())
            }
            Self::UnsupportedPlatform { requested, host } => {
                write!(f, "OS sandbox backend {requested} cannot be enforced on host platform {host}")
            }
            Self::SeatbeltUnavailable { path } => {
                write!(f, "macOS Seatbelt executable not found at {}", path.display())
            }
            Self::InvalidProfilePath { path, reason } => {
                write!(f, "invalid sandbox profile path {}: {reason}", path.display())
            }
            Self::PolicyBuildFailed { reason } => write!(f, "failed to construct sandbox policy: {reason}"),
        }
    }
}

impl std::error::Error for SandboxError {}

impl SandboxPolicy {
    /// Constructs a `WorkspaceOnly` policy with network disabled by default.
    pub fn workspace_only(workspace_root: impl Into<PathBuf>) -> Self {
        Self::WorkspaceOnly { workspace_root: workspace_root.into(), writable_roots: Vec::new(), allow_network: false }
    }

    /// Constructs a `ReadOnly` policy with network disabled by default.
    pub fn read_only(workspace_root: impl Into<PathBuf>) -> Self {
        Self::ReadOnly { workspace_root: workspace_root.into(), allow_network: false }
    }

    /// Constructs a `ZeroAccess` policy (FS/Net 0-permission) permitting only `executable` to load.
    pub fn zero_access(executable: impl Into<PathBuf>) -> Self {
        Self::ZeroAccess { executable: executable.into() }
    }

    /// Whether this policy requires OS confinement.
    pub fn is_restricted(&self) -> bool {
        match self {
            Self::Unrestricted => false,
            Self::WorkspaceOnly { .. } | Self::ReadOnly { .. } | Self::ZeroAccess { .. } => true,
        }
    }

    /// The path a tool argument names, resolved against the call's working
    /// directory: an absolute `path` stands on its own, a relative one is
    /// joined to `cwd`; `.` and `..` components are removed lexically (no
    /// filesystem access, symlinks are not followed).
    pub fn resolve_in_workspace(&self, cwd: &Path, path: &Path) -> PathBuf {
        match self {
            Self::Unrestricted | Self::WorkspaceOnly { .. } | Self::ReadOnly { .. } | Self::ZeroAccess { .. } => normalize(&cwd.join(path)),
        }
    }

    /// Resolves `path` against `cwd` and enforces workspace containment for restricted policies
    /// (failing closed when a normalized path escapes `workspace_root` or declared writable roots).
    pub fn try_resolve_in_workspace(&self, cwd: &Path, path: &Path) -> Result<PathBuf, SandboxError> {
        let resolved = normalize(&cwd.join(path));
        match self {
            Self::Unrestricted => Ok(resolved),
            Self::WorkspaceOnly { workspace_root, writable_roots, .. } => {
                let norm_root = validated_scope_root(workspace_root)?;
                if resolved.starts_with(&norm_root) {
                    return Ok(resolved);
                }
                for root in writable_roots {
                    let norm_extra = validated_scope_root(root)?;
                    if resolved.starts_with(&norm_extra) {
                        return Ok(resolved);
                    }
                }
                Err(SandboxError::PathEscapesWorkspace { path: resolved, root: norm_root })
            }
            Self::ReadOnly { workspace_root, .. } => {
                let norm_root = validated_scope_root(workspace_root)?;
                if resolved.starts_with(&norm_root) { Ok(resolved) } else { Err(SandboxError::PathEscapesWorkspace { path: resolved, root: norm_root }) }
            }
            Self::ZeroAccess { .. } => Err(SandboxError::PolicyBuildFailed { reason: "zero-access sandbox forbids all filesystem paths".to_owned() }),
        }
    }
}

fn validated_scope_root(root: &Path) -> Result<PathBuf, SandboxError> {
    if root.as_os_str().is_empty() {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "workspace root must not be empty".to_owned() });
    }
    if !root.is_absolute() {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: format!("workspace root must be absolute: {}", root.display()) });
    }
    Ok(normalize(root))
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // `..` at a root stays at the root; a relative path keeps its leading `..`.
                match out.components().next_back() {
                    Some(Component::Normal(_)) => {
                        out.pop();
                    }
                    Some(Component::RootDir | Component::Prefix(_)) => {}
                    _ => out.push(".."),
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// How a spawned command is confined by the operating system.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SandboxType {
    None,
    MacOsSeatbelt,
    LinuxLandlockSeccomp,
    WindowsAppContainerJob,
}

/// Host platform selector for deterministic testing and fail-closed enforcement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostPlatform {
    MacOs,
    Linux,
    Windows,
    Other,
}

impl HostPlatform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Other
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::Other => "other",
        }
    }
}

/// Platform-specific compiled confinement artifact attached to an [`ExecRequest`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum OsSandboxPolicy {
    MacOsSeatbelt(seatbelt::SeatbeltProfile),
    LinuxLandlockSeccomp(linux::LinuxSandboxPolicy),
    WindowsAppContainerJob(windows::WindowsSandboxPolicy),
}

/// A command as a tool describes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CommandSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
}

/// A command ready to spawn, with the confinement chosen for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ExecRequest {
    pub command: CommandSpec,
    pub sandbox: SandboxType,
    pub os_policy: Option<OsSandboxPolicy>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SandboxManager;

impl SandboxManager {
    pub fn select_initial(&self, policy: &SandboxPolicy) -> SandboxType {
        self.select_for_platform(policy, HostPlatform::current())
    }

    pub fn select_for_platform(&self, policy: &SandboxPolicy, platform: HostPlatform) -> SandboxType {
        match policy {
            SandboxPolicy::Unrestricted => SandboxType::None,
            SandboxPolicy::WorkspaceOnly { .. } | SandboxPolicy::ReadOnly { .. } | SandboxPolicy::ZeroAccess { .. } => match platform {
                HostPlatform::MacOs => SandboxType::MacOsSeatbelt,
                HostPlatform::Linux => SandboxType::LinuxLandlockSeccomp,
                HostPlatform::Windows => SandboxType::WindowsAppContainerJob,
                HostPlatform::Other => SandboxType::None,
            },
        }
    }

    /// Backward-compatible transform for [`SandboxPolicy::Unrestricted`].
    /// Callers enforcing restricted policies must use [`Self::try_transform`] to handle fail-closed errors.
    pub fn transform(&self, command: CommandSpec, policy: &SandboxPolicy) -> ExecRequest {
        match self.try_transform(command.clone(), policy) {
            Ok(request) => request,
            Err(error) => panic!("SandboxManager::transform failed closed on restricted policy: {error}"),
        }
    }

    /// Fail-closed policy→command transformation on the current host OS.
    pub fn try_transform(&self, command: CommandSpec, policy: &SandboxPolicy) -> Result<ExecRequest, SandboxError> {
        self.try_transform_for_platform(command, policy, HostPlatform::current())
    }

    /// Fail-closed policy→command transformation for an explicit `platform` (enabling cross-OS unit tests).
    pub fn try_transform_for_platform(&self, command: CommandSpec, policy: &SandboxPolicy, platform: HostPlatform) -> Result<ExecRequest, SandboxError> {
        match policy {
            SandboxPolicy::Unrestricted => Ok(ExecRequest { sandbox: SandboxType::None, command, os_policy: None }),
            SandboxPolicy::WorkspaceOnly { workspace_root, writable_roots, allow_network } => match platform {
                HostPlatform::MacOs => {
                    let profile = seatbelt::build_workspace_only_profile(workspace_root, writable_roots, *allow_network)?;
                    let wrapped = seatbelt::wrap_command(command, &profile);
                    Ok(ExecRequest { sandbox: SandboxType::MacOsSeatbelt, command: wrapped, os_policy: Some(OsSandboxPolicy::MacOsSeatbelt(profile)) })
                }
                HostPlatform::Linux => {
                    let built = linux::build_workspace_only_policy(workspace_root, writable_roots, *allow_network)?;
                    Ok(ExecRequest { sandbox: SandboxType::LinuxLandlockSeccomp, command, os_policy: Some(OsSandboxPolicy::LinuxLandlockSeccomp(built)) })
                }
                HostPlatform::Windows => {
                    let built = windows::build_workspace_only_policy(workspace_root, writable_roots, *allow_network)?;
                    Ok(ExecRequest { sandbox: SandboxType::WindowsAppContainerJob, command, os_policy: Some(OsSandboxPolicy::WindowsAppContainerJob(built)) })
                }
                HostPlatform::Other => Err(SandboxError::UnsupportedPlatform { requested: "os-native-sandbox", host: platform.as_str() }),
            },
            SandboxPolicy::ReadOnly { workspace_root, allow_network } => match platform {
                HostPlatform::MacOs => {
                    let profile = seatbelt::build_read_only_profile(workspace_root, *allow_network)?;
                    let wrapped = seatbelt::wrap_command(command, &profile);
                    Ok(ExecRequest { sandbox: SandboxType::MacOsSeatbelt, command: wrapped, os_policy: Some(OsSandboxPolicy::MacOsSeatbelt(profile)) })
                }
                HostPlatform::Linux => {
                    let built = linux::build_read_only_policy(workspace_root, *allow_network)?;
                    Ok(ExecRequest { sandbox: SandboxType::LinuxLandlockSeccomp, command, os_policy: Some(OsSandboxPolicy::LinuxLandlockSeccomp(built)) })
                }
                HostPlatform::Windows => {
                    let built = windows::build_read_only_policy(workspace_root, *allow_network)?;
                    Ok(ExecRequest { sandbox: SandboxType::WindowsAppContainerJob, command, os_policy: Some(OsSandboxPolicy::WindowsAppContainerJob(built)) })
                }
                HostPlatform::Other => Err(SandboxError::UnsupportedPlatform { requested: "os-native-sandbox", host: platform.as_str() }),
            },
            SandboxPolicy::ZeroAccess { executable } => match platform {
                HostPlatform::MacOs => {
                    let profile = seatbelt::build_zero_access_profile(executable)?;
                    let wrapped = seatbelt::wrap_command(command, &profile);
                    Ok(ExecRequest { sandbox: SandboxType::MacOsSeatbelt, command: wrapped, os_policy: Some(OsSandboxPolicy::MacOsSeatbelt(profile)) })
                }
                HostPlatform::Linux => {
                    let built = linux::build_zero_access_policy(executable)?;
                    Ok(ExecRequest { sandbox: SandboxType::LinuxLandlockSeccomp, command, os_policy: Some(OsSandboxPolicy::LinuxLandlockSeccomp(built)) })
                }
                HostPlatform::Windows => {
                    let built = windows::build_zero_access_policy(executable)?;
                    Ok(ExecRequest { sandbox: SandboxType::WindowsAppContainerJob, command, os_policy: Some(OsSandboxPolicy::WindowsAppContainerJob(built)) })
                }
                HostPlatform::Other => Err(SandboxError::UnsupportedPlatform { requested: "os-native-sandbox", host: platform.as_str() }),
            },
        }
    }

    /// Builds the platform's OS policy descriptor without requiring host enforcement (used by policy
    /// planners and cross-platform tests to inspect Seatbelt, Landlock/seccomp, and AppContainer specs).
    pub fn build_os_policy(&self, policy: &SandboxPolicy, platform: HostPlatform) -> Result<Option<OsSandboxPolicy>, SandboxError> {
        match policy {
            SandboxPolicy::Unrestricted => Ok(None),
            SandboxPolicy::WorkspaceOnly { workspace_root, writable_roots, allow_network } => match platform {
                HostPlatform::MacOs => {
                    Ok(Some(OsSandboxPolicy::MacOsSeatbelt(seatbelt::build_workspace_only_profile(workspace_root, writable_roots, *allow_network)?)))
                }
                HostPlatform::Linux => {
                    Ok(Some(OsSandboxPolicy::LinuxLandlockSeccomp(linux::build_workspace_only_policy(workspace_root, writable_roots, *allow_network)?)))
                }
                HostPlatform::Windows => {
                    Ok(Some(OsSandboxPolicy::WindowsAppContainerJob(windows::build_workspace_only_policy(workspace_root, writable_roots, *allow_network)?)))
                }
                HostPlatform::Other => Err(SandboxError::UnsupportedPlatform { requested: "os-native-sandbox", host: platform.as_str() }),
            },
            SandboxPolicy::ReadOnly { workspace_root, allow_network } => match platform {
                HostPlatform::MacOs => Ok(Some(OsSandboxPolicy::MacOsSeatbelt(seatbelt::build_read_only_profile(workspace_root, *allow_network)?))),
                HostPlatform::Linux => Ok(Some(OsSandboxPolicy::LinuxLandlockSeccomp(linux::build_read_only_policy(workspace_root, *allow_network)?))),
                HostPlatform::Windows => Ok(Some(OsSandboxPolicy::WindowsAppContainerJob(windows::build_read_only_policy(workspace_root, *allow_network)?))),
                HostPlatform::Other => Err(SandboxError::UnsupportedPlatform { requested: "os-native-sandbox", host: platform.as_str() }),
            },
            SandboxPolicy::ZeroAccess { executable } => match platform {
                HostPlatform::MacOs => Ok(Some(OsSandboxPolicy::MacOsSeatbelt(seatbelt::build_zero_access_profile(executable)?))),
                HostPlatform::Linux => Ok(Some(OsSandboxPolicy::LinuxLandlockSeccomp(linux::build_zero_access_policy(executable)?))),
                HostPlatform::Windows => Ok(Some(OsSandboxPolicy::WindowsAppContainerJob(windows::build_zero_access_policy(executable)?))),
                HostPlatform::Other => Err(SandboxError::UnsupportedPlatform { requested: "os-native-sandbox", host: platform.as_str() }),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_join_the_cwd_and_lose_dot_components() {
        let policy = SandboxPolicy::Unrestricted;
        let cwd = Path::new("base").join("work");
        let got = policy.resolve_in_workspace(&cwd, Path::new("./a/../b/c.txt"));
        assert_eq!(got, Path::new("base").join("work").join("b").join("c.txt"));
    }

    #[test]
    fn parent_components_may_leave_the_cwd_because_there_is_no_boundary() {
        let policy = SandboxPolicy::Unrestricted;
        let cwd = Path::new("base").join("work");
        let got = policy.resolve_in_workspace(&cwd, Path::new("../../other/x"));
        assert_eq!(got, Path::new("other").join("x"));
        let above = policy.resolve_in_workspace(&cwd, Path::new("../../../x"));
        assert_eq!(above, Path::new("..").join("x"));
    }

    #[cfg(windows)]
    #[test]
    fn absolute_paths_stand_on_their_own_and_stop_at_the_root() {
        let policy = SandboxPolicy::Unrestricted;
        let cwd = Path::new(r"C:\work");
        assert_eq!(policy.resolve_in_workspace(cwd, Path::new(r"D:\x\..\y")), PathBuf::from(r"D:\y"));
        assert_eq!(policy.resolve_in_workspace(cwd, Path::new(r"C:\..\..\y")), PathBuf::from(r"C:\y"));
    }

    #[cfg(unix)]
    #[test]
    fn absolute_paths_stand_on_their_own_and_stop_at_the_root() {
        let policy = SandboxPolicy::Unrestricted;
        let cwd = Path::new("/work");
        assert_eq!(policy.resolve_in_workspace(cwd, Path::new("/x/../y")), PathBuf::from("/y"));
        assert_eq!(policy.resolve_in_workspace(cwd, Path::new("/../../y")), PathBuf::from("/y"));
    }

    #[test]
    fn unrestricted_policy_leaves_the_command_unconfined() {
        let manager = SandboxManager;
        let spec = CommandSpec { program: "tool".into(), args: vec!["--flag".into()], cwd: PathBuf::from("work"), env: BTreeMap::new() };
        let request = manager.transform(spec.clone(), &SandboxPolicy::Unrestricted);
        assert_eq!(request.sandbox, SandboxType::None);
        assert_eq!(request.command, spec);
    }

    #[test]
    fn restricted_policies_reject_workspace_escapes() {
        let ws = if cfg!(windows) { PathBuf::from(r"C:\tmp\ws") } else { PathBuf::from("/tmp/ws") };
        let policy = SandboxPolicy::workspace_only(&ws);
        assert_eq!(policy.try_resolve_in_workspace(&ws, Path::new("src/main.rs")).unwrap(), ws.join("src").join("main.rs"));
        let escaped = policy.try_resolve_in_workspace(&ws, Path::new("../secret")).unwrap_err();
        assert!(matches!(escaped, SandboxError::PathEscapesWorkspace { .. }));

        let ro = SandboxPolicy::read_only(&ws);
        let outside = if cfg!(windows) { Path::new(r"C:\Windows\System32") } else { Path::new("/etc/passwd") };
        assert!(ro.try_resolve_in_workspace(&ws, outside).is_err());
    }

    #[test]
    fn macos_seatbelt_wraps_workspace_and_readonly_commands() {
        let manager = SandboxManager;
        let spec = CommandSpec { program: "/bin/echo".into(), args: vec!["hi".into()], cwd: PathBuf::from("/tmp/ws"), env: BTreeMap::new() };
        let ws_policy = SandboxPolicy::WorkspaceOnly {
            workspace_root: PathBuf::from("/tmp/ws"),
            writable_roots: vec![PathBuf::from("/tmp/scratch")],
            allow_network: false,
        };
        let req = manager.try_transform_for_platform(spec.clone(), &ws_policy, HostPlatform::MacOs).expect("seatbelt wrap");
        assert_eq!(req.sandbox, SandboxType::MacOsSeatbelt);
        assert_eq!(req.command.program, OsString::from(seatbelt::SEATBELT_EXECUTABLE));
        assert_eq!(req.command.args[0], OsString::from("-p"));
        let sbpl = req.command.args[1].to_string_lossy();
        assert!(sbpl.contains("(deny default)"));
        assert!(sbpl.contains("(allow file-write* (subpath \"/tmp/ws\"))"));
        assert!(sbpl.contains("(allow file-write* (subpath \"/tmp/scratch\"))"));
        assert!(sbpl.contains("(deny network*)"));
        assert_eq!(req.command.args[2], OsString::from("--"));
        assert_eq!(req.command.args[3], OsString::from("/bin/echo"));
        assert_eq!(req.command.args[4], OsString::from("hi"));

        let ro_policy = SandboxPolicy::read_only("/tmp/ws");
        let ro_req = manager.try_transform_for_platform(spec, &ro_policy, HostPlatform::MacOs).expect("seatbelt readonly");
        let ro_sbpl = ro_req.command.args[1].to_string_lossy();
        assert!(!ro_sbpl.contains("(allow file-write* (subpath \"/tmp/ws\"))"));
        assert!(ro_sbpl.contains("(allow file-read* (subpath \"/tmp/ws\"))"));
        assert!(ro_sbpl.contains("(deny network*)"));
    }

    #[test]
    fn seatbelt_rejects_malicious_profile_paths() {
        assert!(seatbelt::escape_sbpl_path(Path::new("relative/path")).is_err());
        assert!(seatbelt::escape_sbpl_path(Path::new("/tmp/bad\npath")).is_err());
        assert!(seatbelt::escape_sbpl_path(Path::new("/tmp/bad\0path")).is_err());
        assert!(seatbelt::escape_sbpl_path(Path::new("/tmp/ws/../escape")).is_err());
        let quoted = seatbelt::escape_sbpl_path(Path::new("/tmp/dir\"quote\\slash")).expect("escaped");
        assert_eq!(quoted, r#"/tmp/dir\"quote\\slash"#);

        // Empty or relative workspace roots must never pass try_resolve_in_workspace.
        assert!(matches!(
            SandboxPolicy::workspace_only("").try_resolve_in_workspace(Path::new("/"), Path::new("/etc/passwd")),
            Err(SandboxError::InvalidWorkspaceRoot { .. })
        ));
        assert!(matches!(
            SandboxPolicy::read_only("relative/ws").try_resolve_in_workspace(Path::new("/"), Path::new("/etc/passwd")),
            Err(SandboxError::InvalidWorkspaceRoot { .. })
        ));

        // Root filesystem paths must be rejected for WorkspaceOnly on every OS.
        let manager = SandboxManager;
        assert!(matches!(manager.build_os_policy(&SandboxPolicy::workspace_only("/"), HostPlatform::MacOs), Err(SandboxError::InvalidWorkspaceRoot { .. })));
        assert!(matches!(manager.build_os_policy(&SandboxPolicy::workspace_only("/"), HostPlatform::Linux), Err(SandboxError::InvalidWorkspaceRoot { .. })));
        assert!(matches!(
            manager.build_os_policy(&SandboxPolicy::workspace_only(r"C:\"), HostPlatform::Windows),
            Err(SandboxError::InvalidWorkspaceRoot { .. })
        ));
        assert!(manager.build_os_policy(&SandboxPolicy::workspace_only("/tmp/ws/.."), HostPlatform::Linux).is_err());
        assert!(manager.build_os_policy(&SandboxPolicy::workspace_only(r"C:\ws\.."), HostPlatform::Windows).is_err());

        // macOS SBPL must emit /private/var and /private/tmp aliases for both exact and nested paths.
        let var_policy = SandboxPolicy::workspace_only("/var/folders/demo/ws");
        let Some(OsSandboxPolicy::MacOsSeatbelt(profile)) = manager.build_os_policy(&var_policy, HostPlatform::MacOs).expect("var profile") else {
            panic!("expected seatbelt profile");
        };
        assert!(profile.sbpl.contains("(allow file-read* (subpath \"/private/var/folders/demo/ws\"))"));
        assert!(profile.sbpl.contains("(allow file-write* (subpath \"/private/var/folders/demo/ws\"))"));

        let exact_tmp = SandboxPolicy::workspace_only("/tmp");
        let Some(OsSandboxPolicy::MacOsSeatbelt(tmp_profile)) = manager.build_os_policy(&exact_tmp, HostPlatform::MacOs).expect("tmp profile") else {
            panic!("expected seatbelt profile");
        };
        assert!(tmp_profile.sbpl.contains("(allow file-write* (subpath \"/tmp\"))"));
        assert!(tmp_profile.sbpl.contains("(allow file-write* (subpath \"/private/tmp\"))"));

        let exact_var = SandboxPolicy::workspace_only("/var");
        let Some(OsSandboxPolicy::MacOsSeatbelt(var_exact_profile)) = manager.build_os_policy(&exact_var, HostPlatform::MacOs).expect("exact var profile")
        else {
            panic!("expected seatbelt profile");
        };
        assert!(var_exact_profile.sbpl.contains("(allow file-write* (subpath \"/var\"))"));
        assert!(var_exact_profile.sbpl.contains("(allow file-write* (subpath \"/private/var\"))"));

        // Windows root normalization rejects dot segments (`C:\.`, `C:/./`) and rejects POSIX paths even on Unix hosts.
        assert!(matches!(
            manager.build_os_policy(&SandboxPolicy::workspace_only(r"C:\."), HostPlatform::Windows),
            Err(SandboxError::InvalidWorkspaceRoot { .. })
        ));
        assert!(matches!(
            manager.build_os_policy(&SandboxPolicy::workspace_only("C:/./."), HostPlatform::Windows),
            Err(SandboxError::InvalidWorkspaceRoot { .. })
        ));
        assert!(matches!(
            manager.build_os_policy(&SandboxPolicy::workspace_only("/tmp/ws"), HostPlatform::Windows),
            Err(SandboxError::InvalidProfilePath { .. })
        ));
    }

    #[test]
    fn linux_and_windows_policy_builders_validate_and_fail_closed_when_unenforced() {
        let manager = SandboxManager;
        let ws_policy = SandboxPolicy::workspace_only("/workspace/project");
        let linux_built = manager.build_os_policy(&ws_policy, HostPlatform::Linux).expect("linux policy");
        let Some(OsSandboxPolicy::LinuxLandlockSeccomp(lp)) = linux_built else { panic!("expected linux policy") };
        assert!(lp.no_new_privs);
        assert!(!lp.allow_network);
        assert_eq!(lp.min_landlock_abi, 4);
        assert!(lp.denied_syscalls.contains(&"ptrace"));
        assert!(lp.rules.iter().any(|r| r.path == Path::new("/workspace/project") && r.access == linux::LandlockAccess::ReadWrite));

        let win_policy = SandboxPolicy::workspace_only(r"C:\workspace\project");
        let win_built = manager.build_os_policy(&win_policy, HostPlatform::Windows).expect("windows policy");
        let Some(OsSandboxPolicy::WindowsAppContainerJob(wp)) = win_built else { panic!("expected windows policy") };
        assert!(wp.job_limits.kill_on_job_close);
        assert!(wp.job_limits.disallow_breakaway);
        assert!(!wp.allow_network_capability);
        assert_eq!(wp.writable_roots, vec![PathBuf::from(r"C:\workspace\project")]);

        // Windows builder rejects NTFS ADS colons and ReadOnly drive roots (preventing recursive C:\ ACL mutation).
        let ads_policy = SandboxPolicy::workspace_only(r"C:\workspace\evil:stream");
        assert!(manager.build_os_policy(&ads_policy, HostPlatform::Windows).is_err());
        assert!(matches!(manager.build_os_policy(&SandboxPolicy::read_only(r"C:\"), HostPlatform::Windows), Err(SandboxError::InvalidWorkspaceRoot { .. })));

        // Distinct Windows workspaces receive distinct deterministic AppContainer profile names to prevent cross-workspace ACL reuse.
        let win_other = manager.build_os_policy(&SandboxPolicy::workspace_only(r"C:\workspace\other"), HostPlatform::Windows).expect("other windows policy");
        let Some(OsSandboxPolicy::WindowsAppContainerJob(wp_other)) = win_other else { panic!("expected windows policy") };
        assert!(wp.profile_name.starts_with("easyhub.sandbox.ws."));
        assert!(wp.profile_name.len() <= 64);
        assert_ne!(wp.profile_name, wp_other.profile_name);
        let win_case =
            manager.build_os_policy(&SandboxPolicy::workspace_only("c:/workspace/project/"), HostPlatform::Windows).expect("case-folded windows policy");
        let Some(OsSandboxPolicy::WindowsAppContainerJob(wp_case)) = win_case else { panic!("expected windows policy") };
        assert_eq!(wp.profile_name, wp_case.profile_name);

        // Linux and Windows transforms attach native launcher policies; unsupported platforms still fail closed.
        let spec = CommandSpec { program: "sh".into(), args: vec![], cwd: PathBuf::from("/workspace/project"), env: BTreeMap::new() };
        let linux_req = manager.try_transform_for_platform(spec.clone(), &ws_policy, HostPlatform::Linux).expect("linux transform");
        assert_eq!(linux_req.sandbox, SandboxType::LinuxLandlockSeccomp);
        assert_eq!(linux_req.command, spec);
        assert!(
            matches!(linux_req.os_policy, Some(OsSandboxPolicy::LinuxLandlockSeccomp(ref p)) if p.rules.iter().any(|r| r.path == Path::new("/dev/null") && r.access == linux::LandlockAccess::ReadWrite))
        );

        let linux_ro =
            manager.try_transform_for_platform(spec.clone(), &SandboxPolicy::read_only("/workspace/project"), HostPlatform::Linux).expect("linux ro");
        assert_eq!(linux_ro.sandbox, SandboxType::LinuxLandlockSeccomp);
        assert!(matches!(
            linux_ro.os_policy,
            Some(OsSandboxPolicy::LinuxLandlockSeccomp(ref p)) if p.rules.iter().any(|r| r.path == Path::new("/workspace/project") && r.access == linux::LandlockAccess::ReadOnly)
        ));

        let win_spec = CommandSpec { program: "cmd.exe".into(), args: vec![], cwd: PathBuf::from(r"C:\workspace\project"), env: BTreeMap::new() };
        let win_req = manager.try_transform_for_platform(win_spec.clone(), &win_policy, HostPlatform::Windows).expect("windows transform");
        assert_eq!(win_req.sandbox, SandboxType::WindowsAppContainerJob);
        assert_eq!(win_req.command, win_spec);
        assert!(matches!(win_req.os_policy, Some(OsSandboxPolicy::WindowsAppContainerJob(_))));

        let win_ro =
            manager.try_transform_for_platform(win_spec, &SandboxPolicy::read_only(r"C:\workspace\project"), HostPlatform::Windows).expect("windows ro");
        assert_eq!(win_ro.sandbox, SandboxType::WindowsAppContainerJob);
        assert!(matches!(
            win_ro.os_policy,
            Some(OsSandboxPolicy::WindowsAppContainerJob(ref p)) if p.writable_roots.is_empty() && p.read_only_roots == vec![PathBuf::from(r"C:\workspace\project")]
        ));

        assert!(matches!(manager.try_transform_for_platform(spec, &ws_policy, HostPlatform::Other), Err(SandboxError::UnsupportedPlatform { .. })));
    }

    #[test]
    fn zero_access_policy_enforces_no_fs_no_net_no_fork_across_platforms() {
        let manager = SandboxManager;
        let mac_policy = SandboxPolicy::zero_access("/usr/local/bin/easyhubd");
        assert!(mac_policy.is_restricted());
        assert!(mac_policy.try_resolve_in_workspace(Path::new("/tmp"), Path::new("a.txt")).is_err());

        let Some(OsSandboxPolicy::MacOsSeatbelt(sb)) = manager.build_os_policy(&mac_policy, HostPlatform::MacOs).expect("macos zero-access") else {
            panic!("expected seatbelt profile");
        };
        assert!(!sb.allow_network);
        assert!(sb.writable_roots.is_empty());
        assert!(sb.sbpl.contains("(deny default)"));
        assert!(sb.sbpl.contains("(deny network*)"));
        assert!(!sb.sbpl.contains("(allow process-fork)"));
        assert!(!sb.sbpl.contains("(allow process-exec)\n"));
        assert!(sb.sbpl.contains("(allow process-exec (literal \"/usr/local/bin/easyhubd\"))"));
        assert!(!sb.sbpl.contains("(subpath \"/tmp\")"));
        assert!(sb.sbpl.contains("(allow file-read* (literal \"/usr/local/bin/easyhubd\"))"));

        let Some(OsSandboxPolicy::LinuxLandlockSeccomp(lp)) = manager.build_os_policy(&mac_policy, HostPlatform::Linux).expect("linux zero-access") else {
            panic!("expected linux policy");
        };
        assert!(!lp.allow_network);
        assert!(lp.no_child_processes);
        assert_eq!(lp.min_landlock_abi, 4);
        assert!(lp.no_new_privs);
        assert!(!lp.rules.iter().any(|r| r.path == Path::new("/etc")));
        assert!(lp.rules.iter().any(|r| r.path == Path::new("/lib") && r.access == linux::LandlockAccess::ReadOnlyNoExec));
        assert!(lp.rules.iter().any(|r| r.path == Path::new("/usr/lib") && r.access == linux::LandlockAccess::ReadOnlyNoExec));
        assert!(lp.rules.iter().any(|r| r.path == Path::new("/etc/ld.so.cache") && r.access == linux::LandlockAccess::ReadOnlyNoExec));
        assert!(lp.rules.iter().any(|r| r.path == Path::new("/proc/self") && r.access == linux::LandlockAccess::ReadOnlyNoExec));
        assert!(lp.rules.iter().any(|r| r.path == Path::new("/usr/local/bin/easyhubd") && r.access == linux::LandlockAccess::ReadOnly));
        for interp in linux::LINUX_ZERO_ACCESS_INTERPRETER_PATHS {
            assert!(
                lp.rules.iter().any(|r| r.path == Path::new(interp) && r.access == linux::LandlockAccess::ReadOnly),
                "dynamic linker {interp} must receive FS_EXECUTE so binfmt_elf::open_exec succeeds"
            );
        }
        assert_eq!(
            lp.rules.iter().filter(|r| r.access == linux::LandlockAccess::ReadOnly).count(),
            1 + linux::LINUX_ZERO_ACCESS_INTERPRETER_PATHS.len(),
            "only the worker executable and standard ELF PT_INTERP dynamic linkers may receive FS_EXECUTE under ZeroAccess"
        );

        let win_policy = SandboxPolicy::zero_access(r"C:\Program Files\EasyHub\easyhubd.exe");
        let Some(OsSandboxPolicy::WindowsAppContainerJob(wp)) = manager.build_os_policy(&win_policy, HostPlatform::Windows).expect("windows zero-access")
        else {
            panic!("expected windows policy");
        };
        assert!(!wp.allow_network_capability);
        assert!(wp.writable_roots.is_empty());
        assert_eq!(wp.read_only_roots, vec![PathBuf::from(r"C:\Program Files\EasyHub\easyhubd.exe")]);
        assert_eq!(wp.job_limits.active_process_limit, 1);
        assert!(wp.job_limits.kill_on_job_close);
        assert!(wp.job_limits.disallow_breakaway);
        assert!(wp.profile_name.starts_with("easyhub.sandbox.za."));
        assert!(wp.profile_name.len() <= 64);

        // Root paths are rejected fail-closed on every platform.
        assert!(manager.build_os_policy(&SandboxPolicy::zero_access("/"), HostPlatform::MacOs).is_err());
        assert!(manager.build_os_policy(&SandboxPolicy::zero_access("/"), HostPlatform::Linux).is_err());
        assert!(manager.build_os_policy(&SandboxPolicy::zero_access(r"C:\"), HostPlatform::Windows).is_err());
    }
}

//! Windows AppContainer + Job Object policy builder.
//!
//! Models Windows native confinement via AppContainer capability SIDs, explicit NTFS
//! path grants (read-only vs read-write), and Job Object resource/process-tree limits
//! (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, disallow breakaway, process/memory caps).

use std::path::Path;
use std::path::PathBuf;

use crate::SandboxError;

// WHY: Bound explicit ACL grants applied to an AppContainer profile.
pub const MAX_WINDOWS_ACL_ROOTS: usize = 64;

// WHY: Default conservative process ceiling inside a sandboxed Windows Job Object.
pub const DEFAULT_ACTIVE_PROCESS_LIMIT: u32 = 64;

// WHY: Default 2 GiB commit cap per sandboxed Windows Job Object to prevent memory exhaustion.
pub const DEFAULT_JOB_MEMORY_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Windows Job Object enforcement limits attached to sandboxed child processes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WindowsJobLimits {
    pub kill_on_job_close: bool,
    pub disallow_breakaway: bool,
    pub active_process_limit: u32,
    pub memory_limit_bytes: u64,
}

impl Default for WindowsJobLimits {
    fn default() -> Self {
        Self {
            kill_on_job_close: true,
            disallow_breakaway: true,
            active_process_limit: DEFAULT_ACTIVE_PROCESS_LIMIT,
            memory_limit_bytes: DEFAULT_JOB_MEMORY_LIMIT_BYTES,
        }
    }
}

/// Complete Windows AppContainer + Job Object sandbox policy descriptor.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WindowsSandboxPolicy {
    pub profile_name: String,
    pub allow_network_capability: bool,
    pub read_only_roots: Vec<PathBuf>,
    pub writable_roots: Vec<PathBuf>,
    pub job_limits: WindowsJobLimits,
}

fn validate_windows_path(path: &Path) -> Result<PathBuf, SandboxError> {
    let text = path.to_str().ok_or_else(|| SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Windows sandbox path is not valid UTF-8" })?;
    if text.is_empty() || text.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Windows sandbox path contains NUL or control characters" });
    }
    if text.split(['\\', '/']).any(|seg| seg == "..") {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Windows sandbox paths must not contain parent traversal (..)" });
    }
    // Reject NTFS alternate data stream colons beyond an optional leading drive letter (`C:\...`).
    let after_drive = text.get(2..).filter(|_| text.as_bytes().get(1) == Some(&b':') && text.as_bytes()[0].is_ascii_alphabetic()).unwrap_or(text);
    if after_drive.contains(':') {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Windows sandbox path contains disallowed colon (NTFS ADS)" });
    }
    let looks_absolute = path.is_absolute()
        || (text.len() >= 3 && text.as_bytes()[0].is_ascii_alphabetic() && text.as_bytes()[1] == b':' && matches!(text.as_bytes()[2], b'\\' | b'/'));
    if !looks_absolute {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "Windows sandbox paths must be absolute" });
    }
    Ok(path.to_path_buf())
}

fn is_windows_root(path: &Path) -> bool {
    let Some(text) = path.to_str() else { return false };
    let trimmed = text.trim_end_matches(['\\', '/']);
    trimmed.is_empty() || (trimmed.len() == 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.as_bytes()[1] == b':')
}

/// Builds a Windows AppContainer + Job Object policy for `WorkspaceOnly` confinement.
pub fn build_workspace_only_policy(workspace_root: &Path, extra_writable_roots: &[PathBuf], allow_network: bool) -> Result<WindowsSandboxPolicy, SandboxError> {
    let ws = validate_windows_path(workspace_root)?;
    if is_windows_root(&ws) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable Windows workspace root must not be a drive or filesystem root".to_owned() });
    }
    let mut writable = Vec::with_capacity(1 + extra_writable_roots.len());
    writable.push(ws);
    for root in extra_writable_roots {
        let valid = validate_windows_path(root)?;
        if is_windows_root(&valid) {
            return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable Windows root must not be a drive or filesystem root".to_owned() });
        }
        if !writable.contains(&valid) {
            writable.push(valid);
        }
    }
    if writable.len() > MAX_WINDOWS_ACL_ROOTS {
        return Err(SandboxError::PolicyBuildFailed { reason: format!("writable_roots count {} exceeds limit {MAX_WINDOWS_ACL_ROOTS}", writable.len()) });
    }
    Ok(WindowsSandboxPolicy {
        profile_name: "easyhub.sandbox.workspace".to_owned(),
        allow_network_capability: allow_network,
        read_only_roots: Vec::new(),
        writable_roots: writable,
        job_limits: WindowsJobLimits::default(),
    })
}

/// Builds a Windows AppContainer + Job Object policy for `ReadOnly` confinement.
pub fn build_read_only_policy(workspace_root: &Path, allow_network: bool) -> Result<WindowsSandboxPolicy, SandboxError> {
    let ws = validate_windows_path(workspace_root)?;
    Ok(WindowsSandboxPolicy {
        profile_name: "easyhub.sandbox.readonly".to_owned(),
        allow_network_capability: allow_network,
        read_only_roots: vec![ws],
        writable_roots: Vec::new(),
        job_limits: WindowsJobLimits::default(),
    })
}

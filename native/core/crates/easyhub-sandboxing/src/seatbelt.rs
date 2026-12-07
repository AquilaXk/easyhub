//! macOS Seatbelt (`sandbox-exec`) SBPL profile builder and command wrapper.
//!
//! Generates fail-closed `(version 1) (deny default)` profiles that confine file writes
//! to explicit workspace/writable roots (or deny writes altogether in read-only mode)
//! while allowing normal process execution and system library reads.

use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;

use crate::CommandSpec;
use crate::SandboxError;

// WHY: macOS ships Seatbelt's CLI wrapper at a fixed system path; never resolve it via PATH.
pub const SEATBELT_EXECUTABLE: &str = "/usr/bin/sandbox-exec";

// WHY: Prevent unbounded SBPL profile construction from untrusted writable-root lists.
pub const MAX_WRITABLE_ROOTS: usize = 64;

/// System paths required for spawned POSIX binaries and dynamic loaders to start on macOS.
const SYSTEM_READ_SUBPATHS: &[&str] = &[
    "/bin",
    "/sbin",
    "/usr",
    "/System",
    "/Library",
    "/Applications",
    "/opt/homebrew",
    "/private/etc",
    "/private/var/db",
    "/private/var/run",
    "/private/var/select",
    "/dev",
    "/etc",
    "/var",
    "/tmp",
    "/private/tmp",
];

/// Validated macOS Seatbelt profile ready to pass to `/usr/bin/sandbox-exec -p`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SeatbeltProfile {
    pub sbpl: String,
    pub allow_network: bool,
    pub writable_roots: Vec<PathBuf>,
}

/// Validates and escapes a filesystem path for inclusion inside an SBPL double-quoted string.
/// Rejects NUL bytes, ASCII control characters, and non-absolute paths (fail-closed).
pub fn escape_sbpl_path(path: &Path) -> Result<String, SandboxError> {
    if !path.is_absolute() {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile paths must be absolute" });
    }
    let text = path.to_str().ok_or_else(|| SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile path is not valid UTF-8" })?;
    if text.is_empty() {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile path is empty" });
    }
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\0' || ch.is_control() {
            return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile path contains NUL or control characters" });
        }
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    Ok(escaped)
}

/// Builds a macOS SBPL profile for `WorkspaceOnly` confinement.
pub fn build_workspace_only_profile(workspace_root: &Path, extra_writable_roots: &[PathBuf], allow_network: bool) -> Result<SeatbeltProfile, SandboxError> {
    if extra_writable_roots.len() > MAX_WRITABLE_ROOTS {
        return Err(SandboxError::PolicyBuildFailed {
            reason: format!("writable_roots count {} exceeds limit {MAX_WRITABLE_ROOTS}", extra_writable_roots.len()),
        });
    }
    let mut writable = Vec::with_capacity(1 + extra_writable_roots.len());
    writable.push(workspace_root.to_path_buf());
    for root in extra_writable_roots {
        if !writable.contains(root) {
            writable.push(root.clone());
        }
    }
    let sbpl = render_sbpl(workspace_root, &writable, allow_network)?;
    Ok(SeatbeltProfile { sbpl, allow_network, writable_roots: writable })
}

/// Builds a macOS SBPL profile for `ReadOnly` confinement (writes restricted to `/dev/null` and `/dev/zero`).
pub fn build_read_only_profile(workspace_root: &Path, allow_network: bool) -> Result<SeatbeltProfile, SandboxError> {
    let sbpl = render_sbpl(workspace_root, &[], allow_network)?;
    Ok(SeatbeltProfile { sbpl, allow_network, writable_roots: Vec::new() })
}

fn render_sbpl(workspace_root: &Path, writable_roots: &[PathBuf], allow_network: bool) -> Result<String, SandboxError> {
    let ws_escaped = escape_sbpl_path(workspace_root)?;
    let mut lines = vec![
        "(version 1)".to_owned(),
        "(deny default)".to_owned(),
        "(allow process-exec)".to_owned(),
        "(allow process-fork)".to_owned(),
        "(allow process-info* (target self))".to_owned(),
        "(allow signal (target self))".to_owned(),
        "(allow sysctl-read)".to_owned(),
        "(allow mach-lookup)".to_owned(),
        "(allow ipc-posix-shm-read-data)".to_owned(),
        "(allow file-map-executable)".to_owned(),
        "(allow file-read-metadata)".to_owned(),
        "(allow file-read* (literal \"/\"))".to_owned(),
        format!("(allow file-read* (subpath \"{ws_escaped}\"))"),
    ];
    for sys in SYSTEM_READ_SUBPATHS {
        lines.push(format!("(allow file-read* (subpath \"{sys}\"))"));
    }
    // Always allow writes to null sinks so standard shell redirections (`>/dev/null`) keep working.
    lines.push("(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\"))".to_owned());
    for root in writable_roots {
        let escaped = escape_sbpl_path(root)?;
        lines.push(format!("(allow file-write* (subpath \"{escaped}\"))"));
        // Also ensure macOS `/var` -> `/private/var` and `/tmp` -> `/private/tmp` aliases are covered when canonicalized or symlinked.
        if let Some(rest) = escaped.strip_prefix("/var/") {
            lines.push(format!("(allow file-write* (subpath \"/private/var/{rest}\"))"));
        } else if let Some(rest) = escaped.strip_prefix("/private/var/") {
            lines.push(format!("(allow file-write* (subpath \"/var/{rest}\"))"));
        } else if let Some(rest) = escaped.strip_prefix("/tmp/") {
            lines.push(format!("(allow file-write* (subpath \"/private/tmp/{rest}\"))"));
        } else if let Some(rest) = escaped.strip_prefix("/private/tmp/") {
            lines.push(format!("(allow file-write* (subpath \"/tmp/{rest}\"))"));
        }
    }
    if allow_network {
        lines.push("(allow network*)".to_owned());
    } else {
        lines.push("(deny network*)".to_owned());
    }
    Ok(lines.join("\n"))
}

/// Wraps `command` so it executes under `/usr/bin/sandbox-exec -p <profile> -- <program> <args...>`.
pub fn wrap_command(command: CommandSpec, profile: &SeatbeltProfile) -> CommandSpec {
    let mut args = Vec::with_capacity(command.args.len() + 4);
    args.push(OsString::from("-p"));
    args.push(OsString::from(&profile.sbpl));
    args.push(OsString::from("--"));
    args.push(command.program);
    args.extend(command.args);
    CommandSpec { program: OsString::from(SEATBELT_EXECUTABLE), args, cwd: command.cwd, env: command.env }
}

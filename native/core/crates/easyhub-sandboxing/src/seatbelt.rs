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

// WHY: Minimal dyld/system library paths required for a zero-access worker binary to load on macOS without exposing workspace, home, `/tmp`, or `/etc`.
const ZERO_ACCESS_SYSTEM_READ_SUBPATHS: &[&str] = &["/usr/lib", "/System/Library", "/Library/Apple", "/private/var/db/dyld"];

/// Validated macOS Seatbelt profile ready to pass to `/usr/bin/sandbox-exec -p`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SeatbeltProfile {
    pub sbpl: String,
    pub allow_network: bool,
    pub writable_roots: Vec<PathBuf>,
}

/// Validates and escapes a filesystem path for inclusion inside an SBPL double-quoted string.
/// Rejects NUL bytes, ASCII control characters, parent-directory traversal (`..`), and non-absolute paths (fail-closed).
pub fn escape_sbpl_path(path: &Path) -> Result<String, SandboxError> {
    let text = path.to_str().ok_or_else(|| SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile path is not valid UTF-8" })?;
    if text.is_empty() {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile path is empty" });
    }
    if !text.starts_with('/') {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile paths must be absolute" });
    }
    if text.split('/').any(|seg| seg == "..") {
        return Err(SandboxError::InvalidProfilePath { path: path.to_path_buf(), reason: "sandbox profile paths must not contain parent traversal (..)" });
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

fn is_filesystem_root(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.starts_with('/') && text.split('/').all(|seg| seg.is_empty() || seg == "."))
}

/// Builds a macOS SBPL profile for `WorkspaceOnly` confinement.
pub fn build_workspace_only_profile(workspace_root: &Path, extra_writable_roots: &[PathBuf], allow_network: bool) -> Result<SeatbeltProfile, SandboxError> {
    if extra_writable_roots.len() > MAX_WRITABLE_ROOTS {
        return Err(SandboxError::PolicyBuildFailed {
            reason: format!("writable_roots count {} exceeds limit {MAX_WRITABLE_ROOTS}", extra_writable_roots.len()),
        });
    }
    if is_filesystem_root(workspace_root) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable workspace root must not be filesystem root '/'".to_owned() });
    }
    let mut writable = Vec::with_capacity(1 + extra_writable_roots.len());
    writable.push(workspace_root.to_path_buf());
    for root in extra_writable_roots {
        if is_filesystem_root(root) {
            return Err(SandboxError::InvalidWorkspaceRoot { reason: "writable_roots entry must not be filesystem root '/'".to_owned() });
        }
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

/// Builds a macOS SBPL profile for `ZeroAccess` confinement: zero user/workspace FS access,
/// zero file writes (except null sinks), zero network, and zero child-process spawning (`process-fork` denied).
pub fn build_zero_access_profile(executable: &Path) -> Result<SeatbeltProfile, SandboxError> {
    if is_filesystem_root(executable) {
        return Err(SandboxError::InvalidWorkspaceRoot { reason: "zero-access executable path must not be filesystem root '/'".to_owned() });
    }
    let exe_escaped = escape_sbpl_path(executable)?;
    let mut lines = vec![
        "(version 1)".to_owned(),
        "(deny default)".to_owned(),
        "(allow process-info* (target self))".to_owned(),
        "(allow signal (target self))".to_owned(),
        "(allow sysctl-read)".to_owned(),
        "(allow file-map-executable)".to_owned(),
        "(allow file-read-metadata)".to_owned(),
        "(allow file-read* (literal \"/\"))".to_owned(),
    ];
    push_literal_with_macos_aliases(&mut lines, "process-exec", &exe_escaped);
    push_literal_with_macos_aliases(&mut lines, "file-read*", &exe_escaped);
    for sys in ZERO_ACCESS_SYSTEM_READ_SUBPATHS {
        lines.push(format!("(allow file-read* (subpath \"{sys}\"))"));
    }
    lines.push("(allow file-read* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/urandom\") (literal \"/dev/random\"))".to_owned());
    lines.push("(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\"))".to_owned());
    lines.push("(deny network*)".to_owned());
    Ok(SeatbeltProfile { sbpl: lines.join("\n"), allow_network: false, writable_roots: Vec::new() })
}

fn push_literal_with_macos_aliases(lines: &mut Vec<String>, operation: &str, escaped: &str) {
    lines.push(format!("(allow {operation} (literal \"{escaped}\"))"));
    if let Some(rest) = escaped.strip_prefix("/var/") {
        lines.push(format!("(allow {operation} (literal \"/private/var/{rest}\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/private/var/") {
        lines.push(format!("(allow {operation} (literal \"/var/{rest}\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/tmp/") {
        lines.push(format!("(allow {operation} (literal \"/private/tmp/{rest}\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/private/tmp/") {
        lines.push(format!("(allow {operation} (literal \"/tmp/{rest}\"))"));
    }
}

fn push_subpath_with_macos_aliases(lines: &mut Vec<String>, operation: &str, escaped: &str) {
    lines.push(format!("(allow {operation} (subpath \"{escaped}\"))"));
    // Cover macOS `/var` <-> `/private/var` and `/tmp` <-> `/private/tmp` symlinks so Seatbelt
    // matches canonical kernel paths even when callers pass un-canonicalized `/var`, `/var/folders/...`, `/tmp`, or `/tmp/...`.
    if escaped == "/var" {
        lines.push(format!("(allow {operation} (subpath \"/private/var\"))"));
    } else if escaped == "/private/var" {
        lines.push(format!("(allow {operation} (subpath \"/var\"))"));
    } else if escaped == "/tmp" {
        lines.push(format!("(allow {operation} (subpath \"/private/tmp\"))"));
    } else if escaped == "/private/tmp" {
        lines.push(format!("(allow {operation} (subpath \"/tmp\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/var/") {
        lines.push(format!("(allow {operation} (subpath \"/private/var/{rest}\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/private/var/") {
        lines.push(format!("(allow {operation} (subpath \"/var/{rest}\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/tmp/") {
        lines.push(format!("(allow {operation} (subpath \"/private/tmp/{rest}\"))"));
    } else if let Some(rest) = escaped.strip_prefix("/private/tmp/") {
        lines.push(format!("(allow {operation} (subpath \"/tmp/{rest}\"))"));
    }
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
    ];
    push_subpath_with_macos_aliases(&mut lines, "file-read*", &ws_escaped);
    for sys in SYSTEM_READ_SUBPATHS {
        lines.push(format!("(allow file-read* (subpath \"{sys}\"))"));
    }
    // Always allow writes to null sinks so standard shell redirections (`>/dev/null`) keep working.
    lines.push("(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\"))".to_owned());
    for root in writable_roots {
        let escaped = escape_sbpl_path(root)?;
        if escaped != ws_escaped {
            push_subpath_with_macos_aliases(&mut lines, "file-read*", &escaped);
        }
        push_subpath_with_macos_aliases(&mut lines, "file-write*", &escaped);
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

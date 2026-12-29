//! Cross-platform pure logic for Windows command resolution (`PATHEXT`), `.cmd`/`.bat` launching
//! via system `cmd.exe`, and exact argument validation rejecting unpassable control characters.
//!
//! Compiled on all targets so unit tests verify every edge case on macOS/Linux CI as well as Windows.
#![cfg(any(windows, test))]

use std::io;
use std::path::Path;
use std::path::PathBuf;

/// Default Windows `PATHEXT` order when the environment variable is unset or empty.
pub(crate) const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";

/// Parses `PATHEXT` into normalized lowercase extensions with a leading dot (e.g. `[".com", ".exe", ".bat", ".cmd"]`).
pub(crate) fn parse_pathext(pathext: Option<&str>) -> Vec<String> {
    let raw = pathext.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_PATHEXT);
    let mut out = Vec::new();
    for entry in raw.split(';') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = if trimmed.starts_with('.') { trimmed.to_ascii_lowercase() } else { format!(".{}", trimmed.to_ascii_lowercase()) };
        if normalized.len() > 1 && !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        return parse_pathext(Some(DEFAULT_PATHEXT));
    }
    out
}

/// Whether `path` names a Windows batch script (`.cmd` or `.bat`, case-insensitive).
pub(crate) fn is_batch_script(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

/// Whether `program` ends with one of the configured `PATHEXT` extensions (case-insensitive).
fn ends_with_pathext(program: &str, exts: &[String]) -> bool {
    let lower = program.to_ascii_lowercase();
    exts.iter().any(|ext| lower.ends_with(ext))
}

/// Resolves a Windows program name or path using `PATHEXT`.
///
/// - When `program` contains a path separator (`/` or `\`), checks `PATHEXT` candidates before an
///   extensionless sibling so `node_modules/.bin/foo` prefers `foo.cmd`/`foo.exe` over a POSIX shim.
/// - When `program` is a bare command name, searches `search_dirs` in order, checking every
///   `PATHEXT` extension before ever accepting an exact match, and never selecting an extensionless
///   sibling over `.exe`/`.cmd`/`.bat`.
pub(crate) fn resolve_windows_program(
    program: &str,
    pathext: Option<&str>,
    search_dirs: &[PathBuf],
    file_exists: impl Fn(&Path) -> bool,
) -> io::Result<PathBuf> {
    if program.is_empty() || program.ends_with(['/', '\\']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "program path has no file name"));
    }
    let exts = parse_pathext(pathext);
    let has_known_ext = ends_with_pathext(program, &exts);

    if program.contains(['/', '\\']) {
        if has_known_ext {
            return Ok(PathBuf::from(program));
        }
        for ext in &exts {
            let candidate = PathBuf::from(format!("{program}{ext}"));
            if file_exists(&candidate) {
                return Ok(candidate);
            }
        }
        // Only fall back to the exact given path if it already has an explicit extension (e.g. `.foo`)
        // or exists as given when no PATHEXT sibling was found.
        let direct = PathBuf::from(program);
        if file_exists(&direct) {
            return Ok(direct);
        }
        return Ok(direct);
    }

    for dir in search_dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if has_known_ext {
            let candidate = dir.join(program);
            if file_exists(&candidate) {
                return Ok(candidate);
            }
            continue;
        }
        // Always try PATHEXT extensions first so an extensionless POSIX shim never wins over `.exe`/`.cmd`/`.bat`.
        for ext in &exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if file_exists(&candidate) {
                return Ok(candidate);
            }
        }
        // Allow an explicit non-PATHEXT extension (e.g. `tool.custom`) only after all PATHEXT candidates miss;
        // never select a bare extensionless file on Windows.
        let has_explicit_ext = program.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty());
        if has_explicit_ext {
            let candidate = dir.join(program);
            if file_exists(&candidate) {
                return Ok(candidate);
            }
        }
    }

    Err(io::Error::new(io::ErrorKind::NotFound, format!("program not found: {program}")))
}

/// Validates an argument before passing it through `cmd.exe /d /s /c` to a `.cmd`/`.bat` script.
/// Rejects NUL, CR, LF, and C0 control characters (other than tab) that `cmd.exe` cannot pass safely.
pub(crate) fn validate_batch_arg(arg: &str) -> io::Result<()> {
    for ch in arg.chars() {
        if ch == '\0' || ch == '\r' || ch == '\n' || ((ch as u32) < 0x20 && ch != '\t') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("batch argument contains unpassable control character U+{:04X}", ch as u32)));
        }
    }
    Ok(())
}

/// Escapes one validated argument for `cmd.exe /d /s /c` invocation of a `.cmd`/`.bat` script.
pub(crate) fn quote_batch_arg(arg: &str) -> io::Result<String> {
    validate_batch_arg(arg)?;
    // Apply MSVCRT double-quote rules first, then caret-escape cmd.exe metacharacters when needed.
    let mut quoted = String::with_capacity(arg.len() + 4);
    let needs_quotes = arg.is_empty() || arg.contains([' ', '\t', '"', '&', '|', '<', '>', '(', ')', '^', '%', '!', ';', ',', '=']);
    if !needs_quotes {
        return Ok(arg.to_owned());
    }
    quoted.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            '%' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                // Break `%VAR%` expansion inside cmd.exe by quoting each `%` outside quotes with `^%` -> `"^%"`?
                // Inside double quotes cmd.exe still expands `%VAR%`; closing quotes, caret-escaping `%`, and reopening prevents expansion.
                quoted.push_str("\"^%\"");
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    Ok(quoted)
}

/// Builds the `(application, command_line)` pair to launch a `.cmd`/`.bat` file through the system
/// `cmd.exe` at an absolute path, rejecting unpassable control characters or newlines.
pub(crate) fn build_batch_launch(system_cmd_exe: &Path, batch_path: &Path, args: &[String]) -> io::Result<(PathBuf, String)> {
    let cmd_str = system_cmd_exe.to_string_lossy();
    let batch_str = batch_path.to_string_lossy();
    validate_batch_arg(&cmd_str)?;
    validate_batch_arg(&batch_str)?;
    if !is_windows_abs(&cmd_str) && !system_cmd_exe.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "system cmd.exe path must be absolute"));
    }
    if !is_windows_abs(&batch_str) && !batch_path.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "batch script path must be absolute"));
    }
    let mut inner = format!("\"{batch_str}\"");
    for arg in args {
        inner.push(' ');
        inner.push_str(&quote_batch_arg(arg)?);
    }
    let command_line = format!("\"{cmd_str}\" /d /s /c \"{inner}\"");
    Ok((system_cmd_exe.to_path_buf(), command_line))
}

fn is_windows_abs(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
        || (bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/'))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn fake_fs(files: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<String> = files.iter().map(|p| p.replace('\\', "/").to_ascii_lowercase()).collect();
        move |path: &Path| set.contains(&path.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
    }

    #[test]
    fn pathext_never_selects_extensionless_sibling_over_cmd_or_exe() {
        let dir = PathBuf::from("C:/repo/node_modules/.bin");
        let fs = fake_fs(&["C:/repo/node_modules/.bin/eslint", "C:/repo/node_modules/.bin/eslint.cmd"]);
        let resolved = resolve_windows_program("eslint", Some(".COM;.EXE;.BAT;.CMD"), std::slice::from_ref(&dir), &fs).unwrap();
        assert_eq!(resolved, dir.join("eslint.cmd"));

        // Explicit relative/absolute path without extension also prefers `.cmd`/`.exe` over extensionless shim.
        let explicit = resolve_windows_program("C:/repo/node_modules/.bin/eslint", Some(".EXE;.CMD"), &[], &fs).unwrap();
        assert_eq!(explicit, PathBuf::from("C:/repo/node_modules/.bin/eslint.cmd"));

        // Bare command with ONLY an extensionless file must not match on Windows.
        let only_shim = fake_fs(&["C:/repo/node_modules/.bin/onlyshim"]);
        let err = resolve_windows_program("onlyshim", Some(".EXE;.CMD"), std::slice::from_ref(&dir), &only_shim).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn pathext_respects_order_and_handles_dotted_bare_names() {
        let dir = PathBuf::from("C:/tools");
        let fs = fake_fs(&["C:/tools/python3.12.exe", "C:/tools/tool.bat", "C:/tools/tool.cmd", "C:/tools/tool.exe"]);
        assert_eq!(resolve_windows_program("python3.12", None, std::slice::from_ref(&dir), &fs).unwrap(), dir.join("python3.12.exe"));
        assert_eq!(resolve_windows_program("tool", Some(".CMD;.EXE;.BAT"), std::slice::from_ref(&dir), &fs).unwrap(), dir.join("tool.cmd"));
        assert_eq!(resolve_windows_program("tool", Some(".EXE;.CMD"), std::slice::from_ref(&dir), &fs).unwrap(), dir.join("tool.exe"));
    }

    #[test]
    fn batch_launch_uses_absolute_system_cmd_and_rejects_control_chars_and_newlines() {
        let cmd = Path::new("C:\\Windows\\System32\\cmd.exe");
        let script = Path::new("C:\\Users\\dev\\bin\\my-tool.cmd");
        let (app, line) = build_batch_launch(cmd, script, &["--flag".into(), "hello world".into(), "a&b".into()]).unwrap();
        assert_eq!(app, cmd);
        assert!(line.starts_with("\"C:\\Windows\\System32\\cmd.exe\" /d /s /c \"\"C:\\Users\\dev\\bin\\my-tool.cmd\""));
        assert!(line.contains("--flag"));
        assert!(line.contains("\"hello world\""));
        assert!(line.contains("\"a&b\""));

        // Reject newlines, carriage returns, NUL, and C0 control chars.
        for bad in ["ok\necho pwned", "ok\recho pwned", "ok\0arg", "bad\x1bseq", "bad\x07bell"] {
            let err = build_batch_launch(cmd, script, &[bad.to_owned()]).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "must reject {bad:?}");
        }

        // Reject non-absolute cmd.exe or batch path.
        assert_eq!(build_batch_launch(Path::new("cmd.exe"), script, &[]).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(build_batch_launch(cmd, Path::new("tool.cmd"), &[]).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        assert!(is_batch_script(script));
        assert!(is_batch_script(Path::new("C:\\tools\\build.BAT")));
        assert!(!is_batch_script(cmd));
    }

    #[test]
    fn batch_arg_escapes_percent_env_expansion() {
        let escaped = quote_batch_arg("%PATH%").unwrap();
        assert!(!escaped.contains("%PATH%"), "must break cmd.exe %VAR% expansion: {escaped}");
    }
}

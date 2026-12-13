//! Target argument parsing, path normalization, coordinate resolution, and guarded path helpers for `read`.

use std::path::Path;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::fs::{FsError, FsErrorKind, ReadRange};
use easyhub_core_api::domain::tool::{ToolContext, ToolError};
use easyhub_protocol::JsonValue;

use super::super::common::{
    Access, FollowCache, URL_AS_PATH, admit, admit_with_cache, display_path, fs_failure_worded, fwd, guarded, has_glob_magic, invalid, resolve_path,
    url_as_path,
};
use super::super::read_batch::BEntry;
use super::super::read_legacy;
use super::super::read_paths;
use super::{GUARD_DEFAULT_LIMIT, MAX_WINDOW, PUBLIC_BATCH_LIMIT};

/// The public arguments, normalized the way `normalizePublicReadTargets` does: every window is
/// explicit, with a 0-based offset.
pub(super) struct Public {
    pub(super) single: bool,
    pub(super) entries: Vec<BEntry>,
    /// Distinct files past the per-call cap, named to the caller.
    pub(super) skipped: Vec<String>,
}

const WINDOW_RANGE_TEXT: &str = "offset must be an integer >= 1 and limit an integer from 1 to 100000";

/// A JSON number that is an integer (JS `Number.isInteger`).
pub(super) fn as_int(v: &JsonValue) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15).map(|f| f as i64))
}

/// `windowValue`/`limitValue`: the value, or the fallback when it is absent (or, for a limit, 0).
/// `None` is a value that is not an integer.
fn window_value(v: Option<&JsonValue>, fallback: i64, zero_is_unset: bool) -> Option<i64> {
    match v {
        None => Some(fallback),
        Some(v) => as_int(v).map(|n| if zero_is_unset && n == 0 { fallback } else { n }),
    }
}

fn valid_window(offset: Option<i64>, limit: Option<i64>) -> Option<(u64, u64)> {
    match (offset, limit) {
        (Some(o), Some(l)) if o >= 1 && (1..=MAX_WINDOW).contains(&l) => Some(((o - 1) as u64, l as u64)),
        _ => None,
    }
}

fn bad_read(field: &str, reason: &str, text: String) -> ToolError {
    invalid(field, reason, format!("Error: {text}"))
}

fn parse_target(args: &JsonValue, index: usize, target: &JsonValue, (default_offset, default_limit): (i64, i64)) -> Result<BEntry, ToolError> {
    let shape = || bad_read("file_path", "target", format!("read target {} must be a path string or {{file_path, offset?, limit?, tail?, pages?}}", index + 1));
    let (path, offset, limit, tail, entry_pages) = match target {
        JsonValue::String(s) => (s.as_str(), None, None, None, None),
        JsonValue::Object(o) => {
            if o.keys().any(|k| !matches!(k.as_str(), "file_path" | "offset" | "limit" | "tail" | "pages")) {
                return Err(shape());
            }
            match o.get("file_path").and_then(JsonValue::as_str) {
                Some(p) => (p, o.get("offset"), o.get("limit"), o.get("tail"), o.get("pages").filter(|v| !v.is_null())),
                None => return Err(shape()),
            }
        }
        _ => return Err(shape()),
    };
    if path.is_empty() {
        return Err(shape());
    }
    let pages = entry_pages.or_else(|| args.get("pages")).cloned();
    if let Some(tail) = tail.or_else(|| args.get("tail")) {
        if offset.or_else(|| args.get("offset")).is_some() {
            return Err(bad_read(
                "offset",
                "tail",
                format!("read target {} tail cannot be combined with offset (tail is counted from the end of the file)", index + 1),
            ));
        }
        let Some(n) = as_int(tail).filter(|n| (1..=MAX_WINDOW).contains(n)) else {
            return Err(bad_read("tail", "range", format!("read target {} tail must be an integer from 1 to {MAX_WINDOW}", index + 1)));
        };
        return Ok(BEntry { path: path.to_owned(), offset: Some(0.0), limit: Some(n as f64), tail: Some(n as u64), pages, ..BEntry::default() });
    }
    let explicit_offset = offset.or_else(|| args.get("offset")).is_some();
    let explicit_limit = limit.or_else(|| args.get("limit")).is_some_and(|v| as_int(v) != Some(0));
    let injected = !explicit_offset && !explicit_limit;
    let offset = window_value(offset, default_offset, false);
    let limit = window_value(limit, default_limit, true);
    let Some((offset, limit)) = valid_window(offset, limit) else {
        return Err(bad_read("offset", "range", format!("read target {} {WINDOW_RANGE_TEXT}", index + 1)));
    };
    Ok(BEntry {
        path: path.to_owned(),
        offset: Some(offset as f64),
        limit: Some(limit as f64),
        injected,
        explicit_offset,
        explicit_limit,
        pages,
        ..BEntry::default()
    })
}

fn cap_distinct_files(entries: &mut Vec<BEntry>, cwd: &AbsPath) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut skipped_keys: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for e in entries.iter() {
        let k = canonical_path_key(cwd, &e.path);
        if kept.contains(&k) {
            continue;
        }
        if kept.len() < PUBLIC_BATCH_LIMIT {
            kept.push(k);
        } else if !skipped_keys.contains(&k) {
            skipped_keys.push(k);
            skipped.push(e.path.clone());
        }
    }
    entries.retain(|e| kept.contains(&canonical_path_key(cwd, &e.path)));
    skipped
}

pub(super) fn parse_public(args: &JsonValue, cwd: &AbsPath) -> Result<Public, ToolError> {
    let Some(raw) = args.get("file_path") else {
        return Err(invalid("file_path", "required", "Error: read requires \"path\" (or alias file_path)."));
    };
    if args.get("path").is_some() {
        return Err(bad_read("path", "both", "read accepts file_path or legacy path, not both".to_owned()));
    }
    if let JsonValue::Object(o) = args {
        for k in o.keys() {
            if !matches!(k.as_str(), "file_path" | "offset" | "limit" | "tail" | "pages") {
                return Err(bad_read(
                    k,
                    "unknown",
                    format!("read does not accept argument \"{k}\"; allowed arguments are file_path, offset, limit, tail, pages"),
                ));
            }
        }
    }
    let targets: Vec<&JsonValue> = match raw {
        JsonValue::Array(items) => items.iter().collect(),
        JsonValue::String(_) => vec![raw],
        _ => return Err(bad_read("file_path", "type", "read arg \"file_path\" must be a path string or an array of targets".to_owned())),
    };
    if targets.is_empty() {
        return Err(bad_read("file_path", "empty", "read arg \"file_path\" must contain at least 1 target".to_owned()));
    }
    let default_offset = window_value(args.get("offset"), 1, false);
    let default_limit = window_value(args.get("limit"), GUARD_DEFAULT_LIMIT as i64, true);
    if valid_window(default_offset, default_limit).is_none() {
        return Err(bad_read("offset", "range", format!("read {WINDOW_RANGE_TEXT}")));
    }
    let defaults = (default_offset.expect("validated"), default_limit.expect("validated"));
    let mut entries = Vec::new();
    for (index, target) in targets.iter().enumerate() {
        entries.push(parse_target(args, index, target, defaults)?);
    }
    let skipped = cap_distinct_files(&mut entries, cwd);
    let single = entries.len() == 1 && skipped.is_empty();
    Ok(Public { single, entries, skipped })
}

pub(super) async fn apply_public_coordinate(ctx: &ToolContext, e: &mut BEntry) -> Result<(), ToolError> {
    let path = normalize_read_path(&e.path);
    if let Some((file, start, end)) = line_coordinate(ctx, &path).await? {
        if e.tail.is_none() && !e.explicit_offset {
            e.offset = Some((start - 1) as f64);
            if !e.explicit_limit {
                e.limit = Some((end.unwrap_or(start) - start + 1) as f64);
            }
            e.injected = false;
        }
        e.path = file;
    }
    Ok(())
}

pub(super) async fn legacy_batch_entry(ctx: &ToolContext, map: &read_legacy::Obj, item: &JsonValue, object: bool, injected: bool) -> Result<BEntry, ToolError> {
    let pick = |k: &str| -> Option<&JsonValue> { if object { item.get(k) } else { map.get(k) }.filter(|v| !v.is_null()) };
    let (raw_path, alias) = match item {
        JsonValue::Object(o) => match (o.get("path").and_then(JsonValue::as_str), o.get("file_path").and_then(JsonValue::as_str)) {
            (Some(p), _) => (p, false),
            (None, Some(p)) => (p, !p.is_empty()),
            (None, None) => ("", false),
        },
        JsonValue::String(s) if !object => (s.as_str(), false),
        _ => ("", false),
    };
    let mode = pick("mode").and_then(JsonValue::as_str).map(str::to_owned);
    let mut offset = pick("offset").and_then(JsonValue::as_f64);
    let mut limit = pick("limit").and_then(JsonValue::as_f64);
    if object
        && alias
        && let Some(o) = offset.filter(|o| o.is_finite() && *o > 0.0)
    {
        offset = Some(o.trunc() - 1.0);
    }
    let mut path = normalize_read_path(raw_path);
    if let Some((stripped, start, end)) = line_coordinate(ctx, &path).await? {
        if matches!(mode.as_deref(), None | Some("full")) && offset.is_none() {
            offset = Some((start as f64 - 1.0).max(0.0));
            if limit.is_none() {
                limit = Some((end.unwrap_or(start) as f64 - start as f64 + 1.0).max(1.0));
            }
        }
        path = stripped;
    }
    Ok(BEntry {
        path,
        mode,
        n: pick("n").cloned(),
        offset,
        limit,
        full: pick("full").and_then(JsonValue::as_bool),
        tail: if object { item.get("tail").and_then(js_tail) } else { None },
        injected,
        ..BEntry::default()
    })
}

/// Path normalization for `read`: trimmed, control characters dropped, `~` expanded, host
/// spelling applied, preserving the caller's Unicode normalization form so NFD names match
/// verbatim before any NFC/NFD fallback.
pub(super) fn normalize_read_path(p: &str) -> String {
    let mut out: String = easyhub_js::js_trim(p).chars().filter(|c| !matches!(*c, '\u{0}'..='\u{1f}' | '\u{7f}')).collect();
    if (out == "~" || out.starts_with("~/") || out.starts_with("~\\"))
        && let Some(home) = read_paths::home_dir()
    {
        out = format!("{home}{}", &out[1..]);
    }
    read_paths::host_spelling(&out, read_paths::Host::current())
}

/// `normalizeInputPath`: trimmed, control characters dropped, `~` expanded, NFC.
pub(crate) fn normalize_input_path(p: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    normalize_read_path(p).nfc().collect()
}

pub(super) fn canonical_path_key(cwd: &AbsPath, raw: &str) -> String {
    let norm = normalize_read_path(raw);
    let resolved = match resolve_path(cwd, &norm) {
        Ok(abs) => fwd(abs.as_path()),
        Err(_) => norm.replace('\\', "/"),
    };
    super::super::read_state::canonical_key(&resolved)
}

fn strip_cwd_ci<'a>(p: &'a str, cwd_trim: &str) -> Option<&'a str> {
    let mut pi = p.char_indices();
    for cc in cwd_trim.chars() {
        let (_, pc) = pi.next()?;
        if !pc.to_lowercase().eq(cc.to_lowercase()) {
            return None;
        }
    }
    let (sep_at, sep) = pi.next()?;
    (sep == '/' && sep_at + 1 < p.len()).then(|| &p[sep_at + 1..])
}

pub(super) fn read_display_path(path: &Path, cwd: &AbsPath) -> String {
    if cfg!(windows) {
        let p = fwd(path);
        let c = fwd(cwd.as_path());
        if let Some(rel) = strip_cwd_ci(&p, c.trim_end_matches('/')) {
            return rel.to_owned();
        }
    }
    display_path(path, cwd)
}

/// `hasLineCoordinate`: the path names a `#L5` / `:5-7` coordinate.
pub(in crate::fs) fn has_line_coordinate(path: &str) -> bool {
    static COORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    COORD.get_or_init(|| regex::Regex::new(r"(?i)(?:#L\d+|:\d+(?:-\d+)?(?::|$))").expect("a fixed pattern")).is_match(path)
}

/// `parseLineLimitArg`: a missing limit is the default, `0` is no limit.
pub(super) fn limit_arg(v: Option<f64>, default: u64) -> u64 {
    match v {
        None => default,
        Some(0.0) => u64::MAX,
        Some(n) => (n.trunc().max(1.0)) as u64,
    }
}

/// len bytes of a file from offset.
pub(super) async fn read_range(ctx: &ToolContext, abs: &AbsPath, shown: &str, offset: u64, len: u64) -> Result<Vec<u8>, ToolError> {
    match guarded(ctx, "read", ctx.files.read(ctx.io.interactive, abs.clone(), ReadRange { offset, max_len: Some(len) })).await? {
        Ok(b) => Ok(b.bytes),
        Err(err) => Err(read_failure(&err, abs, shown)),
    }
}

/// A failed open or read of `abs` in Node's words: `Error: ${normalizeErrorMessage(err.message)}`
/// (read-single-tool.mjs `readBodyResult`, read-mode-tool.mjs `modeError`).
pub(super) fn read_failure(err: &FsError, abs: &AbsPath, shown: &str) -> ToolError {
    let message = read_paths::normalize_error_message(&super::super::os_error::read_message(err, abs.as_path()), None);
    fs_failure_worded(err, shown, format!("Error: {message}"))
}

pub(in crate::fs) async fn read_target(ctx: &ToolContext, raw: &str) -> Result<Result<AbsPath, String>, ToolError> {
    if url_as_path(raw) {
        return Ok(Err(URL_AS_PATH.to_owned()));
    }
    guarded_target(ctx, raw).await
}

/// [`read_target`] sharing a per-walk [`FollowCache`] so repeated ancestor directories are stat'd once per walk.
pub(in crate::fs) async fn read_target_cached(ctx: &ToolContext, cache: &std::sync::Arc<FollowCache>, raw: &str) -> Result<Result<AbsPath, String>, ToolError> {
    if url_as_path(raw) {
        return Ok(Err(URL_AS_PATH.to_owned()));
    }
    admit_with_cache(ctx, &ctx.cwd, raw, Access::Read, Some(std::sync::Arc::clone(cache))).await
}

/// `raw` resolved against the cwd once the spelling given, its resolution and every link on the way meet the read guards;
/// the refusal text otherwise. Every tool that opens a path it was handed passes through here before the OS sees it.
pub(in crate::fs) async fn guarded_target(ctx: &ToolContext, raw: &str) -> Result<Result<AbsPath, String>, ToolError> {
    admit(ctx, &ctx.cwd, raw, Access::Read).await
}

/// `Math.trunc(Number(tail))` of a legacy `path` call's `tail`: a number, or the text of one.
pub(super) fn js_tail(v: &JsonValue) -> Option<u64> {
    let n = match v {
        JsonValue::Number(n) => n.as_f64()?,
        JsonValue::String(s) => easyhub_js::string_to_number(s),
        _ => return None,
    };
    n.is_finite().then(|| n.trunc().max(0.0) as u64)
}

/// Admit and stat `raw`; if the exact spelling is absent and non-ASCII, try NFC and NFD
/// alternatives through the same path guard before reporting `NotFound`.
pub(super) async fn resolve_stat(
    ctx: &ToolContext,
    raw: &str,
) -> Result<Result<(AbsPath, Result<easyhub_core_api::domain::fs::FileStat, FsError>), String>, ToolError> {
    use unicode_normalization::UnicodeNormalization;
    let abs = match read_target(ctx, raw).await? {
        Ok(abs) => abs,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let stat = guarded(ctx, "read", ctx.files.stat(ctx.io.interactive, abs.clone())).await?;
    if let Err(ref err) = stat
        && err.kind == FsErrorKind::NotFound
        && !raw.is_ascii()
    {
        let nfc: String = raw.nfc().collect();
        let nfd: String = raw.nfd().collect();
        for alt in [nfc, nfd] {
            if alt == raw {
                continue;
            }
            if let Ok(alt_abs) = read_target(ctx, &alt).await?
                && let Ok(alt_stat) = guarded(ctx, "read", ctx.files.stat(ctx.io.interactive, alt_abs.clone())).await?
            {
                return Ok(Ok((alt_abs, Ok(alt_stat))));
            }
        }
    }
    Ok(Ok((abs, stat)))
}

pub(super) async fn exists(ctx: &ToolContext, raw: &str) -> Result<bool, ToolError> {
    if raw.trim().is_empty() {
        return Ok(false);
    }
    let Ok((_, stat)) = resolve_stat(ctx, raw).await? else { return Ok(false) };
    Ok(stat.is_ok())
}

pub(super) async fn path_is_absent(ctx: &ToolContext, raw: &str) -> Result<bool, ToolError> {
    let Ok((_, stat)) = resolve_stat(ctx, raw).await? else { return Ok(false) };
    Ok(stat.is_err_and(|e| {
        matches!(e.kind, FsErrorKind::NotFound | FsErrorKind::NotADirectory)
            || (cfg!(windows) && matches!(e.kind, FsErrorKind::Io { os_code: Some(123 | 161 | 267) }))
    }))
}

pub(super) async fn expand_glob(ctx: &ToolContext, raw: &str) -> Result<bool, ToolError> {
    let raw = normalize_read_path(raw);
    if !has_glob_magic(&raw) {
        return Ok(false);
    }
    path_is_absent(ctx, &raw).await
}

fn windows_colon_coordinate(path: &str) -> bool {
    cfg!(windows) && read_paths::has_unsafe_win32_component(path) && !read_paths::is_unc_path(path) && !read_paths::is_windows_device_path(path)
}

/// `resolveExistingPathLineCoordinate` / `normaliseReadLineWindowArgs`: `file.rs:12-20` names
/// `file.rs` and its lines (start, then the end when it is not before the start) when only
/// `file.rs` exists. An inverted range is refused.
pub(super) async fn line_coordinate(ctx: &ToolContext, raw: &str) -> Result<Option<(String, u64, Option<u64>)>, ToolError> {
    static HASH: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static COLON: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let hash = HASH.get_or_init(|| regex::Regex::new(r"(?i)^(.+?)#L(\d+)(?:-L?(\d+))?(?:\b.*)?$").expect("a fixed pattern"));
    let colon = COLON.get_or_init(|| regex::Regex::new(r"^(.+):(\d+)(?:-(\d+))?(?::.*)?$").expect("a fixed pattern"));
    let text = raw.trim();
    let hash_match = hash.captures(text);
    let windows_colon = hash_match.is_none() && windows_colon_coordinate(text);
    // Windows treats extra colons as stream syntax, not as part of the file we can probe.
    static WIN_COLON: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let colon = if windows_colon { WIN_COLON.get_or_init(|| regex::Regex::new(r"^(.+):([0-9]+)(?:-([0-9]+))?$").expect("a fixed pattern")) } else { colon };
    let Some(m) = hash_match.or_else(|| colon.captures(text)) else { return Ok(None) };
    let positive = |s: &str| s.parse::<u64>().ok().filter(|n| *n > 0);
    let Some(line_no) = positive(&m[2]) else { return Ok(None) };
    if m[1].is_empty() || (!windows_colon && !path_is_absent(ctx, raw).await?) || !exists(ctx, &m[1]).await? {
        return Ok(None);
    }
    let end = m.get(3).and_then(|e| positive(e.as_str()));
    if let Some(end) = end.filter(|end| *end < line_no) {
        let text = format!("Error: inverted range in path \"{raw}\" — end ({end}) precedes start ({line_no}); use file:{end}-{line_no} or remove the range");
        return Err(invalid("file_path", "range", text));
    }
    Ok(Some((m[1].to_owned(), line_no, end)))
}

/// Splits a glob path into its literal directory prefix and the pattern.
pub(super) fn split_glob(raw: &str) -> (String, String) {
    let norm = raw.replace('\\', "/");
    let parts: Vec<&str> = norm.split('/').collect();
    let first = parts.iter().position(|p| has_glob_magic(p)).unwrap_or(parts.len());
    let base = parts[..first].join("/");
    let pattern = parts[first..].join("/");
    let base = if base.is_empty() {
        if norm.starts_with('/') { "/".to_owned() } else { ".".to_owned() }
    } else if cfg!(windows) && base.ends_with(':') {
        format!("{base}/")
    } else {
        base
    };
    (base, pattern)
}

#[cfg(all(test, unix))]
#[test]
fn a_root_glob_keeps_its_absolute_base() {
    assert_eq!(split_glob("/*.txt"), ("/".to_owned(), "*.txt".to_owned()));
    assert_eq!(split_glob("*.txt"), (".".to_owned(), "*.txt".to_owned()));
}

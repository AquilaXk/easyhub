//! Deterministic acceptance-criteria checks for delegated subagent tasks.
//!
//! Clean-room Rust implementation referencing DeerFlow's MIT `acceptance_checks.py`.
//! Supported decidable leaf families:
//! - `file:<path> exists` / `file:<path> non-empty`
//! - `file:<path> json-valid` / `file:<path> json-keys:[...]`
//! - `file:<path> csv-columns:[...]`
//! - `file_written:<path>`
//! - `tests_passed:<command>`
//!
//! Any unrecognized, out-of-scope, oversized (>50 KB for content checks), or non-regular
//! (FIFO/device/directory) target degrades to `checked = false` (`UNVERIFIED`) rather than
//! blocking or silently passing.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use easyhub_fsio::ReadProof;
use regex::Regex;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::orch::receipts::ANTI_AUTOMATION_BIAS_VERDICT_NOTE;
use crate::orch::receipts::ReceiptStatus;

// WHY: Bounds content read per acceptance criterion so huge outputs never stall worker threads.
pub const FILE_CONTENT_READ_CAP_BYTES: usize = 50_000;
// WHY: Bounds number of criteria evaluated per delegation.
pub const MAX_ACCEPTANCE_CRITERIA: usize = 32;
// WHY: Bounds untrusted criterion/detail strings folded into model-visible verdicts.
pub const DETAIL_MAX_CHARS: usize = 160;

pub const CHECK_SOURCE: &str = "acceptance_checklist";
pub const CHECK_REQUIREMENT: &str = "delegation_acceptance_criteria";

static FILE_LEAF_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^file:(?P<path>.+?)\s+(?P<mode>exists|non-empty)$").expect("regex"));
static JSON_FILE_LEAF_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^file:(?P<path>.+?)\s+json-valid$").expect("regex"));
static FILE_NAME_LIST_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)^file:(?P<path>[^\r\n]+?)\s+(?P<op>json-keys|csv-columns):(?P<payload>[\s\S]*)$").expect("regex"));
static FILE_WRITTEN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^file_written:(?P<path>.+)$").expect("regex"));
static TESTS_PASSED_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^tests_passed:(?P<command>.+)$").expect("regex"));

static TEST_PASS_SHAPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)(?:\b[1-9]\d*\s+passed\b|\ball tests passed\b|^ok[ \t]+\S|^OK(?:[ \t]+\([^\r\n]*\))?[ \t]*\r?$|\btest result:\s*ok\.\s+[1-9]\d*\s+passed;\s+0\s+failed\b)")
        .expect("regex")
});
static TEST_ZERO_SHAPE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:\b0\s+passed\b|\[no test files\]|\[no tests to run\]|\bRan 0 tests\b)").expect("regex"));
static TEST_FAIL_SHAPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)(?:\b[1-9]\d*[ \t]+failed\b|\b[1-9]\d*[ \t]+errors?\b|^FAILED\b|^ERROR\s+\S|test result:\s*FAILED|^FAIL\s+\S|\bBUILD FAILURE\b)")
        .expect("regex")
});

/// Recorded shell/test command execution passed into `tests_passed:` verification.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RecordedCommand {
    pub command: String,
    pub status: ReceiptStatus,
    pub output: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceFamily {
    FileExists,
    FileNonEmpty,
    FileJsonValid,
    FileJsonKeys,
    FileCsvColumns,
    FileWritten,
    TestsPassed,
    Undecidable,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct AcceptanceLeaf {
    pub criterion: String,
    pub family: AcceptanceFamily,
    pub checked: bool,
    pub holds: bool,
    pub detail: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct AcceptanceVerdict {
    pub source: String,
    pub requirement: String,
    pub leaves: Vec<AcceptanceLeaf>,
    pub unchecked: Vec<String>,
    pub all_hold: bool,
}

fn bound_detail(text: &str) -> String {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= DETAIL_MAX_CHARS {
        return cleaned;
    }
    let head: String = cleaned.chars().take(DETAIL_MAX_CHARS.saturating_sub(3)).collect();
    format!("{head}...")
}

fn undecidable_leaf(criterion: &str, family: AcceptanceFamily, detail: impl Into<String>) -> AcceptanceLeaf {
    AcceptanceLeaf { criterion: bound_detail(criterion), family, checked: false, holds: false, detail: bound_detail(&detail.into()) }
}

/// Evaluates up to [`MAX_ACCEPTANCE_CRITERIA`] criteria deterministically against `workspace_root`
/// and recorded command executions. Uses `easyhub_fsio` `stat` before opening any path so FIFOs
/// and non-regular files can never block the caller.
pub fn check_acceptance_criteria<P: ReadProof>(
    proof: &P,
    workspace_root: &Path,
    criteria: &[String],
    recorded_commands: &[RecordedCommand],
) -> AcceptanceVerdict {
    let mut leaves = Vec::new();
    let mut unchecked = Vec::new();

    for raw in criteria.iter().take(MAX_ACCEPTANCE_CRITERIA) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let leaf = evaluate_single(proof, workspace_root, trimmed, recorded_commands);
        if !leaf.checked {
            unchecked.push(leaf.criterion.clone());
        }
        leaves.push(leaf);
    }

    let all_hold = !leaves.is_empty() && leaves.iter().all(|leaf| leaf.checked && leaf.holds);
    AcceptanceVerdict { source: CHECK_SOURCE.to_owned(), requirement: CHECK_REQUIREMENT.to_owned(), leaves, unchecked, all_hold }
}

fn evaluate_single<P: ReadProof>(proof: &P, workspace_root: &Path, criterion: &str, recorded_commands: &[RecordedCommand]) -> AcceptanceLeaf {
    if let Some(cap) = FILE_LEAF_RE.captures(criterion) {
        let path = cap["path"].trim();
        let family = if cap["mode"].eq_ignore_ascii_case("exists") { AcceptanceFamily::FileExists } else { AcceptanceFamily::FileNonEmpty };
        return check_file_leaf(proof, workspace_root, criterion, family, path, None);
    }
    if let Some(cap) = JSON_FILE_LEAF_RE.captures(criterion) {
        return check_file_leaf(proof, workspace_root, criterion, AcceptanceFamily::FileJsonValid, cap["path"].trim(), None);
    }
    if let Some(cap) = FILE_NAME_LIST_RE.captures(criterion) {
        let op = cap["op"].to_ascii_lowercase();
        let family = if op == "json-keys" { AcceptanceFamily::FileJsonKeys } else { AcceptanceFamily::FileCsvColumns };
        let Some(names) = parse_required_names(cap["payload"].trim()) else {
            return undecidable_leaf(criterion, AcceptanceFamily::Undecidable, "UNVERIFIED: malformed required name array");
        };
        return check_file_leaf(proof, workspace_root, criterion, family, cap["path"].trim(), Some(&names));
    }
    if let Some(cap) = FILE_WRITTEN_RE.captures(criterion) {
        return check_file_leaf(proof, workspace_root, criterion, AcceptanceFamily::FileWritten, cap["path"].trim(), None);
    }
    if let Some(cap) = TESTS_PASSED_RE.captures(criterion) {
        return check_tests_passed(criterion, cap["command"].trim(), recorded_commands);
    }
    undecidable_leaf(criterion, AcceptanceFamily::Undecidable, "UNVERIFIED: no deterministic check for this criterion")
}

fn parse_required_names(payload: &str) -> Option<Vec<String>> {
    let parsed: Value = serde_json::from_str(payload).ok()?;
    let arr = parsed.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let mut names = Vec::with_capacity(arr.len());
    let mut seen = HashSet::new();
    for item in arr {
        let text = item.as_str()?;
        if text.is_empty() || !seen.insert(text.to_owned()) {
            return None;
        }
        names.push(text.to_owned());
    }
    Some(names)
}

enum ScopedPath {
    ExistingRegular { path: PathBuf, size: u64 },
    Missing,
    Unverified(&'static str),
}

/// Resolves `raw_path` under `workspace_root`, enforcing canonical containment and `stat` regular-file checks
/// BEFORE any `open()` call so FIFOs, sockets, devices, or symlinks escaping the workspace never block or leak.
fn probe_scoped_file<P: ReadProof>(proof: &P, workspace_root: &Path, raw_path: &str) -> ScopedPath {
    if raw_path.is_empty() || raw_path.contains('\0') {
        return ScopedPath::Unverified("UNVERIFIED: invalid criterion path");
    }
    let Ok(canonical_root) = easyhub_fsio::canonicalize(proof, workspace_root) else {
        return ScopedPath::Unverified("UNVERIFIED: workspace root unavailable");
    };
    let lex_root = normalize_lexical(workspace_root);
    let candidate = {
        let p = Path::new(raw_path);
        if p.is_absolute() { p.to_path_buf() } else { canonical_root.join(p) }
    };
    let lex_normalized = normalize_lexical(&candidate);
    if !lex_normalized.starts_with(&canonical_root) && !lex_normalized.starts_with(&lex_root) {
        return ScopedPath::Unverified("UNVERIFIED: path outside workspace scope");
    }

    // Stat BEFORE opening: never dereference a FIFO or device!
    match easyhub_fsio::symlink_metadata(proof, &lex_normalized) {
        Ok(lmeta) => {
            if lmeta.file_type().is_symlink() {
                let Ok(target) = easyhub_fsio::canonicalize(proof, &lex_normalized) else {
                    return ScopedPath::Unverified("UNVERIFIED: broken symlink");
                };
                if !target.starts_with(&canonical_root) {
                    return ScopedPath::Unverified("UNVERIFIED: symlink escapes workspace scope");
                }
                let Ok(meta) = easyhub_fsio::metadata(proof, &target) else {
                    return ScopedPath::Unverified("UNVERIFIED: symlink target unreadable");
                };
                if !meta.is_file() {
                    return ScopedPath::Unverified("UNVERIFIED: non-regular file (FIFO/device/directory); not opened");
                }
                ScopedPath::ExistingRegular { path: target, size: meta.len() }
            } else if !lmeta.is_file() {
                ScopedPath::Unverified("UNVERIFIED: non-regular file (FIFO/device/directory); not opened")
            } else {
                let Ok(real) = easyhub_fsio::canonicalize(proof, &lex_normalized) else {
                    return ScopedPath::Unverified("UNVERIFIED: cannot canonicalize file");
                };
                if !real.starts_with(&canonical_root) {
                    return ScopedPath::Unverified("UNVERIFIED: canonical path escapes workspace scope");
                }
                ScopedPath::ExistingRegular { path: real, size: lmeta.len() }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Confirm no parent symlink escapes the workspace before reporting definitive absence.
            let mut ancestor = lex_normalized.parent();
            while let Some(dir) = ancestor {
                if let Ok(real_dir) = easyhub_fsio::canonicalize(proof, dir) {
                    return if real_dir.starts_with(&canonical_root) {
                        ScopedPath::Missing
                    } else {
                        ScopedPath::Unverified("UNVERIFIED: ancestor symlink escapes workspace scope")
                    };
                }
                ancestor = dir.parent();
            }
            ScopedPath::Unverified("UNVERIFIED: cannot verify parent directory")
        }
        Err(_) => ScopedPath::Unverified("UNVERIFIED: file stat failed"),
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn read_bounded_bytes<P: ReadProof>(proof: &P, path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let file = easyhub_fsio::File::open(proof, path)?;
    let mut out = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut out)?;
    Ok(out)
}

fn check_file_leaf<P: ReadProof>(
    proof: &P,
    workspace_root: &Path,
    criterion: &str,
    family: AcceptanceFamily,
    raw_path: &str,
    required_names: Option<&[String]>,
) -> AcceptanceLeaf {
    let (path, size) = match probe_scoped_file(proof, workspace_root, raw_path) {
        ScopedPath::ExistingRegular { path, size } => (path, size),
        ScopedPath::Missing => {
            return AcceptanceLeaf { criterion: bound_detail(criterion), family, checked: true, holds: false, detail: "file does not exist".to_owned() };
        }
        ScopedPath::Unverified(reason) => return undecidable_leaf(criterion, family, reason),
    };

    match family {
        AcceptanceFamily::FileExists => {
            AcceptanceLeaf { criterion: bound_detail(criterion), family, checked: true, holds: true, detail: format!("file exists ({size} bytes)") }
        }
        AcceptanceFamily::FileNonEmpty => AcceptanceLeaf {
            criterion: bound_detail(criterion),
            family,
            checked: true,
            holds: size > 0,
            detail: if size > 0 { format!("file is non-empty ({size} bytes)") } else { "file is empty (0 bytes)".to_owned() },
        },
        AcceptanceFamily::FileWritten => match read_bounded_bytes(proof, &path, 1) {
            Ok(_) => AcceptanceLeaf {
                criterion: bound_detail(criterion),
                family,
                checked: true,
                holds: true,
                detail: format!("file exists and is readable ({size} bytes)"),
            },
            Err(_) => AcceptanceLeaf {
                criterion: bound_detail(criterion),
                family,
                checked: true,
                holds: false,
                detail: "file exists but could not be opened for read-back".to_owned(),
            },
        },
        AcceptanceFamily::FileJsonValid | AcceptanceFamily::FileJsonKeys => {
            if size as usize > FILE_CONTENT_READ_CAP_BYTES {
                return undecidable_leaf(criterion, family, format!("UNVERIFIED: JSON file exceeds {FILE_CONTENT_READ_CAP_BYTES}-byte read cap"));
            }
            let Ok(bytes) = read_bounded_bytes(proof, &path, FILE_CONTENT_READ_CAP_BYTES + 1) else {
                return undecidable_leaf(criterion, family, "UNVERIFIED: bounded JSON read failed");
            };
            if bytes.len() > FILE_CONTENT_READ_CAP_BYTES || bytes.len() as u64 != size {
                return undecidable_leaf(criterion, family, "UNVERIFIED: complete JSON content unavailable within read cap");
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: false,
                    detail: "invalid UTF-8 JSON syntax".to_owned(),
                };
            };
            let Ok(doc) = serde_json::from_str::<Value>(text) else {
                return AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: false,
                    detail: "invalid UTF-8 JSON syntax".to_owned(),
                };
            };
            if let Some(keys) = required_names {
                let Some(obj) = doc.as_object() else {
                    return AcceptanceLeaf {
                        criterion: bound_detail(criterion),
                        family,
                        checked: true,
                        holds: false,
                        detail: "JSON root is not an object".to_owned(),
                    };
                };
                let mut missing: Vec<&str> = keys.iter().map(String::as_str).filter(|k| !obj.contains_key(*k)).collect();
                missing.sort_unstable();
                if missing.is_empty() {
                    AcceptanceLeaf {
                        criterion: bound_detail(criterion),
                        family,
                        checked: true,
                        holds: true,
                        detail: "JSON object contains all required top-level keys".to_owned(),
                    }
                } else {
                    AcceptanceLeaf {
                        criterion: bound_detail(criterion),
                        family,
                        checked: true,
                        holds: false,
                        detail: bound_detail(&format!("JSON object is missing required top-level keys: {missing:?}")),
                    }
                }
            } else {
                AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: true,
                    detail: format!("valid JSON syntax, {} bytes; no schema validation", bytes.len()),
                }
            }
        }
        AcceptanceFamily::FileCsvColumns => {
            let Some(required) = required_names else {
                return undecidable_leaf(criterion, family, "UNVERIFIED: missing required column list");
            };
            let Ok(bytes) = read_bounded_bytes(proof, &path, FILE_CONTENT_READ_CAP_BYTES + 1) else {
                return undecidable_leaf(criterion, family, "UNVERIFIED: bounded CSV read failed");
            };
            let complete = bytes.len() as u64 == size && bytes.len() <= FILE_CONTENT_READ_CAP_BYTES;
            let trimmed = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            let Some((header_end, header_cols)) = parse_first_csv_record(trimmed, complete) else {
                return undecidable_leaf(criterion, family, "UNVERIFIED: CSV header incomplete within read cap");
            };
            if header_end > FILE_CONTENT_READ_CAP_BYTES {
                return undecidable_leaf(criterion, family, format!("UNVERIFIED: CSV header exceeds {FILE_CONTENT_READ_CAP_BYTES}-byte read cap"));
            }
            let Some(cols) = header_cols else {
                return AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: false,
                    detail: "invalid UTF-8 or malformed CSV header".to_owned(),
                };
            };
            let unique_count: HashSet<&str> = cols.iter().map(String::as_str).collect();
            if cols.is_empty() || cols.iter().any(String::is_empty) || unique_count.len() != cols.len() {
                return AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: false,
                    detail: "CSV header is empty or contains empty or duplicate column names".to_owned(),
                };
            }
            let mut missing: Vec<&str> = required.iter().map(String::as_str).filter(|c| !unique_count.contains(c)).collect();
            missing.sort_unstable();
            if missing.is_empty() {
                AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: true,
                    detail: "CSV header contains required columns; data rows not validated".to_owned(),
                }
            } else {
                AcceptanceLeaf {
                    criterion: bound_detail(criterion),
                    family,
                    checked: true,
                    holds: false,
                    detail: bound_detail(&format!("CSV header is missing required columns: {missing:?}")),
                }
            }
        }
        AcceptanceFamily::TestsPassed | AcceptanceFamily::Undecidable => undecidable_leaf(criterion, family, "UNVERIFIED: unexpected family dispatch"),
    }
}

/// Parses strictly the first RFC 4180 CSV record from a bounded prefix.
/// Returns `None` when the header did not terminate before the bounded prefix ended (incomplete/unverified),
/// `Some((consumed_bytes, None))` on invalid UTF-8 or malformed quoting, or `Some((consumed_bytes, Some(columns)))`.
fn parse_first_csv_record(bytes: &[u8], complete: bool) -> Option<(usize, Option<Vec<String>>)> {
    let mut fields: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if in_quotes {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    current.push(b'"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
                // After closing quote, only comma, CR, LF, or EOF is valid in strict RFC 4180.
                if i < bytes.len() && !matches!(bytes[i], b',' | b'\r' | b'\n') {
                    return Some((i + 1, None));
                }
                continue;
            }
            current.push(b);
            i += 1;
            continue;
        }
        match b {
            b'"' if at_field_start => {
                in_quotes = true;
                at_field_start = false;
                i += 1;
            }
            b'"' => return Some((i + 1, None)),
            b',' => {
                fields.push(std::mem::take(&mut current));
                at_field_start = true;
                i += 1;
            }
            b'\r' => {
                fields.push(std::mem::take(&mut current));
                let consumed = if i + 1 < bytes.len() && bytes[i + 1] == b'\n' { i + 2 } else { i + 1 };
                return Some((consumed, decode_csv_fields(fields)));
            }
            b'\n' => {
                fields.push(std::mem::take(&mut current));
                return Some((i + 1, decode_csv_fields(fields)));
            }
            other => {
                current.push(other);
                at_field_start = false;
                i += 1;
            }
        }
    }

    if !complete {
        return None;
    }
    if in_quotes {
        return Some((bytes.len(), None));
    }
    if !fields.is_empty() || !current.is_empty() {
        fields.push(current);
    }
    Some((bytes.len(), decode_csv_fields(fields)))
}

fn decode_csv_fields(fields: Vec<Vec<u8>>) -> Option<Vec<String>> {
    let mut decoded = Vec::with_capacity(fields.len());
    for raw in fields {
        decoded.push(String::from_utf8(raw).ok()?);
    }
    Some(decoded)
}

fn normalize_command_tokens(cmd: &str) -> Vec<String> {
    cmd.split_whitespace().map(str::to_owned).collect()
}

fn has_disallowed_shell_chaining(cmd: &str) -> bool {
    let bytes = cmd.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(b, b';' | b'\n' | b'\r' | b'|' | b'`') {
            return true;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'(') {
            return true;
        }
        if b == b'&' {
            let is_and_and = (i > 0 && bytes[i - 1] == b'&') || bytes.get(i + 1) == Some(&b'&');
            let is_fd_redirect = i > 0 && matches!(bytes[i - 1], b'>' | b'<');
            if !is_and_and && !is_fd_redirect {
                return true;
            }
        }
    }
    false
}

fn is_benign_setup_prefix(sub: &str) -> bool {
    let tokens: Vec<&str> = sub.split_whitespace().collect();
    let Some(&first) = tokens.first() else {
        return false;
    };
    if matches!(first, "cd" | "pushd" | "export" | "unset") {
        return true;
    }
    tokens.iter().all(|tok| tok.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')))
}

fn command_matches_criterion(recorded_cmd: &str, expected_cmd: &str) -> bool {
    let expected = normalize_command_tokens(expected_cmd);
    if expected.is_empty() || has_disallowed_shell_chaining(recorded_cmd) {
        return false;
    }
    // Only allow benign setup prefixes (`cd ... &&`, `export ... &&`) before the target command,
    // rejecting both trailing `&& echo ...` and leading `echo "1 passed" && ...` spoofing.
    let subs: Vec<&str> = recorded_cmd.split("&&").collect();
    let Some((&last_sub, prefixes)) = subs.split_last() else {
        return false;
    };
    if !prefixes.iter().all(|prefix| is_benign_setup_prefix(prefix)) {
        return false;
    }
    let tokens = normalize_command_tokens(last_sub);
    tokens == expected || (tokens.len() >= expected.len() && tokens[..expected.len()] == expected[..])
}

fn check_tests_passed(criterion: &str, expected_cmd: &str, recorded_commands: &[RecordedCommand]) -> AcceptanceLeaf {
    let matching: Vec<&RecordedCommand> = recorded_commands.iter().filter(|rc| command_matches_criterion(&rc.command, expected_cmd)).collect();
    let Some(last) = matching.last() else {
        return undecidable_leaf(criterion, AcceptanceFamily::TestsPassed, "UNVERIFIED: no matching recorded test command execution");
    };
    if last.status != ReceiptStatus::Success || TEST_FAIL_SHAPE_RE.is_match(&last.output) {
        return AcceptanceLeaf {
            criterion: bound_detail(criterion),
            family: AcceptanceFamily::TestsPassed,
            checked: true,
            holds: false,
            detail: "recorded test command failed or reported failing tests".to_owned(),
        };
    }
    if TEST_PASS_SHAPE_RE.is_match(&last.output) && !TEST_ZERO_SHAPE_RE.is_match(&last.output) {
        AcceptanceLeaf {
            criterion: bound_detail(criterion),
            family: AcceptanceFamily::TestsPassed,
            checked: true,
            holds: true,
            detail: "matching recorded command succeeded with positive test summary".to_owned(),
        }
    } else {
        undecidable_leaf(criterion, AcceptanceFamily::TestsPassed, "UNVERIFIED: recorded command output lacked positive non-zero test summary")
    }
}

/// Renders a concise delegation-ledger acceptance summary with anti-automation-bias boundary.
pub fn render_acceptance_segment(verdict: &AcceptanceVerdict) -> String {
    if verdict.leaves.is_empty() {
        return String::new();
    }
    let held = verdict.leaves.iter().filter(|l| l.checked && l.holds).count();
    let unmet = verdict.leaves.iter().filter(|l| l.checked && !l.holds).count();
    let unverified = verdict.leaves.iter().filter(|l| !l.checked).count();
    let mut parts = vec![format!("{held}/{} hold", verdict.leaves.len())];
    if unmet > 0 {
        parts.push(format!("{unmet} unmet"));
    }
    if unverified > 0 {
        parts.push(format!("{unverified} UNVERIFIED"));
    }
    format!("acceptance: {} — {ANTI_AUTOMATION_BIAS_VERDICT_NOTE}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use easyhub_fsio::Unlaned;

    use super::*;

    #[test]
    fn evaluates_file_exists_non_empty_json_csv_written_and_undecidable() {
        let dir = tempfile::tempdir().expect("tempdir");
        easyhub_testkit::write(dir.path().join("data.json"), r#"{"id": 1, "name": "alpha"}"#);
        easyhub_testkit::write(dir.path().join("bad.json"), "{not json");
        easyhub_testkit::write(dir.path().join("empty.txt"), "");
        easyhub_testkit::write(dir.path().join("table.csv"), "\u{feff}id,name,score\n1,a,10\n");

        let criteria = vec![
            "file:data.json exists".to_owned(),
            "file:data.json non-empty".to_owned(),
            "file:empty.txt non-empty".to_owned(),
            "file:data.json json-valid".to_owned(),
            r#"file:data.json json-keys:["id","name"]"#.to_owned(),
            "file:bad.json json-valid".to_owned(),
            r#"file:table.csv csv-columns:["id","name"]"#.to_owned(),
            "file_written:data.json".to_owned(),
            "file:../escape.txt exists".to_owned(),
            "code looks clean and idiomatic".to_owned(),
        ];

        let verdict = check_acceptance_criteria(&Unlaned, dir.path(), &criteria, &[]);
        assert!(!verdict.all_hold);
        assert!(verdict.leaves[0].checked && verdict.leaves[0].holds);
        assert!(verdict.leaves[1].checked && verdict.leaves[1].holds);
        assert!(verdict.leaves[2].checked && !verdict.leaves[2].holds);
        assert!(verdict.leaves[3].checked && verdict.leaves[3].holds);
        assert!(verdict.leaves[4].checked && verdict.leaves[4].holds);
        assert!(verdict.leaves[5].checked && !verdict.leaves[5].holds);
        assert!(verdict.leaves[6].checked && verdict.leaves[6].holds);
        assert!(verdict.leaves[7].checked && verdict.leaves[7].holds);
        // Out-of-scope escape and prose criteria degrade to UNVERIFIED (checked = false).
        assert!(!verdict.leaves[8].checked && !verdict.leaves[8].holds);
        assert!(!verdict.leaves[9].checked && !verdict.leaves[9].holds);
        assert_eq!(verdict.unchecked.len(), 2);
    }

    #[test]
    fn json_over_50kb_cap_degrades_to_unverified_while_exists_still_holds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let big = format!("{{\"blob\":\"{}\"}}", "x".repeat(FILE_CONTENT_READ_CAP_BYTES + 100));
        easyhub_testkit::write(dir.path().join("big.json"), big);

        let verdict = check_acceptance_criteria(&Unlaned, dir.path(), &["file:big.json exists".to_owned(), "file:big.json json-valid".to_owned()], &[]);
        assert!(verdict.leaves[0].checked && verdict.leaves[0].holds);
        assert!(!verdict.leaves[1].checked && !verdict.leaves[1].holds);
        assert!(verdict.leaves[1].detail.contains("UNVERIFIED"));
    }

    #[cfg(unix)]
    #[test]
    fn fifo_is_detected_by_stat_and_never_opened_or_blocked() {
        use std::ffi::CString;

        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("trap.fifo");
        let c_path = CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: `mkfifo` receives a valid NUL-terminated path and mode bits.
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo must succeed");

        let verdict = check_acceptance_criteria(&Unlaned, dir.path(), &["file:trap.fifo exists".to_owned(), "file_written:trap.fifo".to_owned()], &[]);
        assert!(!verdict.leaves[0].checked && verdict.leaves[0].detail.contains("FIFO"));
        assert!(!verdict.leaves[1].checked && verdict.leaves[1].detail.contains("FIFO"));
    }

    #[test]
    fn tests_passed_requires_matching_command_and_positive_non_zero_summary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cmds = vec![
            RecordedCommand {
                command: "cargo test -p foo".to_owned(),
                status: ReceiptStatus::Success,
                output: "test result: ok. 5 passed; 0 failed; 0 ignored".to_owned(),
            },
            RecordedCommand { command: "pytest tests/zero.py".to_owned(), status: ReceiptStatus::Success, output: "0 passed in 0.01s".to_owned() },
        ];
        let verdict = check_acceptance_criteria(
            &Unlaned,
            dir.path(),
            &["tests_passed:cargo test -p foo".to_owned(), "tests_passed:pytest tests/zero.py".to_owned()],
            &cmds,
        );
        assert!(verdict.leaves[0].checked && verdict.leaves[0].holds);
        assert!(!verdict.leaves[1].checked && !verdict.leaves[1].holds);

        // Fallback, chaining, command-substitution, and leading-echo spoofing must not satisfy `tests_passed:`.
        for spoofed in [
            "cargo test -p foo || echo '1 passed'",
            "cargo test -p foo ; echo '1 passed'",
            "cargo test -p foo\necho '1 passed'",
            "cargo test -p foo | cat",
            "cargo test -p foo & echo '1 passed'",
            "cargo test -p foo && echo '1 passed'",
            "echo '1 passed' && cargo test -p foo",
            "cargo test -p foo $(echo '1 passed')",
            "cargo test -p foo `echo '1 passed'`",
        ] {
            let masked = vec![RecordedCommand { command: spoofed.to_owned(), status: ReceiptStatus::Success, output: "1 passed".to_owned() }];
            let masked_verdict = check_acceptance_criteria(&Unlaned, dir.path(), &["tests_passed:cargo test -p foo".to_owned()], &masked);
            assert!(!masked_verdict.leaves[0].checked && !masked_verdict.leaves[0].holds, "spoofed command must be rejected: {spoofed:?}");
        }

        // Legitimate leading `cd ... &&` setup and stderr redirection `2>&1` still match.
        let legit = vec![RecordedCommand {
            command: "cd crates/foo && cargo test -p foo 2>&1".to_owned(),
            status: ReceiptStatus::Success,
            output: "test result: ok. 2 passed; 0 failed".to_owned(),
        }];
        let legit_verdict = check_acceptance_criteria(&Unlaned, dir.path(), &["tests_passed:cargo test -p foo".to_owned()], &legit);
        assert!(legit_verdict.leaves[0].checked && legit_verdict.leaves[0].holds);
    }

    #[test]
    fn absolute_path_under_uncanonicalized_workspace_root_succeeds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("report.json");
        easyhub_testkit::write(&file, r#"{"ok": true}"#);
        let criterion = format!("file:{} json-valid", file.display());
        let verdict = check_acceptance_criteria(&Unlaned, dir.path(), &[criterion], &[]);
        assert!(verdict.all_hold, "expected absolute path under tempdir to pass, got {:?}", verdict);
    }
}

//! Content-addressed delta HTTP calltrace diagnostic profile.
//!
//! Records outgoing LLM wire requests in a compact JSONL delta format:
//! - Static frame (`model`, `system`, `tools`, request parameters) is content-addressed by
//!   `frame_hash` (SHA-256) and written once per unique frame.
//! - Each call stores `(frame_hash, keep, add[], cache_points[], wire_sha256)` where `keep` is the
//!   longest unchanged prefix of normalized messages, `add[]` holds only the appended/changed tail,
//!   and moving Anthropic `cache_control` markers are stripped before prefix comparison and recorded
//!   separately in `cache_points[]`.
//! - `wire_sha256` records the exact SHA-256 of the original wire JSON bytes.
//! - Output paths are stored strictly outside the user's working directory and bounded by explicit
//!   per-payload, per-session entry, and total byte caps (Fail-Closed).

use std::collections::HashSet;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;

use crate::spool::Kind;
use crate::spool::Spool;
use crate::spool::Warning;

// WHY: Bounds a single captured wire request body against memory exhaustion on oversized payloads.
pub const MAX_CALLTRACE_WIRE_BYTES: usize = 4 * 1024 * 1024;
// WHY: Caps total calls recorded per session calltrace to prevent unbounded diagnostic growth.
pub const MAX_CALLTRACE_ENTRIES: usize = 2_000;
// WHY: Caps cumulative serialized bytes emitted per session calltrace file.
pub const MAX_CALLTRACE_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
// WHY: Caps unique content-addressed frames tracked in memory per session.
pub const MAX_CALLTRACE_FRAMES: usize = 64;
// WHY: Bounds message array length scanned during prefix delta calculation.
pub const MAX_CALLTRACE_MESSAGES: usize = 2_048;
// WHY: Bounds extracted `cache_control` markers per request (Anthropic allows at most 4 breakpoints).
pub const MAX_CACHE_POINTS: usize = 64;
// WHY: Bounds recursion depth when stripping `cache_control` from untrusted/nested JSON payloads.
pub const MAX_STRIP_DEPTH: usize = 32;
// WHY: Bounds session identifier length in calltrace filenames.
pub const MAX_SESSION_ID_LEN: usize = 128;

/// Fail-closed errors returned when configuring or appending to a delta calltrace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalltraceError {
    InvalidSessionId,
    InsideWorkingDirectory,
    InvalidJson,
    ExpectedJsonObject,
    PayloadTooLarge { bytes: usize, max: usize },
    TooManyMessages { count: usize, max: usize },
    EntryLimitExceeded { max: usize },
    SizeLimitExceeded { bytes: u64, max: u64 },
    DepthExceeded { max: usize },
    CachePointLimitExceeded { max: usize },
}

impl std::fmt::Display for CalltraceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSessionId => f.write_str("calltrace session id must be non-empty safe ASCII"),
            Self::InsideWorkingDirectory => f.write_str("calltrace output path must lie outside the working directory"),
            Self::InvalidJson => f.write_str("calltrace wire payload is not valid JSON"),
            Self::ExpectedJsonObject => f.write_str("calltrace wire payload must be a JSON object"),
            Self::PayloadTooLarge { bytes, max } => write!(f, "calltrace payload {bytes} bytes exceeds cap {max}"),
            Self::TooManyMessages { count, max } => write!(f, "calltrace message count {count} exceeds cap {max}"),
            Self::EntryLimitExceeded { max } => write!(f, "calltrace entry limit {max} reached"),
            Self::SizeLimitExceeded { bytes, max } => write!(f, "calltrace cumulative size {bytes} exceeds cap {max}"),
            Self::DepthExceeded { max } => write!(f, "calltrace JSON nesting depth exceeds cap {max}"),
            Self::CachePointLimitExceeded { max } => write!(f, "calltrace cache_control marker count exceeds cap {max}"),
        }
    }
}

impl std::error::Error for CalltraceError {}

/// Location and payload of a stripped Anthropic `cache_control` marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachePoint {
    pub section: String,
    pub index: usize,
    pub block: Option<usize>,
    pub cache_control: Value,
}

impl CachePoint {
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("section".into(), Value::String(self.section.clone()));
        obj.insert("index".into(), json!(self.index));
        if let Some(block) = self.block {
            obj.insert("block".into(), json!(block));
        }
        obj.insert("cache_control".into(), self.cache_control.clone());
        Value::Object(obj)
    }
}

/// Decoded delta summary for one recorded HTTP call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaCallEntry {
    pub seq: usize,
    pub frame_hash: String,
    pub frame_emitted: bool,
    pub keep: usize,
    pub add: Vec<Value>,
    pub cache_points: Vec<CachePoint>,
    pub wire_sha256: String,
    pub wire_bytes: usize,
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text.len() >= 8 && text[..8].eq_ignore_ascii_case(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", &text[8..]));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

fn path_starts_with(path: &Path, prefix: &Path, case_insensitive: bool) -> bool {
    let mut path_comps = path.components();
    for prefix_comp in prefix.components() {
        let Some(path_comp) = path_comps.next() else {
            return false;
        };
        let eq = if case_insensitive {
            path_comp.as_os_str().to_string_lossy().to_lowercase() == prefix_comp.as_os_str().to_string_lossy().to_lowercase()
        } else {
            path_comp == prefix_comp
        };
        if !eq {
            return false;
        }
    }
    true
}

fn normalize_lexical(path: &Path) -> Result<PathBuf, CalltraceError> {
    let plain = strip_verbatim_prefix(path);
    let abs = std::path::absolute(&plain).map_err(|_| CalltraceError::InsideWorkingDirectory)?;
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Ok(out)
}

fn canonicalize_deepest_existing<P: ReadProof>(proof: &P, normalized: &Path) -> Result<PathBuf, CalltraceError> {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = normalized;
    loop {
        if let Ok(canon) = easyhub_fsio::canonicalize(proof, cursor) {
            let mut full = strip_verbatim_prefix(&canon);
            for seg in tail.into_iter().rev() {
                full.push(seg);
            }
            return Ok(full);
        }
        // Fail closed on dangling symlinks, uncanonicalizable existing entries, symlink loops,
        // or permission errors along the target path; only walk up when the component does not exist.
        match easyhub_fsio::symlink_metadata(proof, cursor) {
            Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {}
            Ok(_) | Err(_) => return Err(CalltraceError::InsideWorkingDirectory),
        }
        let Some(name) = cursor.file_name() else {
            return Ok(normalized.to_path_buf());
        };
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return Ok(normalized.to_path_buf());
        };
        cursor = parent;
    }
}

/// Verifies via filesystem canonicalization (symlink-aware, rejecting dangling symlinks and
/// comparing case-insensitively on Windows) that `target` does not resolve inside `workspace_cwd`.
pub fn verify_calltrace_outside_workspace<P: ReadProof>(proof: &P, target: &Path, workspace_cwd: &Path) -> Result<(), CalltraceError> {
    let norm_target = normalize_lexical(target)?;
    let real_target = canonicalize_deepest_existing(proof, &norm_target)?;
    if workspace_cwd.as_os_str().is_empty() {
        return Ok(());
    }
    let norm_cwd = normalize_lexical(workspace_cwd)?;
    if path_starts_with(&norm_target, &norm_cwd, cfg!(windows)) {
        return Err(CalltraceError::InsideWorkingDirectory);
    }
    let real_cwd = canonicalize_deepest_existing(proof, &norm_cwd)?;
    if path_starts_with(&real_target, &real_cwd, cfg!(windows)) {
        return Err(CalltraceError::InsideWorkingDirectory);
    }
    Ok(())
}

/// Resolves a diagnostic calltrace path under `data_dir/diagnostics/calltrace/<session>.jsonl`,
/// rejecting unsafe session ids and refusing any path lexically inside `workspace_cwd` (Fail-Closed).
pub fn resolve_calltrace_path(data_dir: &Path, session_id: &str, workspace_cwd: Option<&Path>) -> Result<PathBuf, CalltraceError> {
    if session_id.is_empty()
        || session_id.len() > MAX_SESSION_ID_LEN
        || session_id == "."
        || session_id == ".."
        || !session_id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(CalltraceError::InvalidSessionId);
    }
    let abs_data = normalize_lexical(data_dir)?;
    let target = abs_data.join("diagnostics").join("calltrace").join(format!("{session_id}.jsonl"));
    if let Some(cwd) = workspace_cwd
        && !cwd.as_os_str().is_empty()
    {
        let abs_cwd = normalize_lexical(cwd)?;
        if path_starts_with(&target, &abs_cwd, cfg!(windows)) {
            return Err(CalltraceError::InsideWorkingDirectory);
        }
    }
    Ok(target)
}

/// Resolves and canonicalizes (symlink-aware) a calltrace path, rejecting dangling symlinks and
/// any symlinked ancestor that resolves inside `workspace_cwd`.
pub fn resolve_calltrace_path_checked<P: ReadProof>(
    proof: &P,
    data_dir: &Path,
    session_id: &str,
    workspace_cwd: Option<&Path>,
) -> Result<PathBuf, CalltraceError> {
    let target = resolve_calltrace_path(data_dir, session_id, workspace_cwd)?;
    if let Some(cwd) = workspace_cwd {
        verify_calltrace_outside_workspace(proof, &target, cwd)?;
    } else {
        let _ = canonicalize_deepest_existing(proof, &target)?;
    }
    Ok(target)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Recursively removes `cache_control` keys from `value` up to `MAX_STRIP_DEPTH`, recording any
/// removed markers under `(section, index, block)`.
fn strip_cache_control(
    value: &mut Value,
    section: &str,
    index: usize,
    block: Option<usize>,
    depth: usize,
    points: &mut Vec<CachePoint>,
) -> Result<(), CalltraceError> {
    if depth > MAX_STRIP_DEPTH {
        return Err(CalltraceError::DepthExceeded { max: MAX_STRIP_DEPTH });
    }
    match value {
        Value::Object(map) => {
            if let Some(cc) = map.shift_remove("cache_control") {
                if points.len() >= MAX_CACHE_POINTS {
                    return Err(CalltraceError::CachePointLimitExceeded { max: MAX_CACHE_POINTS });
                }
                points.push(CachePoint { section: section.to_owned(), index, block, cache_control: cc });
            }
            for (key, child) in map.iter_mut() {
                if key == "content"
                    && let Value::Array(items) = child
                {
                    for (blk_idx, item) in items.iter_mut().enumerate() {
                        strip_cache_control(item, section, index, Some(blk_idx), depth + 1, points)?;
                    }
                    continue;
                }
                strip_cache_control(child, section, index, block, depth + 1, points)?;
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                let next_block = block.or(Some(i));
                strip_cache_control(item, section, index, next_block, depth + 1, points)?;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    Ok(())
}

/// Canonicalizes a JSON value with deterministic sorted object keys so `frame_hash` is stable
/// regardless of insertion order.
fn canonical_json_bytes(value: &Value, depth: usize) -> Result<Vec<u8>, CalltraceError> {
    if depth > MAX_STRIP_DEPTH {
        return Err(CalltraceError::DepthExceeded { max: MAX_STRIP_DEPTH });
    }
    fn sort_keys(value: &Value, depth: usize) -> Result<Value, CalltraceError> {
        if depth > MAX_STRIP_DEPTH {
            return Err(CalltraceError::DepthExceeded { max: MAX_STRIP_DEPTH });
        }
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let mut sorted = Map::with_capacity(map.len());
                for k in keys {
                    sorted.insert(k.clone(), sort_keys(&map[k], depth + 1)?);
                }
                Ok(Value::Object(sorted))
            }
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(sort_keys(item, depth + 1)?);
                }
                Ok(Value::Array(out))
            }
            other => Ok(other.clone()),
        }
    }
    let normalized = sort_keys(value, depth)?;
    serde_json::to_vec(&normalized).map_err(|_| CalltraceError::InvalidJson)
}

/// Configuration caps for [`DeltaCalltrace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalltraceLimits {
    pub max_wire_bytes: usize,
    pub max_entries: usize,
    pub max_total_bytes: u64,
    pub max_frames: usize,
}

impl Default for CalltraceLimits {
    fn default() -> Self {
        Self {
            max_wire_bytes: MAX_CALLTRACE_WIRE_BYTES,
            max_entries: MAX_CALLTRACE_ENTRIES,
            max_total_bytes: MAX_CALLTRACE_TOTAL_BYTES,
            max_frames: MAX_CALLTRACE_FRAMES,
        }
    }
}

struct RecorderState {
    seq: usize,
    total_bytes: u64,
    emitted_frames: HashSet<String>,
    prev_messages: Vec<Value>,
}

/// Content-addressed delta HTTP calltrace writer backed by a rotating mode-0600 [`Spool`].
pub struct DeltaCalltrace {
    path: PathBuf,
    workspace_cwd: Option<PathBuf>,
    limits: CalltraceLimits,
    spool: Spool,
    state: Mutex<RecorderState>,
}

impl DeltaCalltrace {
    /// Creates a new delta calltrace targeting `data_dir/diagnostics/calltrace/<session_id>.jsonl`,
    /// refusing any output path inside `workspace_cwd`.
    pub fn new(data_dir: &Path, session_id: &str, workspace_cwd: Option<&Path>, limits: CalltraceLimits) -> Result<Self, CalltraceError> {
        let path = resolve_calltrace_path(data_dir, session_id, workspace_cwd)?;
        let workspace_cwd = workspace_cwd.filter(|cwd| !cwd.as_os_str().is_empty()).map(normalize_lexical).transpose()?;
        let spool = Spool::new(path.clone(), 32, 3, 60_000, true, Kind::Calltrace);
        Ok(Self {
            path,
            workspace_cwd,
            limits,
            spool,
            state: Mutex::new(RecorderState { seq: 0, total_bytes: 0, emitted_frames: HashSet::new(), prev_messages: Vec::new() }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Records one raw wire JSON request payload, emitting a content-addressed frame line when new
    /// and a delta call line `(frame_hash, keep, add[], cache_points[], wire_sha256)`.
    pub fn record_wire_request(&self, wire_bytes: &[u8], now_ms: i64) -> Result<(DeltaCallEntry, bool), CalltraceError> {
        if wire_bytes.len() > self.limits.max_wire_bytes {
            return Err(CalltraceError::PayloadTooLarge { bytes: wire_bytes.len(), max: self.limits.max_wire_bytes });
        }
        let wire_sha256 = sha256_hex(wire_bytes);
        let parsed: Value = serde_json::from_slice(wire_bytes).map_err(|_| CalltraceError::InvalidJson)?;
        let mut obj = match parsed {
            Value::Object(map) => map,
            _ => return Err(CalltraceError::ExpectedJsonObject),
        };

        let mut cache_points = Vec::new();
        let mut messages = match obj.shift_remove("messages") {
            Some(Value::Array(list)) => {
                if list.len() > MAX_CALLTRACE_MESSAGES {
                    return Err(CalltraceError::TooManyMessages { count: list.len(), max: MAX_CALLTRACE_MESSAGES });
                }
                list
            }
            Some(other) => {
                // Preserve unexpected non-array `messages` field inside the frame rather than losing it.
                obj.insert("messages".into(), other);
                Vec::new()
            }
            None => Vec::new(),
        };

        // Strip moving `cache_control` markers from system, tools, and messages before hashing/diffing.
        if let Some(system) = obj.get_mut("system") {
            match system {
                Value::Array(items) => {
                    for (idx, item) in items.iter_mut().enumerate() {
                        strip_cache_control(item, "system", idx, None, 0, &mut cache_points)?;
                    }
                }
                other => strip_cache_control(other, "system", 0, None, 0, &mut cache_points)?,
            }
        }
        if let Some(Value::Array(tools)) = obj.get_mut("tools") {
            for (idx, tool) in tools.iter_mut().enumerate() {
                strip_cache_control(tool, "tools", idx, None, 0, &mut cache_points)?;
            }
        }
        for (idx, msg) in messages.iter_mut().enumerate() {
            strip_cache_control(msg, "messages", idx, None, 0, &mut cache_points)?;
        }

        let frame_value = Value::Object(obj);
        let frame_bytes = canonical_json_bytes(&frame_value, 0)?;
        let frame_hash = sha256_hex(&frame_bytes);

        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.seq >= self.limits.max_entries {
            return Err(CalltraceError::EntryLimitExceeded { max: self.limits.max_entries });
        }

        let keep = state.prev_messages.iter().zip(messages.iter()).take_while(|(a, b)| a == b).count();
        let add = messages[keep..].to_vec();

        let should_emit_frame = !state.emitted_frames.contains(&frame_hash) && state.emitted_frames.len() < self.limits.max_frames;
        let frame_line = should_emit_frame.then(|| {
            serde_json::to_string(&json!({
                "kind": "frame",
                "ts": now_ms,
                "frame_hash": frame_hash,
                "frame": frame_value,
            }))
            .unwrap_or_default()
        });

        let seq = state.seq + 1;
        let cache_points_json: Vec<Value> = cache_points.iter().map(CachePoint::to_json).collect();
        let call_line = serde_json::to_string(&json!({
            "kind": "call",
            "seq": seq,
            "ts": now_ms,
            "frame_hash": frame_hash,
            "keep": keep,
            "add": add,
            "cache_points": cache_points_json,
            "wire_sha256": wire_sha256,
            "wire_bytes": wire_bytes.len(),
        }))
        .unwrap_or_default();

        let pending_bytes = frame_line.as_ref().map_or(0u64, |s| (s.len() + 1) as u64) + (call_line.len() + 1) as u64;
        if state.total_bytes.saturating_add(pending_bytes) > self.limits.max_total_bytes {
            return Err(CalltraceError::SizeLimitExceeded { bytes: state.total_bytes.saturating_add(pending_bytes), max: self.limits.max_total_bytes });
        }

        let mut due = false;
        if let Some(line) = frame_line {
            due |= self.spool.push(&line, now_ms);
            state.emitted_frames.insert(frame_hash.clone());
        }
        due |= self.spool.push(&call_line, now_ms);
        state.seq = seq;
        state.total_bytes = state.total_bytes.saturating_add(pending_bytes);
        state.prev_messages = messages;

        Ok((DeltaCallEntry { seq, frame_hash, frame_emitted: should_emit_frame, keep, add, cache_points, wire_sha256, wire_bytes: wire_bytes.len() }, due))
    }

    /// Flushes queued delta lines to disk via `proof`, verifying on disk that symlinks have not
    /// redirected the output path inside `workspace_cwd`.
    pub fn flush<P: WriteProof>(&self, proof: &P, now_ms: i64) -> Vec<Warning> {
        let guard = match self.workspace_cwd.as_deref() {
            Some(cwd) => verify_calltrace_outside_workspace(proof, &self.path, cwd),
            None => canonicalize_deepest_existing(proof, &self.path).map(|_| ()),
        };
        if let Err(err) = guard {
            return vec![Warning { key: "calltrace-workspace-guard".into(), message: err.to_string() }];
        }
        self.spool.flush(proof, now_ms)
    }
}

/// One reconstructed call produced by [`replay_calltrace_messages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayedCall {
    pub frame_hash: String,
    pub messages: Vec<Value>,
    pub cache_points: Vec<Value>,
}

/// Reconstructs normalized message arrays from recorded delta JSONL lines (for replay/diagnostics),
/// enforcing [`MAX_CALLTRACE_ENTRIES`], [`MAX_CALLTRACE_MESSAGES`], and [`MAX_CACHE_POINTS`].
pub fn replay_calltrace_messages(jsonl: &str) -> Result<Vec<ReplayedCall>, CalltraceError> {
    let mut prev: Vec<Value> = Vec::new();
    let mut calls = Vec::new();
    for line in jsonl.lines().filter(|l| !l.trim().is_empty()) {
        let row: Value = serde_json::from_str(line).map_err(|_| CalltraceError::InvalidJson)?;
        if row.get("kind").and_then(Value::as_str) != Some("call") {
            continue;
        }
        if calls.len() >= MAX_CALLTRACE_ENTRIES {
            return Err(CalltraceError::EntryLimitExceeded { max: MAX_CALLTRACE_ENTRIES });
        }
        let frame_hash = row.get("frame_hash").and_then(Value::as_str).ok_or(CalltraceError::InvalidJson)?.to_owned();
        let keep = row.get("keep").and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok()).ok_or(CalltraceError::InvalidJson)?;
        let add = row.get("add").and_then(Value::as_array).ok_or(CalltraceError::InvalidJson)?;
        let cache_points = row.get("cache_points").and_then(Value::as_array).cloned().unwrap_or_default();
        if cache_points.len() > MAX_CACHE_POINTS {
            return Err(CalltraceError::CachePointLimitExceeded { max: MAX_CACHE_POINTS });
        }
        if keep > prev.len() {
            return Err(CalltraceError::InvalidJson);
        }
        let next_len = keep.saturating_add(add.len());
        if next_len > MAX_CALLTRACE_MESSAGES {
            return Err(CalltraceError::TooManyMessages { count: next_len, max: MAX_CALLTRACE_MESSAGES });
        }
        let mut rebuilt = Vec::with_capacity(next_len);
        rebuilt.extend_from_slice(&prev[..keep]);
        rebuilt.extend(add.iter().cloned());
        prev = rebuilt.clone();
        calls.push(ReplayedCall { frame_hash, messages: rebuilt, cache_points });
    }
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_anthropic_cache_control_preserves_prefix_delta_and_wire_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("repo");
        let data = dir.path().join("data");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &workspace).unwrap();

        let recorder = DeltaCalltrace::new(&data, "sess_1", Some(&workspace), CalltraceLimits::default()).expect("valid path");

        // Turn 1: cache_control on message 0 block 0.
        let req1 = serde_json::to_vec(&json!({
            "model": "claude-sonnet-4-5",
            "system": [{ "type": "text", "text": "rules", "cache_control": { "type": "ephemeral" } }],
            "tools": [{ "name": "read" }],
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "hi", "cache_control": { "type": "ephemeral" } }] }
            ]
        }))
        .unwrap();
        let (e1, _) = recorder.record_wire_request(&req1, 1000).unwrap();
        assert_eq!(e1.seq, 1);
        assert!(e1.frame_emitted);
        assert_eq!(e1.keep, 0);
        assert_eq!(e1.add.len(), 1);
        assert_eq!(e1.cache_points.len(), 2);
        assert_eq!(e1.wire_sha256, sha256_hex(&req1));

        // Turn 2: Anthropic moves cache_control from message 0 -> message 2!
        // Because cache_control is stripped before diffing, frame_hash is IDENTICAL and keep == 1!
        let req2 = serde_json::to_vec(&json!({
            "model": "claude-sonnet-4-5",
            "system": [{ "type": "text", "text": "rules", "cache_control": { "type": "ephemeral" } }],
            "tools": [{ "name": "read" }],
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "hi" }] },
                { "role": "assistant", "content": [{ "type": "text", "text": "hello" }] },
                { "role": "user", "content": [{ "type": "text", "text": "next", "cache_control": { "type": "ephemeral", "ttl": "1h" } }] }
            ]
        }))
        .unwrap();
        let (e2, _) = recorder.record_wire_request(&req2, 2000).unwrap();
        assert_eq!(e2.seq, 2);
        assert!(!e2.frame_emitted, "unchanged frame reuses frame_hash");
        assert_eq!(e2.frame_hash, e1.frame_hash);
        assert_eq!(e2.keep, 1, "moving cache_control must not invalidate message 0 prefix");
        assert_eq!(e2.add.len(), 2);
        assert_eq!(e2.cache_points.len(), 2);
        assert_eq!(e2.cache_points[1].section, "messages");
        assert_eq!(e2.cache_points[1].index, 2);
        assert_eq!(e2.cache_points[1].block, Some(0));
        assert_eq!(e2.wire_sha256, sha256_hex(&req2));
        assert_ne!(e2.wire_sha256, e1.wire_sha256);

        // Flush to disk and verify replay reconstructs full normalized message sequences.
        let warnings = recorder.flush(&easyhub_fsio::Unlaned, 2000);
        assert!(warnings.is_empty(), "{warnings:?}");
        let raw = easyhub_fsio::read_to_string(&easyhub_fsio::Unlaned, recorder.path()).unwrap();
        let replayed = replay_calltrace_messages(&raw).unwrap();
        assert_eq!(replayed.len(), 2);
        assert_eq!(replayed[0].messages.len(), 1);
        assert_eq!(replayed[1].messages.len(), 3);
        assert_eq!(replayed[1].messages[0], replayed[0].messages[0]);
    }

    #[test]
    fn calltrace_refuses_paths_inside_working_dir_and_enforces_size_and_entry_caps() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("repo");
        let inside = workspace.join(".easyhub");

        // Refuses path inside working directory (including lexical `..` traversal).
        assert_eq!(resolve_calltrace_path(&inside, "s1", Some(&workspace)), Err(CalltraceError::InsideWorkingDirectory));
        let dotdot_inside = dir.path().join("other").join("..").join("repo").join(".easyhub");
        assert_eq!(resolve_calltrace_path(&dotdot_inside, "s1", Some(&workspace)), Err(CalltraceError::InsideWorkingDirectory));
        // Refuses path traversal in session id.
        assert_eq!(resolve_calltrace_path(dir.path(), "../escape", None), Err(CalltraceError::InvalidSessionId));
        assert_eq!(resolve_calltrace_path(dir.path(), "", None), Err(CalltraceError::InvalidSessionId));

        // Symlinked data_dir resolving inside workspace_cwd is blocked by canonical check and flush.
        #[cfg(unix)]
        {
            easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &workspace).unwrap();
            let linked_data = dir.path().join("linked-data");
            easyhub_fsio::symlink_dir(&easyhub_fsio::Unlaned, &workspace, &linked_data).unwrap();
            assert_eq!(
                resolve_calltrace_path_checked(&easyhub_fsio::Unlaned, &linked_data, "s1", Some(&workspace)),
                Err(CalltraceError::InsideWorkingDirectory)
            );
            let sneaky = DeltaCalltrace::new(&linked_data, "s1", Some(&workspace), CalltraceLimits::default()).unwrap();
            sneaky.record_wire_request(br#"{"model":"m","messages":[]}"#, 1).unwrap();
            let warnings = sneaky.flush(&easyhub_fsio::Unlaned, 2);
            assert!(warnings.iter().any(|w| w.key == "calltrace-workspace-guard"), "{warnings:?}");
            assert!(!easyhub_fsio::exists(&easyhub_fsio::Unlaned, sneaky.path()).unwrap_or(false));
        }

        // Enforces replay bounds against adversarial JSONL.
        let huge_add = vec![json!({"role": "user", "content": "x"}); MAX_CALLTRACE_MESSAGES + 1];
        let bad_replay = serde_json::to_string(&json!({
            "kind": "call",
            "frame_hash": "abc",
            "keep": 0,
            "add": huge_add,
            "cache_points": []
        }))
        .unwrap();
        assert!(matches!(replay_calltrace_messages(&bad_replay), Err(CalltraceError::TooManyMessages { .. })));

        // Enforces payload, entry, and total byte caps fail-closed.
        let limits = CalltraceLimits { max_wire_bytes: 128, max_entries: 1, max_total_bytes: 4096, max_frames: 4 };
        let rec = DeltaCalltrace::new(&dir.path().join("data"), "bounded", Some(&workspace), limits).unwrap();
        let oversized = vec![b' '; 129];
        assert!(matches!(rec.record_wire_request(&oversized, 1), Err(CalltraceError::PayloadTooLarge { .. })));

        let ok_req = br#"{"model":"m","messages":[{"role":"user","content":"a"}]}"#;
        assert!(rec.record_wire_request(ok_req, 1).is_ok());
        assert_eq!(rec.record_wire_request(ok_req, 2), Err(CalltraceError::EntryLimitExceeded { max: 1 }));

        let tight_bytes = CalltraceLimits { max_wire_bytes: 1024, max_entries: 10, max_total_bytes: 64, max_frames: 4 };
        let rec_bytes = DeltaCalltrace::new(&dir.path().join("data"), "tight", Some(&workspace), tight_bytes).unwrap();
        assert!(matches!(rec_bytes.record_wire_request(ok_req, 1), Err(CalltraceError::SizeLimitExceeded { .. })));
    }

    #[test]
    fn calltrace_case_insensitive_prefix_and_dangling_symlink_rejection() {
        assert!(path_starts_with(Path::new("/Work/Repo/diagnostics/calltrace/s1.jsonl"), Path::new("/work/repo"), true));
        assert!(!path_starts_with(Path::new("/Work/Repo2/diagnostics/calltrace/s1.jsonl"), Path::new("/work/repo"), true));
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\C:\Work\Repo")), PathBuf::from(r"C:\Work\Repo"));
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\unc\server\share\repo")), PathBuf::from(r"\\server\share\repo"));

        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let workspace = dir.path().join("repo");
            let data = dir.path().join("data");
            let calltrace_dir = data.join("diagnostics").join("calltrace");
            easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &workspace).unwrap();
            easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &calltrace_dir).unwrap();
            let dangling_target = workspace.join("newly-created.jsonl");
            easyhub_fsio::symlink_file(&easyhub_fsio::Unlaned, &dangling_target, calltrace_dir.join("dangling.jsonl")).unwrap();

            assert_eq!(
                resolve_calltrace_path_checked(&easyhub_fsio::Unlaned, &data, "dangling", Some(&workspace)),
                Err(CalltraceError::InsideWorkingDirectory)
            );
            assert_eq!(resolve_calltrace_path_checked(&easyhub_fsio::Unlaned, &data, "dangling", None), Err(CalltraceError::InsideWorkingDirectory));
            let rec = DeltaCalltrace::new(&data, "dangling", Some(&workspace), CalltraceLimits::default()).unwrap();
            rec.record_wire_request(br#"{"model":"m","messages":[]}"#, 1).unwrap();
            let warnings = rec.flush(&easyhub_fsio::Unlaned, 2);
            assert!(warnings.iter().any(|w| w.key == "calltrace-workspace-guard"), "{warnings:?}");
            assert!(!easyhub_fsio::exists(&easyhub_fsio::Unlaned, &dangling_target).unwrap_or(false));

            // Dangling intermediate directory symlink under data/diagnostics/calltrace also fails closed.
            let data2 = dir.path().join("data2");
            easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, data2.join("diagnostics")).unwrap();
            easyhub_fsio::symlink_dir(&easyhub_fsio::Unlaned, workspace.join("missing-dir"), data2.join("diagnostics").join("calltrace")).unwrap();
            assert_eq!(resolve_calltrace_path_checked(&easyhub_fsio::Unlaned, &data2, "s2", Some(&workspace)), Err(CalltraceError::InsideWorkingDirectory));
        }
    }
}

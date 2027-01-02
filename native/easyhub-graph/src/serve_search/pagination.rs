// Keyset pagination cursors for inventory (`--files`), recency (`mtimeTopK`),
// and ordered content search. Cursors anchor on deterministic sort keys rather
// than numeric offsets, avoiding duplicates and dropped rows when files are
// added or removed between pages.

// WHY: bound cursor token length so untrusted wire requests cannot force large
// allocations when parsing pagination cursors.
const MAX_CURSOR_BYTES: usize = 64 * 1024;

/// Decoded recency keyset cursor in strict `(mtime_ms DESC, path ASC)` order,
/// with unstatted fallback paths ordered after all statted paths by `path ASC`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MtimeCursor {
    Statted { mtime_ms: u128, path: String },
    Unstatted { path: String },
}

impl MtimeCursor {
    /// Returns `true` iff a candidate `(mtime_ms, path)` sorts strictly after this cursor.
    pub(super) fn precedes_candidate(&self, mtime_ms: Option<u128>, path: &str) -> bool {
        match (self, mtime_ms) {
            (Self::Statted { mtime_ms: cur_ms, path: cur_path }, Some(cand_ms)) => cand_ms < *cur_ms || (cand_ms == *cur_ms && path > cur_path.as_str()),
            (Self::Statted { .. }, None) => true,
            (Self::Unstatted { .. }, Some(_)) => false,
            (Self::Unstatted { path: cur_path }, None) => path > cur_path.as_str(),
        }
    }
}

/// Decoded content-search keyset cursor anchored on `(display_file ASC, line_index_in_file ASC)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ContentCursor {
    pub(super) file: String,
    pub(super) line_index: usize,
}

fn validate_cursor_len(raw: &str) -> Result<(), String> {
    if raw.is_empty() || raw.len() > MAX_CURSOR_BYTES || raw.contains('\0') {
        return Err("invalid pagination cursor: empty, contains NUL, or exceeds size limit".to_string());
    }
    Ok(())
}

pub(super) fn encode_inventory_cursor(path: &str) -> String {
    format!("p:{path}")
}

pub(super) fn parse_inventory_cursor(raw: &str) -> Result<String, String> {
    validate_cursor_len(raw)?;
    if let Some(path) = raw.strip_prefix("p:") {
        if path.is_empty() {
            return Err("invalid pagination cursor: empty inventory path".to_string());
        }
        return Ok(path.to_string());
    }
    // Reject cursors explicitly tagged for another mode (mtime or content).
    if raw.starts_with("m:") || raw.starts_with("u:") || raw.starts_with("c:") {
        return Err("invalid pagination cursor: wrong cursor kind for inventory query".to_string());
    }
    Ok(raw.to_string())
}

pub(super) fn encode_mtime_cursor(mtime_ms: Option<u128>, path: &str) -> String {
    match mtime_ms {
        Some(ms) => format!("m:{ms}:{path}"),
        None => format!("u:{path}"),
    }
}

pub(super) fn parse_mtime_cursor(raw: &str) -> Result<MtimeCursor, String> {
    validate_cursor_len(raw)?;
    if let Some(rest) = raw.strip_prefix("m:") {
        let (ms_str, path) = rest.split_once(':').ok_or_else(|| "invalid pagination cursor: malformed mtime cursor".to_string())?;
        if path.is_empty() {
            return Err("invalid pagination cursor: empty mtime path".to_string());
        }
        let mtime_ms = ms_str.parse::<u128>().map_err(|_| "invalid pagination cursor: bad mtime timestamp".to_string())?;
        return Ok(MtimeCursor::Statted { mtime_ms, path: path.to_string() });
    }
    if let Some(path) = raw.strip_prefix("u:") {
        if path.is_empty() {
            return Err("invalid pagination cursor: empty unstatted mtime path".to_string());
        }
        return Ok(MtimeCursor::Unstatted { path: path.to_string() });
    }
    Err("invalid pagination cursor: expected mtime cursor prefix (`m:` or `u:`)".to_string())
}

pub(super) fn encode_content_cursor(file: &str, line_index: usize) -> String {
    format!("c:{}:{file}:{line_index}", file.len())
}

pub(super) fn parse_content_cursor(raw: &str) -> Result<ContentCursor, String> {
    validate_cursor_len(raw)?;
    let rest = raw.strip_prefix("c:").ok_or_else(|| "invalid pagination cursor: expected content cursor prefix (`c:`)".to_string())?;
    let (len_str, after_len) = rest.split_once(':').ok_or_else(|| "invalid pagination cursor: missing file length".to_string())?;
    let file_len = len_str.parse::<usize>().map_err(|_| "invalid pagination cursor: bad file length".to_string())?;
    if file_len == 0 || file_len > MAX_CURSOR_BYTES || after_len.len() <= file_len + 1 {
        return Err("invalid pagination cursor: file length out of range".to_string());
    }
    if !after_len.is_char_boundary(file_len) {
        return Err("invalid pagination cursor: file length splits UTF-8 character".to_string());
    }
    let file = &after_len[..file_len];
    let tail = &after_len[file_len..];
    let line_str = tail.strip_prefix(':').ok_or_else(|| "invalid pagination cursor: missing line index separator".to_string())?;
    let line_index = line_str.parse::<usize>().map_err(|_| "invalid pagination cursor: bad line index".to_string())?;
    Ok(ContentCursor { file: file.to_string(), line_index })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyset_cursors_round_trip_including_windows_colons_and_unicode() {
        let inv = encode_inventory_cursor("src/a:b/한글.rs");
        assert_eq!(parse_inventory_cursor(&inv).unwrap(), "src/a:b/한글.rs");
        assert_eq!(parse_inventory_cursor("src/plain.rs").unwrap(), "src/plain.rs");
        assert!(parse_inventory_cursor("m:10:src/a.rs").is_err());

        let mt = encode_mtime_cursor(Some(1_700_000_000_000), "C:/repo/src/lib.rs");
        assert_eq!(parse_mtime_cursor(&mt).unwrap(), MtimeCursor::Statted { mtime_ms: 1_700_000_000_000, path: "C:/repo/src/lib.rs".to_string() });
        let ut = encode_mtime_cursor(None, "src/unstat.rs");
        assert_eq!(parse_mtime_cursor(&ut).unwrap(), MtimeCursor::Unstatted { path: "src/unstat.rs".to_string() });
        assert!(parse_mtime_cursor("bad").is_err());

        let cc = encode_content_cursor("C:/repo/a:b/한글.rs", 42);
        assert_eq!(parse_content_cursor(&cc).unwrap(), ContentCursor { file: "C:/repo/a:b/한글.rs".to_string(), line_index: 42 });
        assert!(parse_content_cursor("c:999:short:0").is_err());
        assert!(parse_content_cursor("c:1:한:0").is_err());
        assert!(parse_content_cursor("").is_err());
    }
}

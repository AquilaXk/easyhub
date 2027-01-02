//! Turn-level read/grep/list deduplication, target-centered windowing, and torn-read detection.
//!
//! - Avoids re-reading file line ranges already covered in the same or earlier tool call while
//!   the file's `FileVersion` is unchanged.
//! - Starts follow-up read windows centered near the target row (`target_window_start`).
//! - Detects concurrent file modification across a read (`verify_consistent_read`) so a torn read
//!   is never presented to the model as one consistent file state.

use std::collections::HashMap;

use super::read_state::{FileVersion, LineRange, merge_ranges, same_version};

/// Tracks covered `(path -> (FileVersion, merged LineRanges))` across read/grep/list tool calls.
#[derive(Clone, Debug, Default)]
pub struct TurnReadDedup {
    covered: HashMap<String, (FileVersion, Vec<LineRange>)>,
}

/// Decision returned before reading a file range in `read`, `grep`, or `list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DedupDecision {
    /// Range is already completely covered by an earlier call with identical `FileVersion`.
    AlreadyCovered { path: String, range: LineRange },
    /// Caller should read disk (either never read, range uncovered, or file changed on disk).
    ReadRequired,
}

impl TurnReadDedup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks whether `requested` on `canonical_path` at `version` was already covered in the same
    /// or an earlier call.
    pub fn check(&self, canonical_path: &str, version: &FileVersion, requested: LineRange) -> DedupDecision {
        let Some((recorded_ver, ranges)) = self.covered.get(canonical_path) else {
            return DedupDecision::ReadRequired;
        };
        if !same_version(recorded_ver, version) {
            return DedupDecision::ReadRequired;
        }
        let covered = ranges.iter().any(|existing| {
            existing.start <= requested.start
                && match (existing.end, requested.end) {
                    (None, _) => true,
                    (Some(ex_end), Some(req_end)) => ex_end >= req_end,
                    (Some(_), None) => false,
                }
        });
        if covered { DedupDecision::AlreadyCovered { path: canonical_path.to_owned(), range: requested } } else { DedupDecision::ReadRequired }
    }

    /// Records a newly read/grepped/listed range for `canonical_path` at `version`.
    /// Replaces prior ranges if `version` changed on disk.
    pub fn record(&mut self, canonical_path: &str, version: FileVersion, range: LineRange) {
        match self.covered.get_mut(canonical_path) {
            Some((recorded_ver, ranges)) if same_version(recorded_ver, &version) => {
                ranges.push(range);
                *ranges = merge_ranges(ranges);
            }
            _ => {
                self.covered.insert(canonical_path.to_owned(), (version, vec![range]));
            }
        }
    }
}

/// Computes the 1-based start line for a follow-up window near `target_row` (clamped cleanly to
/// `[1, total_lines]` with leading context before the target row).
pub fn target_window_start(target_row: u64, window_lines: u64, total_lines: u64) -> u64 {
    if total_lines == 0 || window_lines == 0 {
        return 1;
    }
    let clamped_target = target_row.clamp(1, total_lines);
    let lead = (window_lines / 3).min(clamped_target.saturating_sub(1));
    let ideal_start = clamped_target.saturating_sub(lead).max(1);
    let max_start = total_lines.saturating_sub(window_lines).saturating_add(1).max(1);
    ideal_start.min(max_start)
}

/// Result of checking whether a file was modified concurrently while being read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TornReadCheck {
    Consistent,
    ConcurrentModification { reason: String },
}

/// Compares pre-read and post-read file metadata (and optional prefix/content digests) so a torn
/// read caused by concurrent modification is NEVER shown as one consistent file state.
pub fn verify_consistent_read(before: &FileVersion, after: &FileVersion, before_hash: Option<&str>, after_hash: Option<&str>) -> TornReadCheck {
    if !same_version(before, after) {
        return TornReadCheck::ConcurrentModification {
            reason: format!("file changed concurrently during read (size {} -> {}, mtime {} -> {})", before.size, after.size, before.mtime_ms, after.mtime_ms),
        };
    }
    if let (Some(h1), Some(h2)) = (before_hash, after_hash)
        && h1 != h2
    {
        return TornReadCheck::ConcurrentModification { reason: "file content hash changed concurrently during read".to_owned() };
    }
    TornReadCheck::Consistent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(mtime_ms: f64, size: u64) -> FileVersion {
        FileVersion { mtime_ms, size, ctime_ms: Some(mtime_ms), ino: Some(42.0), dev: Some(7.0) }
    }

    #[test]
    fn dedup_avoids_rereading_covered_ranges_and_invalidates_on_change() {
        let mut dedup = TurnReadDedup::new();
        let v1 = ver(1000.0, 512);
        let first = LineRange { start: 1, end: Some(100) };
        assert_eq!(dedup.check("/repo/a.rs", &v1, first), DedupDecision::ReadRequired);
        dedup.record("/repo/a.rs", v1, first);

        // Sub-range inside earlier read is deduped.
        assert_eq!(
            dedup.check("/repo/a.rs", &v1, LineRange { start: 20, end: Some(60) }),
            DedupDecision::AlreadyCovered { path: "/repo/a.rs".into(), range: LineRange { start: 20, end: Some(60) } }
        );
        // Contiguous range merges cleanly.
        dedup.record("/repo/a.rs", v1, LineRange { start: 101, end: Some(200) });
        assert!(matches!(dedup.check("/repo/a.rs", &v1, LineRange { start: 50, end: Some(150) }), DedupDecision::AlreadyCovered { .. }));

        // File modified on disk -> must re-read.
        let v2 = ver(2000.0, 540);
        assert_eq!(dedup.check("/repo/a.rs", &v2, first), DedupDecision::ReadRequired);
    }

    #[test]
    fn window_starts_near_target_row_and_detects_torn_concurrent_modification() {
        assert_eq!(target_window_start(150, 60, 500), 130);
        assert_eq!(target_window_start(5, 60, 500), 1);
        assert_eq!(target_window_start(495, 60, 500), 441);

        let v1 = ver(1000.0, 100);
        let v2 = ver(1001.0, 120);
        assert_eq!(verify_consistent_read(&v1, &v1, Some("abc"), Some("abc")), TornReadCheck::Consistent);
        assert!(matches!(verify_consistent_read(&v1, &v2, Some("abc"), Some("abc")), TornReadCheck::ConcurrentModification { .. }));
        assert!(matches!(verify_consistent_read(&v1, &v1, Some("abc"), Some("def")), TornReadCheck::ConcurrentModification { .. }));
    }
}

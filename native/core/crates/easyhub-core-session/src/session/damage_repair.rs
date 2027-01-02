//! Damaged transcript detection and one-click repair/fork helpers.
//!
//! Detects corrupt or truncated JSONL transcript records—including while a session is still
//! opening or when its control lane is saturated—surfaces structured damage state, repairs cleanly
//! up to the exact damage byte offset while backing up trailing corrupt bytes, and offers a fork
//! continuation path when a transcript is unrepairable.

use std::path::{Path, PathBuf};

use easyhub_fsio::{ReadProof, WriteProof};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Damage inspection state surfaced to callers/UI even while opening or when the control lane is full.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDamageReport {
    pub healthy: bool,
    pub valid_records: usize,
    pub valid_prefix_bytes: usize,
    pub corrupt_tail_bytes: usize,
    pub damaged_line: Option<usize>,
    pub repairable: bool,
    pub reason: Option<String>,
}

/// Result of attempting one-click repair on a damaged session transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RepairOutcome {
    AlreadyHealthy { valid_records: usize },
    Repaired { valid_records: usize, kept_bytes: usize, discarded_bytes: usize, backup_path: String },
    Unrepairable { backup_path: String, fork_suggested: bool, reason: String },
}

/// Fork descriptor returned when continuing from an unrepairable session in a new forked session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DamagedForkResult {
    pub source_thread_id: String,
    pub forked_thread_id: String,
    pub backup_path: Option<String>,
    pub recovered_records: usize,
}

/// Inspects raw JSONL transcript bytes for corrupt/truncated records.
///
/// Pure and non-blocking so it can run while a session is still opening or when the actor's
/// control lane is full.
pub fn inspect_transcript_bytes(bytes: &[u8]) -> SessionDamageReport {
    if bytes.is_empty() {
        return SessionDamageReport {
            healthy: true,
            valid_records: 0,
            valid_prefix_bytes: 0,
            corrupt_tail_bytes: 0,
            damaged_line: None,
            repairable: false,
            reason: None,
        };
    }

    let mut offset = 0usize;
    let mut valid_records = 0usize;
    let mut line_no = 0usize;

    while offset < bytes.len() {
        line_no += 1;
        let line_end = bytes[offset..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |rel| offset + rel + 1);
        let raw_line = &bytes[offset..line_end];
        let trimmed_bytes = trim_ascii_whitespace(raw_line);
        if trimmed_bytes.is_empty() {
            offset = line_end;
            continue;
        }
        let Ok(text) = std::str::from_utf8(trimmed_bytes) else {
            return damaged_report(valid_records, offset, bytes.len() - offset, line_no, "invalid UTF-8 bytes in transcript record");
        };
        let Ok(parsed) = serde_json::from_str::<Value>(text) else {
            return damaged_report(valid_records, offset, bytes.len() - offset, line_no, "malformed or truncated JSON record");
        };
        if !parsed.is_object() {
            return damaged_report(valid_records, offset, bytes.len() - offset, line_no, "transcript record must be a JSON object");
        }
        valid_records += 1;
        offset = line_end;
    }

    SessionDamageReport {
        healthy: true,
        valid_records,
        valid_prefix_bytes: bytes.len(),
        corrupt_tail_bytes: 0,
        damaged_line: None,
        repairable: false,
        reason: None,
    }
}

fn damaged_report(valid_records: usize, valid_prefix_bytes: usize, corrupt_tail_bytes: usize, line_no: usize, reason: &str) -> SessionDamageReport {
    SessionDamageReport {
        healthy: false,
        valid_records,
        valid_prefix_bytes,
        corrupt_tail_bytes,
        damaged_line: Some(line_no),
        repairable: valid_records > 0 && valid_prefix_bytes > 0,
        reason: Some(reason.to_owned()),
    }
}

fn trim_ascii_whitespace(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if matches!(first, b' ' | b'\t' | b'\r' | b'\n') {
            slice = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = slice.split_last() {
        if matches!(last, b' ' | b'\t' | b'\r' | b'\n') {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

/// Inspects a transcript file on disk via the lane's `ReadProof`.
pub fn inspect_transcript_file<P: ReadProof>(lane: &P, path: &Path) -> std::io::Result<SessionDamageReport> {
    let bytes = easyhub_fsio::read(lane, path)?;
    Ok(inspect_transcript_bytes(&bytes))
}

/// Builds the sibling backup path where trailing corrupt bytes are set aside.
pub fn corrupt_backup_path(transcript_path: &Path, stamp: &str) -> PathBuf {
    let clean_stamp: String = stamp.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    let suffix = if clean_stamp.is_empty() { "backup".to_owned() } else { clean_stamp };
    let name = transcript_path.file_name().and_then(|n| n.to_str()).unwrap_or("transcript.jsonl");
    transcript_path.with_file_name(format!("{name}.corrupt-{suffix}.bak"))
}

/// Repairs a damaged transcript up to the exact damage point while setting aside trailing corrupt
/// bytes in a backup file. When no valid prefix exists (`valid_records == 0`), sets aside the raw
/// bytes in the backup file and returns `RepairOutcome::Unrepairable { fork_suggested: true }`.
pub fn repair_damaged_transcript<P: ReadProof + WriteProof>(lane: &P, transcript_path: &Path, stamp: &str) -> std::io::Result<RepairOutcome> {
    let bytes = easyhub_fsio::read(lane, transcript_path)?;
    let report = inspect_transcript_bytes(&bytes);
    if report.healthy {
        return Ok(RepairOutcome::AlreadyHealthy { valid_records: report.valid_records });
    }

    let backup = corrupt_backup_path(transcript_path, stamp);
    let corrupt_tail = &bytes[report.valid_prefix_bytes..];
    // Write backup BEFORE modifying the original transcript so trailing bytes are never lost.
    easyhub_fsio::write(lane, &backup, corrupt_tail)?;

    if !report.repairable {
        return Ok(RepairOutcome::Unrepairable {
            backup_path: backup.to_string_lossy().into_owned(),
            fork_suggested: true,
            reason: report.reason.unwrap_or_else(|| "transcript header or opening record is corrupt".to_owned()),
        });
    }

    let valid_prefix = &bytes[..report.valid_prefix_bytes];
    easyhub_fsio::write(lane, transcript_path, valid_prefix)?;

    Ok(RepairOutcome::Repaired {
        valid_records: report.valid_records,
        kept_bytes: report.valid_prefix_bytes,
        discarded_bytes: report.corrupt_tail_bytes,
        backup_path: backup.to_string_lossy().into_owned(),
    })
}

/// Builds a fresh forked transcript containing any salvageable valid prefix records from a
/// damaged session so the user can continue immediately in a new session even when the source is
/// unrepairable in place.
pub fn fork_from_damaged_transcript<P: ReadProof + WriteProof>(
    lane: &P,
    source_thread_id: &str,
    source_path: &Path,
    forked_thread_id: &str,
    forked_path: &Path,
    stamp: &str,
) -> std::io::Result<DamagedForkResult> {
    let bytes = easyhub_fsio::read(lane, source_path)?;
    let report = inspect_transcript_bytes(&bytes);
    let backup_path = if report.healthy {
        None
    } else {
        let backup = corrupt_backup_path(source_path, stamp);
        easyhub_fsio::write(lane, &backup, &bytes[report.valid_prefix_bytes..])?;
        Some(backup.to_string_lossy().into_owned())
    };
    let mut seed = bytes[..report.valid_prefix_bytes].to_vec();
    if seed.is_empty() {
        let header = json!({
            "kind": "header",
            "id": forked_thread_id,
            "forkedFromDamaged": source_thread_id,
        });
        seed.extend_from_slice(header.to_string().as_bytes());
        seed.push(b'\n');
    }
    easyhub_fsio::write(lane, forked_path, &seed)?;
    Ok(DamagedForkResult {
        source_thread_id: source_thread_id.to_owned(),
        forked_thread_id: forked_thread_id.to_owned(),
        backup_path,
        recovered_records: report.valid_records,
    })
}

/// RPC method names for damaged-session inspection, repair, and fork continuation.
pub const THREAD_DAMAGE_INSPECT: &str = "thread/damage/inspect";
pub const THREAD_REPAIR: &str = "thread/repair";
pub const THREAD_FORK_FROM_DAMAGED: &str = "thread/forkFromDamaged";

/// Dispatches the one-click repair/fork RPC methods against a transcript file path.
pub fn handle_damage_rpc<P: ReadProof + WriteProof>(
    lane: &P,
    method: &str,
    thread_id: &str,
    transcript_path: &Path,
    fork_target: Option<(&str, &Path)>,
    stamp: &str,
) -> Result<Value, String> {
    match method {
        THREAD_DAMAGE_INSPECT => {
            let report = inspect_transcript_file(lane, transcript_path).map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        THREAD_REPAIR => {
            let outcome = repair_damaged_transcript(lane, transcript_path, stamp).map_err(|e| e.to_string())?;
            serde_json::to_value(outcome).map_err(|e| e.to_string())
        }
        THREAD_FORK_FROM_DAMAGED => {
            let (forked_id, forked_path) = fork_target.ok_or_else(|| "fork target path is required".to_owned())?;
            let result = fork_from_damaged_transcript(lane, thread_id, transcript_path, forked_id, forked_path, stamp).map_err(|e| e.to_string())?;
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
        other => Err(format!("unsupported damage RPC method: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_repairs_truncated_tail_with_backup_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sess_1.jsonl");
        let content = b"{\"kind\":\"header\",\"id\":\"sess_1\"}\n{\"role\":\"user\",\"content\":\"hello\"}\n{\"role\":\"assistant\",\"content\":\"trun";
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &path, content).unwrap();

        let report = inspect_transcript_file(&easyhub_fsio::Unlaned, &path).unwrap();
        assert!(!report.healthy);
        assert!(report.repairable);
        assert_eq!(report.valid_records, 2);
        assert_eq!(report.damaged_line, Some(3));

        let outcome = repair_damaged_transcript(&easyhub_fsio::Unlaned, &path, "20270102").unwrap();
        let RepairOutcome::Repaired { valid_records, backup_path, discarded_bytes, .. } = outcome else {
            panic!("expected Repaired, got {outcome:?}");
        };
        assert_eq!(valid_records, 2);
        assert_eq!(discarded_bytes, b"{\"role\":\"assistant\",\"content\":\"trun".len());

        let backup_bytes = easyhub_fsio::read(&easyhub_fsio::Unlaned, Path::new(&backup_path)).unwrap();
        assert_eq!(backup_bytes, b"{\"role\":\"assistant\",\"content\":\"trun");

        let after = inspect_transcript_file(&easyhub_fsio::Unlaned, &path).unwrap();
        assert!(after.healthy);
        assert_eq!(after.valid_records, 2);
    }

    #[test]
    fn unrepairable_header_suggests_and_creates_clean_forked_session() {
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("sess_bad.jsonl");
        let forked = dir.path().join("sess_fork.jsonl");
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &broken, b"\xff\xfe{not json").unwrap();

        let outcome = repair_damaged_transcript(&easyhub_fsio::Unlaned, &broken, "t1").unwrap();
        assert!(matches!(outcome, RepairOutcome::Unrepairable { fork_suggested: true, .. }));

        let rpc = handle_damage_rpc(&easyhub_fsio::Unlaned, THREAD_FORK_FROM_DAMAGED, "sess_bad", &broken, Some(("sess_fork", &forked)), "t2").unwrap();
        assert_eq!(rpc["forkedThreadId"], "sess_fork");
        assert_eq!(rpc["recoveredRecords"], 0);
        let fork_report = inspect_transcript_file(&easyhub_fsio::Unlaned, &forked).unwrap();
        assert!(fork_report.healthy);
        assert_eq!(fork_report.valid_records, 1);
    }
}

//! Lightweight ACP rewind checkpoints (storing transcript offsets & digests instead of full
//! conversation copies) and bounded 3-day ACP log retention pruning.

use std::path::Path;

use easyhub_core_api::domain::common::AbsPath;
use serde_json::Value;
use serde_json::json;

use crate::files::TextFiles;

// WHY: Retain ACP diagnostic logs for 3 days so recent failures can be inspected without unbounded disk growth.
pub const LOG_RETENTION_DAYS: i64 = 3;
// WHY: Three days in milliseconds (`LOG_RETENTION_DAYS * 86_400_000`).
pub const LOG_RETENTION_MS: i64 = LOG_RETENTION_DAYS * 24 * 60 * 60 * 1_000;
// WHY: Cap rewind checkpoints retained per session journal so metadata stays bounded.
pub const MAX_REWIND_CHECKPOINTS: usize = 256;
// WHY: Fail-closed serialized byte limit for a rewind journal JSON payload (256 KiB).
pub const MAX_CHECKPOINT_JSON_BYTES: usize = 256 * 1024;
// WHY: Cap log entries inspected per retention pass (Fail-Closed).
pub const MAX_LOG_FILES_SCANNED: usize = 4_096;

/// Lightweight pointer to a conversation rewind point: stores ONLY turn/offset/digest metadata
/// rather than duplicating conversation messages or tool payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewindCheckpoint {
    pub checkpoint_id: String,
    pub turn_id: String,
    pub session_id: String,
    pub created_at_ms: i64,
    /// Number of conversation messages kept up to this checkpoint.
    pub message_count: usize,
    /// Byte offset into the append-only transcript file to slice back to on rewind.
    pub transcript_byte_offset: u64,
    /// Integrity digest over the prefix (not the conversation text itself).
    pub content_digest: String,
    pub prompt_digest: Option<String>,
    pub model: Option<String>,
}

impl RewindCheckpoint {
    pub fn to_json(&self) -> Value {
        json!({
            "checkpointId": self.checkpoint_id,
            "turnId": self.turn_id,
            "sessionId": self.session_id,
            "createdAtMs": self.created_at_ms,
            "messageCount": self.message_count,
            "transcriptByteOffset": self.transcript_byte_offset,
            "contentDigest": self.content_digest,
            "promptDigest": self.prompt_digest,
            "model": self.model,
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let str_field = |key: &str| obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        Some(Self {
            checkpoint_id: str_field("checkpointId")?,
            turn_id: str_field("turnId")?,
            session_id: str_field("sessionId")?,
            created_at_ms: obj.get("createdAtMs")?.as_i64()?,
            message_count: usize::try_from(obj.get("messageCount")?.as_u64()?).ok()?,
            transcript_byte_offset: obj.get("transcriptByteOffset")?.as_u64()?,
            content_digest: str_field("contentDigest")?,
            prompt_digest: str_field("promptDigest"),
            model: str_field("model"),
        })
    }
}

/// Target returned when rewinding a session to a lightweight checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewindTarget {
    pub checkpoint: RewindCheckpoint,
    pub discarded_checkpoints: usize,
}

/// Bounded journal of lightweight [`RewindCheckpoint`]s for one ACP session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RewindJournal {
    checkpoints: Vec<RewindCheckpoint>,
}

impl RewindJournal {
    pub fn len(&self) -> usize {
        self.checkpoints.len()
    }

    pub fn is_empty(&self) -> bool {
        self.checkpoints.is_empty()
    }

    pub fn checkpoints(&self) -> &[RewindCheckpoint] {
        &self.checkpoints
    }

    pub fn latest(&self) -> Option<&RewindCheckpoint> {
        self.checkpoints.last()
    }

    /// Appends a lightweight checkpoint (evicting the oldest if past [`MAX_REWIND_CHECKPOINTS`]).
    pub fn record(&mut self, checkpoint: RewindCheckpoint) {
        if let Some(existing) = self.checkpoints.iter_mut().find(|c| c.checkpoint_id == checkpoint.checkpoint_id) {
            *existing = checkpoint;
            return;
        }
        if self.checkpoints.len() >= MAX_REWIND_CHECKPOINTS {
            self.checkpoints.remove(0);
        }
        self.checkpoints.push(checkpoint);
    }

    /// Rewinds the journal to `checkpoint_id`, discarding all later checkpoints and returning the
    /// exact `(message_count, transcript_byte_offset)` target without copying conversation history.
    pub fn rewind_to(&mut self, checkpoint_id: &str) -> Option<RewindTarget> {
        let idx = self.checkpoints.iter().position(|c| c.checkpoint_id == checkpoint_id)?;
        let discarded = self.checkpoints.len().saturating_sub(idx + 1);
        self.checkpoints.truncate(idx + 1);
        Some(RewindTarget { checkpoint: self.checkpoints[idx].clone(), discarded_checkpoints: discarded })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "checkpoints": self.checkpoints.iter().map(RewindCheckpoint::to_json).collect::<Vec<_>>(),
        })
    }

    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.len() > MAX_CHECKPOINT_JSON_BYTES {
            return Err(format!("rewind checkpoint journal exceeds {MAX_CHECKPOINT_JSON_BYTES} byte limit"));
        }
        let value: Value = serde_json::from_slice(raw).map_err(|err| format!("invalid rewind checkpoint JSON: {err}"))?;
        let items = value.get("checkpoints").and_then(Value::as_array).ok_or_else(|| "rewind checkpoint journal missing checkpoints array".to_owned())?;
        let checkpoints = items.iter().take(MAX_REWIND_CHECKPOINTS).filter_map(RewindCheckpoint::from_json).collect();
        Ok(Self { checkpoints })
    }
}

/// Metadata for one candidate ACP log file evaluated for 3-day retention pruning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFileEntry {
    pub file_name: String,
    pub modified_at_ms: i64,
}

/// Summary of a 3-day ACP log retention sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogRetentionReport {
    pub deleted: Vec<String>,
    pub kept: Vec<String>,
    pub failed: Vec<(String, String)>,
}

fn is_safe_log_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.bytes().any(|b| b.is_ascii_control())
        && (name.ends_with(".log") || name.ends_with(".jsonl") || name.ends_with(".txt"))
}

/// Pure selector partitioning log files into `(expired, kept)` under the 3-day retention window.
/// Files strictly older than [`LOG_RETENTION_MS`] (`now_ms - modified_at_ms > LOG_RETENTION_MS`)
/// expire; files at or within the 3-day boundary and unsafe filenames are never selected for deletion.
pub fn select_expired_logs(entries: &[LogFileEntry], now_ms: i64) -> (Vec<String>, Vec<String>) {
    let mut expired = Vec::new();
    let mut kept = Vec::new();
    for entry in entries.iter().take(MAX_LOG_FILES_SCANNED) {
        if !is_safe_log_filename(&entry.file_name) {
            kept.push(entry.file_name.clone());
            continue;
        }
        let age_ms = now_ms.saturating_sub(entry.modified_at_ms);
        if age_ms > LOG_RETENTION_MS {
            expired.push(entry.file_name.clone());
        } else {
            kept.push(entry.file_name.clone());
        }
    }
    (expired, kept)
}

/// Deletes ACP log files older than 3 days inside `log_dir` through `files` (off the async runtime).
pub async fn prune_expired_logs(files: &dyn TextFiles, log_dir: &Path, entries: &[LogFileEntry], now_ms: i64) -> LogRetentionReport {
    let (expired, kept) = select_expired_logs(entries, now_ms);
    let mut report = LogRetentionReport { deleted: Vec::new(), kept, failed: Vec::new() };
    for file_name in expired {
        let Some(path) = AbsPath::new(log_dir.join(&file_name)) else {
            report.failed.push((file_name, "invalid log path".to_owned()));
            continue;
        };
        match files.remove_file(path).await {
            Ok(()) => report.deleted.push(file_name),
            Err(err) => report.failed.push((file_name, err)),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;

    #[derive(Default)]
    struct StubFiles {
        files: Mutex<HashMap<PathBuf, String>>,
    }

    #[async_trait]
    impl TextFiles for StubFiles {
        async fn read(&self, path: AbsPath) -> Result<String, String> {
            self.files.lock().unwrap().get(path.as_path()).cloned().ok_or_else(|| "missing".to_owned())
        }
        async fn resolved(&self, path: AbsPath) -> Result<AbsPath, String> {
            Ok(path)
        }
        async fn create(&self, path: AbsPath, text: String) -> Result<(), String> {
            self.files.lock().unwrap().insert(path.as_path().to_path_buf(), text);
            Ok(())
        }
        async fn make_folder(&self, _: AbsPath) -> Result<(), String> {
            Ok(())
        }
        async fn remove_folder(&self, _: AbsPath) -> Result<(), String> {
            Ok(())
        }
        async fn folders(&self, _: AbsPath) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
        async fn replace(&self, path: AbsPath, text: String) -> Result<(), String> {
            self.files.lock().unwrap().insert(path.as_path().to_path_buf(), text);
            Ok(())
        }
        async fn remove_file(&self, path: AbsPath) -> Result<(), String> {
            self.files.lock().unwrap().remove(path.as_path());
            Ok(())
        }
        async fn is_file(&self, path: AbsPath) -> bool {
            self.files.lock().unwrap().contains_key(path.as_path())
        }
    }

    #[test]
    fn lightweight_rewind_checkpoints_store_offsets_without_copying_conversation() {
        let mut journal = RewindJournal::default();
        // Simulate a 2 MiB conversation transcript represented only by byte offset + prefix digest.
        let cp1 = RewindCheckpoint {
            checkpoint_id: "cp-1".into(),
            turn_id: "turn-1".into(),
            session_id: "sess-1".into(),
            created_at_ms: 1_000,
            message_count: 12,
            transcript_byte_offset: 512_000,
            content_digest: crate::session::digest("prefix-1"),
            prompt_digest: Some("p1".into()),
            model: Some("gemini-4-neon".into()),
        };
        let cp2 = RewindCheckpoint {
            checkpoint_id: "cp-2".into(),
            turn_id: "turn-2".into(),
            session_id: "sess-1".into(),
            created_at_ms: 2_000,
            message_count: 40,
            transcript_byte_offset: 2_097_152,
            content_digest: crate::session::digest("prefix-2"),
            prompt_digest: Some("p1".into()),
            model: Some("gemini-4-neon".into()),
        };
        journal.record(cp1.clone());
        journal.record(cp2);

        let encoded = journal.to_json().to_string();
        assert!(encoded.len() < 1_024, "lightweight checkpoint journal must stay tiny (no conversation copy): {} bytes", encoded.len());
        let mut reloaded = RewindJournal::from_json_bytes(encoded.as_bytes()).unwrap();
        assert_eq!(reloaded.len(), 2);

        let target = reloaded.rewind_to("cp-1").expect("rewind target");
        assert_eq!(target.checkpoint, cp1);
        assert_eq!(target.discarded_checkpoints, 1);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded.latest(), Some(&cp1));

        let huge = vec![b' '; MAX_CHECKPOINT_JSON_BYTES + 1];
        assert!(RewindJournal::from_json_bytes(&huge).is_err());
    }

    #[tokio::test]
    async fn acp_logs_are_retained_for_3_days_and_older_logs_are_pruned() {
        let now = 10 * 24 * 60 * 60 * 1_000_i64;
        let log_dir = std::env::temp_dir().join("easyhub-acp-logs-test");
        let files = StubFiles::default();
        let entries = vec![
            LogFileEntry { file_name: "old-4d.log".into(), modified_at_ms: now - (LOG_RETENTION_MS + 1_000) },
            LogFileEntry { file_name: "boundary-3d.log".into(), modified_at_ms: now - LOG_RETENTION_MS },
            LogFileEntry { file_name: "fresh-1d.jsonl".into(), modified_at_ms: now - 86_400_000 },
            LogFileEntry { file_name: "../escape.log".into(), modified_at_ms: 0 },
            LogFileEntry { file_name: "config.json".into(), modified_at_ms: 0 },
        ];
        for e in &entries {
            if !e.file_name.contains("..") {
                files.files.lock().unwrap().insert(log_dir.join(&e.file_name), "x".into());
            }
        }

        let report = prune_expired_logs(&files, &log_dir, &entries, now).await;
        assert_eq!(report.deleted, vec!["old-4d.log"]);
        assert_eq!(report.kept, vec!["boundary-3d.log", "fresh-1d.jsonl", "../escape.log", "config.json"]);
        assert!(report.failed.is_empty());
        assert!(!files.files.lock().unwrap().contains_key(&log_dir.join("old-4d.log")));
        assert!(files.files.lock().unwrap().contains_key(&log_dir.join("boundary-3d.log")));
        assert!(files.files.lock().unwrap().contains_key(&log_dir.join("fresh-1d.jsonl")));
    }
}

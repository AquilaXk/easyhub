//! Durable carry-forward reapply state created by a `force_restore` undo.
//!
//! When a user force-restores over hand-edited files, the shadow snapshot engine saves a
//! GC-pinned `overwritten` backup commit before modifying disk. Storing the reference here
//! lets a later `reapply` action recover those overwritten edits even after subsequent turns
//! have started and completed.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use serde_json::json;

use super::patch::clean;
use super::ports::ReviewDisk;
use super::store::session_hash;

/// Persisted handle for a `force_restore` backup that carries forward across later turns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReapplyEntry {
    pub session_id: String,
    pub checkpoint_id: String,
    pub worktree: String,
    pub overwritten_commit: String,
    pub overwritten_ref: String,
    pub paths: Vec<String>,
    pub created_at_ms: u64,
}

impl ReapplyEntry {
    pub fn to_json(&self) -> Value {
        json!({
            "sessionId": self.session_id,
            "checkpointId": self.checkpoint_id,
            "worktree": self.worktree,
            "overwrittenCommit": self.overwritten_commit,
            "overwrittenRef": self.overwritten_ref,
            "paths": self.paths,
            "createdAtMs": self.created_at_ms,
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let str_field = |k: &str| value.get(k).and_then(Value::as_str).map(str::to_owned);
        let paths =
            value.get("paths").and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        Some(Self {
            session_id: str_field("sessionId")?,
            checkpoint_id: str_field("checkpointId")?,
            worktree: str_field("worktree")?,
            overwritten_commit: str_field("overwrittenCommit")?,
            overwritten_ref: str_field("overwrittenRef")?,
            paths,
            created_at_ms: value.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

/// Per-session durable reapply ledger under `<data>/turn-snapshots/reapply/<hash>.json`.
pub(super) struct ReapplyStore {
    disk: Arc<dyn ReviewDisk>,
    root: PathBuf,
}

impl ReapplyStore {
    pub(super) fn new(disk: Arc<dyn ReviewDisk>, data_dir: &Path) -> Self {
        Self { disk, root: data_dir.join("turn-snapshots").join("reapply") }
    }

    fn path_for(&self, session_id: &str) -> PathBuf {
        self.root.join(format!("{}.json", session_hash(session_id)))
    }

    pub(super) async fn save(&self, entry: &ReapplyEntry) -> std::io::Result<()> {
        let id = clean(&entry.session_id);
        if id.is_empty() {
            return Ok(());
        }
        self.disk.create_dir_all(&self.root).await?;
        let bytes = serde_json::to_vec(&entry.to_json()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        self.disk.write_atomic(&self.path_for(id), bytes).await
    }

    pub(super) async fn load(&self, session_id: &str) -> Option<ReapplyEntry> {
        let id = clean(session_id);
        if id.is_empty() {
            return None;
        }
        let bytes = self.disk.read(&self.path_for(id)).await.ok()??;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        let entry = ReapplyEntry::from_json(&value)?;
        (clean(&entry.session_id) == id).then_some(entry)
    }

    pub(super) async fn clear(&self, session_id: &str) -> std::io::Result<()> {
        let id = clean(session_id);
        if id.is_empty() {
            return Ok(());
        }
        self.disk.remove(&self.path_for(id)).await
    }
}

//! Project checkpoint storage accounting, safe clear-all, and unreferenced pruning.
//!
//! Operates strictly inside `<data>/turn-snapshots` and `<data>/turn-worktree-snapshots-v1`:
//! never touches workspace files, conversation logs, user `.git` repositories, or active turns.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use easyhub_core_api::turn_review::ReviewError;
use serde_json::Value;
use serde_json::json;

use super::patch::clean;
use super::ports::ReadFs;
use super::ports::ReviewDisk;
use super::store::session_hash;

// WHY: bounds recursive checkpoint storage walks against pathological or cyclic directory trees.
const MAX_CHECKPOINT_SCAN_DEPTH: usize = 32;
// WHY: bounds total filesystem entries visited while measuring checkpoint storage usage.
const MAX_CHECKPOINT_SCAN_ENTRIES: usize = 100_000;

/// Aggregate disk footprint of project checkpoints (shadow repos + per-session turn records).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckpointStorageUsage {
    pub total_bytes: u64,
    pub shadow_repo_bytes: u64,
    pub change_record_bytes: u64,
    pub shadow_repo_count: usize,
    pub session_record_count: usize,
}

impl CheckpointStorageUsage {
    pub fn to_json(&self) -> Value {
        json!({
            "totalBytes": self.total_bytes,
            "shadowRepoBytes": self.shadow_repo_bytes,
            "changeRecordBytes": self.change_record_bytes,
            "shadowRepoCount": self.shadow_repo_count,
            "sessionRecordCount": self.session_record_count,
        })
    }
}

/// Summary returned after safely clearing checkpoint storage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClearCheckpointsReport {
    pub removed_shadow_repos: usize,
    pub removed_session_records: usize,
    pub skipped_active_sessions: usize,
    pub freed_bytes: u64,
}

impl ClearCheckpointsReport {
    pub fn to_json(&self) -> Value {
        json!({
            "removedShadowRepos": self.removed_shadow_repos,
            "removedSessionRecords": self.removed_session_records,
            "skippedActiveSessions": self.skipped_active_sessions,
            "freedBytes": self.freed_bytes,
        })
    }
}

/// Summary returned after pruning checkpoints belonging to deleted sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PruneCheckpointsReport {
    pub removed_session_records: usize,
    pub removed_shadow_repos: usize,
    pub freed_bytes: u64,
}

impl PruneCheckpointsReport {
    pub fn to_json(&self) -> Value {
        json!({
            "removedSessionRecords": self.removed_session_records,
            "removedShadowRepos": self.removed_shadow_repos,
            "freedBytes": self.freed_bytes,
        })
    }
}

fn dir_bytes_sync(fs: &dyn ReadFs, root: &Path) -> std::io::Result<u64> {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    let mut total = 0u64;
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_CHECKPOINT_SCAN_DEPTH {
            return Err(std::io::Error::other("checkpoint scan depth limit exceeded"));
        }
        let entries = fs.list(&dir)?;
        for (name, is_file, is_dir) in entries {
            visited += 1;
            if visited > MAX_CHECKPOINT_SCAN_ENTRIES {
                return Err(std::io::Error::other("checkpoint scan entry limit exceeded"));
            }
            let child = dir.join(name);
            if is_dir {
                stack.push((child, depth + 1));
            } else if is_file && let Some(stamp) = fs.stat(&child)? {
                total = total.saturating_add(stamp.size);
            }
        }
    }
    Ok(total)
}

async fn dir_bytes(disk: &dyn ReviewDisk, root: &Path) -> Result<u64, ReviewError> {
    let target = root.to_path_buf();
    let result: Arc<Mutex<Option<std::io::Result<u64>>>> = Arc::new(Mutex::new(None));
    let out = Arc::clone(&result);
    disk.blocking_read(Box::new(move |fs: &dyn ReadFs| {
        let measured = dir_bytes_sync(fs, &target);
        *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(measured);
    }))
    .await
    .map_err(|e| ReviewError::new(format!("checkpoint usage scan failed: {e}")))?;
    let taken = result.lock().unwrap_or_else(|e| e.into_inner()).take();
    match taken {
        Some(Ok(bytes)) => Ok(bytes),
        Some(Err(err)) => Err(ReviewError::new(format!("checkpoint usage scan failed: {err}"))),
        None => Err(ReviewError::new("checkpoint usage scan did not complete")),
    }
}

fn hash_stem(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".jsonl").or_else(|| name.strip_suffix(".json"))?;
    (stem.len() == 24 && stem.bytes().all(|b| b.is_ascii_hexdigit())).then_some(stem)
}

/// Computes total checkpoint storage usage under `data_dir` without blocking async worker threads.
pub(super) async fn compute_checkpoint_storage_usage(disk: &dyn ReviewDisk, data_dir: &Path) -> Result<CheckpointStorageUsage, ReviewError> {
    let shadow_dir = data_dir.join("turn-worktree-snapshots-v1");
    let snapshots_dir = data_dir.join("turn-snapshots");
    let shadow_entries = disk.list(&shadow_dir).await.unwrap_or_default();
    let mut shadow_repo_count = 0usize;
    for (name, _) in &shadow_entries {
        if disk.is_dir(&shadow_dir.join(name)).await {
            shadow_repo_count += 1;
        }
    }
    let snapshot_entries = disk.list(&snapshots_dir).await.unwrap_or_default();
    let changes_entries = disk.list(&snapshots_dir.join("changes")).await.unwrap_or_default();
    let mut hashes: HashSet<String> = HashSet::new();
    for (name, _) in snapshot_entries.iter().chain(changes_entries.iter()) {
        if let Some(stem) = hash_stem(name) {
            hashes.insert(stem.to_owned());
        }
    }
    let shadow_repo_bytes = dir_bytes(disk, &shadow_dir).await?;
    let change_record_bytes = dir_bytes(disk, &snapshots_dir).await?;
    Ok(CheckpointStorageUsage {
        total_bytes: shadow_repo_bytes.saturating_add(change_record_bytes),
        shadow_repo_bytes,
        change_record_bytes,
        shadow_repo_count,
        session_record_count: hashes.len(),
    })
}

/// Safely removes checkpoint files and shadow repos not referenced by `protected_sessions` or
/// `protected_shadow_dirs`. Never touches workspace files, transcripts, or user `.git` dirs.
pub(super) async fn clear_checkpoints_storage(
    disk: &dyn ReviewDisk,
    data_dir: &Path,
    protected_sessions: &HashSet<String>,
    protected_shadow_dirs: &HashSet<PathBuf>,
) -> Result<ClearCheckpointsReport, ReviewError> {
    let protected_hashes: HashSet<String> = protected_sessions.iter().map(|s| session_hash(clean(s))).collect();
    let snapshots_dir = data_dir.join("turn-snapshots");
    let shadow_dir = data_dir.join("turn-worktree-snapshots-v1");
    let mut removed_hashes: HashSet<String> = HashSet::new();
    let mut skipped_hashes: HashSet<String> = HashSet::new();
    let mut freed_bytes = 0u64;

    for dir in [snapshots_dir.clone(), snapshots_dir.join("changes"), snapshots_dir.join("cleared"), snapshots_dir.join("reapply")] {
        let entries = disk.list(&dir).await.unwrap_or_default();
        for (name, stamp) in entries {
            let Some(stem) = hash_stem(&name) else {
                continue;
            };
            if protected_hashes.contains(stem) {
                skipped_hashes.insert(stem.to_owned());
                continue;
            }
            let path = dir.join(&name);
            if disk.remove(&path).await.is_ok() {
                removed_hashes.insert(stem.to_owned());
                freed_bytes = freed_bytes.saturating_add(stamp.size);
            }
        }
    }

    let mut removed_shadow_repos = 0usize;
    let shadow_entries = disk.list(&shadow_dir).await.unwrap_or_default();
    for (name, _) in shadow_entries {
        let repo_path = shadow_dir.join(&name);
        if !disk.is_dir(&repo_path).await || protected_shadow_dirs.contains(&repo_path) {
            continue;
        }
        let repo_bytes = dir_bytes(disk, &repo_path).await.unwrap_or(0);
        if disk.remove_tree(&repo_path).await.is_ok() {
            removed_shadow_repos += 1;
            freed_bytes = freed_bytes.saturating_add(repo_bytes);
        }
    }

    Ok(ClearCheckpointsReport {
        removed_shadow_repos,
        removed_session_records: removed_hashes.len(),
        skipped_active_sessions: skipped_hashes.len().max(protected_sessions.len()),
        freed_bytes,
    })
}

/// Removes checkpoint records for deleted sessions not in `live_session_ids`, plus shadow repos
/// whose directory path is not in `live_shadow_dirs`.
pub(super) async fn prune_unreferenced_storage(
    disk: &dyn ReviewDisk,
    data_dir: &Path,
    live_session_ids: &HashSet<String>,
    live_shadow_dirs: &HashSet<PathBuf>,
) -> Result<PruneCheckpointsReport, ReviewError> {
    let report = clear_checkpoints_storage(disk, data_dir, live_session_ids, live_shadow_dirs).await?;
    Ok(PruneCheckpointsReport {
        removed_session_records: report.removed_session_records,
        removed_shadow_repos: report.removed_shadow_repos,
        freed_bytes: report.freed_bytes,
    })
}

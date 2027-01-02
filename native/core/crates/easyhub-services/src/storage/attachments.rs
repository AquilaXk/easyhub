//! Symlink-safe conversation attachment reference scanning and non-blocking old-attachment cleanup.
//!
//! Before declaring any stored attachment or image safe to delete, this scanner follows symlinked
//! conversation directories (with canonical-path cycle protection and explicit depth/entry/byte
//! bounds) so live references stored behind symlinks are always discovered. Any unreadable or
//! broken conversation source fails closed: candidate images whose liveness could not be proven
//! are reported explicitly in [`AttachmentCleanupPlan::uncheckable_images`] and never deleted.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use easyhub_fsio::{ReadProof, WriteProof};
use easyhub_rt::{CancellationToken, InLane, LaneToken};
use serde::{Deserialize, Serialize};

// WHY: bounds recursive traversal depth when following conversation directories and symlinks.
const MAX_CONVERSATION_SCAN_DEPTH: usize = 24;
// WHY: bounds total filesystem entries visited in one conversation scan against hostile trees.
const MAX_CONVERSATION_SCAN_ENTRIES: usize = 65_536;
// WHY: bounds bytes read per conversation transcript/log file during attachment reference scanning.
const MAX_CONVERSATION_FILE_BYTES: u64 = 16 * 1024 * 1024;
// WHY: bounds deletion work per lane job so old attachment cleanup yields between batches and
// never stalls other sessions or log appends.
pub const ATTACHMENT_CLEANUP_BATCH_SIZE: usize = 32;

/// A conversation directory or file that could not be inspected completely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UncheckableSource {
    pub path: PathBuf,
    pub reason: String,
}

/// An attachment/image whose liveness could not be verified and therefore must not be deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UncheckableAttachment {
    pub id: String,
    pub path: PathBuf,
    pub reason: String,
}

/// Result of inspecting conversation roots and stored attachment files before deletion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCleanupPlan {
    pub referenced_ids: HashSet<String>,
    pub safe_to_delete: Vec<PathBuf>,
    pub skipped_recent: Vec<PathBuf>,
    pub uncheckable_sources: Vec<UncheckableSource>,
    pub uncheckable_images: Vec<UncheckableAttachment>,
}

/// Outcome of executing non-blocking old-attachment cleanup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCleanupReport {
    pub deleted_paths: Vec<PathBuf>,
    pub reclaimed_bytes: u64,
    pub skipped_recent: usize,
    pub uncheckable_sources: Vec<UncheckableSource>,
    pub uncheckable_images: Vec<UncheckableAttachment>,
    pub batches_run: usize,
    pub cancelled: bool,
}

struct ScanState {
    visited_dirs: HashSet<PathBuf>,
    visited_entries: usize,
    referenced_ids: HashSet<String>,
    uncheckable_sources: Vec<UncheckableSource>,
}

impl ScanState {
    fn new() -> Self {
        Self { visited_dirs: HashSet::new(), visited_entries: 0, referenced_ids: HashSet::new(), uncheckable_sources: Vec::new() }
    }
}

/// Scans `conversations_root` (following symlinked conversation directories and files with cycle
/// detection) and classifies every candidate file under `attachments_root` into live, recent,
/// safe-to-delete, or explicitly uncheckable images.
pub fn plan_attachment_cleanup<P: ReadProof>(
    proof: &P,
    conversations_root: &Path,
    attachments_root: &Path,
    min_age: Duration,
    now_ms: i64,
) -> AttachmentCleanupPlan {
    let mut plan = AttachmentCleanupPlan::default();
    let candidates = collect_attachment_candidates(proof, attachments_root, &mut plan.uncheckable_images);
    if candidates.is_empty() {
        return plan;
    }

    let candidate_ids: HashSet<String> = candidates.iter().map(|(id, _, _)| id.clone()).collect();
    let mut scan = ScanState::new();
    match easyhub_fsio::metadata(proof, conversations_root) {
        Ok(meta) if meta.is_dir() => {
            scan_conversation_dir(proof, conversations_root, 0, &candidate_ids, &mut scan);
        }
        Ok(_) => {
            scan.uncheckable_sources
                .push(UncheckableSource { path: conversations_root.to_path_buf(), reason: "conversations root is not a directory".to_owned() });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Check whether the root itself is a broken symlink before treating it as empty.
            if easyhub_fsio::symlink_metadata(proof, conversations_root).is_ok() {
                scan.uncheckable_sources
                    .push(UncheckableSource { path: conversations_root.to_path_buf(), reason: format!("broken symlink at conversations root: {err}") });
            }
        }
        Err(err) => {
            scan.uncheckable_sources
                .push(UncheckableSource { path: conversations_root.to_path_buf(), reason: format!("cannot inspect conversations root: {err}") });
        }
    }

    plan.referenced_ids = scan.referenced_ids;
    plan.uncheckable_sources = scan.uncheckable_sources;
    let min_age_ms = i64::try_from(min_age.as_millis()).unwrap_or(i64::MAX);
    let incomplete_scan_reason = (!plan.uncheckable_sources.is_empty()).then(|| {
        format!("conversation scan incomplete ({} uncheckable source(s), e.g. {})", plan.uncheckable_sources.len(), plan.uncheckable_sources[0].reason)
    });

    for (id, path, mtime_ms) in candidates {
        if plan.referenced_ids.contains(&id) {
            continue;
        }
        if let Some(reason) = &incomplete_scan_reason {
            plan.uncheckable_images.push(UncheckableAttachment { id, path, reason: reason.clone() });
            continue;
        }
        let Some(modified_ms) = mtime_ms else {
            plan.uncheckable_images.push(UncheckableAttachment { id, path, reason: "attachment modification time could not be read".to_owned() });
            continue;
        };
        if now_ms.saturating_sub(modified_ms) < min_age_ms {
            plan.skipped_recent.push(path);
            continue;
        }
        plan.safe_to_delete.push(path);
    }
    plan
}

/// Lists candidate attachment files under `attachments_root`, reporting symlinks or unreadable
/// entries explicitly as uncheckable images so they are never deleted.
fn collect_attachment_candidates<P: ReadProof>(
    proof: &P,
    attachments_root: &Path,
    uncheckable_images: &mut Vec<UncheckableAttachment>,
) -> Vec<(String, PathBuf, Option<i64>)> {
    let mut out = Vec::new();
    let mut stack = vec![(attachments_root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_CONVERSATION_SCAN_DEPTH || visited >= MAX_CONVERSATION_SCAN_ENTRIES {
            uncheckable_images.push(UncheckableAttachment {
                id: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path: dir,
                reason: "attachment traversal limit exceeded".to_owned(),
            });
            continue;
        }
        let entries = match easyhub_fsio::read_dir(proof, &dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && depth == 0 => return out,
            Err(err) => {
                uncheckable_images.push(UncheckableAttachment {
                    id: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    path: dir,
                    reason: format!("cannot read attachments directory: {err}"),
                });
                continue;
            }
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries {
            visited += 1;
            match entry {
                Ok(e) => children.push(e.path()),
                Err(err) => uncheckable_images.push(UncheckableAttachment {
                    id: String::new(),
                    path: dir.clone(),
                    reason: format!("cannot read attachment entry: {err}"),
                }),
            }
        }
        children.sort();
        for child in children {
            let id = attachment_id_for(&child);
            let meta = match easyhub_fsio::symlink_metadata(proof, &child) {
                Ok(meta) => meta,
                Err(err) => {
                    uncheckable_images.push(UncheckableAttachment { id, path: child, reason: format!("cannot stat attachment: {err}") });
                    continue;
                }
            };
            if meta.file_type().is_symlink() {
                uncheckable_images.push(UncheckableAttachment {
                    id,
                    path: child,
                    reason: "attachment path is a symlink and cannot be safely deleted".to_owned(),
                });
                continue;
            }
            if meta.is_dir() {
                stack.push((child, depth + 1));
            } else if meta.is_file() {
                let mtime_ms = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).and_then(|d| i64::try_from(d.as_millis()).ok());
                out.push((id, child, mtime_ms));
            }
        }
    }
    out
}

fn attachment_id_for(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn scan_conversation_dir<P: ReadProof>(proof: &P, dir: &Path, depth: usize, candidate_ids: &HashSet<String>, state: &mut ScanState) {
    if depth > MAX_CONVERSATION_SCAN_DEPTH {
        state.uncheckable_sources.push(UncheckableSource { path: dir.to_path_buf(), reason: "conversation directory depth limit exceeded".to_owned() });
        return;
    }
    let canonical = match easyhub_fsio::canonicalize(proof, dir) {
        Ok(path) => path,
        Err(err) => {
            state.uncheckable_sources.push(UncheckableSource { path: dir.to_path_buf(), reason: format!("cannot resolve conversation directory: {err}") });
            return;
        }
    };
    if !state.visited_dirs.insert(canonical) {
        return;
    }
    let entries = match easyhub_fsio::read_dir(proof, dir) {
        Ok(entries) => entries,
        Err(err) => {
            state.uncheckable_sources.push(UncheckableSource { path: dir.to_path_buf(), reason: format!("cannot read conversation directory: {err}") });
            return;
        }
    };
    let mut children = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) => children.push(e.path()),
            Err(err) => state.uncheckable_sources.push(UncheckableSource { path: dir.to_path_buf(), reason: format!("cannot read conversation entry: {err}") }),
        }
    }
    children.sort();
    for child in children {
        state.visited_entries += 1;
        if state.visited_entries > MAX_CONVERSATION_SCAN_ENTRIES {
            state.uncheckable_sources.push(UncheckableSource { path: child, reason: "conversation scan entry limit exceeded".to_owned() });
            return;
        }
        // Follow symlinks deliberately via `metadata` so symlinked conversation directories
        // and symlinked transcript files are inspected before declaring attachments unused.
        let meta = match easyhub_fsio::metadata(proof, &child) {
            Ok(meta) => meta,
            Err(err) => {
                state.uncheckable_sources.push(UncheckableSource { path: child, reason: format!("cannot follow conversation path: {err}") });
                continue;
            }
        };
        if meta.is_dir() {
            scan_conversation_dir(proof, &child, depth + 1, candidate_ids, state);
        } else if meta.is_file() {
            scan_conversation_file(proof, &child, meta.len(), candidate_ids, state);
        }
    }
}

fn scan_conversation_file<P: ReadProof>(proof: &P, path: &Path, len: u64, candidate_ids: &HashSet<String>, state: &mut ScanState) {
    if len > MAX_CONVERSATION_FILE_BYTES {
        state.uncheckable_sources.push(UncheckableSource {
            path: path.to_path_buf(),
            reason: format!("conversation file exceeds scan limit ({len} > {MAX_CONVERSATION_FILE_BYTES} bytes)"),
        });
        return;
    }
    let mut file = match easyhub_fsio::File::open(proof, path) {
        Ok(file) => file,
        Err(err) => {
            state.uncheckable_sources.push(UncheckableSource { path: path.to_path_buf(), reason: format!("cannot open conversation file: {err}") });
            return;
        }
    };
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0).min(64 * 1024));
    if let Err(err) = file.by_ref().take(MAX_CONVERSATION_FILE_BYTES + 1).read_to_end(&mut bytes) {
        state.uncheckable_sources.push(UncheckableSource { path: path.to_path_buf(), reason: format!("cannot read conversation file: {err}") });
        return;
    }
    if bytes.len() as u64 > MAX_CONVERSATION_FILE_BYTES {
        state
            .uncheckable_sources
            .push(UncheckableSource { path: path.to_path_buf(), reason: "conversation file grew beyond scan limit while reading".to_owned() });
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    for id in candidate_ids {
        if state.referenced_ids.contains(id) {
            continue;
        }
        let stem = Path::new(id).file_stem().and_then(|s| s.to_str()).filter(|s| s.len() >= 8);
        if text.contains(id.as_str()) || stem.is_some_and(|s| text.contains(s)) {
            state.referenced_ids.insert(id.clone());
        }
    }
}

/// Runs old-attachment cleanup asynchronously in bounded batches on `lane`, yielding between
/// batches and honoring `cancel` so cleanup never stalls other sessions or log appends.
pub async fn cleanup_old_attachments_nonblocking<L>(
    lane: L,
    conversations_root: PathBuf,
    attachments_root: PathBuf,
    min_age: Duration,
    now_ms: Option<i64>,
    cancel: &CancellationToken,
) -> AttachmentCleanupReport
where
    L: LaneToken,
    InLane<L>: WriteProof,
{
    let mut report = AttachmentCleanupReport::default();
    if cancel.is_cancelled() {
        report.cancelled = true;
        return report;
    }
    let now_ms = now_ms.unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok()).unwrap_or(0));
    let scan_conversations = conversations_root.clone();
    let scan_attachments = attachments_root.clone();
    let plan = match lane.submit_wait(cancel, move |proof| plan_attachment_cleanup(proof, &scan_conversations, &scan_attachments, min_age, now_ms)).await {
        Ok(job) => match job.await {
            Ok(plan) => plan,
            Err(_) => {
                report.cancelled = cancel.is_cancelled();
                return report;
            }
        },
        Err(_) => {
            report.cancelled = cancel.is_cancelled();
            return report;
        }
    };

    report.skipped_recent = plan.skipped_recent.len();
    report.uncheckable_sources = plan.uncheckable_sources;
    report.uncheckable_images = plan.uncheckable_images;

    for chunk in plan.safe_to_delete.chunks(ATTACHMENT_CLEANUP_BATCH_SIZE) {
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let batch = chunk.to_vec();
        let outcome = match lane
            .submit_wait(cancel, move |proof| {
                let mut deleted = Vec::new();
                let mut bytes = 0u64;
                let mut uncheckable = Vec::new();
                for path in batch {
                    let meta = match easyhub_fsio::symlink_metadata(proof, &path) {
                        Ok(meta) => meta,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => {
                            uncheckable.push(UncheckableAttachment {
                                id: attachment_id_for(&path),
                                path,
                                reason: format!("cannot stat attachment before delete: {err}"),
                            });
                            continue;
                        }
                    };
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        uncheckable.push(UncheckableAttachment {
                            id: attachment_id_for(&path),
                            path,
                            reason: "attachment became a symlink or non-regular file before delete".to_owned(),
                        });
                        continue;
                    }
                    let size = meta.len();
                    if easyhub_fsio::remove_file(proof, &path).is_ok() {
                        deleted.push(path);
                        bytes = bytes.saturating_add(size);
                    }
                }
                (deleted, bytes, uncheckable)
            })
            .await
        {
            Ok(job) => match job.await {
                Ok(outcome) => outcome,
                Err(_) => {
                    report.cancelled = cancel.is_cancelled();
                    break;
                }
            },
            Err(_) => {
                report.cancelled = cancel.is_cancelled();
                break;
            }
        };
        report.batches_run += 1;
        report.deleted_paths.extend(outcome.0);
        report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(outcome.1);
        report.uncheckable_images.extend(outcome.2);
        // Yield back to the async runtime between batches so active sessions and log writes progress smoothly.
        tokio::task::yield_now().await;
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn follows_symlinked_conversation_directories_before_declaring_attachments_safe_to_delete() {
        let dir = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;

        let conversations = dir.path().join("conversations");
        let attachments = dir.path().join("attachments");
        easyhub_fsio::create_dir_all(proof, &conversations).unwrap();
        easyhub_fsio::create_dir_all(proof, &attachments).unwrap();

        let linked_conv_target = external.path().join("conv-real");
        easyhub_fsio::create_dir_all(proof, &linked_conv_target).unwrap();
        easyhub_fsio::write(proof, linked_conv_target.join("log.jsonl"), b"{\"image\":\"live_image_001.png\"}\n").unwrap();
        easyhub_fsio::symlink_dir(proof, &linked_conv_target, conversations.join("conv-symlink")).unwrap();

        let live_img = attachments.join("live_image_001.png");
        let orphan_img = attachments.join("orphan_image_002.png");
        easyhub_fsio::write(proof, &live_img, b"live-png-bytes").unwrap();
        easyhub_fsio::write(proof, &orphan_img, b"orphan-png-bytes").unwrap();

        let future_now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + 86_400_000;
        let plan = plan_attachment_cleanup(proof, &conversations, &attachments, Duration::from_secs(60), future_now_ms);
        assert!(plan.uncheckable_sources.is_empty(), "{:?}", plan.uncheckable_sources);
        assert!(plan.uncheckable_images.is_empty(), "{:?}", plan.uncheckable_images);
        assert!(plan.referenced_ids.contains("live_image_001.png"));
        assert_eq!(plan.safe_to_delete, vec![orphan_img]);
    }

    #[cfg(unix)]
    #[test]
    fn broken_symlink_in_conversations_reports_uncheckable_images_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;

        let conversations = dir.path().join("conversations");
        let attachments = dir.path().join("attachments");
        easyhub_fsio::create_dir_all(proof, &conversations).unwrap();
        easyhub_fsio::create_dir_all(proof, &attachments).unwrap();

        easyhub_fsio::symlink_dir(proof, dir.path().join("does-not-exist"), conversations.join("broken-conv")).unwrap();
        let img = attachments.join("maybe_live_img.png");
        easyhub_fsio::write(proof, &img, b"png").unwrap();

        let future_now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + 86_400_000;
        let plan = plan_attachment_cleanup(proof, &conversations, &attachments, Duration::from_secs(60), future_now_ms);
        assert!(plan.safe_to_delete.is_empty(), "must never delete when a symlinked conversation cannot be inspected");
        assert_eq!(plan.uncheckable_sources.len(), 1);
        assert_eq!(plan.uncheckable_images.len(), 1);
        assert_eq!(plan.uncheckable_images[0].id, "maybe_live_img.png");
    }

    #[tokio::test]
    async fn nonblocking_cleanup_processes_in_batches_and_yields_without_stalling_peers() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let conversations = dir.path().join("conversations");
        let attachments = dir.path().join("attachments");
        easyhub_fsio::create_dir_all(proof, &conversations).unwrap();
        easyhub_fsio::create_dir_all(proof, &attachments).unwrap();

        let total = ATTACHMENT_CLEANUP_BATCH_SIZE + 5;
        for i in 0..total {
            easyhub_fsio::write(proof, attachments.join(format!("old_{i:04}.png")), vec![b'x'; 16]).unwrap();
        }
        let lane = easyhub_rt::testing::tokens().maintenance_io;
        let future_now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + 86_400_000;
        let cancel = CancellationToken::new();

        let peer_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = peer_ran.clone();
        let peer = tokio::spawn(async move {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let report = cleanup_old_attachments_nonblocking(lane, conversations, attachments, Duration::from_secs(60), Some(future_now_ms), &cancel).await;
        peer.await.unwrap();

        assert!(peer_ran.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!report.cancelled);
        assert_eq!(report.deleted_paths.len(), total);
        assert_eq!(report.batches_run, 2);
        assert_eq!(report.reclaimed_bytes, (total * 16) as u64);
    }
}

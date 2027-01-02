//! Asynchronous rename-and-delete worktree cleanup, unique gitignored file protection,
//! and bounded cleanup queue accounting (never reporting a full queue as "nothing to free").

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use easyhub_rt::MaintenanceIo;
use easyhub_rt::TaskClass;
use sha2::Digest;
use sha2::Sha256;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::error::ScmFailure;
use crate::repo::in_lane;
use crate::worktree::housekeeping;
use crate::worktree::names::managed_root;
use crate::worktree::registry::WorktreeRecord;

// WHY: Hidden staging directory under each repository's managed root for O(1) rename-before-delete.
pub const TRASH_DIR: &str = ".trash";
// WHY: Upper bound on concurrently queued background directory deletions so disk I/O stays bounded.
pub const MAX_PENDING_TRASH_DELETES: usize = 64;
// WHY: Bound ignored-directory traversal entries so huge untracked trees fail closed instead of hanging cleanup.
const MAX_IGNORED_SCAN_ENTRIES: usize = 8_192;
// WHY: Cap single-file hash reads for uniqueness comparison; larger ignored files fail closed as unique.
const MAX_IGNORED_HASH_BYTES: u64 = 16 * 1024 * 1024;
// WHY: Cache directory marker defined by the Cache Directory Tagging Specification.
const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

static TRASH_SEQ: AtomicU64 = AtomicU64::new(1);

/// Result of staging a worktree folder into `.trash/` and queuing its background deletion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AsyncDeleteOutcome {
    /// Folder did not exist on disk; slot is already free.
    AlreadyGone,
    /// Folder was renamed out of the slot and queued for asynchronous background deletion.
    StagedAndQueued { staged_path: PathBuf },
    /// Folder was renamed out of the slot, but the deletion queue is at capacity; the staged
    /// directory remains in `.trash/` and MUST be swept on a later pass (never "nothing to free").
    StagedQueueFull { staged_path: PathBuf },
    /// Atomic rename could not move the folder (e.g. cross-device or busy); caller should fall back.
    RenameFailed { error: String },
}

/// Overall cleanup queue verdict ensuring a full cleanup queue is NEVER treated as "nothing to free".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupQueueStatus {
    /// No staged deletions in flight and no deferred trash entries waiting.
    Idle,
    /// Background deletions are actively draining and capacity remains for more entries.
    Active { pending: usize },
    /// Queue reached capacity or holds deferred `.trash/` entries; work remains to be freed.
    Full { pending: usize, deferred: usize },
}

impl CleanupQueueStatus {
    /// Returns `true` ONLY when no cleanup work is queued, deferred, or blocked by a full queue.
    pub fn is_nothing_to_free(self) -> bool {
        matches!(self, Self::Idle)
    }

    /// Returns `true` when cleanup work remains (including whenever the queue is full).
    pub fn has_work_to_free(self) -> bool {
        !self.is_nothing_to_free()
    }
}

#[derive(Default)]
struct TrashQueueState {
    in_flight: HashSet<PathBuf>,
    deferred: Vec<PathBuf>,
}

/// Bounded asynchronous worktree trash deletion queue.
pub struct TrashQueue {
    capacity: usize,
    state: Mutex<TrashQueueState>,
    drained: Notify,
}

impl Default for TrashQueue {
    fn default() -> Self {
        Self::with_capacity(MAX_PENDING_TRASH_DELETES)
    }
}

impl TrashQueue {
    pub fn with_capacity(capacity: usize) -> Self {
        Self { capacity: capacity.max(1), state: Mutex::default(), drained: Notify::new() }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn status(&self) -> CleanupQueueStatus {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let pending = state.in_flight.len();
        let deferred = state.deferred.len();
        if pending >= self.capacity || deferred > 0 {
            CleanupQueueStatus::Full { pending, deferred }
        } else if pending > 0 {
            CleanupQueueStatus::Active { pending }
        } else {
            CleanupQueueStatus::Idle
        }
    }

    pub fn is_full(&self) -> bool {
        matches!(self.status(), CleanupQueueStatus::Full { .. })
    }

    pub fn has_pending_work(&self) -> bool {
        self.status().has_work_to_free()
    }

    /// Waits until every currently in-flight background deletion finishes.
    pub async fn wait_idle(&self) {
        loop {
            let notified = self.drained.notified();
            {
                let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if state.in_flight.is_empty() && state.deferred.is_empty() {
                    return;
                }
            }
            notified.await;
        }
    }

    /// Atomically renames `worktree_path` into `<trash_root>/<id>-<ts>-<seq>` so the worktree slot
    /// is freed immediately, then schedules recursive deletion asynchronously on `lane`.
    pub async fn stage_and_enqueue(
        self: &Arc<Self>,
        lane: MaintenanceIo,
        worktree_path: &Path,
        trash_root: &Path,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<AsyncDeleteOutcome, ScmFailure> {
        let src = worktree_path.to_path_buf();
        let root = trash_root.to_path_buf();
        let tag = sanitize_trash_tag(id);
        let staged = in_lane(lane, cancel, move |proof| stage_rename_sync(proof, &src, &root, &tag)).await?;
        let staged_path = match staged {
            StageSync::AlreadyGone => return Ok(AsyncDeleteOutcome::AlreadyGone),
            StageSync::RenameFailed(error) => return Ok(AsyncDeleteOutcome::RenameFailed { error }),
            StageSync::Staged(path) => path,
        };
        Ok(self.enqueue_staged(lane, staged_path))
    }

    /// Enqueues an already-staged trash directory for asynchronous background deletion on `lane`.
    pub fn enqueue_staged(self: &Arc<Self>, lane: MaintenanceIo, staged_path: PathBuf) -> AsyncDeleteOutcome {
        let admitted = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.in_flight.contains(&staged_path) {
                return AsyncDeleteOutcome::StagedAndQueued { staged_path };
            }
            if state.in_flight.len() >= self.capacity {
                if !state.deferred.contains(&staged_path) {
                    state.deferred.push(staged_path.clone());
                }
                false
            } else {
                state.in_flight.insert(staged_path.clone());
                true
            }
        };
        if !admitted {
            return AsyncDeleteOutcome::StagedQueueFull { staged_path };
        }
        self.spawn_delete(lane, staged_path.clone());
        AsyncDeleteOutcome::StagedAndQueued { staged_path }
    }

    /// Scans `trash_root` for leftover `.trash/*` entries (e.g. after a crash or full-queue spill)
    /// and schedules them for background deletion up to queue capacity.
    pub async fn sweep_trash_dir(
        self: &Arc<Self>,
        lane: MaintenanceIo,
        trash_root: &Path,
        cancel: &CancellationToken,
    ) -> Result<CleanupQueueStatus, ScmFailure> {
        let root = trash_root.to_path_buf();
        let entries = in_lane(lane, cancel, move |proof| list_trash_entries(proof, &root)).await?;
        for entry in entries {
            let _ = self.enqueue_staged(lane, entry);
        }
        Ok(self.status())
    }

    fn spawn_delete(self: &Arc<Self>, lane: MaintenanceIo, staged_path: PathBuf) {
        let queue = Arc::clone(self);
        drop(easyhub_rt::spawn("scm.worktree.trash", TaskClass::Work, async move {
            let cancel = CancellationToken::new();
            let path_for_lane = staged_path.clone();
            let _ = in_lane(lane, &cancel, move |proof| {
                let _ = housekeeping::remove_tree(proof, &path_for_lane);
                if let Some(parent) = path_for_lane.parent()
                    && parent.file_name().is_some_and(|name| name == TRASH_DIR)
                {
                    let _ = easyhub_fsio::remove_dir(proof, parent);
                }
            })
            .await;
            let next = {
                let mut state = queue.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.in_flight.remove(&staged_path);
                let next = if state.in_flight.len() < queue.capacity {
                    state.deferred.pop().inspect(|item| {
                        state.in_flight.insert(item.clone());
                    })
                } else {
                    None
                };
                if state.in_flight.is_empty() && state.deferred.is_empty() {
                    queue.drained.notify_waiters();
                }
                next
            };
            if let Some(next_path) = next {
                queue.spawn_delete(lane, next_path);
            }
        }));
    }
}

enum StageSync {
    AlreadyGone,
    Staged(PathBuf),
    RenameFailed(String),
}

fn sanitize_trash_tag(id: &str) -> String {
    let cleaned: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).take(48).collect();
    if cleaned.is_empty() { "worktree".to_owned() } else { cleaned }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

fn stage_rename_sync<P: WriteProof>(proof: &P, src: &Path, trash_root: &Path, tag: &str) -> StageSync {
    if housekeeping::is_gone(proof, src) {
        return StageSync::AlreadyGone;
    }
    if let Err(err) = easyhub_fsio::create_dir_all(proof, trash_root) {
        return StageSync::RenameFailed(err.to_string());
    }
    let seq = TRASH_SEQ.fetch_add(1, Ordering::Relaxed);
    let dest = trash_root.join(format!("{tag}-{}-{seq}", now_ms()));
    match easyhub_fsio::rename(proof, src, &dest) {
        Ok(()) => StageSync::Staged(dest),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => StageSync::AlreadyGone,
        Err(err) => StageSync::RenameFailed(err.to_string()),
    }
}

fn list_trash_entries<P: ReadProof>(proof: &P, trash_root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = easyhub_fsio::read_dir(proof, trash_root) else {
        return Vec::new();
    };
    entries.filter_map(Result::ok).map(|entry| entry.path()).collect()
}

/// Computes `<managed_root(data_dir, common_dir)>/.trash`.
pub fn trash_root_for(data_dir: &Path, repo_common_dir: &Path) -> PathBuf {
    managed_root(data_dir, repo_common_dir).join(TRASH_DIR)
}

/// Verdict for a candidate ignored file when checking whether a clean worktree holds unique
/// gitignored data not present elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UniqueCheck {
    PresentElsewhere,
    Unique,
}

fn hash_file_bounded<P: ReadProof>(proof: &P, path: &Path) -> Option<[u8; 32]> {
    let meta = easyhub_fsio::symlink_metadata(proof, path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_IGNORED_HASH_BYTES {
        return None;
    }
    let bytes = easyhub_fsio::read(proof, path).ok()?;
    let digest = Sha256::digest(&bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Some(out)
}

fn is_cache_dir<P: ReadProof>(proof: &P, dir: &Path) -> bool {
    easyhub_fsio::read(proof, dir.join("CACHEDIR.TAG")).is_ok_and(|bytes| bytes.starts_with(CACHEDIR_SIGNATURE.as_bytes()))
}

fn expand_ignored_files<P: ReadProof>(proof: &P, base: &Path, entry: &str, out: &mut Vec<String>, scanned: &mut usize) -> bool {
    let rel = entry.trim_end_matches('/');
    if rel.is_empty() {
        return true;
    }
    let path = rel.split('/').fold(base.to_path_buf(), |p, seg| p.join(seg));
    let Ok(meta) = easyhub_fsio::symlink_metadata(proof, &path) else {
        // Unreadable ignored entry fails closed: protect the worktree.
        out.push(rel.to_owned());
        return true;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        out.push(rel.to_owned());
        return true;
    }
    let mut stack = vec![(path, rel.to_owned())];
    while let Some((dir, dir_rel)) = stack.pop() {
        if dir_rel.split('/').any(|part| part == "__pycache__") || is_cache_dir(proof, &dir) {
            continue;
        }
        let Ok(rd) = easyhub_fsio::read_dir(proof, &dir) else {
            out.push(dir_rel);
            return true;
        };
        for item in rd.filter_map(Result::ok) {
            *scanned += 1;
            easyhub_rt::job_progress();
            if *scanned > MAX_IGNORED_SCAN_ENTRIES {
                out.push(dir_rel);
                return false;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case(".git") {
                continue;
            }
            let child_rel = format!("{dir_rel}/{name}");
            let child_path = item.path();
            match easyhub_fsio::symlink_metadata(proof, &child_path) {
                Ok(child_meta) if child_meta.is_dir() && !child_meta.file_type().is_symlink() => {
                    stack.push((child_path, child_rel));
                }
                Ok(_) | Err(_) => out.push(child_rel),
            }
        }
    }
    true
}

fn check_file_uniqueness<P: ReadProof>(proof: &P, worktree_root: &Path, rel: &str, peer_roots: &[PathBuf]) -> UniqueCheck {
    let candidate_path = rel.split('/').fold(worktree_root.to_path_buf(), |p, seg| p.join(seg));
    // Fail-closed: if the candidate cannot be hashed (symlink, unreadable, or > 16 MiB), treat it as unique.
    let Some(candidate_hash) = hash_file_bounded(proof, &candidate_path) else {
        return UniqueCheck::Unique;
    };
    for peer in peer_roots {
        let peer_path = rel.split('/').fold(peer.clone(), |p, seg| p.join(seg));
        if let Some(peer_hash) = hash_file_bounded(proof, &peer_path)
            && peer_hash == candidate_hash
        {
            return UniqueCheck::PresentElsewhere;
        }
    }
    UniqueCheck::Unique
}

/// Identifies any gitignored files in `worktree_root` (from `ignored_entries`) that are NOT present
/// with identical content in `peer_roots` (the main project checkout and sibling worktrees).
/// Reproducible caches (`__pycache__`, `CACHEDIR.TAG`, `reproducible_artefacts`) and `identity_path`
/// are excluded. Fails closed on unreadable or oversized files so unique user data is never lost.
pub fn find_unique_gitignored_files<P: ReadProof>(
    proof: &P,
    worktree_root: &Path,
    ignored_entries: &[String],
    reproducible_artefacts: &[String],
    identity_path: &str,
    peer_roots: &[PathBuf],
) -> Vec<String> {
    if ignored_entries.is_empty() {
        return Vec::new();
    }
    let mut expanded = Vec::new();
    let mut scanned = 0usize;
    for entry in ignored_entries {
        let clean = entry.trim_end_matches('/');
        if clean == identity_path || reproducible_artefacts.iter().any(|art| clean == art || clean.starts_with(&format!("{art}/"))) {
            continue;
        }
        if !expand_ignored_files(proof, worktree_root, entry, &mut expanded, &mut scanned) {
            // Exceeded scan cap: fail closed and return what we have as unique protection.
            break;
        }
    }
    let mut unique = Vec::new();
    for rel in expanded {
        if rel == identity_path || reproducible_artefacts.iter().any(|art| rel == *art || rel.starts_with(&format!("{art}/"))) {
            continue;
        }
        if check_file_uniqueness(proof, worktree_root, &rel, peer_roots) == UniqueCheck::Unique {
            unique.push(rel);
        }
    }
    unique.sort();
    unique.dedup();
    unique
}

/// Computes peer comparison roots (main project checkout + other ready sibling worktrees of the same repo).
pub fn peer_roots_for(record: &WorktreeRecord, all_records: &[WorktreeRecord]) -> Vec<PathBuf> {
    let target_repo = crate::locks::path_key(Path::new(&record.repo_common_dir));
    let self_key = crate::locks::path_key(Path::new(&record.path));
    let mut seen = HashSet::new();
    seen.insert(self_key);
    let mut peers = Vec::new();
    let project = PathBuf::from(&record.project_path);
    if seen.insert(crate::locks::path_key(&project)) {
        peers.push(project);
    }
    for other in all_records {
        if other.state != "ready" || other.id == record.id {
            continue;
        }
        if crate::locks::path_key(Path::new(&other.repo_common_dir)) != target_repo {
            continue;
        }
        let path = PathBuf::from(&other.path);
        if seen.insert(crate::locks::path_key(&path)) {
            peers.push(path);
        }
    }
    peers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rename_and_delete_frees_worktree_slot_immediately_and_deletes_in_background() {
        let dir = tempfile::tempdir().unwrap();
        let lane = easyhub_rt::testing::tokens().maintenance_io;
        let worktree = dir.path().join("wt-slot-1");
        let trash = dir.path().join(TRASH_DIR);
        easyhub_testkit::create_dir_all(worktree.join("nested"));
        easyhub_testkit::write(worktree.join("nested").join("file.txt"), "payload");

        let queue = Arc::new(TrashQueue::default());
        let cancel = CancellationToken::new();
        let outcome = queue.stage_and_enqueue(lane, &worktree, &trash, "wt-slot-1", &cancel).await.unwrap();
        let staged = match outcome {
            AsyncDeleteOutcome::StagedAndQueued { staged_path } => staged_path,
            other => panic!("expected StagedAndQueued, got {other:?}"),
        };
        // Original worktree slot is freed immediately after rename!
        assert!(!easyhub_testkit::exists(&worktree), "worktree slot must be freed immediately");
        // Wait for background worker to finish recursive removal.
        queue.wait_idle().await;
        assert!(!easyhub_testkit::exists(&staged), "staged trash folder must be removed asynchronously");
        assert_eq!(queue.status(), CleanupQueueStatus::Idle);
    }

    #[test]
    fn full_cleanup_queue_is_never_treated_as_nothing_to_free() {
        let queue = TrashQueue::with_capacity(2);
        assert_eq!(queue.status(), CleanupQueueStatus::Idle);
        assert!(queue.status().is_nothing_to_free());

        // Fill the queue to capacity.
        {
            let mut state = queue.state.lock().unwrap();
            state.in_flight.insert(PathBuf::from("/trash/a"));
            state.in_flight.insert(PathBuf::from("/trash/b"));
        }
        assert!(queue.is_full());
        assert_eq!(queue.status(), CleanupQueueStatus::Full { pending: 2, deferred: 0 });
        assert!(!queue.status().is_nothing_to_free(), "full queue must never report nothing to free");
        assert!(queue.status().has_work_to_free());

        // Deferred overflow item also keeps the queue in Full state even if in_flight drops below capacity.
        {
            let mut state = queue.state.lock().unwrap();
            state.in_flight.remove(&PathBuf::from("/trash/a"));
            state.deferred.push(PathBuf::from("/trash/c"));
        }
        assert_eq!(queue.status(), CleanupQueueStatus::Full { pending: 1, deferred: 1 });
        assert!(!queue.status().is_nothing_to_free());
        assert!(queue.status().has_work_to_free());
    }

    #[test]
    fn unique_gitignored_file_protects_clean_worktree_while_identical_peer_copy_is_not_unique() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let main_repo = dir.path().join("main");
        let wt = dir.path().join("wt-1");
        let sibling = dir.path().join("wt-2");
        easyhub_testkit::create_dir_all(&main_repo);
        easyhub_testkit::create_dir_all(wt.join("local-notes"));
        easyhub_testkit::create_dir_all(&sibling);

        // Identical `.env` exists in main checkout -> NOT unique.
        easyhub_testkit::write(main_repo.join(".env"), "KEY=same\n");
        easyhub_testkit::write(wt.join(".env"), "KEY=same\n");
        // Modified `.env.local` differs from main checkout -> UNIQUE!
        easyhub_testkit::write(main_repo.join(".env.local"), "SECRET=old\n");
        easyhub_testkit::write(wt.join(".env.local"), "SECRET=new-only-in-wt\n");
        // File in ignored folder that exists nowhere else -> UNIQUE!
        easyhub_testkit::write(wt.join("local-notes").join("scratch.md"), "important notes");
        // Identical copy in sibling worktree -> NOT unique.
        easyhub_testkit::write(sibling.join("shared.cache"), "shared-bytes");
        easyhub_testkit::write(wt.join("shared.cache"), "shared-bytes");

        let ignored = vec![".env".into(), ".env.local".into(), "local-notes/".into(), "shared.cache".into()];
        let unique = find_unique_gitignored_files(proof, &wt, &ignored, &[], ".easyhub/project.id", &[main_repo, sibling]);
        assert_eq!(unique, vec![".env.local".to_owned(), "local-notes/scratch.md".to_owned()]);
    }
}

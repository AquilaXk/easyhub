//! Crash-safe worktree state archiving and seamless restore on conversation reopen.
//!
//! Before cleaning up a worktree that holds uncommitted edits, untracked files, or unmerged
//! commits, [`Worktrees::archive_and_remove_worktree`] captures its complete state in ordered,
//! journaled steps:
//! 1. [`ArchiveStep::PrepareDir`] — create archive directory and write `InProgress` journal.
//! 2. [`ArchiveStep::CaptureCommits`] — pin `HEAD` under `refs/easyhub/archive/<id>/head`.
//! 3. [`ArchiveStep::CaptureTrackedPatch`] — save binary-safe staged + unstaged patches with SHA-256.
//! 4. [`ArchiveStep::CaptureUntrackedFiles`] — copy untracked non-ignored files with SHA-256 & path bounds.
//! 5. [`ArchiveStep::CommitManifest`] — atomically write & fsync `manifest.json` (`Complete`).
//! 6. [`ArchiveStep::RemoveWorktree`] — remove the worktree only AFTER `manifest.json` is durable.
//!
//! Interrupting at steps 1–5 leaves the original worktree untouched and refuses any partial archive;
//! interrupting at step 6 leaves a complete, verifiable archive that seamlessly restores commits,
//! staged/unstaged edits, and untracked files when the conversation reopens.

use std::path::Path;
use std::path::PathBuf;

use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use tokio_util::sync::CancellationToken;

use crate::error::ScmFailure;
use crate::git::RunOptions;
use crate::git::nul_records;
use crate::repo::in_lane;
use crate::worktree::errors;
use crate::worktree::housekeeping;
use crate::worktree::manager::Worktrees;
use crate::worktree::registry::STORE_DIR;
use crate::worktree::registry::WorktreeRecord;
use crate::worktree::removal::RemoveRequest;

// WHY: Directory under `<dataDir>/worktrees-v1/` storing archived worktree states for restore.
pub const ARCHIVES_DIR: &str = "archives";
// WHY: Fail-closed byte ceiling for serialized archive manifests/journals before JSON parsing.
pub const MAX_ARCHIVE_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
// WHY: Fail-closed byte ceiling per captured git binary diff patch (32 MiB).
pub const MAX_PATCH_BYTES: usize = 32 * 1024 * 1024;
// WHY: Fail-closed cap on untracked files captured per archived worktree.
pub const MAX_UNTRACKED_FILES: usize = 2_048;
// WHY: Fail-closed total byte cap across all archived untracked files (64 MiB).
pub const MAX_UNTRACKED_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
// WHY: Manifest schema version for forward-safe deserialization.
const ARCHIVE_VERSION: u32 = 1;
const JOURNAL_FILE: &str = "journal.json";
const MANIFEST_FILE: &str = "manifest.json";
const STAGED_PATCH_FILE: &str = "staged.patch";
const UNSTAGED_PATCH_FILE: &str = "unstaged.patch";
const UNTRACKED_DIR: &str = "untracked";

/// Ordered durable steps of archiving a worktree before cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveStep {
    PrepareDir,
    CaptureCommits,
    CaptureTrackedPatch,
    CaptureUntrackedFiles,
    CommitManifest,
    RemoveWorktree,
}

impl ArchiveStep {
    pub const ALL: [Self; 6] =
        [Self::PrepareDir, Self::CaptureCommits, Self::CaptureTrackedPatch, Self::CaptureUntrackedFiles, Self::CommitManifest, Self::RemoveWorktree];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveStatus {
    InProgress,
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveJournal {
    pub version: u32,
    pub worktree_id: String,
    pub session_id: Option<String>,
    pub status: ArchiveStatus,
    pub last_step: ArchiveStep,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchArtifact {
    pub file: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UntrackedEntry {
    pub rel_path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// Complete, verified archive manifest persisted atomically once all state is captured.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeArchiveManifest {
    pub version: u32,
    pub worktree_id: String,
    pub session_id: Option<String>,
    pub repo_common_dir: String,
    pub project_path: String,
    pub worktree_path: String,
    pub branch: Option<String>,
    pub base_commit: Option<String>,
    pub head_commit: String,
    pub merge_target: Option<String>,
    pub archive_ref: Option<String>,
    pub staged_patch: Option<PatchArtifact>,
    pub unstaged_patch: Option<PatchArtifact>,
    pub untracked: Vec<UntrackedEntry>,
    pub archived_at_ms: i64,
}

/// Hook invoked at each [`ArchiveStep`] boundary for observability and deterministic interruption tests.
pub trait ArchiveStepObserver: Send + Sync {
    /// Called immediately BEFORE executing `step`; returning `Err` simulates an interruption at that step.
    fn before_step(&self, _step: ArchiveStep) -> Result<(), ScmFailure> {
        Ok(())
    }

    /// Called immediately AFTER executing `step`; returning `Err` simulates a crash right after that step.
    fn after_step(&self, _step: ArchiveStep) -> Result<(), ScmFailure> {
        Ok(())
    }
}

/// Default no-op observer.
pub struct NoopArchiveObserver;

impl ArchiveStepObserver for NoopArchiveObserver {}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn is_safe_archive_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.contains("..") && !id.contains('/') && !id.contains('\\') && !id.bytes().any(|b| b.is_ascii_control())
}

fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.bytes().any(|b| b == 0) {
        return false;
    }
    let normalized = rel.replace('\\', "/");
    normalized.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != ".." && !seg.eq_ignore_ascii_case(".git"))
}

fn archive_root(data_dir: &Path) -> PathBuf {
    data_dir.join(STORE_DIR).join(ARCHIVES_DIR)
}

fn archive_dir_for(data_dir: &Path, worktree_id: &str) -> Result<PathBuf, ScmFailure> {
    if !is_safe_archive_id(worktree_id) {
        return Err(ScmFailure::invalid("worktreeId", "unsafe archive identifier"));
    }
    Ok(archive_root(data_dir).join(worktree_id))
}

fn archive_ref_name(worktree_id: &str) -> String {
    format!("refs/easyhub/archive/{worktree_id}/head")
}

fn write_atomic_bytes<P: WriteProof>(proof: &P, path: &Path, bytes: &[u8]) -> Result<(), ScmFailure> {
    if let Some(parent) = path.parent() {
        easyhub_fsio::create_dir_all(proof, parent)?;
    }
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), now_ms()));
    {
        use std::io::Write;
        let mut file = easyhub_fsio::File::create(proof, &tmp)?;
        file.write_all(bytes)?;
        file.sync_all(proof)?;
    }
    easyhub_fsio::rename(proof, &tmp, path)?;
    Ok(())
}

fn read_json_bounded<P: ReadProof, T: serde::de::DeserializeOwned>(proof: &P, path: &Path) -> Result<T, ScmFailure> {
    let meta = easyhub_fsio::metadata(proof, path)?;
    if meta.len() as usize > MAX_ARCHIVE_MANIFEST_BYTES {
        return Err(ScmFailure::git(format!("archive file {} exceeds {MAX_ARCHIVE_MANIFEST_BYTES} byte bound", path.display())));
    }
    let bytes = easyhub_fsio::read(proof, path)?;
    if bytes.len() > MAX_ARCHIVE_MANIFEST_BYTES {
        return Err(ScmFailure::git("archive JSON payload exceeds byte bound"));
    }
    serde_json::from_slice(&bytes).map_err(|err| ScmFailure::git(format!("invalid archive JSON: {err}")))
}

fn write_journal_sync<P: WriteProof>(proof: &P, dir: &Path, journal: &ArchiveJournal) -> Result<(), ScmFailure> {
    let bytes = serde_json::to_vec_pretty(journal).map_err(|err| ScmFailure::git(err.to_string()))?;
    write_atomic_bytes(proof, &dir.join(JOURNAL_FILE), &bytes)
}

fn copy_untracked_files_sync<P: WriteProof>(proof: &P, worktree_path: &Path, dir: &Path, rel_paths: &[String]) -> Result<Vec<UntrackedEntry>, ScmFailure> {
    if rel_paths.len() > MAX_UNTRACKED_FILES {
        return Err(ScmFailure::git(format!("untracked file count {} exceeds archive cap {MAX_UNTRACKED_FILES}", rel_paths.len())));
    }
    let dest_root = dir.join(UNTRACKED_DIR);
    let _ = housekeeping::remove_tree(proof, &dest_root);
    let mut entries = Vec::with_capacity(rel_paths.len());
    let mut total_bytes = 0u64;
    for rel in rel_paths {
        if !is_safe_rel_path(rel) {
            return Err(ScmFailure::invalid("untrackedPath", format!("unsafe relative path {rel:?}")));
        }
        let src = rel.split('/').fold(worktree_path.to_path_buf(), |p, seg| p.join(seg));
        let meta = easyhub_fsio::symlink_metadata(proof, &src)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(ScmFailure::git(format!("refusing to archive non-regular untracked entry {rel:?}")));
        }
        let file_len = meta.len();
        total_bytes = total_bytes.saturating_add(file_len);
        if total_bytes > MAX_UNTRACKED_TOTAL_BYTES {
            return Err(ScmFailure::git(format!("untracked archive bytes exceed {MAX_UNTRACKED_TOTAL_BYTES} byte cap")));
        }
        let data = easyhub_fsio::read(proof, &src)?;
        let digest = sha256_hex(&data);
        let dest = rel.split('/').fold(dest_root.clone(), |p, seg| p.join(seg));
        write_atomic_bytes(proof, &dest, &data)?;
        entries.push(UntrackedEntry { rel_path: rel.clone(), sha256: digest, bytes: data.len() as u64 });
    }
    Ok(entries)
}

fn restore_untracked_files_sync<P: WriteProof>(proof: &P, archive_dir: &Path, worktree_path: &Path, entries: &[UntrackedEntry]) -> Result<(), ScmFailure> {
    if entries.len() > MAX_UNTRACKED_FILES {
        return Err(ScmFailure::git("archive untracked entry count exceeds cap"));
    }
    let src_root = archive_dir.join(UNTRACKED_DIR);
    let mut total = 0u64;
    for entry in entries {
        if !is_safe_rel_path(&entry.rel_path) {
            return Err(ScmFailure::invalid("untrackedPath", format!("unsafe archive path {:?}", entry.rel_path)));
        }
        let src = entry.rel_path.split('/').fold(src_root.clone(), |p, seg| p.join(seg));
        let bytes = easyhub_fsio::read(proof, &src)?;
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_UNTRACKED_TOTAL_BYTES {
            return Err(ScmFailure::git("archive untracked restore exceeds total byte cap"));
        }
        if sha256_hex(&bytes) != entry.sha256 {
            return Err(ScmFailure::git(format!("checksum mismatch for archived untracked file {:?}", entry.rel_path)));
        }
        let dest = entry.rel_path.split('/').fold(worktree_path.to_path_buf(), |p, seg| p.join(seg));
        write_atomic_bytes(proof, &dest, &bytes)?;
    }
    Ok(())
}

impl Worktrees {
    /// Captures all uncommitted changes (staged patch, unstaged patch, untracked files) and unmerged
    /// commits of `record` into a verified, crash-safe archive, then removes the worktree cleanly
    /// only after the archive manifest is durably committed.
    pub async fn archive_and_remove_worktree(
        &self,
        record: &WorktreeRecord,
        observer: &dyn ArchiveStepObserver,
        cancel: &CancellationToken,
    ) -> Result<WorktreeArchiveManifest, ScmFailure> {
        let dir = archive_dir_for(self.data_dir(), &record.id)?;
        let wt_path = PathBuf::from(&record.path);
        if !self.path_exists(&wt_path, cancel).await? {
            return Err(errors::missing(Some(record.id.clone()), None, Some(record.path.clone())));
        }

        // Step 1: PrepareDir
        observer.before_step(ArchiveStep::PrepareDir)?;
        let init_journal = ArchiveJournal {
            version: ARCHIVE_VERSION,
            worktree_id: record.id.clone(),
            session_id: record.owner_session_id.clone(),
            status: ArchiveStatus::InProgress,
            last_step: ArchiveStep::PrepareDir,
            updated_at_ms: now_ms(),
        };
        let dir_step1 = dir.clone();
        in_lane(self.scm().lane, cancel, move |proof| {
            easyhub_fsio::create_dir_all(proof, &dir_step1)?;
            let manifest_path = dir_step1.join(MANIFEST_FILE);
            if easyhub_fsio::exists(proof, &manifest_path).unwrap_or(false) {
                let _ = easyhub_fsio::remove_file(proof, &manifest_path);
            }
            write_journal_sync(proof, &dir_step1, &init_journal)
        })
        .await??;
        observer.after_step(ArchiveStep::PrepareDir)?;

        // Step 2: CaptureCommits
        observer.before_step(ArchiveStep::CaptureCommits)?;
        let head_commit =
            self.checkout_head_commit(record, cancel).await?.ok_or_else(|| ScmFailure::git(format!("worktree {} has no resolvable HEAD commit", record.id)))?;
        let cwd = self.repo_cwd_of(record, cancel).await?;
        let ref_name = archive_ref_name(&record.id);
        let msg = format!("easyhub: archive worktree {}", record.id);
        let ref_out = self.scm().git.outcome(cancel, &cwd, &["update-ref", "-m", &msg, &ref_name, &head_commit], &RunOptions::default()).await?;
        if !ref_out.success() {
            return Err(ScmFailure::git(format!("failed to pin archive ref {ref_name}: {}", ref_out.stderr_text().trim())));
        }
        self.update_archive_journal(&dir, record, ArchiveStatus::InProgress, ArchiveStep::CaptureCommits, cancel).await?;
        observer.after_step(ArchiveStep::CaptureCommits)?;

        // Step 3: CaptureTrackedPatch
        observer.before_step(ArchiveStep::CaptureTrackedPatch)?;
        let staged_patch = self.capture_patch(&wt_path, &dir, STAGED_PATCH_FILE, &["diff", "--cached", "--binary"], cancel).await?;
        let unstaged_patch = self.capture_patch(&wt_path, &dir, UNSTAGED_PATCH_FILE, &["diff", "--binary"], cancel).await?;
        self.update_archive_journal(&dir, record, ArchiveStatus::InProgress, ArchiveStep::CaptureTrackedPatch, cancel).await?;
        observer.after_step(ArchiveStep::CaptureTrackedPatch)?;

        // Step 4: CaptureUntrackedFiles
        observer.before_step(ArchiveStep::CaptureUntrackedFiles)?;
        let ls_out = self.scm().git.outcome(cancel, &wt_path, &["ls-files", "--others", "--exclude-standard", "-z"], &RunOptions::default()).await?;
        if !ls_out.success() {
            return Err(ScmFailure::git(format!("failed to list untracked files: {}", ls_out.stderr_text().trim())));
        }
        let identity = Self::identity_path(record);
        let rel_paths: Vec<String> = nul_records(&ls_out.stdout_text()).filter(|p| !p.is_empty() && *p != identity).map(str::to_owned).collect();
        let wt_for_copy = wt_path.clone();
        let dir_for_copy = dir.clone();
        let untracked = in_lane(self.scm().lane, cancel, move |proof| copy_untracked_files_sync(proof, &wt_for_copy, &dir_for_copy, &rel_paths)).await??;
        self.update_archive_journal(&dir, record, ArchiveStatus::InProgress, ArchiveStep::CaptureUntrackedFiles, cancel).await?;
        observer.after_step(ArchiveStep::CaptureUntrackedFiles)?;

        // Step 5: CommitManifest
        observer.before_step(ArchiveStep::CommitManifest)?;
        let manifest = WorktreeArchiveManifest {
            version: ARCHIVE_VERSION,
            worktree_id: record.id.clone(),
            session_id: record.owner_session_id.clone(),
            repo_common_dir: record.repo_common_dir.clone(),
            project_path: record.project_path.clone(),
            worktree_path: record.path.clone(),
            branch: record.branch.clone(),
            base_commit: record.base_commit.clone(),
            head_commit,
            merge_target: record.merge_target.clone(),
            archive_ref: Some(ref_name),
            staged_patch,
            unstaged_patch,
            untracked,
            archived_at_ms: now_ms(),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| ScmFailure::git(err.to_string()))?;
        if manifest_bytes.len() > MAX_ARCHIVE_MANIFEST_BYTES {
            return Err(ScmFailure::git("serialized archive manifest exceeds byte cap"));
        }
        let dir_commit = dir.clone();
        let complete_journal = ArchiveJournal {
            version: ARCHIVE_VERSION,
            worktree_id: record.id.clone(),
            session_id: record.owner_session_id.clone(),
            status: ArchiveStatus::Complete,
            last_step: ArchiveStep::CommitManifest,
            updated_at_ms: now_ms(),
        };
        in_lane(self.scm().lane, cancel, move |proof| {
            write_atomic_bytes(proof, &dir_commit.join(MANIFEST_FILE), &manifest_bytes)?;
            write_journal_sync(proof, &dir_commit, &complete_journal)
        })
        .await??;
        observer.after_step(ArchiveStep::CommitManifest)?;

        // Step 6: RemoveWorktree (only AFTER manifest is durably committed)
        observer.before_step(ArchiveStep::RemoveWorktree)?;
        let remove_req = RemoveRequest { entry_id: record.id.clone(), force: true, session_id: record.owner_session_id.clone(), ..RemoveRequest::default() };
        let _ = self.remove_managed(remove_req, cancel).await?;
        self.update_archive_journal(&dir, record, ArchiveStatus::Complete, ArchiveStep::RemoveWorktree, cancel).await?;
        observer.after_step(ArchiveStep::RemoveWorktree)?;

        Ok(manifest)
    }

    async fn update_archive_journal(
        &self,
        dir: &Path,
        record: &WorktreeRecord,
        status: ArchiveStatus,
        step: ArchiveStep,
        cancel: &CancellationToken,
    ) -> Result<(), ScmFailure> {
        let dir = dir.to_path_buf();
        let journal = ArchiveJournal {
            version: ARCHIVE_VERSION,
            worktree_id: record.id.clone(),
            session_id: record.owner_session_id.clone(),
            status,
            last_step: step,
            updated_at_ms: now_ms(),
        };
        in_lane(self.scm().lane, cancel, move |proof| write_journal_sync(proof, &dir, &journal)).await?
    }

    async fn capture_patch(
        &self,
        wt_path: &Path,
        archive_dir: &Path,
        file_name: &str,
        git_args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<PatchArtifact>, ScmFailure> {
        let out = self.scm().git.outcome(cancel, wt_path, git_args, &RunOptions::default()).await?;
        if !out.success() {
            return Err(ScmFailure::git(format!("git {} failed: {}", git_args.join(" "), out.stderr_text().trim())));
        }
        if out.stdout.is_empty() {
            return Ok(None);
        }
        if out.stdout.len() > MAX_PATCH_BYTES {
            return Err(ScmFailure::git(format!("captured patch {} exceeds {MAX_PATCH_BYTES} byte cap", file_name)));
        }
        let digest = sha256_hex(&out.stdout);
        let len = out.stdout.len();
        let dest = archive_dir.join(file_name);
        let bytes = out.stdout;
        in_lane(self.scm().lane, cancel, move |proof| write_atomic_bytes(proof, &dest, &bytes)).await??;
        Ok(Some(PatchArtifact { file: file_name.to_owned(), sha256: digest, bytes: len }))
    }

    /// Reads and validates a completed archive manifest for `worktree_id`. Fails closed if the
    /// archive is missing, incomplete (`ArchiveStatus::InProgress`), or malformed.
    pub async fn read_completed_archive(&self, worktree_id: &str, cancel: &CancellationToken) -> Result<WorktreeArchiveManifest, ScmFailure> {
        let dir = archive_dir_for(self.data_dir(), worktree_id)?;
        let id = worktree_id.to_owned();
        in_lane(self.scm().lane, cancel, move |proof| {
            let journal: ArchiveJournal = read_json_bounded(proof, &dir.join(JOURNAL_FILE))?;
            if journal.status != ArchiveStatus::Complete {
                return Err(ScmFailure::git(format!("archive for {id} is incomplete (last step: {:?})", journal.last_step)));
            }
            let manifest: WorktreeArchiveManifest = read_json_bounded(proof, &dir.join(MANIFEST_FILE))?;
            if manifest.worktree_id != id || manifest.version != ARCHIVE_VERSION {
                return Err(ScmFailure::git("archive manifest metadata mismatch"));
            }
            Ok(manifest)
        })
        .await?
    }

    /// Finds the completed archive associated with `session_id`, if any, so reopening a
    /// conversation can restore its archived worktree seamlessly.
    pub async fn find_archive_for_session(&self, session_id: &str, cancel: &CancellationToken) -> Result<Option<WorktreeArchiveManifest>, ScmFailure> {
        let root = archive_root(self.data_dir());
        let wanted = session_id.to_owned();
        in_lane(self.scm().lane, cancel, move |proof| {
            let Ok(rd) = easyhub_fsio::read_dir(proof, &root) else {
                return None;
            };
            for entry in rd.filter_map(Result::ok) {
                let dir = entry.path();
                let Ok(journal) = read_json_bounded::<_, ArchiveJournal>(proof, &dir.join(JOURNAL_FILE)) else {
                    continue;
                };
                if journal.status != ArchiveStatus::Complete || journal.session_id.as_deref() != Some(wanted.as_str()) {
                    continue;
                }
                if let Ok(manifest) = read_json_bounded::<_, WorktreeArchiveManifest>(proof, &dir.join(MANIFEST_FILE)) {
                    return Some(manifest);
                }
            }
            None
        })
        .await
    }

    /// Cleans up any `InProgress` (interrupted) archive directories left behind before
    /// [`ArchiveStep::CommitManifest`], returning the cleaned worktree ids. Completed archives
    /// and live worktrees are never touched.
    pub async fn cleanup_incomplete_archives(&self, cancel: &CancellationToken) -> Result<Vec<String>, ScmFailure> {
        let root = archive_root(self.data_dir());
        let incomplete: Vec<(String, PathBuf)> = in_lane(self.scm().lane, cancel, move |proof| {
            let Ok(rd) = easyhub_fsio::read_dir(proof, &root) else {
                return Vec::new();
            };
            let mut found = Vec::new();
            for entry in rd.filter_map(Result::ok) {
                let dir = entry.path();
                let manifest_present = easyhub_fsio::exists(proof, dir.join(MANIFEST_FILE)).unwrap_or(false);
                let complete = read_json_bounded::<_, ArchiveJournal>(proof, &dir.join(JOURNAL_FILE))
                    .is_ok_and(|j| j.status == ArchiveStatus::Complete && manifest_present);
                if !complete {
                    let id = entry.file_name().to_string_lossy().into_owned();
                    found.push((id, dir));
                }
            }
            found
        })
        .await?;

        let mut cleaned = Vec::new();
        for (id, dir) in incomplete {
            let dir_rm = dir.clone();
            let _ = in_lane(self.scm().lane, cancel, move |proof| housekeeping::remove_tree(proof, &dir_rm)).await;
            cleaned.push(id);
        }
        Ok(cleaned)
    }

    /// Restores a previously archived worktree (commits, staged changes, unstaged changes, and
    /// untracked files) back into its managed path and registry entry so reopening the
    /// conversation resumes seamlessly.
    pub async fn restore_archived_worktree(&self, worktree_id: &str, cancel: &CancellationToken) -> Result<WorktreeRecord, ScmFailure> {
        let manifest = self.read_completed_archive(worktree_id, cancel).await?;
        let dir = archive_dir_for(self.data_dir(), worktree_id)?;
        let wt_path = PathBuf::from(&manifest.worktree_path);
        let cwd = {
            let project = PathBuf::from(&manifest.project_path);
            if self.path_exists(&project, cancel).await? { project } else { PathBuf::from(&manifest.repo_common_dir) }
        };

        // Ensure parent directory exists and recreate worktree at the archived HEAD commit.
        let parent = wt_path.parent().map(Path::to_path_buf);
        if let Some(parent) = parent {
            in_lane(self.scm().lane, cancel, move |proof| easyhub_fsio::create_dir_all(proof, &parent)).await??;
        }
        if self.path_exists(&wt_path, cancel).await? {
            let _ = self.remove_tree(&wt_path, cancel).await?;
        }

        let target_commit = manifest.archive_ref.as_deref().unwrap_or(&manifest.head_commit);
        let wt_text = manifest.worktree_path.clone();
        // If an earlier archive removal was interrupted before pruning the worktree registration,
        // unlock and prune the stale entry so `git worktree add` recreates the path cleanly.
        let _ = self.scm().git.outcome(cancel, &cwd, &["worktree", "unlock", &wt_text], &RunOptions::default()).await;
        let _ = self.scm().git.outcome(cancel, &cwd, &["worktree", "prune"], &RunOptions::default()).await;
        let add_args: Vec<String> = match manifest.branch.as_deref() {
            Some(branch) => {
                // Create or reset the branch at the archived HEAD commit if not checked out elsewhere.
                let exists = self
                    .scm()
                    .git
                    .outcome(cancel, &cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")], &RunOptions::default())
                    .await?
                    .success();
                if exists {
                    vec!["worktree".into(), "add".into(), "--force".into(), wt_text, branch.to_owned()]
                } else {
                    vec!["worktree".into(), "add".into(), "-b".into(), branch.to_owned(), wt_text, target_commit.to_owned()]
                }
            }
            None => vec!["worktree".into(), "add".into(), "--detach".into(), wt_text, target_commit.to_owned()],
        };
        let arg_refs: Vec<&str> = add_args.iter().map(String::as_str).collect();
        let add_out = self.scm().git.outcome(cancel, &cwd, &arg_refs, &RunOptions::default()).await?;
        if !add_out.success() {
            return Err(ScmFailure::git(format!("failed to recreate archived worktree: {}", add_out.stderr_text().trim())));
        }

        // Verify and re-apply staged patch, then unstaged patch.
        if let Some(staged) = &manifest.staged_patch {
            self.verify_and_apply_patch(&dir, &wt_path, staged, true, cancel).await?;
        }
        if let Some(unstaged) = &manifest.unstaged_patch {
            self.verify_and_apply_patch(&dir, &wt_path, unstaged, false, cancel).await?;
        }

        // Verify and restore all untracked files.
        let dir_untracked = dir.clone();
        let wt_untracked = wt_path.clone();
        let untracked = manifest.untracked.clone();
        in_lane(self.scm().lane, cancel, move |proof| restore_untracked_files_sync(proof, &dir_untracked, &wt_untracked, &untracked)).await??;

        // Re-register the worktree record cleanly in the registry.
        let mut extra = serde_json::Map::new();
        extra.insert("restoredFromArchive".into(), Value::Bool(true));
        extra.insert("disposable".into(), Value::Bool(false));
        let record = WorktreeRecord {
            id: manifest.worktree_id.clone(),
            repo_common_dir: manifest.repo_common_dir.clone(),
            project_path: manifest.project_path.clone(),
            path: manifest.worktree_path.clone(),
            branch: manifest.branch.clone(),
            base_commit: manifest.base_commit.clone(),
            created_at: manifest.archived_at_ms,
            last_used_at: Some(now_ms()),
            owner_session_id: manifest.session_id.clone(),
            state: "ready".into(),
            merge_target: manifest.merge_target.clone(),
            shared_session_ids: Vec::new(),
            extra,
        };
        self.put_record(cancel, record.clone()).await?;

        // Clean up archive directory and archive ref after successful restore.
        if let Some(archive_ref) = &manifest.archive_ref {
            let _ = self.scm().git.outcome(cancel, &cwd, &["update-ref", "-d", archive_ref], &RunOptions::default()).await;
        }
        let dir_clean = dir.clone();
        let _ = in_lane(self.scm().lane, cancel, move |proof| housekeeping::remove_tree(proof, &dir_clean)).await;

        Ok(record)
    }

    async fn verify_and_apply_patch(
        &self,
        archive_dir: &Path,
        wt_path: &Path,
        patch: &PatchArtifact,
        staged: bool,
        cancel: &CancellationToken,
    ) -> Result<(), ScmFailure> {
        let patch_path = archive_dir.join(&patch.file);
        let expected_sha = patch.sha256.clone();
        let verify_path = patch_path.clone();
        in_lane(self.scm().lane, cancel, move |proof| {
            let bytes = easyhub_fsio::read(proof, &verify_path)?;
            if bytes.len() > MAX_PATCH_BYTES {
                return Err(ScmFailure::git("archived patch exceeds byte cap"));
            }
            if sha256_hex(&bytes) != expected_sha {
                return Err(ScmFailure::git(format!("checksum mismatch for archived patch {}", verify_path.display())));
            }
            Ok(())
        })
        .await??;
        let patch_text = patch_path.to_string_lossy().into_owned();
        let args: Vec<&str> = if staged { vec!["apply", "--index", "--binary", &patch_text] } else { vec!["apply", "--binary", &patch_text] };
        let out = self.scm().git.outcome(cancel, wt_path, &args, &RunOptions::default()).await?;
        if !out.success() {
            return Err(ScmFailure::git(format!("failed to apply archived patch {}: {}", patch.file, out.stderr_text().trim())));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;

    use super::*;
    use crate::engine::Scm;
    use crate::worktree::manager::CreateRequest;

    struct FailAtStep {
        target: ArchiveStep,
        after: bool,
        seen: Mutex<Vec<ArchiveStep>>,
    }

    impl FailAtStep {
        fn before(target: ArchiveStep) -> Self {
            Self { target, after: false, seen: Mutex::default() }
        }

        fn after(target: ArchiveStep) -> Self {
            Self { target, after: true, seen: Mutex::default() }
        }
    }

    impl ArchiveStepObserver for FailAtStep {
        fn before_step(&self, step: ArchiveStep) -> Result<(), ScmFailure> {
            self.seen.lock().unwrap().push(step);
            if !self.after && step == self.target {
                return Err(ScmFailure::git(format!("simulated interruption before {step:?}")));
            }
            Ok(())
        }

        fn after_step(&self, step: ArchiveStep) -> Result<(), ScmFailure> {
            if self.after && step == self.target {
                return Err(ScmFailure::git(format!("simulated interruption after {step:?}")));
            }
            Ok(())
        }
    }

    async fn git_run(scm: &Scm, cwd: &Path, args: &[&str]) -> String {
        let cancel = CancellationToken::new();
        let out = scm.git.outcome(&cancel, cwd, args, &RunOptions::default()).await.unwrap();
        assert!(out.success(), "git {:?} failed: {}", args, out.stderr_text());
        out.stdout_text()
    }

    async fn setup_repo_and_worktree() -> (tempfile::TempDir, Arc<Scm>, Worktrees, WorktreeRecord) {
        let dir = crate::golden_tests::real_tempdir();
        let repo = dir.path().join("repo");
        let data_dir = dir.path().join("data");
        easyhub_testkit::create_dir_all(&repo);
        easyhub_testkit::create_dir_all(&data_dir);
        let scm = Scm::new(crate::testing::TestProcesses::shared(), easyhub_rt::testing::tokens().maintenance_io, data_dir.clone());
        git_run(&scm, &repo, &["init", "-b", "main"]).await;
        git_run(&scm, &repo, &["config", "user.email", "test@example.com"]).await;
        git_run(&scm, &repo, &["config", "user.name", "Test"]).await;
        easyhub_testkit::write(repo.join("tracked.txt"), "base line\n");
        easyhub_testkit::write(repo.join("staged.txt"), "staged base\n");
        git_run(&scm, &repo, &["add", "tracked.txt", "staged.txt"]).await;
        git_run(&scm, &repo, &["commit", "-m", "initial"]).await;

        let worktrees = Worktrees::new(scm.clone(), data_dir);
        let cancel = CancellationToken::new();
        let created = worktrees
            .create(
                CreateRequest {
                    project_path: repo.clone(),
                    session_id: "sess-archive-1".into(),
                    tx_id: "tx-1".into(),
                    name_hint: "feature-work".into(),
                    runtime_token: "rt-1".into(),
                    ..CreateRequest::default()
                },
                &cancel,
            )
            .await
            .unwrap();
        let wt_path = PathBuf::from(&created.path);

        // 1. Unmerged commit on the worktree branch.
        easyhub_testkit::write(wt_path.join("committed.txt"), "unmerged commit content\n");
        git_run(&scm, &wt_path, &["add", "committed.txt"]).await;
        git_run(&scm, &wt_path, &["commit", "-m", "unmerged feature commit"]).await;

        // 2. Staged modification.
        easyhub_testkit::write(wt_path.join("staged.txt"), "staged modified content\n");
        git_run(&scm, &wt_path, &["add", "staged.txt"]).await;

        // 3. Unstaged modification.
        easyhub_testkit::write(wt_path.join("tracked.txt"), "unstaged edited content\n");

        // 4. Untracked file (nested).
        easyhub_testkit::create_dir_all(wt_path.join("notes"));
        easyhub_testkit::write(wt_path.join("notes").join("draft.md"), "untracked draft\n");

        (dir, scm, worktrees, created)
    }

    #[tokio::test]
    async fn archive_and_restore_preserves_unmerged_commits_staged_unstaged_and_untracked() {
        let (_dir, scm, worktrees, record) = setup_repo_and_worktree().await;
        let cancel = CancellationToken::new();
        let wt_path = PathBuf::from(&record.path);
        let original_head = git_run(&scm, &wt_path, &["rev-parse", "HEAD"]).await.trim().to_owned();

        let manifest = worktrees.archive_and_remove_worktree(&record, &NoopArchiveObserver, &cancel).await.unwrap();
        assert_eq!(manifest.head_commit, original_head);
        assert!(manifest.staged_patch.is_some());
        assert!(manifest.unstaged_patch.is_some());
        assert_eq!(manifest.untracked.len(), 1);
        assert_eq!(manifest.untracked[0].rel_path, "notes/draft.md");
        assert!(!easyhub_testkit::exists(&wt_path), "worktree removed after durable archive");
        assert!(worktrees.record(&cancel, &record.id).await.unwrap().is_none());

        // Reopen conversation lookup finds the archived worktree by session_id.
        let found = worktrees.find_archive_for_session("sess-archive-1", &cancel).await.unwrap().expect("archive found");
        assert_eq!(found.worktree_id, record.id);

        // Seamless restore brings back commits, staged, unstaged, and untracked files verbatim.
        let restored = worktrees.restore_archived_worktree(&record.id, &cancel).await.unwrap();
        assert_eq!(restored.id, record.id);
        assert_eq!(git_run(&scm, &wt_path, &["rev-parse", "HEAD"]).await.trim(), original_head);
        assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path.join("committed.txt"))).unwrap(), "unmerged commit content\n");
        assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path.join("staged.txt"))).unwrap(), "staged modified content\n");
        assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path.join("tracked.txt"))).unwrap(), "unstaged edited content\n");
        assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path.join("notes").join("draft.md"))).unwrap(), "untracked draft\n");
        let staged_diff = git_run(&scm, &wt_path, &["diff", "--cached", "--name-only"]).await;
        assert_eq!(staged_diff.trim(), "staged.txt");
        let unstaged_diff = git_run(&scm, &wt_path, &["diff", "--name-only"]).await;
        assert_eq!(unstaged_diff.trim(), "tracked.txt");
    }

    #[tokio::test]
    async fn step_by_step_interruption_tests_cover_every_archive_step() {
        let cancel = CancellationToken::new();

        // Interrupting before or after each pre-removal step (1..=5) MUST keep the original worktree intact
        // and allow clean recovery + retry.
        for step in [
            ArchiveStep::PrepareDir,
            ArchiveStep::CaptureCommits,
            ArchiveStep::CaptureTrackedPatch,
            ArchiveStep::CaptureUntrackedFiles,
            ArchiveStep::CommitManifest,
        ] {
            // (a) Interrupt BEFORE step.
            let (_dir, _scm, worktrees, record) = setup_repo_and_worktree().await;
            let wt_path = PathBuf::from(&record.path);
            let fail_before = FailAtStep::before(step);
            assert!(worktrees.archive_and_remove_worktree(&record, &fail_before, &cancel).await.is_err(), "before {step:?}");
            assert!(easyhub_testkit::exists(&wt_path), "worktree must stay intact when interrupted before {step:?}");
            assert!(worktrees.read_completed_archive(&record.id, &cancel).await.is_err(), "incomplete archive before {step:?} must not be trusted");
            let cleaned = worktrees.cleanup_incomplete_archives(&cancel).await.unwrap();
            if step != ArchiveStep::PrepareDir {
                assert_eq!(cleaned, vec![record.id.clone()], "incomplete archive cleaned after {step:?}");
            }
            // Retry succeeds cleanly and restores verbatim.
            worktrees.archive_and_remove_worktree(&record, &NoopArchiveObserver, &cancel).await.unwrap();
            let restored = worktrees.restore_archived_worktree(&record.id, &cancel).await.unwrap();
            assert_eq!(restored.id, record.id);
            assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path.join("tracked.txt"))).unwrap(), "unstaged edited content\n");

            // (b) Interrupt AFTER step.
            let (_dir2, _scm2, worktrees2, record2) = setup_repo_and_worktree().await;
            let wt_path2 = PathBuf::from(&record2.path);
            let fail_after = FailAtStep::after(step);
            assert!(worktrees2.archive_and_remove_worktree(&record2, &fail_after, &cancel).await.is_err(), "after {step:?}");
            assert!(easyhub_testkit::exists(&wt_path2), "worktree must stay intact when interrupted after {step:?}");
            if step == ArchiveStep::CommitManifest {
                // Manifest IS durably committed after CommitManifest: restore works even if removal was interrupted!
                assert!(worktrees2.read_completed_archive(&record2.id, &cancel).await.is_ok());
            } else {
                assert!(worktrees2.read_completed_archive(&record2.id, &cancel).await.is_err());
            }
        }

        // Step 6: Interrupt BEFORE RemoveWorktree (after CommitManifest succeeded):
        // manifest is already durable and complete, so restoring works cleanly.
        let (_dir, _scm, worktrees, record) = setup_repo_and_worktree().await;
        let wt_path = PathBuf::from(&record.path);
        let fail_remove = FailAtStep::before(ArchiveStep::RemoveWorktree);
        assert!(worktrees.archive_and_remove_worktree(&record, &fail_remove, &cancel).await.is_err());
        assert!(worktrees.read_completed_archive(&record.id, &cancel).await.is_ok());
        let restored = worktrees.restore_archived_worktree(&record.id, &cancel).await.unwrap();
        assert_eq!(restored.id, record.id);
        assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path.join("notes").join("draft.md"))).unwrap(), "untracked draft\n");

        // Step 6: Interrupt AFTER RemoveWorktree: worktree is gone, archive is complete, restore succeeds.
        let (_dir2, _scm2, worktrees2, record2) = setup_repo_and_worktree().await;
        let wt_path2 = PathBuf::from(&record2.path);
        let fail_after_remove = FailAtStep::after(ArchiveStep::RemoveWorktree);
        assert!(worktrees2.archive_and_remove_worktree(&record2, &fail_after_remove, &cancel).await.is_err());
        assert!(!easyhub_testkit::exists(&wt_path2));
        let restored2 = worktrees2.restore_archived_worktree(&record2.id, &cancel).await.unwrap();
        assert_eq!(restored2.id, record2.id);
        assert_eq!(String::from_utf8(easyhub_testkit::read(wt_path2.join("staged.txt"))).unwrap(), "staged modified content\n");
    }

    #[tokio::test]
    async fn tampered_patch_or_traversal_path_fails_closed_on_restore() {
        let (_dir, _scm, worktrees, record) = setup_repo_and_worktree().await;
        let cancel = CancellationToken::new();
        let _manifest = worktrees.archive_and_remove_worktree(&record, &NoopArchiveObserver, &cancel).await.unwrap();
        let dir = archive_dir_for(worktrees.data_dir(), &record.id).unwrap();
        // Tamper with staged.patch -> checksum mismatch fails closed!
        easyhub_testkit::write(dir.join(STAGED_PATCH_FILE), "tampered diff bytes\n");
        let err = worktrees.restore_archived_worktree(&record.id, &cancel).await.unwrap_err();
        assert!(err.to_string().contains("checksum mismatch"), "{err}");
        // Traversal paths are rejected by path validation.
        assert!(!is_safe_rel_path("../escape.txt"));
        assert!(!is_safe_rel_path("/etc/passwd"));
        assert!(!is_safe_rel_path(".git/config"));
        assert!(is_safe_rel_path("notes/draft.md"));
    }
}

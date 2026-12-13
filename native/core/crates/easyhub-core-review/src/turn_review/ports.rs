//! What the turn review needs from the world around it. Each port has one real implementation
//! (composed in `easyhub-app-server-daemon`) and a scripted one in the tests.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use easyhub_core_api::turn_review::ReviewContent;
use easyhub_core_api::turn_review::ReviewError;
use serde_json::Value;

/// How a snapshot restore handles on-disk edits that diverged from the turn's end state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RestoreMode {
    /// Default strict restore: refuses if any target file diverged on disk and leaves worktree untouched.
    #[default]
    Strict,
    /// 3-way restore: merges non-overlapping edits with `git merge-file` and refuses atomically on any conflict.
    ThreeWay,
    /// Force restore: first records the current disk state as a GC-pinned `overwritten` commit in the
    /// shadow repository for 1-click recovery, then restores the target tree.
    ForceWithBackup,
}

/// One file whose on-disk state conflicts with restoring a turn snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictFile {
    pub path: String,
    pub target_oid: Option<String>,
    pub expected_oid: Option<String>,
    pub current_oid: Option<String>,
}

/// Result of a snapshot restore operation.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RestoreOutcome {
    pub restored_paths: Vec<String>,
    pub merged_paths: Vec<String>,
    pub overwritten_commit: Option<String>,
    pub overwritten_tree: Option<String>,
    pub overwritten_ref: Option<String>,
}

/// Failure of a snapshot restore operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotRestoreError {
    /// One or more files diverged incompatibly on disk; worktree was not modified.
    Conflict { conflicts: Vec<ConflictFile> },
    /// Any other failure (nested `.git`, missing baseline, contention, I/O, or Git failure).
    Review(ReviewError),
}

impl From<ReviewError> for SnapshotRestoreError {
    fn from(value: ReviewError) -> Self {
        Self::Review(value)
    }
}

impl std::fmt::Display for SnapshotRestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict { conflicts } => {
                let paths: Vec<&str> = conflicts.iter().map(|c| c.path.as_str()).collect();
                write!(f, "restore conflict; the worktree was not changed: {}", paths.join(", "))
            }
            Self::Review(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for SnapshotRestoreError {}

/// The Git baseline of one turn (Node's turn worktree snapshot): the tree of the work tree at the
/// start of the turn, kept so a review has a durable source.
#[async_trait]
pub trait WorktreeBase: Send + Sync {
    /// The canonical top level of the repository or plain worktree folder the turn ran in.
    fn root(&self) -> String;
    /// Whether this snapshot backs a real Git repository (`true`) or a plain non-Git folder (`false`).
    fn is_git_repo(&self) -> bool {
        true
    }
    /// Whether the filesystem at [`root`](Self::root) ignores filename ASCII case (probed via `lstat`).
    fn ignores_case(&self) -> bool {
        cfg!(windows)
    }
    fn baseline_tree(&self) -> String;
    /// The latest captured tree OID of this snapshot (empty until captured).
    fn current_tree(&self) -> String {
        String::new()
    }
    /// The recorded first states of the paths tools wrote (`baselineFiles` values), for the
    /// durable record.
    fn baseline_files(&self) -> Vec<Value>;
    /// A tool is about to replace `path`: its first-before bytes fill holes in the baseline
    /// (`recordTurnWorktreeFileChange`).
    fn record_file_change(&self, path: &str, before: &ReviewContent);
    /// The last refresh's review of the baseline against the worktree (the snapshot's `files`,
    /// `patch` and `patchTruncated`).
    fn review(&self) -> SnapshotReview;
    /// Brings the baseline's current capture up to date; `force` always captures afresh
    /// (`refreshTurnWorktreeSnapshot`).
    async fn refresh(&self, force: bool);
    /// One file's diff section between this snapshot's baseline and current tree, up to `max_bytes`.
    async fn file_patch(&self, _path: &str, _old_path: &str, _max_bytes: usize) -> Option<String> {
        None
    }
    /// Restores `paths` (or all paths differing between baseline and current when empty) from this
    /// snapshot's baseline tree under `mode` (Strict / ThreeWay / ForceWithBackup).
    async fn restore_paths(
        &self,
        _expected_tree: Option<&str>,
        _paths: &[String],
        _mode: RestoreMode,
        _checkpoint_id: &str,
    ) -> Result<RestoreOutcome, SnapshotRestoreError> {
        Err(SnapshotRestoreError::Review(ReviewError::new("snapshot restore is unavailable")))
    }
    /// Restores paths from a previously created `overwritten` rollback commit/ref in the shadow repo.
    async fn restore_overwritten(&self, _commit_or_ref: &str, _paths: &[String]) -> Result<Vec<String>, ReviewError> {
        Err(ReviewError::new("overwritten rollback restore is unavailable"))
    }
}

/// What a refreshed snapshot holds of its diff.
#[derive(Clone, Default, Debug)]
pub struct SnapshotReview {
    pub files: Vec<crate::turn_review::review_diff::Obj>,
    pub patch: String,
    pub patch_truncated: bool,
}

/// The scope a recorded baseline is re-opened with.
#[derive(Clone, Default, Debug)]
pub struct ResumeScope {
    /// The paths the recording session owns; empty is unscoped.
    pub paths: Vec<String>,
    pub baseline_files: Vec<Value>,
}

#[async_trait]
pub trait ReviewWorktrees: Send + Sync {
    /// `resumeTurnWorktreeSnapshot`: a recorded baseline tree re-opened; `None` when it is gone.
    async fn resume(&self, worktree: &str, baseline_tree: &str, scope: &ResumeScope) -> Option<Arc<dyn WorktreeBase>>;
    /// `resumeTurnWorktreeFilePatch`: one file of a recorded baseline against the worktree now.
    async fn resume_file_patch(
        &self,
        worktree: &str,
        baseline_tree: &str,
        scope: &ResumeScope,
        path: &str,
        old_path: &str,
        max_bytes: usize,
    ) -> Option<crate::turn_review::review_diff::Obj>;
    /// `forgetTurnWorktreeRoot(root)`: the removed and the kept shadow paths.
    async fn forget_root(&self, root: &str) -> (Vec<std::path::PathBuf>, Vec<std::path::PathBuf>);
    /// `createTurnWorktreeSnapshot(worktree)`: captures a Git repository or plain directory; `None`
    /// only when `worktree` is not an existing directory or capture fails.
    async fn create(&self, worktree: &str) -> Option<Arc<dyn WorktreeBase>>;
    /// Restores `paths` of `worktree` back to `baseline_tree` under `mode`, creating an `overwritten`
    /// rollback commit when `mode == RestoreMode::ForceWithBackup`.
    async fn restore_tree(
        &self,
        _worktree: &str,
        _baseline_tree: &str,
        _expected_tree: Option<&str>,
        _paths: &[String],
        _mode: RestoreMode,
        _checkpoint_id: &str,
    ) -> Result<RestoreOutcome, SnapshotRestoreError> {
        Err(SnapshotRestoreError::Review(ReviewError::new("snapshot restore is unavailable")))
    }
    /// Restores `paths` from an `overwritten` rollback commit/ref in `worktree`'s shadow repository.
    async fn restore_overwritten_commit(&self, _worktree: &str, _commit_or_ref: &str, _paths: &[String]) -> Result<Vec<String>, ReviewError> {
        Err(ReviewError::new("overwritten rollback restore is unavailable"))
    }
    /// `noteTurnWorktreeChange(paths)`: a boundary signal; `None` means anything may have changed.
    fn note_change(&self, paths: Option<&[String]>);
    /// `onTurnReviewChanged(listener)`: the listener runs once after the task that stamped a worktree
    /// or changed a snapshot's review.
    fn on_review_changed(&self, listener: Arc<dyn Fn() + Send + Sync>) -> Arc<dyn Fn() -> bool + Send + Sync>;
    /// `canonicalPath(path)`: the path with the symlinks of its nearest existing ancestor
    /// resolved, spelled the way Git reports the root.
    fn canonical_path(&self, path: &str) -> String;
    /// Resolves once every review signal raised so far has reached its listeners (what a Node caller gets from one `await` after the
    /// signal's task). Only a worktree port that dispatches signals has anything to wait for.
    #[cfg(any(test, feature = "test-support"))]
    async fn review_signal_settled(&self) {}
}

pub struct GitRun {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// `runGitOffThread`: one Git child to completion. An `Err` is a spawn failure, a timeout or an
/// output overflow (Node rejects).
#[async_trait]
pub trait ReviewGit: Send + Sync {
    async fn run_with(&self, cwd: &str, args: &[String], input: Vec<u8>, options: &GitOptions) -> Result<GitRun, String>;

    async fn run(&self, cwd: &str, args: &[String], input: Vec<u8>) -> Result<GitRun, String> {
        self.run_with(cwd, args, input, &GitOptions::default()).await
    }
}

/// What runGitOffThread takes besides the arguments.
#[derive(Clone, Debug)]
pub struct GitOptions {
    /// nv: { GIT_INDEX_FILE }: the scratch index a command reads and writes.
    pub index_file: Option<std::path::PathBuf>,
    /// maxBytes: output past it fails the run with [OUTPUT_OVERFLOW].
    pub max_bytes: Option<u64>,
    /// timeoutMs: the child is killed and the run fails once it has run this long.
    pub timeout: Duration,
}

impl Default for GitOptions {
    fn default() -> Self {
        Self { index_file: None, max_bytes: None, timeout: COMMAND_TIMEOUT }
    }
}

/// `COMMAND_TIMEOUT_MS` of `turn-worktree-snapshot.mjs`: every shadow-repository command.
pub const COMMAND_TIMEOUT: Duration = Duration::from_millis(30_000);
/// The `timeoutMs: 300_000` of `scheduleShadowGc`.
pub const GC_TIMEOUT: Duration = Duration::from_millis(300_000);
/// `APPLY_TIMEOUT_MS` of `turn-changes.mjs`: the Git reads and the apply of an Undo/Reapply.
pub const APPLY_TIMEOUT: Duration = Duration::from_millis(60_000);
/// The `timeoutMs: 10_000` of `ignoredChangePaths` (`turn-snapshot.mjs`).
pub const IGNORED_PATHS_TIMEOUT: Duration = Duration::from_millis(10_000);

impl GitOptions {
    pub fn timeout(timeout: Duration) -> Self {
        Self { timeout, ..Self::default() }
    }
}

/// The Err of a run whose output passed maxBytes (Node's EMAXBUFFER).
pub const OUTPUT_OVERFLOW: &str = "EMAXBUFFER";

/// What [`ReviewDisk::current_text`] found.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CurrentText {
    Absent,
    /// Unreadable, binary, large, or reached through a link.
    Unreadable,
    Text(String),
}

/// Synchronous reads for a job that runs on the interactive read lane.
pub trait ReadFs {
    fn read(&self, path: &Path) -> std::io::Result<Option<Vec<u8>>>;
    fn stat(&self, path: &Path) -> std::io::Result<Option<FileStamp>>;
    /// `readdir(path, { withFileTypes })`: `(name, is_file, is_dir)`; a missing directory is empty.
    fn list(&self, path: &Path) -> std::io::Result<Vec<(String, bool, bool)>>;
}

pub type ReadJob = Box<dyn FnOnce(&dyn ReadFs) + Send>;

/// Synchronous file access for a job that runs on the durability lane.
pub trait BlockingFs: ReadFs {
    /// `writeFileAtomicAsync(path, bytes, { createOnly, fsync })`.
    fn write_atomic(&self, path: &Path, bytes: &[u8], create_only: bool, fsync: bool) -> std::io::Result<()>;
    /// `rm(path, { force: true })`.
    fn remove(&self, path: &Path) -> std::io::Result<()>;
    /// `rm(path, { recursive: true, force: true })`.
    fn remove_tree(&self, path: &Path) -> std::io::Result<()>;
    /// `mkdir(path, { recursive: true, mode: 0o700 })`.
    fn create_private_dir_all(&self, path: &Path) -> std::io::Result<()>;
    /// Appends `bytes` to `path` (created when missing) and reads them back from where they were
    /// written. Bytes that are not all there are cut away (the file returns to its prior size)
    /// before the error is returned, so a later read never applies them and a partial line never
    /// stays in the middle of the file.
    fn append_verified(&self, path: &Path, bytes: &[u8]) -> std::io::Result<Appended>;
}

/// What [`BlockingFs::append_verified`] left in the file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Appended {
    /// The size the file had before the append.
    pub prior_size: u64,
    /// The file after it.
    pub stamp: FileStamp,
}

pub type BlockingJob = Box<dyn FnOnce(&dyn BlockingFs) + Send>;

/// What `currentFile` finds.
#[derive(Clone, PartialEq, Debug)]
pub enum CurrentFile {
    Absent,
    Unsafe,
    Present { file: std::path::PathBuf, size: u64, sig: String },
}

/// lstat of a path (links are not followed).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LinkStat {
    pub is_file: bool,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// mtimeMs and ctimeMs.
    pub mtime_ms: f64,
    pub change_ms: f64,
    /// `(dev, ino)` on Unix, used to verify case-insensitivity via `lstat` probe without writing.
    pub inode: Option<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FileStamp {
    pub mtime_ms: f64,
    pub size: u64,
}

/// The files of the review store (`<data>/turn-snapshots`), on the durability lane.
#[async_trait]
pub trait ReviewDisk: Send + Sync {
    async fn read(&self, path: &Path) -> std::io::Result<Option<Vec<u8>>>;
    async fn stat(&self, path: &Path) -> std::io::Result<Option<FileStamp>>;
    /// Writes by rename, flushed before it is published: a crash must not leave a record that
    /// reads as NUL.
    async fn write_atomic(&self, path: &Path, bytes: Vec<u8>) -> std::io::Result<()>;
    /// Removes a file; a missing one is not an error (`rm({ force: true })`).
    async fn remove(&self, path: &Path) -> std::io::Result<()>;
    async fn list(&self, dir: &Path) -> std::io::Result<Vec<(String, FileStamp)>>;
    async fn create_dir_all(&self, dir: &Path) -> std::io::Result<()>;
    /// lstat(path); a missing path is None.
    async fn lstat(&self, path: &Path) -> std::io::Result<Option<LinkStat>>;
    /// Runs `job` on the interactive read lane, so a read never queues behind writes.
    async fn blocking_read(&self, job: ReadJob) -> std::io::Result<()>;
    /// Runs `job` on the durability lane, under `lock`'s file lock (`<lock>.lock`, waited for as long as given)
    /// when given. A lock not taken in that time is the `Err`; the job did not run.
    async fn blocking(&self, lock: Option<(&Path, Duration)>, job: BlockingJob) -> std::io::Result<()>;
    /// `currentFile({ root, path })` of the session review: the recorded file read under the link
    /// rules of `currentText`.
    async fn current_file(&self, root: &str, path: &str) -> CurrentFile;
    /// `readBounded(file, maxBytes)`: the whole file, `None` when it is larger or cannot be read.
    async fn read_bounded(&self, file: &Path, max_bytes: u64) -> Option<Vec<u8>>;
    /// `fileDigest`: the SHA-256 of a regular file up to `max_bytes`, `None` otherwise.
    async fn file_digest(&self, file: &Path, max_bytes: u64) -> Option<String>;
    /// rename(from, to).
    async fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    /// copyFile(from, to).
    async fn copy_file(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    /// rm(dir, { recursive: true, force: true }).
    async fn remove_tree(&self, dir: &Path) -> std::io::Result<()>;
    /// Removes an empty directory (`rmdir`); a missing directory is not an error, while a
    /// non-empty directory or non-directory fails closed with an I/O error.
    async fn remove_empty_dir(&self, dir: &Path) -> std::io::Result<()>;
    /// Whether `path` is a directory now (`stat(path).isDirectory()`).
    async fn is_dir(&self, path: &Path) -> bool;
    /// `currentText(root, path)`: the recorded file's text now, read only through its recorded
    /// location (never through a link) and only when it is small UTF-8 text.
    async fn current_text(&self, root: &str, path: &str) -> CurrentText;
    /// `Date.now()`.
    fn now_ms(&self) -> f64;
}

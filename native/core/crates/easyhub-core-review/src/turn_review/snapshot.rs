//! A turn's worktree snapshot over the shadow repository (Node `createTurnWorktreeSnapshot`,
//! `resumeTurnWorktreeSnapshot`, `refreshTurnWorktreeSnapshot`, `materializeToolBaselines`,
//! `recordTurnWorktreeFileChange`).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;

use easyhub_rt::SerialChain;

use async_trait::async_trait;
use easyhub_core_api::turn_review::ReviewContent;
use easyhub_core_api::turn_review::ReviewError;
use indexmap::IndexMap;
use serde_json::Value;

use super::nodepath;
use super::patch::clean;
use super::ports::RestoreMode;
use super::ports::RestoreOutcome;
use super::ports::SnapshotRestoreError;
use super::ports::SnapshotReview;
use super::ports::WorktreeBase;
use super::review_diff::Obj;
use super::review_diff::review_diff_too_large;
use super::shadow::BaselineEntry;
use super::shadow::MAX_UNTRACKED_FILE_BYTES;
use super::shadow::Root;
use super::shadow::ShadowRepos;
use super::shadow::TreeReview;
use super::shadow::canonical_path;
use super::shadow::fold_path_key;
use super::shadow::nul_list;
use super::shadow::pending_content;
use super::shadow::safe_relative_path;

type R<T> = Result<T, String>;

/// A tool-written path's first state, not yet folded into the baseline tree.
#[derive(Clone)]
struct Pending {
    content: Option<Vec<u8>>,
    omitted: Option<u64>,
}

/// The pending paths whose first state the baseline tree lacks: a path whose exact baseline is
/// already in the tree keeps it, one that is not and whose bytes were never captured is recorded
/// as omitted.
fn missing_baselines(
    pending: &[(String, Pending)],
    present: &HashSet<String>,
    tracked: &HashSet<String>,
    ignored: &HashSet<String>,
    ignore_case: bool,
) -> Vec<BaselineEntry> {
    pending
        .iter()
        .filter(|(path, p)| {
            let key = fold_path_key(path, ignore_case);
            !present.contains(&key)
                && (p.content.is_none()
                    || p.omitted.is_some()
                    || (!tracked.contains(&key) && (ignored.contains(&key) || p.content.as_ref().is_some_and(|c| c.len() > MAX_UNTRACKED_FILE_BYTES))))
        })
        .map(|(path, p)| BaselineEntry {
            path: path.clone(),
            content: p.content.clone(),
            oid: None,
            omitted: p.omitted.is_some(),
            size: p.omitted.unwrap_or(0),
        })
        .collect()
}

struct Snap {
    baseline_tree: String,
    current_tree: String,
    /// The change stamp the last capture started from.
    captured: Option<u64>,
    refresh_seq: u64,
    review: TreeReview,
    scope_paths: Option<Vec<String>>,
    tool_paths: HashSet<String>,
    pending: IndexMap<String, Pending>,
    baseline_files: IndexMap<String, Value>,
}

pub(super) struct ShadowSnapshot {
    root: Arc<Root>,
    snap: Mutex<Snap>,
    /// A refresh in flight; a caller waits for it (`refreshing`).
    gate: Arc<SerialChain>,
}

pub(super) struct ResumeFilePatch<'a> {
    pub worktree: &'a str,
    pub baseline_tree: &'a str,
    pub paths: &'a [String],
    pub baseline_files: &'a [Value],
    pub path: &'a str,
    pub old_path: &'a str,
    pub max_bytes: usize,
}

impl ShadowSnapshot {
    fn snap(&self) -> std::sync::MutexGuard<'_, Snap> {
        self.snap.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `createTurnWorktreeSnapshot(worktree)`: captures both Git repositories and plain non-Git
    /// directories; returns `None` only when `worktree` is not an existing directory or capture fails.
    pub(super) async fn create(repos: &ShadowRepos, worktree: &str) -> Option<Arc<Self>> {
        let (root_path, is_git_repo) = repos.snapshot_root(worktree).await?;
        let root = repos.state_for_root_kind(&root_path, is_git_repo).await;
        let guard = root.lock().await;
        let mark = root.change_stamp();
        let tree = root.capture_tree(&HashSet::new(), None).await.ok().filter(|t| !t.is_empty())?;
        drop(guard);
        root.schedule_gc();
        Some(Arc::new(Self {
            root,
            snap: Mutex::new(Snap {
                baseline_tree: tree.clone(),
                current_tree: tree,
                captured: Some(mark),
                refresh_seq: 0,
                review: TreeReview::default(),
                scope_paths: None,
                tool_paths: HashSet::new(),
                pending: IndexMap::new(),
                baseline_files: IndexMap::new(),
            }),
            gate: SerialChain::new(),
        }))
    }

    /// `resumeTurnWorktreeSnapshot`: a recorded baseline re-opened after the in-memory tracker was
    /// lost. `paths` scopes both the diff and any later revert to what the recording session owns.
    pub(super) async fn resume(repos: &ShadowRepos, worktree: &str, baseline_tree: &str, paths: &[String], baseline_files: &[Value]) -> Option<Arc<Self>> {
        let tree = clean(baseline_tree).to_owned();
        if tree.is_empty() {
            return None;
        }
        let (root_path, is_git_repo) = repos.snapshot_root(worktree).await?;
        let root = repos.state_for_root_kind(&root_path, is_git_repo).await;
        let after = root.capture_sequence();
        let guard = root.lock().await;
        if !root.recorded_tree(&tree).await.ok()? {
            return None;
        }
        let mut scope: Vec<String> = Vec::new();
        for p in paths {
            if !scope.contains(p) {
                scope.push(p.clone());
            }
        }
        let scope_paths = (!scope.is_empty()).then(|| scope.clone());
        let entries: Vec<BaselineEntry> = baseline_files.iter().filter_map(BaselineEntry::from_value).collect();
        let (baseline, files) = root.apply_baseline_files(&tree, &entries, None).await.ok()?;
        let tool_paths: HashSet<String> = scope.into_iter().collect();
        let current = root.capture_tree(&tool_paths, Some(after)).await.ok()?;
        let review = root.diff_trees(&baseline, &current, scope_paths.as_deref()).await.ok()?;
        drop(guard);
        let baseline_map = files.into_iter().map(|e| (root.key(e["path"].as_str().unwrap_or("")), e)).collect();
        let snapshot = Self {
            root,
            snap: Mutex::new(Snap {
                baseline_tree: baseline,
                current_tree: tree,
                captured: None,
                refresh_seq: 0,
                review: TreeReview::default(),
                scope_paths,
                tool_paths,
                pending: IndexMap::new(),
                baseline_files: baseline_map,
            }),
            gate: SerialChain::new(),
        };
        let review = snapshot.with_omitted_baselines(review).await;
        snapshot.snap().current_tree = review.current_tree.clone();
        snapshot.snap().review = review;
        Some(Arc::new(snapshot))
    }

    /// `resumeTurnWorktreeFilePatch`: one file's patch of a recorded baseline against the worktree
    /// now. `paths` is the recording session's scope, every target checked on its own. `None` when
    /// the baseline is gone.
    pub(super) async fn resume_file_patch(repos: &ShadowRepos, req: ResumeFilePatch<'_>) -> Option<Obj> {
        let ResumeFilePatch { worktree, baseline_tree, paths, baseline_files, path, old_path, max_bytes } = req;
        let tree = clean(baseline_tree).to_owned();
        if tree.is_empty() {
            return None;
        }
        let (root_path, is_git_repo) = repos.snapshot_root(worktree).await?;
        let root = repos.state_for_root_kind(&root_path, is_git_repo).await;
        let scope: Option<HashSet<String>> = (!paths.is_empty()).then(|| paths.iter().map(|p| root.key(p)).collect());
        let allowed = |rel: &str| scope.as_ref().is_none_or(|s| s.contains(&root.key(rel)));
        let target = safe_relative_path(&root_path, path).ok()?;
        if !allowed(&target) {
            let mut reply = Obj::new();
            reply.insert("patch".into(), Value::String(String::new()));
            return Some(reply);
        }
        let source = if clean(old_path).is_empty() { String::new() } else { safe_relative_path(&root_path, old_path).ok()? };
        // Only authorized paths reach the diff.
        let targets: Vec<String> =
            if !source.is_empty() && allowed(&source) && root.key(&source) != root.key(&target) { vec![target, source] } else { vec![target] };
        let keys: HashSet<String> = targets.iter().map(|t| root.key(t)).collect();
        let after = root.capture_sequence();
        let _guard = root.lock().await;
        if !root.recorded_tree(&tree).await.ok()? {
            return None;
        }
        // Only this file's recorded first states change its side of the tree.
        let entries: Vec<BaselineEntry> = baseline_files
            .iter()
            .filter_map(BaselineEntry::from_value)
            .filter(|e| safe_relative_path(&root_path, &e.path).is_ok_and(|rel| keys.contains(&root.key(&rel))))
            .collect();
        let (baseline, _) = root.apply_baseline_files(&tree, &entries, None).await.ok()?;
        let current = root.capture_tree(&targets.iter().cloned().collect(), Some(after)).await.ok()?;
        root.file_patch(&baseline, &current, &targets[0], targets.get(1).map_or("", String::as_str), max_bytes).await.ok()
    }

    pub(super) async fn restore_tree(
        repos: &ShadowRepos,
        worktree: &str,
        baseline_tree: &str,
        expected_tree: Option<&str>,
        paths: &[String],
        mode: RestoreMode,
        checkpoint_id: &str,
    ) -> Result<RestoreOutcome, SnapshotRestoreError> {
        let Some((root_path, is_git_repo)) = repos.snapshot_root(worktree).await else {
            return Err(SnapshotRestoreError::Review(ReviewError::new("worktree directory is unavailable")));
        };
        let root = repos.state_for_root_kind(&root_path, is_git_repo).await;
        root.restore_tree_paths(baseline_tree, expected_tree, paths, mode, checkpoint_id).await
    }

    pub(super) async fn restore_overwritten_commit(
        repos: &ShadowRepos,
        worktree: &str,
        commit_or_ref: &str,
        paths: &[String],
    ) -> Result<Vec<String>, ReviewError> {
        let Some((root_path, is_git_repo)) = repos.snapshot_root(worktree).await else {
            return Err(ReviewError::new("worktree directory is unavailable"));
        };
        let root = repos.state_for_root_kind(&root_path, is_git_repo).await;
        root.restore_overwritten_commit(commit_or_ref, paths).await
    }

    /// `withOmittedBaselines`: rows and patch sections for omitted baselines inside the review scope.
    async fn with_omitted_baselines(&self, mut review: TreeReview) -> TreeReview {
        let omitted: Vec<(String, u64)> = {
            let snap = self.snap();
            let scope = snap.scope_paths.as_ref().map(|p| p.iter().map(|v| self.root.key(v)).collect::<HashSet<_>>());

            snap.baseline_files
                .values()
                .filter(|e| e.get("omitted") == Some(&Value::Bool(true)))
                .filter_map(|e| Some((e.get("path")?.as_str()?.to_owned(), e.get("size").and_then(Value::as_f64).unwrap_or(0.0) as u64)))
                .filter(|(path, _)| scope.as_ref().is_none_or(|s| s.contains(&self.root.key(path))))
                .collect()
        };
        if omitted.is_empty() {
            return review;
        }
        let keys: HashSet<String> = omitted.iter().map(|(p, _)| self.root.key(p)).collect();
        review.files.retain(|f| !keys.contains(&self.root.key(f["path"].as_str().unwrap_or(""))));
        for (path, size) in omitted {
            let present = self.root_disk_exists(&path).await;
            let new_header = if present { format!("b/{path}") } else { "/dev/null".to_owned() };
            review.patch.push_str(&format!(
                "diff --git a/{path} b/{path}\n{}binary/large file {} ({size} bytes; content not captured)\nBinary files a/{path} and {new_header} differ\n",
                if present { "" } else { "deleted file mode 100644\n" },
                if present { "changed" } else { "deleted" },
            ));
            let mut file = Obj::new();
            file.insert("path".into(), Value::String(path));
            file.insert("oldPath".into(), Value::Null);
            file.insert("status".into(), Value::String(if present { "M" } else { "D" }.into()));
            file.insert("additions".into(), Value::Null);
            file.insert("deletions".into(), Value::Null);
            file.insert("binary".into(), Value::Bool(true));
            file.insert("omitted".into(), Value::Bool(true));
            file.insert("size".into(), Value::from(size));
            review.files.push(file);
        }
        review.files.sort_by(|a, b| easyhub_js::locale_compare(a["path"].as_str().unwrap_or(""), b["path"].as_str().unwrap_or("")));
        review.diff_too_large = review_diff_too_large(&review.files, &review.patch);
        review
    }

    async fn root_disk_exists(&self, rel: &str) -> bool {
        self.root.disk_exists(&nodepath::resolve_host(&[&self.root.root, rel])).await
    }

    fn capture_needed(&self) -> bool {
        let snap = self.snap();
        match snap.captured {
            None => true,
            Some(stamp) => !snap.pending.is_empty() || stamp != self.root.change_stamp(),
        }
    }

    async fn ignored_among(&self, paths: &[&str]) -> R<HashSet<String>> {
        if !self.root.is_git_repo {
            return Ok(HashSet::new());
        }
        let input = format!("{}\0", paths.join("\0")).into_bytes();
        let out = self.root.plain_run(&["check-ignore", "--no-index", "-z", "--stdin"], input, true).await?;
        if out.code > 1 {
            return Err(format!("git check-ignore failed ({}): {}", out.code, clean(&String::from_utf8_lossy(&out.stderr))));
        }
        Ok(nul_list(&out.stdout).iter().map(|p| self.root.key(p)).collect())
    }

    /// `materializeToolBaselines`: the pending first states fill what the baseline tree lacks.
    async fn materialize(&self) -> R<()> {
        let (tree, pending): (String, Vec<(String, Pending)>) = {
            let snap = self.snap();
            (snap.baseline_tree.clone(), snap.pending.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        };
        if pending.is_empty() {
            return Ok(());
        }
        let paths: Vec<&str> = pending.iter().map(|(p, _)| p.as_str()).collect();
        let mut args = vec!["ls-tree", "-r", "-z", "--name-only", tree.as_str(), "--"];
        args.extend(&paths);
        let listed = self.root.shadow_run(&args, Vec::new()).await?;
        let present: HashSet<String> = nul_list(&listed.stdout).iter().map(|p| self.root.key(p)).collect();
        // A leading ':' is pathspec magic to ls-tree and check-ignore.
        let literal = paths.iter().all(|p| !p.starts_with(':'));
        let tracked = self.root.source_tracked();
        let ignore_case = self.root.ignores_case;
        let asks_ignored = |(path, p): &(String, Pending)| {
            let key = fold_path_key(path, ignore_case);
            p.content.as_ref().is_some_and(|c| c.len() <= MAX_UNTRACKED_FILE_BYTES) && !present.contains(&key) && !tracked.contains(&key)
        };
        let ignored = if !literal || pending.iter().any(asks_ignored) { self.ignored_among(&paths).await? } else { HashSet::new() };
        let missing = missing_baselines(&pending, &present, &tracked, &ignored, ignore_case);
        let absent: Option<HashSet<String>> = literal.then(|| paths.iter().map(|p| self.root.key(p)).filter(|k| !present.contains(k)).collect());
        let (next_tree, files) = self.root.apply_baseline_files(&tree, &missing, absent.as_ref()).await?;
        let mut snap = self.snap();
        snap.baseline_tree = next_tree;
        for entry in files {
            let key = self.root.key(entry["path"].as_str().unwrap_or(""));
            snap.baseline_files.insert(key, entry);
        }
        for (path, _) in &pending {
            snap.pending.shift_remove(path);
        }
        // A changed baseline can change the diff even when the current tree did not.
        snap.current_tree = String::new();
        Ok(())
    }

    async fn refresh_now(&self, force: bool) -> R<()> {
        let called_at = self.snap().refresh_seq;
        let _flight = self.gate.acquire().await;
        if self.snap().refresh_seq > called_at {
            return Ok(());
        }
        if !force && !self.capture_needed() {
            return Ok(());
        }
        self.snap().refresh_seq += 1;
        let after = self.root.capture_sequence();
        let _lock = self.root.lock().await;
        let mark = self.root.change_stamp();
        self.materialize().await?;
        let (tool_paths, baseline, previous, scope) = {
            let snap = self.snap();
            (snap.tool_paths.clone(), snap.baseline_tree.clone(), snap.current_tree.clone(), snap.scope_paths.clone())
        };
        let current = self.root.capture_tree(&tool_paths, Some(after)).await?;
        if current != previous {
            let review = self.root.diff_trees(&baseline, &current, scope.as_deref()).await?;
            let review = self.with_omitted_baselines(review).await;
            let mut snap = self.snap();
            snap.current_tree = review.current_tree.clone();
            snap.review = review;
            // The turn-end capture (or any other) found what no read has shown.
            self.root.note_review_changed();
        }
        self.snap().captured = Some(mark);
        Ok(())
    }
}

#[async_trait]
impl WorktreeBase for ShadowSnapshot {
    fn root(&self) -> String {
        self.root.root.clone()
    }

    fn is_git_repo(&self) -> bool {
        self.root.is_git_repo
    }

    fn ignores_case(&self) -> bool {
        self.root.ignores_case
    }

    fn baseline_tree(&self) -> String {
        self.snap().baseline_tree.clone()
    }

    fn current_tree(&self) -> String {
        self.snap().current_tree.clone()
    }

    fn baseline_files(&self) -> Vec<Value> {
        self.snap().baseline_files.values().cloned().collect()
    }

    fn review(&self) -> SnapshotReview {
        let snap = self.snap();
        SnapshotReview { files: snap.review.files.clone(), patch: snap.review.patch.clone(), patch_truncated: snap.review.patch_truncated }
    }

    /// `recordTurnWorktreeFileChange`.
    fn record_file_change(&self, path: &str, before: &ReviewContent) {
        let rel = nodepath::relative_host(&self.root.root, &canonical_path(path)).replace('\\', "/");
        if rel.is_empty() || nodepath::is_absolute_host(&rel) || rel.split('/').any(|s| s == "..") {
            return;
        }
        self.root.bump_change();
        let mut snap = self.snap();
        if !snap.tool_paths.insert(rel.clone()) {
            return;
        }
        let (content, omitted) = pending_content(before);
        snap.pending.insert(rel, Pending { content, omitted });
    }

    /// `refreshTurnWorktreeSnapshot`. Best effort: a failure leaves the last capture standing.
    async fn refresh(&self, force: bool) {
        let _ = self.refresh_now(force).await;
    }

    async fn file_patch(&self, path: &str, old_path: &str, max_bytes: usize) -> Option<String> {
        let (baseline, current) = {
            let snap = self.snap();
            (snap.baseline_tree.clone(), snap.current_tree.clone())
        };
        let reply = self.root.file_patch(&baseline, &current, path, old_path, max_bytes).await.ok()?;
        if reply.get("patchOmitted") == Some(&Value::Bool(true)) {
            return None;
        }
        reply.get("patch").and_then(Value::as_str).map(str::to_owned)
    }

    async fn restore_paths(
        &self,
        expected_tree: Option<&str>,
        paths: &[String],
        mode: RestoreMode,
        checkpoint_id: &str,
    ) -> Result<RestoreOutcome, SnapshotRestoreError> {
        let (baseline, current) = {
            let snap = self.snap();
            (snap.baseline_tree.clone(), snap.current_tree.clone())
        };
        let expected = expected_tree.or_else(|| (!current.is_empty()).then_some(current.as_str()));
        self.root.restore_tree_paths(&baseline, expected, paths, mode, checkpoint_id).await
    }

    async fn restore_overwritten(&self, commit_or_ref: &str, paths: &[String]) -> Result<Vec<String>, ReviewError> {
        self.root.restore_overwritten_commit(commit_or_ref, paths).await
    }
}

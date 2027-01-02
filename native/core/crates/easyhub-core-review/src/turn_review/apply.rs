//! Replaying a record's patches: the `git apply` that undoes (reverse) or reapplies (forward) a
//! turn's own writes, all-or-nothing (Node `turn-changes.mjs`, `applyTurnChangeFiles`).

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use easyhub_core_api::turn_review::ReviewError;
use serde_json::Value;

use super::nodepath;
use super::patch::Section;
use super::patch::change_patch_buffer;
use super::patch::change_path_key;
use super::patch::clean;
use super::patch::obj_str;
use super::patch::safe_change_path;
use super::patch::split_patch_sections;
use super::ports::APPLY_TIMEOUT;
use super::ports::GitOptions;
use super::ports::ReadFs;
use super::ports::ReviewDisk;
use super::ports::ReviewGit;
use super::review_diff::Obj;

// WHY: bounds descendant directory walk against deep-tree/cycle DoS during nested `.git` checks; exceeding fails closed.
const MAX_NESTED_GIT_SCAN_DEPTH: usize = 32;
// WHY: bounds total entries scanned during nested `.git` descendant checks; exceeding fails closed.
const MAX_NESTED_GIT_SCAN_ENTRIES: usize = 10_000;

/// Fail-Closed nested `.git` guard (`_check_restore`): refuses a restore immediately if any
/// target path touches `.git`, has a nested `.git` at an ancestor directory under `root`, or
/// targets a directory containing a descendant `.git` (or exceeds scan bounds).
/// When `reject_root_git` is `true` (a plain non-Git folder turn), a `.git` created at `root`
/// itself also fails closed.
pub async fn check_restore_nested_git(disk: &dyn ReviewDisk, root: &str, reject_root_git: bool, rel_paths: &[String]) -> Result<(), ReviewError> {
    let root_path = PathBuf::from(root);
    if reject_root_git {
        match disk.lstat(&root_path.join(".git")).await {
            Ok(Some(_)) => {
                return Err(ReviewError::new("restore refused: nested .git repository found at worktree root"));
            }
            Ok(None) => {}
            Err(error) => {
                return Err(ReviewError::new(format!("restore refused: could not verify worktree root .git: {error}")));
            }
        }
    }
    let mut checked_ancestors: HashSet<PathBuf> = HashSet::new();
    let mut checked_targets: HashSet<PathBuf> = HashSet::new();
    for raw in rel_paths {
        let trimmed = clean(raw);
        if trimmed.is_empty() {
            continue;
        }
        // Fail closed on absolute paths, drive-letter prefixes, root escapes (`..`), `.`, empty
        // segments, unsafe characters, and `.git` segments before joining onto `root_path`.
        let Some(rel) = safe_change_path(trimmed) else {
            return Err(ReviewError::new(format!("restore refused: path {trimmed} is outside the worktree or touches a .git boundary")));
        };
        let segments: Vec<&str> = rel.split('/').collect();
        // Check every intermediate ancestor directory between `root` (exclusive) and the target (exclusive).
        let mut cursor = root_path.clone();
        for seg in segments.iter().take(segments.len().saturating_sub(1)) {
            cursor.push(seg);
            if checked_ancestors.insert(cursor.clone()) {
                match disk.lstat(&cursor).await {
                    Ok(Some(stat)) if stat.is_symlink => {
                        return Err(ReviewError::new(format!("restore refused: symlinked ancestor directory along {rel}")));
                    }
                    Ok(Some(_)) | Ok(None) => {}
                    Err(error) => {
                        return Err(ReviewError::new(format!("restore refused: could not inspect ancestor of {rel}: {error}")));
                    }
                }
                match disk.lstat(&cursor.join(".git")).await {
                    Ok(Some(_)) => {
                        return Err(ReviewError::new(format!("restore refused: nested .git repository found at ancestor of {rel}")));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        return Err(ReviewError::new(format!("restore refused: could not inspect ancestor of {rel}: {error}")));
                    }
                }
            }
        }
        // Check the target itself and any descendants if it is a directory on disk.
        let target = root_path.join(&rel);
        if !checked_targets.insert(target.clone()) {
            continue;
        }
        match disk.lstat(&target).await {
            Ok(Some(stat)) if stat.is_dir => {
                if scan_dir_for_nested_git(disk, &target, &rel).await? {
                    return Err(ReviewError::new(format!("restore refused: nested .git repository found inside {rel}")));
                }
            }
            Ok(Some(_)) | Ok(None) => {}
            Err(error) => {
                return Err(ReviewError::new(format!("restore refused: could not inspect target {rel}: {error}")));
            }
        }
    }
    Ok(())
}

/// Bounded iterative walk of `dir` on the interactive read lane; returns `Ok(true)` if any
/// descendant is named `.git` (ASCII case-insensitive), `Err` fail-closed if scan limits or I/O fail.
async fn scan_dir_for_nested_git(disk: &dyn ReviewDisk, dir: &Path, label: &str) -> Result<bool, ReviewError> {
    let start = dir.to_owned();
    let label_owned = label.to_owned();
    let result: Arc<Mutex<Option<Result<bool, ReviewError>>>> = Arc::new(Mutex::new(None));
    let out = result.clone();
    disk.blocking_read(Box::new(move |fs: &dyn ReadFs| {
        let found = scan_dir_sync(fs, &start, &label_owned);
        *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
    }))
    .await
    .map_err(|error| ReviewError::new(format!("restore refused: could not scan {label} for nested .git: {error}")))?;
    let taken = result.lock().unwrap_or_else(|e| e.into_inner()).take();
    taken.unwrap_or_else(|| Err(ReviewError::new(format!("restore refused: nested .git scan did not complete for {label}"))))
}

fn scan_dir_sync(fs: &dyn ReadFs, start: &Path, label: &str) -> Result<bool, ReviewError> {
    let mut stack: Vec<(PathBuf, usize)> = vec![(start.to_owned(), 0)];
    let mut visited = 0usize;
    while let Some((current, depth)) = stack.pop() {
        if depth > MAX_NESTED_GIT_SCAN_DEPTH {
            return Err(ReviewError::new(format!("restore refused: directory depth under {label} exceeded nested .git scan limit")));
        }
        let entries = fs.list(&current).map_err(|error| ReviewError::new(format!("restore refused: failed to read {label}: {error}")))?;
        for (name, _is_file, is_dir) in entries {
            visited += 1;
            if visited > MAX_NESTED_GIT_SCAN_ENTRIES {
                return Err(ReviewError::new(format!("restore refused: directory entries under {label} exceeded nested .git scan limit")));
            }
            if name.eq_ignore_ascii_case(".git") {
                return Ok(true);
            }
            if is_dir {
                stack.push((current.join(name), depth + 1));
            }
        }
    }
    Ok(false)
}

/// Refuses deleting or overwriting a case-only rename on a case-insensitive filesystem, where
/// deleting the old path would silently remove the renamed file itself.
pub(super) fn check_case_only_rename_deletion(files: &[Obj], ignores_case: bool) -> Result<(), ReviewError> {
    if !ignores_case {
        return Ok(());
    }
    for file in files {
        let path = clean(obj_str(file, "path"));
        let old_path = clean(obj_str(file, "oldPath"));
        if !path.is_empty() && !old_path.is_empty() && path != old_path && path.to_lowercase() == old_path.to_lowercase() {
            return Err(ReviewError::new(format!("restore refused: cannot delete case-only rename ({old_path} -> {path}) on a case-insensitive filesystem")));
        }
    }
    Ok(())
}

/// The scope of a replay: the directory the patches were taken against and how they were taken.
pub struct ReplayRoot<'a> {
    pub root: &'a str,
    pub kind: &'a str,
    pub counts: &'a str,
}

/// The object format (`sha1`/`sha256`) `git apply` hashes blobs with in `root`: the repository's
/// own, or sha1 outside any repository.
pub async fn repository_object_format(git: &dyn ReviewGit, root: &str) -> &'static str {
    let args = vec!["rev-parse".to_owned(), "--show-object-format".to_owned()];
    match git.run_with(root, &args, Vec::new(), &GitOptions::timeout(APPLY_TIMEOUT)).await {
        Ok(result) if result.code == 0 && clean(&String::from_utf8_lossy(&result.stdout)) == "sha256" => "sha256",
        _ => "sha1",
    }
}

fn mismatch(path: &str) -> ReviewError {
    ReviewError::new(format!("{path} has a recorded patch for a different path"))
}

/// Every path a stored patch touches must be exactly the recorded file's. Several sections are the
/// file's own segments in write order: each starts where the one before ended (a foreign edit in
/// between stays out of both), from the recorded old path to its current one.
fn assert_patch_matches_file(file: &Obj, buffer: &[u8]) -> Result<Vec<Section>, ReviewError> {
    let path = obj_str(file, "path");
    let sections = split_patch_sections(buffer);
    if sections.is_empty() {
        return Err(ReviewError::new(format!("{path} has a malformed recorded patch")));
    }
    let old_path = obj_str(file, "oldPath");
    if sections.len() > 1 {
        let mut at: String = if old_path.is_empty() { path.to_owned() } else { old_path.to_owned() };
        for section in &sections {
            for side in [&section.old_path, &section.new_path].into_iter().flatten() {
                if safe_change_path(side).is_none() {
                    return Err(mismatch(path));
                }
            }
            let start = section.old_path.as_ref().or(section.new_path.as_ref());
            if start.map(String::as_str) != Some(at.as_str()) {
                return Err(mismatch(path));
            }
            at = section.new_path.clone().or_else(|| section.old_path.clone()).unwrap_or_default();
        }
        if at != path {
            return Err(mismatch(path));
        }
        return Ok(sections);
    }
    let section = &sections[0];
    let status = obj_str(file, "status");
    let expected_old = if status == "A" { None } else { Some(if old_path.is_empty() { path } else { old_path }) };
    let expected_new = if status == "D" { None } else { Some(path) };
    for (actual, expected) in [(section.old_path.as_deref(), expected_old), (section.new_path.as_deref(), expected_new)] {
        let ok = match expected {
            None => actual.is_none(),
            Some(expected) => actual == Some(expected) && safe_change_path(actual.unwrap_or("")).is_some(),
        };
        if !ok {
            return Err(mismatch(path));
        }
    }
    Ok(sections)
}

/// The recorded root must still be the directory (and, for a Git record, the repository top level)
/// the patches were taken against.
async fn assert_recorded_root(disk: &dyn ReviewDisk, git: &dyn ReviewGit, record: &ReplayRoot<'_>) -> Result<String, ReviewError> {
    let root = clean(record.root);
    if root.is_empty() || !nodepath::is_absolute_host(root) {
        return Err(ReviewError::new("turn changes have no recorded root"));
    }
    if !disk.is_dir(std::path::Path::new(root)).await {
        return Err(ReviewError::new(format!("recorded root {root} is unavailable")));
    }
    if record.kind != "git" {
        return Ok(root.to_owned());
    }
    let args = vec!["rev-parse".to_owned(), "--show-toplevel".to_owned()];
    let result = git.run_with(root, &args, Vec::new(), &GitOptions::timeout(APPLY_TIMEOUT)).await.map_err(ReviewError::new)?;
    let top = clean(&String::from_utf8_lossy(&result.stdout)).to_owned();
    if result.code != 0 || top.is_empty() || change_path_key(&nodepath::resolve_host(&[&top])) != change_path_key(&nodepath::resolve_host(&[root])) {
        return Err(ReviewError::new(format!("recorded root {root} is no longer the repository top level")));
    }
    Ok(root.to_owned())
}

/// Apply (forward) or reverse-apply the given record files atomically in the recorded root: git
/// checks every hunk of every file before it writes any, so a conflict leaves the worktree
/// untouched. No `--reject`, no `--unsafe-paths`.
pub async fn apply_turn_change_files(
    disk: &dyn ReviewDisk,
    git: &dyn ReviewGit,
    record: &ReplayRoot<'_>,
    files: &[Obj],
    reverse: bool,
) -> Result<String, ReviewError> {
    let root = assert_recorded_root(disk, git, record).await?;
    let mut rel_paths: Vec<String> = Vec::with_capacity(files.len() * 2);
    for file in files {
        let path = clean(obj_str(file, "path"));
        if !path.is_empty() {
            rel_paths.push(path.to_owned());
        }
        let old = clean(obj_str(file, "oldPath"));
        if !old.is_empty() {
            rel_paths.push(old.to_owned());
        }
    }
    check_restore_nested_git(disk, &root, record.kind != "git", &rel_paths).await?;
    let ignores_case = super::shadow::probe_ignores_case(disk, &root).await;
    check_case_only_rename_deletion(files, ignores_case)?;
    let input = patch_input(files, reverse)?;
    // An older Git record (worktree diff) replays with the repository's own line-ending
    // conversion, the semantics the shadow snapshot hashed with. A record of the session's own tool
    // bytes (`counts: 'own'`, any kind) holds raw bytes, so nothing may convert them.
    let raw_bytes = record.kind != "git" || record.counts == "own";
    let mut args: Vec<String> = Vec::new();
    if raw_bytes {
        args.extend(["-c", "core.autocrlf=false", "-c", "core.eol=lf"].map(String::from));
    }
    args.extend(["-c", "core.quotepath=false", "apply"].map(String::from));
    if reverse {
        args.push("-R".into());
    }
    args.extend(["--whitespace=nowarn", "-"].map(String::from));
    let result = git.run_with(&root, &args, input, &GitOptions::timeout(APPLY_TIMEOUT)).await.map_err(ReviewError::new)?;
    if result.code != 0 {
        let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
        let detail = if !clean(&stderr).is_empty() {
            clean(&stderr).to_owned()
        } else if !clean(&stdout).is_empty() {
            clean(&stdout).to_owned()
        } else {
            format!("exit {}", result.code)
        };
        return Err(ReviewError::new(format!("{} failed; the worktree was not changed: {detail}", if reverse { "undo" } else { "reapply" })));
    }
    Ok(root)
}

/// The patch sections of every file, concatenated in the order `git apply` takes them.
fn patch_input(files: &[Obj], reverse: bool) -> Result<Vec<u8>, ReviewError> {
    let mut input: Vec<u8> = Vec::new();
    for file in files {
        let path = obj_str(file, "path");
        let old = obj_str(file, "oldPath");
        if safe_change_path(path).is_none() || (!old.is_empty() && safe_change_path(old).is_none()) {
            return Err(ReviewError::new(format!("{path} is not a safe recorded path")));
        }
        let buffer = match change_patch_buffer(file) {
            Some(b) if !b.is_empty() => b,
            _ => return Err(ReviewError::new(format!("{path} has no recorded patch"))),
        };
        let sections = assert_patch_matches_file(file, &buffer)?;
        // `git apply` takes a file's sections in input order, each on the result of the one before:
        // oldest first forward, newest first for an Undo.
        let ordered: Vec<&Section> = if reverse { sections.iter().rev().collect() } else { sections.iter().collect() };
        for section in ordered {
            let patch = &buffer[section.start..section.end];
            input.extend_from_slice(patch);
            if patch.last() != Some(&0x0a) {
                input.push(b'\n');
            }
        }
    }
    Ok(input)
}

/// The `record.files` of a record as owned objects.
pub fn record_files(record: &Obj) -> Vec<Obj> {
    record.get("files").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_object().cloned()).collect()).unwrap_or_default()
}

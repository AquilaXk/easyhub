//! Integration and adversarial tests for P1-9 FreeHand shadow snapshot extensions:
//! (a) non-Git plain directory snapshots,
//! (b) opt-in exec/bash unattributed change bucket,
//! (c) nested `.git` Fail-Closed restore guard (`_check_restore`),
//! (d) 3-way conflict handling + `overwritten` rollback commit preservation,
//! (e) dynamic `ignores_case()` FS `lstat` probe + 1 MiB / generated-dir sticky exclusion,
//! (f) FreeHand multi-session contention refusal for one-click Undo.
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "test fixtures: real directories and git repositories")]

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use easyhub_core_api::turn_review::CallChange;
use easyhub_core_api::turn_review::ChangesRead;
use easyhub_core_api::turn_review::ReviewContent;
use easyhub_core_api::turn_review::ReviewRead;
use easyhub_core_api::turn_review::TurnOpen;
use easyhub_core_api::turn_review::TurnReviewApi;

use super::apply::check_restore_nested_git;
use super::disk::LaneDisk;
use super::patch::CONTENDED_UNDO_REASON;
use super::ports::RestoreMode;
use super::ports::ReviewDisk;
use super::ports::ReviewGit;
use super::ports::SnapshotRestoreError;
use super::ports::WorktreeBase;
use super::scm_ports::ScmGit;
use super::shadow::MAX_UNTRACKED_FILE_BYTES;
use super::shadow::ShadowRepos;
use super::shadow::probe_ignores_case;
use super::snapshot::ShadowSnapshot;
use super::testing::review_at;
use super::tests::plain;

fn init_git_repo(ws: &Path) {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=test", "-c", "user.email=test@local", "-c", "maintenance.auto=false"])
            .args(args)
            .current_dir(ws)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["config", "core.autocrlf", "false"]);
    git(&["config", "core.eol", "lf"]);
    std::fs::write(ws.join("a.txt"), "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
}

fn shadow_repos(data: &Path) -> (ShadowRepos, Arc<dyn ReviewDisk>) {
    let tokens = easyhub_rt::testing::tokens();
    let processes = Arc::new(easyhub_spawn::LocalProcessManager::new(tokens.spawn_io, easyhub_spawn::ProcessConfig::default()));
    let scm = easyhub_scm::engine::Scm::new(processes, tokens.maintenance_io, data.join("scm-scratch"));
    let disk: Arc<dyn ReviewDisk> = Arc::new(LaneDisk::new(tokens));
    let git: Arc<dyn ReviewGit> = Arc::new(ScmGit::new(scm));
    (ShadowRepos::new(data.join("turn-worktree-snapshots-v1"), git, disk.clone()), disk)
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_non_git_directory_supports_shadow_snapshot_without_creating_dot_git() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("plain-folder"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("notes.txt"), "hello\n").unwrap();

    let (repos, _disk) = shadow_repos(&data);
    let ws_text = plain(&ws);
    let snap = ShadowSnapshot::create(&repos, &ws_text).await.expect("plain directory snapshot must succeed");
    assert!(!snap.is_git_repo());
    assert!(!snap.baseline_tree().is_empty());
    assert!(!ws.join(".git").exists(), "shadow snapshot must never create .git in user folder");

    // Non-existent path and regular file fail closed with None.
    assert!(ShadowSnapshot::create(&repos, &plain(&base.join("missing-dir"))).await.is_none());
    assert!(ShadowSnapshot::create(&repos, &plain(&ws.join("notes.txt"))).await.is_none());

    std::fs::write(ws.join("notes.txt"), "hello\nworld\n").unwrap();
    std::fs::write(ws.join("added.txt"), "brand new\n").unwrap();
    snap.refresh(true).await;

    let review = snap.review();
    let paths: Vec<&str> = review.files.iter().filter_map(|f| f.get("path").and_then(|v| v.as_str())).collect();
    assert_eq!(paths, vec!["added.txt", "notes.txt"]);
    assert!(review.patch.contains("+world\n"), "{}", review.patch);
    assert!(review.patch.contains("+brand new\n"), "{}", review.patch);

    // Resuming the recorded baseline tree works on the plain directory too.
    let resumed = ShadowSnapshot::resume(&repos, &ws_text, &snap.baseline_tree(), &[], &[]).await.expect("resume on plain dir");
    assert!(!resumed.is_git_repo());
    assert_eq!(resumed.review().files.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn opt_in_exec_bash_bucket_stays_separate_from_primary_file_tool_segments() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);
    std::fs::write(ws.join("shell.txt"), "before shell\n").unwrap();

    let ws_text = plain(&ws);
    let review = review_at(&data);
    let token = review.begin_turn(&ws_text, "s1", TurnOpen { checkpoint_id: "cp-exec".into() }).await.unwrap();

    // Primary file-tool edit on a.txt.
    let before_a = std::fs::read(ws.join("a.txt")).unwrap();
    let after_a = b"edited-by-tool\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after_a).unwrap();
    review
        .record_tool_changes(
            "s1",
            &ws_text,
            vec![CallChange { path: plain(&ws.join("a.txt")), new_path: None, before: ReviewContent::bytes(before_a), after: ReviewContent::bytes(after_a) }],
        )
        .await;

    // Unattributed exec/bash edits (no record_tool_changes call).
    std::fs::write(ws.join("shell.txt"), "after shell\n").unwrap();
    std::fs::write(ws.join("created_by_bash.txt"), "bash output\n").unwrap();
    review.note_change(None);

    assert!(review.complete_turn("s1", Some(&token)).await);

    let listed = review.turn_changes("s1", ChangesRead { checkpoint_id: "cp-exec".into(), patch: false, file: None }).await.unwrap();
    assert_eq!(listed["status"], "ready");
    let primary_paths: Vec<&str> = listed["files"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(primary_paths, vec!["a.txt"], "primary bucket keeps only file-tool edits");

    let unattr_paths: Vec<&str> = listed["unattributedFiles"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(unattr_paths, vec!["created_by_bash.txt", "shell.txt"]);
    assert_eq!(listed["canUndoUnattributed"], true);

    // Default undo restores ONLY primary file-tool edits; bash changes stay intact.
    let rev1 = listed["revision"].as_f64().unwrap();
    let after_primary_undo = review.revert_turn_changes("s1", "cp-exec", None, rev1).await.unwrap();
    assert!(std::fs::read_to_string(ws.join("a.txt")).unwrap().starts_with("line1\n"));
    assert_eq!(std::fs::read_to_string(ws.join("shell.txt")).unwrap(), "after shell\n");
    assert!(ws.join("created_by_bash.txt").exists());

    // Opt-in unattributed undo restores shell.txt and removes created_by_bash.txt.
    let rev2 = after_primary_undo["revision"].as_f64().unwrap();
    let after_exec_undo = review.revert_unattributed_turn_changes("s1", "cp-exec", None, rev2).await.unwrap();
    assert_eq!(std::fs::read_to_string(ws.join("shell.txt")).unwrap(), "before shell\n");
    assert!(!ws.join("created_by_bash.txt").exists());
    assert_eq!(after_exec_undo["canReapplyUnattributed"], true);

    // Opt-in unattributed reapply puts bash changes back.
    let rev3 = after_exec_undo["revision"].as_f64().unwrap();
    let _after_exec_redo = review.reapply_unattributed_turn_changes("s1", "cp-exec", None, rev3).await.unwrap();
    assert_eq!(std::fs::read_to_string(ws.join("shell.txt")).unwrap(), "after shell\n");
    assert_eq!(std::fs::read_to_string(ws.join("created_by_bash.txt")).unwrap(), "bash output\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn nested_git_guard_refuses_ancestor_descendant_and_direct_dot_git_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(ws.join("subrepo/.git")).unwrap();
    std::fs::write(ws.join("subrepo/inside.txt"), "v1\n").unwrap();
    std::fs::create_dir_all(ws.join("worktree-sub")).unwrap();
    std::fs::write(ws.join("worktree-sub/.git"), "gitdir: /somewhere/else\n").unwrap();
    std::fs::create_dir_all(ws.join("container/deep/.git")).unwrap();
    std::fs::write(ws.join("safe.txt"), "ok\n").unwrap();

    let (_repos, disk) = shadow_repos(&data);
    let ws_text = plain(&ws);

    // Safe sibling file passes even when unrelated subrepos exist elsewhere in root.
    assert!(check_restore_nested_git(disk.as_ref(), &ws_text, false, &["safe.txt".to_owned()]).await.is_ok());

    // Direct .git path (case-insensitive) fails closed.
    assert!(check_restore_nested_git(disk.as_ref(), &ws_text, false, &[".git/config".to_owned()]).await.is_err());
    assert!(check_restore_nested_git(disk.as_ref(), &ws_text, false, &[".GIT/HEAD".to_owned()]).await.is_err());

    // Ancestor nested .git directory fails closed.
    let err = check_restore_nested_git(disk.as_ref(), &ws_text, false, &["subrepo/inside.txt".to_owned()]).await.unwrap_err();
    assert!(err.message.contains("nested .git"), "{}", err.message);

    // Ancestor nested .git file (submodule / worktree) fails closed.
    let err = check_restore_nested_git(disk.as_ref(), &ws_text, false, &["worktree-sub/file.txt".to_owned()]).await.unwrap_err();
    assert!(err.message.contains("nested .git"), "{}", err.message);

    // Descendant nested .git inside target directory fails closed.
    let err = check_restore_nested_git(disk.as_ref(), &ws_text, false, &["container".to_owned()]).await.unwrap_err();
    assert!(err.message.contains("nested .git"), "{}", err.message);

    // Plain folder that later acquired a root .git fails closed when reject_root_git is true.
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    let err = check_restore_nested_git(disk.as_ref(), &ws_text, true, &["safe.txt".to_owned()]).await.unwrap_err();
    assert!(err.message.contains("nested .git"), "{}", err.message);
}

#[tokio::test(flavor = "multi_thread")]
async fn three_way_conflict_merge_and_force_restore_with_overwritten_rollback_commit() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);

    let ws_text = plain(&ws);
    let review = review_at(&data);
    let token = review.begin_turn(&ws_text, "s1", TurnOpen { checkpoint_id: "cp-3way".into() }).await.unwrap();

    // Turn modifies line 1 of a.txt.
    let before = std::fs::read(ws.join("a.txt")).unwrap();
    let after = b"turn-edit-1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after).unwrap();
    review
        .record_tool_changes(
            "s1",
            &ws_text,
            vec![CallChange { path: plain(&ws.join("a.txt")), new_path: None, before: ReviewContent::bytes(before), after: ReviewContent::bytes(after) }],
        )
        .await;
    assert!(review.complete_turn("s1", Some(&token)).await);

    // Case 1: User edits non-overlapping line 10 after turn.
    let user_non_overlap = "turn-edit-1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nuser-edit-10\n";
    std::fs::write(ws.join("a.txt"), user_non_overlap).unwrap();

    // Strict mode refuses and leaves worktree unchanged.
    let strict_err = review.restore_turn_with_mode(&ws_text, "s1", "cp-3way", &["a.txt".to_owned()], RestoreMode::Strict).await.unwrap_err();
    assert!(matches!(strict_err, SnapshotRestoreError::Conflict { ref conflicts } if conflicts.len() == 1 && conflicts[0].path == "a.txt"));
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), user_non_overlap);

    // ThreeWay merges non-overlapping edits cleanly (reverts line 1, keeps user's line 10).
    let merged = review.restore_turn_with_mode(&ws_text, "s1", "cp-3way", &["a.txt".to_owned()], RestoreMode::ThreeWay).await.unwrap();
    assert_eq!(merged.merged_paths, vec!["a.txt"]);
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nuser-edit-10\n");

    // Case 2: User edits conflicting line 1 directly.
    let user_conflict = "user-conflict-line-1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n";
    std::fs::write(ws.join("a.txt"), user_conflict).unwrap();

    // ThreeWay refuses true conflict without modifying disk.
    let conflict_err = review.restore_turn_with_mode(&ws_text, "s1", "cp-3way", &["a.txt".to_owned()], RestoreMode::ThreeWay).await.unwrap_err();
    assert!(matches!(conflict_err, SnapshotRestoreError::Conflict { ref conflicts } if conflicts.len() == 1 && conflicts[0].path == "a.txt"));
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), user_conflict);

    // ForceWithBackup records an `overwritten` rollback commit before overwriting disk.
    let forced = review.restore_turn_with_mode(&ws_text, "s1", "cp-3way", &["a.txt".to_owned()], RestoreMode::ForceWithBackup).await.unwrap();
    assert_eq!(forced.restored_paths, vec!["a.txt"]);
    let overwritten_ref = forced.overwritten_ref.expect("overwritten ref must be pinned");
    assert!(overwritten_ref.starts_with("refs/easyhub/overwritten/"), "{overwritten_ref}");
    assert!(forced.overwritten_commit.as_ref().is_some_and(|c| c.len() >= 40));
    assert!(std::fs::read_to_string(ws.join("a.txt")).unwrap().starts_with("line1\n"));

    // 1-click rollback restores the user's overwritten content back from the shadow repo.
    let rolled_back = review.restore_overwritten_backup(&ws_text, &overwritten_ref, &["a.txt".to_owned()]).await.unwrap();
    assert_eq!(rolled_back, vec!["a.txt"]);
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), user_conflict);
}

#[tokio::test(flavor = "multi_thread")]
async fn dynamic_ignores_case_probe_and_sticky_exclusions_for_over_1mib_and_generated_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("CaseProbeDir"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    let (repos, disk) = shadow_repos(&data);
    let ws_text = plain(&ws);

    // Verify dynamic `probe_ignores_case` agrees with actual FS behavior.
    let probed = probe_ignores_case(disk.as_ref(), &ws_text).await;
    let probe_lower = base.join("caseprobedir");
    let expected = std::fs::symlink_metadata(&probe_lower).is_ok();
    assert_eq!(probed, expected, "lstat probe must match real FS case-sensitivity");

    // Create snapshot on plain folder and test sticky exclusions.
    let snap = ShadowSnapshot::create(&repos, &ws_text).await.unwrap();
    assert_eq!(snap.ignores_case(), probed);

    // 1. File > 1 MiB is excluded and remains stickily excluded even after shrinking.
    let big_file = ws.join("artifact.bin");
    std::fs::write(&big_file, vec![b'x'; MAX_UNTRACKED_FILE_BYTES + 1]).unwrap();
    // 2. Generated directory (`node_modules`) is excluded stickily.
    std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
    std::fs::write(ws.join("node_modules/pkg/index.js"), "module.exports = 1;\n").unwrap();
    // 3. Normal small file IS captured.
    std::fs::write(ws.join("keep.txt"), "small\n").unwrap();

    snap.refresh(true).await;
    let paths_first: Vec<String> = snap.review().files.iter().filter_map(|f| f["path"].as_str().map(str::to_owned)).collect();
    assert_eq!(paths_first, vec!["keep.txt"]);

    // Shrink artifact.bin below 1 MiB and add another file under node_modules: both remain stickily excluded.
    std::fs::write(&big_file, "tiny now\n").unwrap();
    std::fs::write(ws.join("node_modules/pkg/second.js"), "module.exports = 2;\n").unwrap();
    std::fs::write(ws.join("keep2.txt"), "also small\n").unwrap();

    snap.refresh(true).await;
    let paths_second: Vec<String> = snap.review().files.iter().filter_map(|f| f["path"].as_str().map(str::to_owned)).collect();
    assert_eq!(paths_second, vec!["keep.txt", "keep2.txt"], "sticky exclusions must persist for session");
}

#[tokio::test(flavor = "multi_thread")]
async fn multi_session_contention_refuses_one_click_undo_and_sequential_turns_remain_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);
    let ws_text = plain(&ws);
    let review = review_at(&data);

    // Two concurrent live turns in the same worktree -> contended.
    let t1 = review.begin_turn(&ws_text, "s1", TurnOpen { checkpoint_id: "cp1".into() }).await.unwrap();
    let t2 = review.begin_turn(&ws_text, "s2", TurnOpen { checkpoint_id: "cp2".into() }).await.unwrap();

    let before = std::fs::read(ws.join("a.txt")).unwrap();
    let after = b"s1-edit\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after).unwrap();
    review
        .record_tool_changes(
            "s1",
            &ws_text,
            vec![CallChange {
                path: plain(&ws.join("a.txt")),
                new_path: None,
                before: ReviewContent::bytes(before),
                after: ReviewContent::bytes(after.clone()),
            }],
        )
        .await;

    // Live review reports contended and empty revertMode.
    let live = review.turn_review_diff(&ws_text, "s1", ReviewRead::default()).await;
    assert_eq!(live["contended"], true);
    assert_eq!(live["revertMode"], "");

    // Live one-click Undo is refused and leaves disk untouched.
    let err = review.revert_turn_review(&ws_text, "s1", "cp1").await.unwrap_err();
    assert_eq!(err.message, CONTENDED_UNDO_REASON);
    assert_eq!(std::fs::read(ws.join("a.txt")).unwrap(), after);

    // After sealing, historical undo and restore_turn_with_mode remain refused for the contended turn.
    assert!(review.complete_turn("s1", Some(&t1)).await);
    assert!(review.complete_turn("s2", Some(&t2)).await);

    let changes = review.turn_changes("s1", ChangesRead { checkpoint_id: "cp1".into(), patch: false, file: None }).await.unwrap();
    assert_eq!(changes["contended"], true);
    assert_eq!(changes["canUndo"], false);
    let rev = changes["revision"].as_f64().unwrap();
    let hist_err = review.revert_turn_changes("s1", "cp1", None, rev).await.unwrap_err();
    assert_eq!(hist_err.message, CONTENDED_UNDO_REASON);

    let restore_err = review.restore_turn_with_mode(&ws_text, "s1", "cp1", &["a.txt".to_owned()], RestoreMode::Strict).await.unwrap_err();
    assert!(matches!(restore_err, SnapshotRestoreError::Review(ref e) if e.message == CONTENDED_UNDO_REASON));

    // A subsequent non-overlapping turn (s3 alone, since s1 and s2 are sealed) is NOT contended.
    let t3 = review.begin_turn(&ws_text, "s3", TurnOpen { checkpoint_id: "cp3".into() }).await.unwrap();
    let before3 = std::fs::read(ws.join("a.txt")).unwrap();
    let after3 = b"s3-edit\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after3).unwrap();
    review
        .record_tool_changes(
            "s3",
            &ws_text,
            vec![CallChange {
                path: plain(&ws.join("a.txt")),
                new_path: None,
                before: ReviewContent::bytes(before3.clone()),
                after: ReviewContent::bytes(after3),
            }],
        )
        .await;
    let live3 = review.turn_review_diff(&ws_text, "s3", ReviewRead::default()).await;
    assert!(live3.get("contended").is_none());
    assert_eq!(live3["revertMode"], "worktree");
    assert!(review.complete_turn("s3", Some(&t3)).await);
    review.revert_turn_review(&ws_text, "s3", "cp3").await.unwrap();
    assert_eq!(std::fs::read(ws.join("a.txt")).unwrap(), before3);
}

#[tokio::test(flavor = "multi_thread")]
async fn three_way_preserves_untouched_post_turn_files_and_handles_file_dir_replacement_and_symlink_guard() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);
    std::fs::write(ws.join("morph"), "originally a file\n").unwrap();

    let ws_text = plain(&ws);
    let review = review_at(&data);
    let token = review.begin_turn(&ws_text, "s1", TurnOpen { checkpoint_id: "cp-edge".into() }).await.unwrap();

    // Turn edits a.txt and replaces file `morph` with directory `morph/child.txt`.
    let before_a = std::fs::read(ws.join("a.txt")).unwrap();
    let after_a = b"turn-line-1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after_a).unwrap();
    review
        .record_tool_changes(
            "s1",
            &ws_text,
            vec![CallChange { path: plain(&ws.join("a.txt")), new_path: None, before: ReviewContent::bytes(before_a), after: ReviewContent::bytes(after_a) }],
        )
        .await;
    std::fs::remove_file(ws.join("morph")).unwrap();
    std::fs::create_dir_all(ws.join("morph")).unwrap();
    std::fs::write(ws.join("morph/child.txt"), "nested child\n").unwrap();
    review.note_change(None);
    assert!(review.complete_turn("s1", Some(&token)).await);

    // After the turn, user creates an unrelated file `user_new.txt` and makes a non-overlapping edit on a.txt.
    std::fs::write(ws.join("user_new.txt"), "keep me\n").unwrap();
    std::fs::write(ws.join("a.txt"), "turn-line-1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nuser-tail\n").unwrap();

    // Whole-turn ThreeWay restore (empty scope_paths) must:
    // 1. Merge a.txt cleanly (undo line 1, keep user-tail),
    // 2. Replace `morph/child.txt` directory back to regular file `morph`,
    // 3. Preserve user's unrelated `user_new.txt` untouched with zero false conflict!
    let outcome = review.restore_turn_with_mode(&ws_text, "s1", "cp-edge", &[], RestoreMode::ThreeWay).await.unwrap();
    assert_eq!(outcome.merged_paths, vec!["a.txt"]);
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nuser-tail\n");
    assert!(ws.join("morph").is_file(), "morph must be restored back to a regular file");
    assert_eq!(std::fs::read_to_string(ws.join("morph")).unwrap(), "originally a file\n");
    assert_eq!(std::fs::read_to_string(ws.join("user_new.txt")).unwrap(), "keep me\n");

    // Option-like ref injection to restore_overwritten_backup fails closed.
    assert!(review.restore_overwritten_backup(&ws_text, "--all", &["a.txt".to_owned()]).await.is_err());

    // Symlinked ancestor directory guard + plain non-Git directory accessed via symlinked path.
    #[cfg(unix)]
    {
        let external_repo = base.join("external-repo");
        std::fs::create_dir_all(external_repo.join(".git")).unwrap();
        std::fs::create_dir_all(external_repo.join("sub")).unwrap();
        std::os::unix::fs::symlink(external_repo.join("sub"), ws.join("escape_link")).unwrap();
        let (_repos, disk) = shadow_repos(&data);
        let err = check_restore_nested_git(disk.as_ref(), &ws_text, false, &["escape_link/file.txt".to_owned()]).await.unwrap_err();
        assert!(err.message.contains("symlinked ancestor"), "{}", err.message);

        // Plain non-Git folder opened via a symlinked worktree path must still attribute tool edits
        // to primary `files` (not leak them into `unattributedFiles`).
        let real_plain = base.join("real-plain");
        let link_plain = base.join("link-plain");
        std::fs::create_dir_all(&real_plain).unwrap();
        std::fs::write(real_plain.join("note.txt"), "v1\n").unwrap();
        std::os::unix::fs::symlink(&real_plain, &link_plain).unwrap();

        let link_text = plain(&link_plain);
        let tok_plain = review.begin_turn(&link_text, "s-plain-link", TurnOpen { checkpoint_id: "cp-pl".into() }).await.unwrap();
        std::fs::write(link_plain.join("note.txt"), "v2\n").unwrap();
        review
            .record_tool_changes(
                "s-plain-link",
                &link_text,
                vec![CallChange {
                    path: plain(&link_plain.join("note.txt")),
                    new_path: None,
                    before: ReviewContent::bytes(b"v1\n".to_vec()),
                    after: ReviewContent::bytes(b"v2\n".to_vec()),
                }],
            )
            .await;
        assert!(review.complete_turn("s-plain-link", Some(&tok_plain)).await);
        let changes = review.turn_changes("s-plain-link", ChangesRead { checkpoint_id: "cp-pl".into(), patch: false, file: None }).await.unwrap();
        let files: Vec<&str> = changes["files"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
        assert_eq!(files, vec!["note.txt"], "symlinked plain-folder edit must land in primary files");
        assert!(changes.get("unattributedFiles").is_none(), "primary tool edit must not leak into unattributedFiles");
        let rev = changes["revision"].as_f64().unwrap();
        review.revert_turn_changes("s-plain-link", "cp-pl", None, rev).await.unwrap();
        assert_eq!(std::fs::read_to_string(real_plain.join("note.txt")).unwrap(), "v1\n");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_refuses_non_empty_directory_holding_excluded_file_and_preserves_it() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);
    std::fs::write(ws.join("foo"), "original file content\n").unwrap();

    let ws_text = plain(&ws);
    let review = review_at(&data);
    let tok = review.begin_turn(&ws_text, "s-dir-excl", TurnOpen { checkpoint_id: "cp-dir-excl".into() }).await.unwrap();

    // Replace regular file `foo` with a directory containing an excluded (> 1 MiB) binary file.
    std::fs::remove_file(ws.join("foo")).unwrap();
    std::fs::create_dir_all(ws.join("foo")).unwrap();
    let big_bytes = vec![0xABu8; MAX_UNTRACKED_FILE_BYTES + 64];
    std::fs::write(ws.join("foo/large.bin"), &big_bytes).unwrap();
    review.note_change(None);
    assert!(review.complete_turn("s-dir-excl", Some(&tok)).await);

    // Every restore mode must fail closed via `rmdir` instead of recursively deleting `foo/large.bin`.
    for mode in [RestoreMode::Strict, RestoreMode::ThreeWay, RestoreMode::ForceWithBackup] {
        let err = review.restore_turn_with_mode(&ws_text, "s-dir-excl", "cp-dir-excl", &[], mode).await.unwrap_err();
        assert!(matches!(err, SnapshotRestoreError::Review(_)), "expected fail-closed Review error for {mode:?}, got {err:?}");
        assert!(ws.join("foo").is_dir(), "directory foo must remain after refused {mode:?} restore");
        assert_eq!(std::fs::read(ws.join("foo/large.bin")).unwrap(), big_bytes, "excluded file must remain intact after refused {mode:?} restore");
    }

    // Once the user removes the excluded file, leaving `foo/` empty, restore removes the empty dir and restores file `foo`.
    std::fs::remove_file(ws.join("foo/large.bin")).unwrap();
    let outcome = review.restore_turn_with_mode(&ws_text, "s-dir-excl", "cp-dir-excl", &[], RestoreMode::Strict).await.unwrap();
    assert!(outcome.restored_paths.iter().any(|p| p == "foo"));
    assert!(ws.join("foo").is_file());
    assert_eq!(std::fs::read_to_string(ws.join("foo")).unwrap(), "original file content\n");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn parent_pruning_preserves_broken_symlink_and_rm_recursive_unlinks_dir_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);

    let ws_text = plain(&ws);
    let review = review_at(&data);
    let tok = review.begin_turn(&ws_text, "s-broken-link", TurnOpen { checkpoint_id: "cp-broken".into() }).await.unwrap();

    // During the turn, create a directory containing both a tracked file and an untracked broken symlink.
    std::fs::create_dir_all(ws.join("holder")).unwrap();
    std::fs::write(ws.join("holder/temp.txt"), "remove me\n").unwrap();
    std::os::unix::fs::symlink(base.join("does-not-exist-target"), ws.join("holder/dangling")).unwrap();
    review.note_change(None);
    assert!(review.complete_turn("s-broken-link", Some(&tok)).await);

    // `ReviewDisk::list` must report the broken symlink so the directory is never misclassified as empty.
    let (_repos, disk) = shadow_repos(&data);
    let listed = disk.list(&ws.join("holder")).await.unwrap();
    assert!(listed.iter().any(|(name, _)| name == "dangling"), "broken symlink must appear in ReviewDisk::list: {listed:?}");

    // Restoring removes `holder/temp.txt` but must NOT delete `holder/` or `holder/dangling`.
    review.restore_turn_with_mode(&ws_text, "s-broken-link", "cp-broken", &["holder/temp.txt".to_owned()], RestoreMode::Strict).await.unwrap();
    assert!(!ws.join("holder/temp.txt").exists(), "tracked added file should be removed");
    assert!(ws.join("holder").is_dir(), "parent dir holding broken symlink must remain");
    let link_meta = std::fs::symlink_metadata(ws.join("holder/dangling")).expect("broken symlink must be preserved");
    assert!(link_meta.file_type().is_symlink());

    // `remove_empty_dir` must fail closed on a directory containing only a broken symlink.
    assert!(disk.remove_empty_dir(&ws.join("holder")).await.is_err());
    assert!(std::fs::symlink_metadata(ws.join("holder/dangling")).is_ok());

    // `remove_tree` on a symlink pointing to an external directory must unlink only the symlink, not the target dir.
    let external = base.join("external-keep");
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("keep.txt"), "precious\n").unwrap();
    let dir_link = ws.join("dir_link");
    std::os::unix::fs::symlink(&external, &dir_link).unwrap();
    disk.remove_tree(&dir_link).await.unwrap();
    assert!(std::fs::symlink_metadata(&dir_link).is_err(), "symlink itself should be unlinked");
    assert_eq!(std::fs::read_to_string(external.join("keep.txt")).unwrap(), "precious\n", "external target directory must remain intact");
}

#[tokio::test(flavor = "multi_thread")]
async fn check_restore_nested_git_rejects_absolute_and_escaping_paths() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    let (_repos, disk) = shadow_repos(&data);
    let ws_text = plain(&ws);

    for bad in [
        "/etc/passwd",
        "/tmp/outside",
        "C:/Windows/win.ini",
        r"C:\Windows\win.ini",
        "../outside.txt",
        "sub/../../outside.txt",
        "./relative.txt",
        "sub//double.txt",
    ] {
        let err = check_restore_nested_git(disk.as_ref(), &ws_text, false, &[bad.to_owned()]).await.unwrap_err();
        assert!(err.message.contains("restore refused"), "expected refusal for {bad:?}, got {}", err.message);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_refusal_on_non_empty_dir_does_not_partially_delete_other_absent_files() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);
    std::fs::write(ws.join("foo"), "original foo\n").unwrap();

    let ws_text = plain(&ws);
    let review = review_at(&data);
    let tok = review.begin_turn(&ws_text, "s-atomic-dir", TurnOpen { checkpoint_id: "cp-atomic".into() }).await.unwrap();

    // During the turn: replace file `foo` with a directory holding both a tracked file and an excluded (>1 MiB) binary,
    // and also add an unrelated tracked file `added_other.txt` that would otherwise be removed by `absent_remove`.
    std::fs::remove_file(ws.join("foo")).unwrap();
    std::fs::create_dir_all(ws.join("foo/sub")).unwrap();
    let big_bytes = vec![0xCDu8; MAX_UNTRACKED_FILE_BYTES + 64];
    std::fs::write(ws.join("foo/large.bin"), &big_bytes).unwrap();
    std::fs::write(ws.join("foo/sub/tracked.txt"), "inside foo\n").unwrap();
    std::fs::write(ws.join("added_other.txt"), "must not be partially deleted\n").unwrap();
    review.note_change(None);
    assert!(review.complete_turn("s-atomic-dir", Some(&tok)).await);

    for mode in [RestoreMode::Strict, RestoreMode::ThreeWay, RestoreMode::ForceWithBackup] {
        let err = review.restore_turn_with_mode(&ws_text, "s-atomic-dir", "cp-atomic", &[], mode).await.unwrap_err();
        assert!(matches!(err, SnapshotRestoreError::Review(_)), "expected Review error for {mode:?}, got {err:?}");
        assert_eq!(
            std::fs::read_to_string(ws.join("added_other.txt")).unwrap(),
            "must not be partially deleted\n",
            "refused {mode:?} restore must not partially delete unrelated absent_remove files"
        );
        assert_eq!(
            std::fs::read_to_string(ws.join("foo/sub/tracked.txt")).unwrap(),
            "inside foo\n",
            "refused {mode:?} restore must not partially delete tracked children before refusing"
        );
        assert_eq!(std::fs::read(ws.join("foo/large.bin")).unwrap(), big_bytes);
    }

    // Replace the excluded binary with a stray empty nested subdirectory: restore must still fail
    // closed atomically without deleting `added_other.txt` or `foo/sub/tracked.txt`.
    std::fs::remove_file(ws.join("foo/large.bin")).unwrap();
    std::fs::create_dir_all(ws.join("foo/empty_nested")).unwrap();
    let err = review.restore_turn_with_mode(&ws_text, "s-atomic-dir", "cp-atomic", &[], RestoreMode::Strict).await.unwrap_err();
    assert!(matches!(err, SnapshotRestoreError::Review(_)), "expected Review error for stray empty subdir, got {err:?}");
    assert_eq!(std::fs::read_to_string(ws.join("added_other.txt")).unwrap(), "must not be partially deleted\n");
    assert_eq!(std::fs::read_to_string(ws.join("foo/sub/tracked.txt")).unwrap(), "inside foo\n");

    // Once the stray empty nested dir is removed, only tracked descendants (`foo/sub/tracked.txt`) remain,
    // so restore cleans them up, prunes `foo/sub` and `foo`, deletes `added_other.txt`, and restores file `foo`.
    std::fs::remove_dir(ws.join("foo/empty_nested")).unwrap();
    let outcome = review.restore_turn_with_mode(&ws_text, "s-atomic-dir", "cp-atomic", &[], RestoreMode::Strict).await.unwrap();
    assert!(outcome.restored_paths.iter().any(|p| p == "foo"));
    assert!(!ws.join("added_other.txt").exists());
    assert!(ws.join("foo").is_file());
    assert_eq!(std::fs::read_to_string(ws.join("foo")).unwrap(), "original foo\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn force_restore_saves_reapply_that_carries_forward_across_later_turns() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);

    let ws_text = plain(&ws);
    let review = review_at(&data);

    // Turn 1 edits a.txt and completes.
    let token1 = review.begin_turn(&ws_text, "s-reapply", TurnOpen { checkpoint_id: "cp-1".into() }).await.unwrap();
    let before = std::fs::read(ws.join("a.txt")).unwrap();
    let after1 = b"turn1-edit\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after1).unwrap();
    review
        .record_tool_changes(
            "s-reapply",
            &ws_text,
            vec![CallChange { path: plain(&ws.join("a.txt")), new_path: None, before: ReviewContent::bytes(before), after: ReviewContent::bytes(after1) }],
        )
        .await;
    assert!(review.complete_turn("s-reapply", Some(&token1)).await);

    // User hand-edits a.txt after Turn 1.
    let hand_edited = "hand-edited-line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n";
    std::fs::write(ws.join("a.txt"), hand_edited).unwrap();

    // Non-forced undo refuses with Conflict on the hand-edited file.
    let conflict = review
        .undo_to_checkpoint(super::UndoCheckpointRequest {
            worktree: ws_text.clone(),
            session_id: "s-reapply".into(),
            checkpoint_id: "cp-1".into(),
            paths: vec![],
            force_restore: false,
        })
        .await
        .unwrap_err();
    assert!(matches!(conflict, SnapshotRestoreError::Conflict { .. }), "expected Conflict, got {conflict:?}");
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), hand_edited);

    // Forced undo restores baseline AND persists a reapply handle.
    let undone = review
        .undo_to_checkpoint(super::UndoCheckpointRequest {
            worktree: ws_text.clone(),
            session_id: "s-reapply".into(),
            checkpoint_id: "cp-1".into(),
            paths: vec![],
            force_restore: true,
        })
        .await
        .unwrap();
    let reapply_ref = undone.reapply_ref.clone().expect("force_restore must persist reapply_ref");
    assert!(std::fs::read_to_string(ws.join("a.txt")).unwrap().starts_with("line1\n"));

    // Later Turn 2 runs on another file and completes — reapply handle MUST carry forward.
    let token2 = review.begin_turn(&ws_text, "s-reapply", TurnOpen { checkpoint_id: "cp-2".into() }).await.unwrap();
    std::fs::write(ws.join("other.txt"), "turn2 work\n").unwrap();
    review
        .record_tool_changes(
            "s-reapply",
            &ws_text,
            vec![CallChange {
                path: plain(&ws.join("other.txt")),
                new_path: None,
                before: ReviewContent::Absent,
                after: ReviewContent::bytes(b"turn2 work\n".to_vec()),
            }],
        )
        .await;
    assert!(review.complete_turn("s-reapply", Some(&token2)).await);

    let pending = review.pending_reapply("s-reapply").await.expect("reapply handle must survive later turns");
    assert_eq!(pending.overwritten_ref, reapply_ref);

    // Reapplying the carried-forward backup restores the user's hand-edited a.txt without disturbing other.txt.
    let restored = review.reapply_carried_changes("s-reapply", Some(&reapply_ref), &["a.txt".into()]).await.unwrap();
    assert_eq!(restored, vec!["a.txt".to_owned()]);
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), hand_edited);
    assert_eq!(std::fs::read_to_string(ws.join("other.txt")).unwrap(), "turn2 work\n");
}

#[test]
fn case_only_rename_deletion_is_refused_on_case_insensitive_filesystems() {
    let mut entry = super::review_diff::Obj::new();
    entry.insert("path".into(), serde_json::json!("src/Readme.md"));
    entry.insert("oldPath".into(), serde_json::json!("src/readme.md"));
    let err = super::apply::check_case_only_rename_deletion(&[entry.clone()], true).unwrap_err();
    assert!(err.message.contains("case-only rename"), "{}", err.message);
    assert!(err.message.contains("case-insensitive"), "{}", err.message);
    assert!(super::apply::check_case_only_rename_deletion(&[entry], false).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn checkpoint_usage_clear_all_and_unreferenced_pruning_preserve_active_and_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let base = PathBuf::from(plain(&dir.path().canonicalize().unwrap()));
    let (ws, data) = (base.join("ws"), base.join("data"));
    std::fs::create_dir_all(&ws).unwrap();
    init_git_repo(&ws);
    let ws_text = plain(&ws);
    let review = review_at(&data);

    // Completed session s-old creates checkpoint storage.
    let t_old = review.begin_turn(&ws_text, "s-old", TurnOpen { checkpoint_id: "cp-old".into() }).await.unwrap();
    let before = std::fs::read(ws.join("a.txt")).unwrap();
    let after = b"updated\nline2\n".to_vec();
    std::fs::write(ws.join("a.txt"), &after).unwrap();
    review
        .record_tool_changes(
            "s-old",
            &ws_text,
            vec![CallChange { path: plain(&ws.join("a.txt")), new_path: None, before: ReviewContent::bytes(before), after: ReviewContent::bytes(after) }],
        )
        .await;
    assert!(review.complete_turn("s-old", Some(&t_old)).await);

    // Active session s-active has an in-progress turn.
    let _t_active = review.begin_turn(&ws_text, "s-active", TurnOpen { checkpoint_id: "cp-active".into() }).await.unwrap();

    let usage = review.checkpoint_storage_usage().await.unwrap();
    assert!(usage.total_bytes > 0, "usage must count checkpoint bytes: {usage:?}");
    assert!(usage.session_record_count >= 1);
    assert!(usage.shadow_repo_count >= 1);

    // Clear all while s-active is running: skips s-active, removes s-old's records, never touches ws/a.txt or .git.
    let active = std::collections::HashSet::from(["s-active".to_owned()]);
    let cleared = review.clear_all_checkpoints(&active).await.unwrap();
    assert!(cleared.removed_session_records >= 1);
    assert!(cleared.skipped_active_sessions >= 1);
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "updated\nline2\n");
    assert!(ws.join(".git").is_dir(), "user .git must never be touched");

    // Once s-active finishes, pruning with empty live sets clears everything cleanly.
    assert!(review.complete_turn("s-active", None).await);
    let pruned = review.prune_unreferenced_checkpoints(&std::collections::HashSet::new(), &std::collections::HashSet::new()).await.unwrap();
    assert!(pruned.removed_session_records >= 1 || pruned.removed_shadow_repos >= 1);
    assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "updated\nline2\n");
}

//! Safe automatic worktree archiving on PR merge (`archive-if-safe`).
//!
//! Enforces strict fail-closed invariants before archiving any managed worktree:
//! 1. Opt-in policy (`enabled == true`; default is `false`).
//! 2. Observed `Open -> Merged` PR transition latch (never archives a PR first seen already merged).
//! 3. Valid git commit SHA with exact `local_head_sha == pr_head_sha` match.
//! 4. Clean working tree (`!is_dirty`).
//! 5. No local divergence (`ahead == 0 && behind == 0`) and known git status (`status_known == true`).
//! 6. No active session holding the worktree (`!has_active_session`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use async_trait::async_trait;

use crate::error::ScmFailure;

// WHY: Bound in-memory PR transition latch entries so untrusted polling streams cannot grow unbounded.
pub const MAX_LATCH_ENTRIES: usize = 2_048;
// WHY: Match worktree identifier length cap across worktree modules.
const MAX_WORKTREE_ID_BYTES: usize = 128;

/// Opt-in policy for automatic worktree archiving on PR merge. Default is disabled (`false`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoArchivePolicy {
    pub enabled: bool,
}

/// Normalized pull/merge request lifecycle state observed by the poller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrLifecycleState {
    Open,
    Closed,
    Merged,
}

/// One PR status observation for a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrObservation {
    pub worktree_id: String,
    pub pr_number: u64,
    pub state: PrLifecycleState,
    pub pr_head_sha: String,
}

/// Local git & lifecycle state of the candidate worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeGitState {
    pub local_head_sha: String,
    pub is_dirty: bool,
    pub ahead: u32,
    pub behind: u32,
    pub has_active_session: bool,
    pub status_known: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveSkipReason {
    Disabled,
    InvalidWorktreeOrPr,
    UnknownStatus,
    PrNotMerged,
    NotOpenToMergedTransition,
    AlreadyArchived,
    InFlight,
    InvalidHeadSha,
    HeadShaMismatch,
    WorktreeDirty,
    BranchDiverged { ahead: u32, behind: u32 },
    ActiveSession,
    LatchCapacityExceeded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveDecision {
    Archive,
    Skip(ArchiveSkipReason),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LatchKey {
    worktree_id: String,
    pr_number: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LatchState {
    SawOpen,
    SawNonOpenWithoutOpen,
    InFlight { attempt_id: u64 },
    Archived { head_sha: String },
}

/// Tracks observed `Open -> Merged` PR transitions per `(worktree_id, pr_number)`.
#[derive(Default)]
pub struct PrMergeLatch {
    next_attempt_id: u64,
    entries: HashMap<LatchKey, LatchState>,
}

impl PrMergeLatch {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn forget_worktree(&mut self, worktree_id: &str) {
        self.entries.retain(|key, _| key.worktree_id != worktree_id);
    }

    fn record_observation(&mut self, key: LatchKey, state: PrLifecycleState, enabled: bool) -> Result<bool, ArchiveSkipReason> {
        let existing = self.entries.get(&key).cloned();
        if existing.is_none() && self.entries.len() >= MAX_LATCH_ENTRIES {
            return Err(ArchiveSkipReason::LatchCapacityExceeded);
        }
        match state {
            PrLifecycleState::Open => {
                match existing {
                    Some(LatchState::InFlight { .. }) => return Err(ArchiveSkipReason::InFlight),
                    Some(LatchState::Archived { .. }) => {
                        // A reopened PR resets back to SawOpen so a future merge can be re-evaluated.
                        self.entries.insert(key, LatchState::SawOpen);
                    }
                    Some(LatchState::SawOpen | LatchState::SawNonOpenWithoutOpen) | None => {
                        self.entries.insert(key, LatchState::SawOpen);
                    }
                }
                Err(ArchiveSkipReason::PrNotMerged)
            }
            PrLifecycleState::Closed => {
                match existing {
                    Some(LatchState::InFlight { .. }) => return Err(ArchiveSkipReason::InFlight),
                    Some(LatchState::Archived { .. }) => return Err(ArchiveSkipReason::AlreadyArchived),
                    Some(LatchState::SawOpen | LatchState::SawNonOpenWithoutOpen) | None => {
                        self.entries.insert(key, LatchState::SawNonOpenWithoutOpen);
                    }
                }
                Err(ArchiveSkipReason::PrNotMerged)
            }
            PrLifecycleState::Merged => match existing {
                Some(LatchState::SawOpen) => {
                    if !enabled {
                        // A merge that already happened while auto-archive was disabled must not fire
                        // retroactively if the user enables the setting later.
                        self.entries.insert(key, LatchState::SawNonOpenWithoutOpen);
                        return Err(ArchiveSkipReason::Disabled);
                    }
                    Ok(true)
                }
                Some(LatchState::InFlight { .. }) => Err(ArchiveSkipReason::InFlight),
                Some(LatchState::Archived { .. }) => Err(ArchiveSkipReason::AlreadyArchived),
                Some(LatchState::SawNonOpenWithoutOpen) | None => {
                    self.entries.insert(key, LatchState::SawNonOpenWithoutOpen);
                    Err(ArchiveSkipReason::NotOpenToMergedTransition)
                }
            },
        }
    }
}

fn is_valid_worktree_id(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= MAX_WORKTREE_ID_BYTES && raw.trim() == raw && !raw.bytes().any(|b| b.is_ascii_control())
}

/// Validates a full git commit SHA (40 hex chars for SHA-1 or 64 hex chars for SHA-256).
pub fn normalize_commit_sha(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() != raw.len() {
        return None;
    }
    if !matches!(trimmed.len(), 40 | 64) || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

/// Evaluates every `archive-if-safe` invariant against `latch`, `policy`, `obs`, and `git`.
///
/// Updates `latch` with `obs.state` (recording `Open` transitions while disabled, and consuming
/// `Merged` transitions seen while disabled so enabling the setting later never archives old merges).
pub fn evaluate_archive_if_safe(latch: &mut PrMergeLatch, policy: AutoArchivePolicy, obs: &PrObservation, git: &WorktreeGitState) -> ArchiveDecision {
    if !is_valid_worktree_id(&obs.worktree_id) || obs.pr_number == 0 {
        return ArchiveDecision::Skip(ArchiveSkipReason::InvalidWorktreeOrPr);
    }
    let key = LatchKey { worktree_id: obs.worktree_id.clone(), pr_number: obs.pr_number };
    let transitioned = latch.record_observation(key, obs.state, policy.enabled);
    if !policy.enabled {
        return ArchiveDecision::Skip(ArchiveSkipReason::Disabled);
    }
    if let Err(reason) = transitioned {
        return ArchiveDecision::Skip(reason);
    }
    if !git.status_known {
        return ArchiveDecision::Skip(ArchiveSkipReason::UnknownStatus);
    }
    let (Some(pr_sha), Some(local_sha)) = (normalize_commit_sha(&obs.pr_head_sha), normalize_commit_sha(&git.local_head_sha)) else {
        return ArchiveDecision::Skip(ArchiveSkipReason::InvalidHeadSha);
    };
    if local_sha != pr_sha {
        return ArchiveDecision::Skip(ArchiveSkipReason::HeadShaMismatch);
    }
    if git.is_dirty {
        return ArchiveDecision::Skip(ArchiveSkipReason::WorktreeDirty);
    }
    if git.ahead != 0 || git.behind != 0 {
        return ArchiveDecision::Skip(ArchiveSkipReason::BranchDiverged { ahead: git.ahead, behind: git.behind });
    }
    if git.has_active_session {
        return ArchiveDecision::Skip(ArchiveSkipReason::ActiveSession);
    }
    ArchiveDecision::Archive
}

/// Executes the actual worktree archive action once [`evaluate_archive_if_safe`] approves it.
#[async_trait]
pub trait WorktreeArchiver: Send + Sync {
    async fn archive(&self, worktree_id: &str) -> Result<(), ScmFailure>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoArchiveOutcome {
    Archived,
    Skipped(ArchiveSkipReason),
    Failed(String),
}

struct ArchiveFlightGuard<'a> {
    latch: &'a Mutex<PrMergeLatch>,
    key: LatchKey,
    attempt_id: u64,
    completed: bool,
}

impl ArchiveFlightGuard<'_> {
    fn finish(mut self, next: LatchState) {
        self.completed = true;
        let mut latch = self.latch.lock().unwrap_or_else(PoisonError::into_inner);
        if latch.entries.get(&self.key) == Some(&LatchState::InFlight { attempt_id: self.attempt_id }) {
            latch.entries.insert(self.key.clone(), next);
        }
    }
}

impl Drop for ArchiveFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut latch = self.latch.lock().unwrap_or_else(PoisonError::into_inner);
            if latch.entries.get(&self.key) == Some(&LatchState::InFlight { attempt_id: self.attempt_id }) {
                latch.entries.insert(self.key.clone(), LatchState::SawOpen);
            }
        }
    }
}

/// Thread-safe coordinator combining [`PrMergeLatch`], [`evaluate_archive_if_safe`], and [`WorktreeArchiver`].
pub struct AutoArchiveExecutor {
    latch: Mutex<PrMergeLatch>,
    archiver: Arc<dyn WorktreeArchiver>,
}

impl AutoArchiveExecutor {
    pub fn new(archiver: Arc<dyn WorktreeArchiver>) -> Self {
        Self { latch: Mutex::new(PrMergeLatch::default()), archiver }
    }

    pub fn forget_worktree(&self, worktree_id: &str) {
        self.latch.lock().unwrap_or_else(PoisonError::into_inner).forget_worktree(worktree_id);
    }

    /// Evaluates the PR observation and archives the worktree only if every safety invariant passes.
    pub async fn handle_observation(&self, policy: AutoArchivePolicy, obs: &PrObservation, git: &WorktreeGitState) -> AutoArchiveOutcome {
        let key = LatchKey { worktree_id: obs.worktree_id.clone(), pr_number: obs.pr_number };
        let (claimed_sha, guard) = {
            let mut latch = self.latch.lock().unwrap_or_else(PoisonError::into_inner);
            match evaluate_archive_if_safe(&mut latch, policy, obs, git) {
                ArchiveDecision::Skip(reason) => return AutoArchiveOutcome::Skipped(reason),
                ArchiveDecision::Archive => {
                    let sha = normalize_commit_sha(&obs.pr_head_sha).unwrap_or_default();
                    latch.next_attempt_id = latch.next_attempt_id.wrapping_add(1).max(1);
                    let attempt_id = latch.next_attempt_id;
                    latch.entries.insert(key.clone(), LatchState::InFlight { attempt_id });
                    (sha, ArchiveFlightGuard { latch: &self.latch, key, attempt_id, completed: false })
                }
            }
        };

        match self.archiver.archive(&obs.worktree_id).await {
            Ok(()) => {
                guard.finish(LatchState::Archived { head_sha: claimed_sha });
                AutoArchiveOutcome::Archived
            }
            Err(error) => {
                // Restore SawOpen so a transient archive failure can be retried on a later poll.
                guard.finish(LatchState::SawOpen);
                AutoArchiveOutcome::Failed(error.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use super::*;

    const SHA_A: &str = "0123456789abcdef0123456789abcdef01234567";
    const SHA_A_UPPER: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
    const SHA_B: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn clean_git(sha: &str) -> WorktreeGitState {
        WorktreeGitState { local_head_sha: sha.to_owned(), is_dirty: false, ahead: 0, behind: 0, has_active_session: false, status_known: true }
    }

    fn obs(state: PrLifecycleState, sha: &str) -> PrObservation {
        PrObservation { worktree_id: "wt-1".into(), pr_number: 42, state, pr_head_sha: sha.to_owned() }
    }

    struct RecordingArchiver {
        calls: AtomicUsize,
        fail: Mutex<Option<String>>,
    }

    impl RecordingArchiver {
        fn ok() -> Arc<Self> {
            Arc::new(Self { calls: AtomicUsize::new(0), fail: Mutex::new(None) })
        }

        fn failing(msg: &str) -> Arc<Self> {
            Arc::new(Self { calls: AtomicUsize::new(0), fail: Mutex::new(Some(msg.to_owned())) })
        }

        fn count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl WorktreeArchiver for RecordingArchiver {
        async fn archive(&self, _worktree_id: &str) -> Result<(), ScmFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(msg) = self.fail.lock().unwrap().clone() {
                return Err(ScmFailure::git(msg));
            }
            Ok(())
        }
    }

    #[test]
    fn default_policy_is_disabled_opt_in() {
        let mut latch = PrMergeLatch::default();
        let policy = AutoArchivePolicy::default();
        assert!(!policy.enabled);
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, policy, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::Disabled)
        );
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, policy, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::Disabled)
        );
    }

    #[test]
    fn requires_open_to_merged_transition_latch() {
        let mut latch = PrMergeLatch::default();
        let on = AutoArchivePolicy { enabled: true };
        // First seen already merged -> must NOT archive.
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::NotOpenToMergedTransition)
        );
        // Open -> Closed (unmerged) -> must NOT archive.
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::PrNotMerged)
        );
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Closed, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::PrNotMerged)
        );
        // Closed -> Merged without seeing Open again -> must NOT archive.
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::NotOpenToMergedTransition)
        );
        // Open -> Merged with matching case-insensitive SHA -> Archive!
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::PrNotMerged)
        );
        assert_eq!(evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Merged, SHA_A_UPPER), &clean_git(SHA_A)), ArchiveDecision::Archive);
    }

    #[test]
    fn enforces_all_safety_and_malicious_boundary_invariants() {
        let on = AutoArchivePolicy { enabled: true };
        let run = |pr_sha: &str, git: WorktreeGitState| {
            let mut latch = PrMergeLatch::default();
            let _ = evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Open, pr_sha), &git);
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Merged, pr_sha), &git)
        };

        assert_eq!(run(SHA_A, clean_git(SHA_B)), ArchiveDecision::Skip(ArchiveSkipReason::HeadShaMismatch));
        assert_eq!(run("not-a-sha", clean_git("not-a-sha")), ArchiveDecision::Skip(ArchiveSkipReason::InvalidHeadSha));
        assert_eq!(run(&format!(" {SHA_A}"), clean_git(SHA_A)), ArchiveDecision::Skip(ArchiveSkipReason::InvalidHeadSha));
        assert_eq!(run("", clean_git("")), ArchiveDecision::Skip(ArchiveSkipReason::InvalidHeadSha));

        let mut dirty = clean_git(SHA_A);
        dirty.is_dirty = true;
        assert_eq!(run(SHA_A, dirty), ArchiveDecision::Skip(ArchiveSkipReason::WorktreeDirty));

        let mut ahead = clean_git(SHA_A);
        ahead.ahead = 1;
        assert_eq!(run(SHA_A, ahead), ArchiveDecision::Skip(ArchiveSkipReason::BranchDiverged { ahead: 1, behind: 0 }));

        let mut behind = clean_git(SHA_A);
        behind.behind = 2;
        assert_eq!(run(SHA_A, behind), ArchiveDecision::Skip(ArchiveSkipReason::BranchDiverged { ahead: 0, behind: 2 }));

        let mut active = clean_git(SHA_A);
        active.has_active_session = true;
        assert_eq!(run(SHA_A, active), ArchiveDecision::Skip(ArchiveSkipReason::ActiveSession));

        let mut unknown = clean_git(SHA_A);
        unknown.status_known = false;
        assert_eq!(run(SHA_A, unknown), ArchiveDecision::Skip(ArchiveSkipReason::UnknownStatus));
    }

    #[test]
    fn latch_enforces_capacity_bound() {
        let mut latch = PrMergeLatch::default();
        let on = AutoArchivePolicy { enabled: true };
        for n in 1..=(MAX_LATCH_ENTRIES as u64) {
            let o = PrObservation { worktree_id: format!("wt-{n}"), pr_number: n, state: PrLifecycleState::Open, pr_head_sha: SHA_A.into() };
            assert_eq!(evaluate_archive_if_safe(&mut latch, on, &o, &clean_git(SHA_A)), ArchiveDecision::Skip(ArchiveSkipReason::PrNotMerged));
        }
        let overflow = PrObservation { worktree_id: "wt-overflow".into(), pr_number: 99_999, state: PrLifecycleState::Open, pr_head_sha: SHA_A.into() };
        assert_eq!(evaluate_archive_if_safe(&mut latch, on, &overflow, &clean_git(SHA_A)), ArchiveDecision::Skip(ArchiveSkipReason::LatchCapacityExceeded));
    }

    #[tokio::test]
    async fn executor_archives_once_and_allows_retry_after_transient_error() {
        let on = AutoArchivePolicy { enabled: true };
        let ok = RecordingArchiver::ok();
        let exec = AutoArchiveExecutor::new(ok.clone());

        assert_eq!(
            exec.handle_observation(on, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)).await,
            AutoArchiveOutcome::Skipped(ArchiveSkipReason::PrNotMerged)
        );
        assert_eq!(exec.handle_observation(on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)).await, AutoArchiveOutcome::Archived);
        assert_eq!(ok.count(), 1);

        // Subsequent poll seeing Merged again is idempotently skipped.
        assert_eq!(
            exec.handle_observation(on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)).await,
            AutoArchiveOutcome::Skipped(ArchiveSkipReason::AlreadyArchived)
        );
        assert_eq!(ok.count(), 1);

        // Transient failure does not permanently mark archived, allowing retry.
        let failing = RecordingArchiver::failing("busy");
        let exec_retry = AutoArchiveExecutor::new(failing.clone());
        let _ = exec_retry.handle_observation(on, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)).await;
        assert!(matches!(exec_retry.handle_observation(on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)).await, AutoArchiveOutcome::Failed(_)));
        *failing.fail.lock().unwrap() = None;
        assert_eq!(exec_retry.handle_observation(on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)).await, AutoArchiveOutcome::Archived);
        assert_eq!(failing.count(), 2);
    }

    #[test]
    fn merge_observed_while_disabled_does_not_fire_retroactively_when_enabled_later() {
        let mut latch = PrMergeLatch::default();
        let off = AutoArchivePolicy { enabled: false };
        let on = AutoArchivePolicy { enabled: true };

        assert_eq!(
            evaluate_archive_if_safe(&mut latch, off, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::Disabled)
        );
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, off, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::Disabled)
        );
        // Enabling auto-archive after the PR already merged must NOT retroactively archive it.
        assert_eq!(
            evaluate_archive_if_safe(&mut latch, on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)),
            ArchiveDecision::Skip(ArchiveSkipReason::NotOpenToMergedTransition)
        );

        // Control chars and leading/trailing spaces in worktree_id are rejected fail-closed.
        let bad_id = PrObservation { worktree_id: " wt-1\n".into(), pr_number: 42, state: PrLifecycleState::Open, pr_head_sha: SHA_A.into() };
        assert_eq!(evaluate_archive_if_safe(&mut latch, on, &bad_id, &clean_git(SHA_A)), ArchiveDecision::Skip(ArchiveSkipReason::InvalidWorktreeOrPr));
    }

    #[tokio::test]
    async fn cancelled_archive_future_rolls_back_inflight_and_forget_worktree_prevents_reinsertion() {
        struct GatedArchiver {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }

        #[async_trait]
        impl WorktreeArchiver for GatedArchiver {
            async fn archive(&self, _worktree_id: &str) -> Result<(), ScmFailure> {
                self.started.notify_one();
                self.release.notified().await;
                Ok(())
            }
        }

        let on = AutoArchivePolicy { enabled: true };
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let exec = Arc::new(AutoArchiveExecutor::new(Arc::new(GatedArchiver { started: started.clone(), release: release.clone() })));
        let _ = exec.handle_observation(on, &obs(PrLifecycleState::Open, SHA_A), &clean_git(SHA_A)).await;

        // Abort the archive task mid-flight: RAII guard must release InFlight back to SawOpen.
        let task = tokio::spawn({
            let exec = exec.clone();
            async move { exec.handle_observation(on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)).await }
        });
        started.notified().await;
        task.abort();
        let _ = task.await;

        // Retry now succeeds instead of staying wedged in InFlight.
        let task2 = tokio::spawn({
            let exec = exec.clone();
            async move { exec.handle_observation(on, &obs(PrLifecycleState::Merged, SHA_A), &clean_git(SHA_A)).await }
        });
        started.notified().await;
        // Forgetting the worktree while in flight prevents completion from re-inserting Archived.
        exec.forget_worktree("wt-1");
        release.notify_waiters();
        assert_eq!(task2.await.unwrap(), AutoArchiveOutcome::Archived);
        assert!(exec.latch.lock().unwrap().is_empty());
    }
}

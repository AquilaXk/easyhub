//! The folder a task opened in a Project runs in: the one answer of Node's `SessionHost.resolveSessionWorkspace`
//! (`session-host.ts`) and `resolveManagedWorktree` (`managed-worktree-path.ts`), kept in the core. A desktop
//! new-task draft asks for the skill status by `projectPath`; the Node host resolved it before the call
//! (`session-host-lifecycle.ts` `forwardedArgs`), so on a core connection the core must.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use async_trait::async_trait;
use easyhub_core::run_host::late::Bound;
use easyhub_core_session::session::thread_settings::ProjectFolders;
use easyhub_js::js_trim;
use easyhub_mcp::skills_service::ProjectWorkspaces;
use easyhub_rt::CancellationToken;
use easyhub_scm::locks::path_key;
use easyhub_scm::repo::in_lane;
use easyhub_scm::worktree::manager::Worktrees;

/// `key` is `base` or below it (keys are separator-normalised, case-folded on Windows).
fn within(key: &str, base: &str) -> bool {
    key == base || key.strip_prefix(base).is_some_and(|rest| rest.starts_with('/'))
}

pub struct SessionProjectWorkspaces {
    projects: Arc<dyn ProjectFolders>,
    worktrees: Arc<Worktrees>,
}

impl SessionProjectWorkspaces {
    pub fn new(projects: Arc<dyn ProjectFolders>, worktrees: Arc<Worktrees>) -> Self {
        Self { projects, worktrees }
    }

    /// `resolveManagedWorktree`: the registered Project that owns the ready managed worktree at (or below)
    /// `requested`, and the folder's real path. Anything else, an unreadable registry included, is `None`.
    async fn managed(&self, requested: &str) -> Option<(String, String)> {
        let path = self.projects.canonical_directory(requested).await.ok()?;
        let registry = self.worktrees.registry().clone();
        let records = in_lane(self.worktrees.scm().lane, &CancellationToken::new(), move |lane| registry.read(lane)).await.ok()?.ok()?;
        let key = path_key(Path::new(&path));
        let entry = records.into_values().find(|record| within(&key, &path_key(Path::new(&record.path))))?;
        if entry.state != "ready" {
            return None;
        }
        let entry_path = self.projects.canonical_directory(&entry.path).await.ok()?;
        if !within(&key, &path_key(Path::new(&entry_path))) {
            return None;
        }
        let project = self.projects.registered(&entry.project_path).await.ok()?;
        Some((project, path))
    }
}

/// The states a recovery call may still reach a managed worktree in (`projectRecoveryDirectory`).
const RECOVERY_STATES: [&str; 3] = ["ready", "deleting", "recovery"];

/// The folder `requested` names inside the checkout `entry_path` (Node's `projectRecoveryDirectory` worktree branch, after the
/// registry lookup): spelled from the checkout's real parent (the checkout itself is not resolved, it may be a replacement link),
/// then its real path if that stays in the checkout. A lane job.
fn recovery_folder<P: easyhub_fsio::ReadProof>(lane: &P, entry_path: &Path, requested: &Path) -> Option<PathBuf> {
    use easyhub_workspace::pathguard::{canonical, canonical_path, is_within, resolve};
    let stable = canonical_path(lane, entry_path.parent()?).join(entry_path.file_name()?);
    let lexical_within = |base: &Path| is_within(&resolve(base), requested);
    let spelling = [resolve(entry_path), stable.clone()].into_iter().find(|base| lexical_within(base))?;
    // `relative(spelling, requested)`: the components of `requested` past the checkout (compared case-folded on Windows).
    let target = stable.join(requested.components().skip(spelling.components().count()).collect::<PathBuf>());
    match canonical(lane, &target) {
        Ok(real) => Some(if is_within(&stable, &real) { real } else { target }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(target),
        Err(_) => None,
    }
}

#[async_trait]
impl easyhub_workspace::service::ManagedProjects for SessionProjectWorkspaces {
    async fn owner(&self, path: &str) -> Option<(String, String)> {
        self.managed(path).await
    }

    async fn recovery_root(&self, path: &str) -> Option<PathBuf> {
        if !Path::new(path).is_absolute() {
            return None;
        }
        let requested = easyhub_workspace::pathguard::resolve(Path::new(path));
        let registry = self.worktrees.registry().clone();
        let probe = requested.clone();
        let entry = in_lane(self.worktrees.scm().lane, &CancellationToken::new(), move |lane| {
            use easyhub_workspace::pathguard::{canonical_path, is_within};
            let wanted = canonical_path(lane, &probe);
            registry.read(lane).ok().and_then(|records| records.into_values().find(|record| is_within(&canonical_path(lane, Path::new(&record.path)), &wanted)))
        })
        .await
        .ok()??;
        if !RECOVERY_STATES.contains(&entry.state.as_str()) {
            return None;
        }
        self.projects.registered(&entry.project_path).await.ok()?;
        let entry_path = PathBuf::from(&entry.path);
        in_lane(self.worktrees.scm().lane, &CancellationToken::new(), move |lane| recovery_folder(lane, &entry_path, &requested)).await.ok()?
    }

    async fn recovery_store(
        &self,
        root: &Path,
        directory: &Path,
        action: easyhub_workspace::service::RecoveryUse,
        run: std::pin::Pin<Box<dyn std::future::Future<Output = easyhub_workspace::error::WsResult<serde_json::Value>> + Send>>,
    ) -> easyhub_workspace::error::WsResult<serde_json::Value> {
        use easyhub_scm::worktree::housekeeping::RecoveryAction;
        use easyhub_workspace::service::RecoveryUse;
        let action = match action {
            RecoveryUse::Inspect => RecoveryAction::Inspect,
            RecoveryUse::Restore => RecoveryAction::Restore,
            RecoveryUse::Discard => RecoveryAction::Discard,
        };
        // The run's own refusal passes through the worktree manager untouched.
        let mut refused = None;
        let outcome = self
            .worktrees
            .with_recovery_store(
                root,
                directory,
                action,
                || async {
                    run.await.map_err(|error| {
                        refused = Some(error);
                        easyhub_scm::error::ScmFailure::Cancelled
                    })
                },
                &CancellationToken::new(),
            )
            .await;
        match outcome {
            Ok(value) => Ok(value),
            Err(_) if refused.is_some() => Err(refused.expect("checked")),
            Err(failure) => Err(worktree_refusal(&failure)),
        }
    }
}

/// A worktree manager refusal as Node's `WorktreeError` reached the caller: its code with its text.
fn worktree_refusal(failure: &easyhub_scm::error::ScmFailure) -> easyhub_workspace::error::WsError {
    match failure.code() {
        Some(code) => {
            let text = failure
                .message()
                .or_else(|| easyhub_scm::worktree::texts::contract_message(code, failure.detail()))
                .map_or_else(|| failure.to_string(), str::to_owned);
            easyhub_workspace::error::WsError::coded(code, text)
        }
        None => easyhub_workspace::error::WsError::plain(failure.to_string()),
    }
}

#[async_trait]
impl ProjectWorkspaces for SessionProjectWorkspaces {
    async fn workspace_cwd(&self, project_path: &str) -> Result<PathBuf, String> {
        let requested = js_trim(project_path);
        if requested.is_empty() {
            return self.projects.task_workspace().await.map(PathBuf::from);
        }
        // A managed worktree executes in its own folder while the project identity stays the registered main Project.
        let (registered, worktree) = match self.projects.registered(requested).await {
            Ok(path) => (path, None),
            Err(refusal) => match self.managed(requested).await {
                Some((project, path)) => (project, Some(path)),
                None => return Err(refusal),
            },
        };
        let project = self.projects.canonical_directory(&registered).await?;
        Ok(PathBuf::from(worktree.unwrap_or(project)))
    }
}

/// The resolver the skills service holds, bound once the workspace and the worktree manager exist (the skills are
/// composed before them).
#[derive(Default)]
pub struct LateProjectWorkspaces(OnceLock<Arc<dyn ProjectWorkspaces>>);

impl LateProjectWorkspaces {
    pub fn bind(&self, resolver: Arc<dyn ProjectWorkspaces>) -> Result<(), Arc<dyn ProjectWorkspaces>> {
        self.0.set(resolver)
    }
}

#[async_trait]
impl ProjectWorkspaces for LateProjectWorkspaces {
    async fn workspace_cwd(&self, project_path: &str) -> Result<PathBuf, String> {
        self.0.get().expect("the project workspaces are bound before the first request is served").workspace_cwd(project_path).await
    }
}

impl Bound for LateProjectWorkspaces {
    fn cell(&self) -> &'static str {
        "project workspaces"
    }

    fn is_bound(&self) -> bool {
        self.0.get().is_some()
    }
}

/// Unifies Windows mapped network drive paths (`Z:\repo`) and UNC share paths (`\\server\share\repo`)
/// into the same canonical workspace identity while preserving the mapped drive letter for display.
pub fn canonical_project_identity(table: &easyhub_workspace::pathguard::MappedDriveTable, path: &str) -> String {
    table.canonical_workspace_identity(path)
}

pub fn display_project_path(table: &easyhub_workspace::pathguard::MappedDriveTable, path: &str) -> String {
    table.preserve_mapped_drive_display(path)
}

#[cfg(test)]
mod mapped_drive_tests {
    use super::*;
    use easyhub_workspace::pathguard::MappedDriveTable;

    #[test]
    fn windows_mapped_drive_and_unc_share_unify_while_preserving_drive_letter() {
        let mut table = MappedDriveTable::new();
        table.insert('Z', r"\\fileserver\projects");

        let from_drive = canonical_project_identity(&table, r"Z:\EasyHub\core");
        let from_unc = canonical_project_identity(&table, r"\\FILESERVER\Projects\easyhub\core\");
        let from_extended_unc = canonical_project_identity(&table, r"\\?\UNC\fileserver\projects\EasyHub\core");
        assert_eq!(from_drive, "//fileserver/projects/easyhub/core");
        assert_eq!(from_drive, from_unc);
        assert_eq!(from_drive, from_extended_unc);

        assert_eq!(display_project_path(&table, r"z:\EasyHub\core"), r"Z:\EasyHub\core");
        assert_eq!(display_project_path(&table, r"\\?\UNC\fileserver\projects\EasyHub\core"), r"Z:\EasyHub\core");
    }
}

//! Per-search sandbox directories and the stale-directory sweep.

use std::sync::Arc;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_tools::web::AcpSearchError;

use crate::agents::Agents;
use crate::agents::lock;
use crate::files::TextFiles;

pub(super) const SEARCH_SANDBOX_DIR: &str = "search-sandbox";
const SEARCH_SANDBOX_FOLDER: &str = "the ACP web search sandbox folder";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SandboxState {
    Creating { remove_after: bool },
    Ready,
    Cleaned,
}

/// RAII guard for a per-search sandbox directory with ordered create-then-remove state transitions.
/// While `make_folder` is in flight, dropping marks `remove_after = true` so the creation task
/// itself runs `remove_folder` sequentially once creation completes instead of spawning a racing
/// deletion task. Once `Ready`, explicit [`Self::cleanup`] or `Drop` transitions to `Cleaned` and
/// removes the directory.
pub(super) struct SearchSandbox {
    path: AbsPath,
    files: Arc<dyn TextFiles>,
    state: Arc<std::sync::Mutex<SandboxState>>,
}

impl SearchSandbox {
    #[cfg(test)]
    pub(super) fn new(path: AbsPath, files: Arc<dyn TextFiles>) -> Self {
        Self { path, files, state: Arc::new(std::sync::Mutex::new(SandboxState::Ready)) }
    }

    pub(super) async fn create(path: AbsPath, files: Arc<dyn TextFiles>) -> Result<Self, AcpSearchError> {
        let state = Arc::new(std::sync::Mutex::new(SandboxState::Creating { remove_after: false }));
        let sandbox = Self { path: path.clone(), files: files.clone(), state: state.clone() };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task_path = path.clone();
        let task_files = files.clone();
        let task_state = state.clone();
        drop(easyhub_rt::spawn("acp.search.sandbox_create", easyhub_rt::TaskClass::Work, async move {
            let made = task_files.make_folder(task_path.clone()).await;
            let remove_now = {
                let mut guard = lock(&task_state);
                match *guard {
                    SandboxState::Creating { remove_after: true } => {
                        *guard = SandboxState::Cleaned;
                        true
                    }
                    SandboxState::Creating { remove_after: false } => {
                        if made.is_ok() {
                            *guard = SandboxState::Ready;
                            false
                        } else {
                            *guard = SandboxState::Cleaned;
                            true
                        }
                    }
                    SandboxState::Ready | SandboxState::Cleaned => false,
                }
            };
            if remove_now {
                crate::connection::remove_folder(task_files.as_ref(), task_path, SEARCH_SANDBOX_FOLDER).await;
            }
            let _ = tx.send(made);
        }));
        match rx.await {
            Ok(Ok(())) => Ok(sandbox),
            Ok(Err(error)) => Err(AcpSearchError::failed(format!("could not create ACP web search sandbox directory: {error}"))),
            Err(_) => Err(AcpSearchError::failed("could not create ACP web search sandbox directory")),
        }
    }

    pub(super) fn path(&self) -> &AbsPath {
        &self.path
    }

    pub(super) async fn cleanup(&mut self) {
        let remove_now = {
            let mut guard = lock(&self.state);
            match *guard {
                SandboxState::Creating { ref mut remove_after } => {
                    *remove_after = true;
                    false
                }
                SandboxState::Ready => {
                    *guard = SandboxState::Cleaned;
                    true
                }
                SandboxState::Cleaned => false,
            }
        };
        if remove_now {
            crate::connection::remove_folder(self.files.as_ref(), self.path.clone(), SEARCH_SANDBOX_FOLDER).await;
        }
    }
}

impl Drop for SearchSandbox {
    fn drop(&mut self) {
        let remove_now = {
            let mut guard = lock(&self.state);
            match *guard {
                SandboxState::Creating { ref mut remove_after } => {
                    *remove_after = true;
                    false
                }
                SandboxState::Ready => {
                    *guard = SandboxState::Cleaned;
                    true
                }
                SandboxState::Cleaned => false,
            }
        };
        if remove_now {
            let files = self.files.clone();
            let path = self.path.clone();
            if tokio::runtime::Handle::try_current().is_ok() {
                drop(easyhub_rt::spawn("acp.search.sandbox_cleanup", easyhub_rt::TaskClass::Work, async move {
                    crate::connection::remove_folder(files.as_ref(), path, SEARCH_SANDBOX_FOLDER).await;
                }));
            } else {
                tracing::warn!(
                    "[acp] {SEARCH_SANDBOX_FOLDER} {} was not removed on drop (no async runtime); deferred to startup sweep",
                    path.as_path().display()
                );
            }
        }
    }
}

impl Agents {
    /// Clears away stale per-search sandbox directories left behind by earlier daemon runs or
    /// failed removals.
    pub(crate) async fn sweep_search_sandboxes(&self) {
        let Some(root) = AbsPath::new(self.parts.data_dir.join(SEARCH_SANDBOX_DIR)) else { return };
        let Ok(folders) = self.parts.files.folders(root.clone()).await else { return };
        for name in folders {
            let stale = match name.strip_prefix("pid-").and_then(|rest| rest.split('-').next()).and_then(|pid| pid.parse::<u32>().ok()) {
                Some(pid) => pid != std::process::id() && !easyhub_statefile::process_exists(pid),
                None => true,
            };
            if stale && let Some(folder) = AbsPath::new(root.as_path().join(&name)) {
                crate::connection::remove_folder(self.parts.files.as_ref(), folder, SEARCH_SANDBOX_FOLDER).await;
            }
        }
    }
}

//! The external-edit watch of the config file (`ensureConfigWatcher` in `config.mjs`): a change
//! another process (or a hand edit) makes to `easyhub-config.json` reaches the document and is
//! published. It rides the workspace's one file-watch service (`FolderWatcher`), which batches
//! events; bursts then coalesce into one reload after the last batch, as Node's trailing 100 ms
//! debounce does. A reload that finds the same bytes publishes nothing, and an unparsable file
//! keeps the current document (`Config::reload`).
//!
//! The directory is watched, not the file: the atomic rename replaces the file, which would
//! orphan a file-level watch.
//!
//! The push is backed by a slow poll: every [`POLL_INTERVAL`] the config file and the secrets marker
//! are stat'ed on the read lane, and a stamp (length, mtime, inode, or "missing") that differs from
//! the one the last reload pass saw raises the same event a file event raises, so batching and the
//! debounce still apply. FSEvents can drop events on macOS VMs (a hand edit then never reached the
//! document on the hosted macOS runner), and the push alone cannot tell. The poll is cheap: two
//! `stat` calls per interval, no read of the file unless a stamp changed (bar one catch-up pass at the first tick), and an edit the push
//! delivered moves the stamp the poll compares with, so it adds no second reload.

use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::SystemTime;

use easyhub_workspace::watcher::ChangeKind;
use easyhub_workspace::watcher::ChangeSink;
use easyhub_workspace::watcher::FolderWatcher;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::Config;
use super::ConfigError;
use super::SecretChanges;
use super::lock;
use super::on_lane;

const DEBOUNCE: Duration = Duration::from_millis(100);
const WATCH_ID: &str = "config-file";
/// How often the files are stat'ed for a change the file events did not report.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// What a `stat` of one watched file saw: length, mtime and inode (where the platform has one); `None` when the file is missing
/// or cannot be stat'ed, which is a stamp too, so a delete and a recreate each differ from what came before.
type FileStamp = Option<(u64, Option<SystemTime>, Option<u64>)>;
/// The stamps of the config file and the secrets marker.
type Stamp = [FileStamp; 2];

/// The stamp of the last reload pass, taken before that pass read the files: an edit made during the pass differs from it. `None`
/// until a pass has run.
type Seen = Arc<Mutex<Option<Stamp>>>;

#[cfg(unix)]
fn inode(meta: &std::fs::Metadata) -> Option<u64> {
    std::os::unix::fs::MetadataExt::ino(meta).into()
}

#[cfg(not(unix))]
fn inode(_: &std::fs::Metadata) -> Option<u64> {
    None
}

async fn stamp(config: &Config, files: &Arc<[PathBuf; 2]>) -> Option<Stamp> {
    let files = files.clone();
    on_lane(config.lanes.read, move |lane| {
        files.each_ref().map(|file| easyhub_statefile::metadata(lane, file).ok().map(|meta| (meta.len(), meta.modified().ok(), inode(&meta))))
    })
    .await
    .ok()
}

/// Keeps the watch, its reload task and the poll alive; dropping it stops all three.
pub struct ConfigWatcher {
    watcher: FolderWatcher,
    task: JoinHandle<()>,
    poll: JoinHandle<()>,
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        self.watcher.unwatch(WATCH_ID);
        self.task.abort();
        self.poll.abort();
    }
}

struct Sink {
    files: Vec<OsString>,
    heard: mpsc::UnboundedSender<()>,
}

impl ChangeSink for Sink {
    fn changed(&self, _watch_id: &str, paths: Vec<String>, _kind: ChangeKind) {
        // A batch naming no file is a rescan: it may be any file.
        if paths.is_empty() || paths.iter().any(|path| Path::new(path).file_name().is_some_and(|name| self.files.iter().any(|file| file == name))) {
            let _ = self.heard.send(());
        }
    }
}

impl ConfigWatcher {
    /// Watches the directory of `config`'s file. Fails when the directory cannot be watched.
    pub fn start(config: Config) -> Result<Self, ConfigError> {
        Self::start_with(config, None)
    }

    /// As [`ConfigWatcher::start`], and the stored-secret change marker beside the file is
    /// followed too: another process saving a key reaches `secrets` (Node's one directory watch
    /// serves the config file and its marker alike).
    pub fn start_with_secrets(config: Config, secrets: Arc<SecretChanges>) -> Result<Self, ConfigError> {
        Self::start_with(config, Some(secrets))
    }

    fn start_with(config: Config, secrets: Option<Arc<SecretChanges>>) -> Result<Self, ConfigError> {
        let path = config.shared.path.clone();
        let (Some(dir), Some(file)) = (path.parent(), path.file_name()) else {
            return Err(ConfigError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the config file has no directory")));
        };
        let (heard, mut events) = mpsc::unbounded_channel();
        let io = |error: easyhub_workspace::error::WsError| ConfigError::Io(std::io::Error::other(error.to_string()));
        let watcher = FolderWatcher::new(Arc::new(Sink { files: vec![file.to_owned(), OsString::from(SecretChanges::marker_name())], heard: heard.clone() }))
            .map_err(io)?;
        watcher.watch(WATCH_ID, dir, false).map_err(io)?;
        let files = Arc::new([path.clone(), dir.join(SecretChanges::marker_name())]);
        let seen: Seen = Arc::default();
        let poll = tokio::spawn(poll_for_changes(config.clone(), files.clone(), seen.clone(), heard.clone()));
        let task = tokio::spawn(async move {
            while events.recv().await.is_some() {
                // Trailing debounce: the reload reads after the last batch of the burst.
                while let Ok(Some(())) = easyhub_rt::time::timeout(DEBOUNCE, events.recv()).await {}
                let before = stamp(&config, &files).await;
                // A file that does not parse yet is a write in progress: the document stays, and
                // the completing write raises the next event.
                match config.reload().await {
                    Ok(_) | Err(ConfigError::Parse(_) | ConfigError::Stopped) => {}
                    Err(error) => tracing::warn!("[config] the file watch could not reload easyhub-config.json: {error}"),
                }
                if before.is_some() {
                    *lock(&seen) = before;
                }
                if let Some(secrets) = &secrets {
                    secrets.sync().await;
                }
                config.shared.passes.send_modify(|passes| *passes += 1);
            }
        });
        Ok(Self { watcher, task, poll })
    }
}

/// Raises the event of a file change for a change that no file event reported: the files' stamp now differs from the one the last
/// reload pass saw. Before any pass has run there is none, so the first tick is a catch-up pass: it also covers an edit made
/// between the config's first read and the watch's start, which no event can report.
async fn poll_for_changes(config: Config, files: Arc<[PathBuf; 2]>, seen: Seen, heard: mpsc::UnboundedSender<()>) {
    loop {
        easyhub_rt::time::sleep(POLL_INTERVAL).await;
        let Some(now) = stamp(&config, &files).await else { continue };
        if lock(&seen).as_ref() != Some(&now) && heard.send(()).is_err() {
            return;
        }
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "test setup")]
mod tests;

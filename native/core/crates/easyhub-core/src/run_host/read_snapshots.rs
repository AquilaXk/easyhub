//! The read state's file store (`snapshot-store.mjs`): a session's read snapshots survive a restart as
//! `<plugin data>/read-snapshots/<scope>.json`, in Node's format. `ReadState` calls it from the
//! blocking pool, so the file calls here are the blocking calls the trait names.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use easyhub_fsio::{ReadProof, WriteProof};
use easyhub_rt::{CancellationToken, DurabilityIo, InLane, LaneToken, MaintenanceIo};
use easyhub_tools::fs::SnapshotPersist;

/// `SNAPSHOT_STALE_MS`: a scope file untouched this long is swept.
const STALE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub struct FileSnapshotPersist {
    dir: PathBuf,
}

/// `snapshotScopeFilePath`: the scope key with every character outside `[A-Za-z0-9._-]` replaced
/// by `_`, cut to 200 characters.
fn file_name(scope: &str) -> String {
    let safe: String = scope.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).take(200).collect();
    format!("{safe}.json")
}

/// The sweep's file calls; only ever run as a maintenance-lane job.
fn sweep_dir(lane: &InLane<MaintenanceIo>, dir: &Path, now: SystemTime) {
    let Ok(entries) = easyhub_fsio::read_dir(lane, dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let stale = entry.metadata(lane).and_then(|m| m.modified()).is_ok_and(|m| now.duration_since(m).is_ok_and(|age| age > STALE));
        if stale {
            let _ = easyhub_fsio::remove_file(lane, &path);
        }
    }
}

/// `mkdirSync(dir, { recursive: true, mode: 0o700 })`: the snapshot directory belongs to the user alone where the system has modes.
fn make_private_dir<P: WriteProof>(proof: &P, dir: &Path) -> std::io::Result<()> {
    let mut builder = easyhub_fsio::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(proof, dir)
}

impl FileSnapshotPersist {
    /// The store under `<data dir>/read-snapshots`; the directory is made on first save.
    pub fn new(data_dir: &Path) -> Self {
        Self { dir: data_dir.join("read-snapshots") }
    }

    fn load_on<P: ReadProof>(&self, proof: &P, scope: &str) -> Option<String> {
        easyhub_fsio::read_to_string(proof, self.dir.join(file_name(scope))).ok()
    }

    fn scopes_on<P: ReadProof>(&self, proof: &P) -> Vec<String> {
        let Ok(entries) = easyhub_fsio::read_dir(proof, &self.dir) else { return Vec::new() };
        entries.flatten().filter_map(|e| e.path().file_name()?.to_str()?.strip_suffix(".json").map(str::to_owned)).collect()
    }

    fn save_on<P: WriteProof>(&self, proof: &P, scope: &str, json: Option<&str>) {
        let path = self.dir.join(file_name(scope));
        let Some(json) = json else {
            let _ = easyhub_fsio::remove_file(proof, &path);
            return;
        };
        if make_private_dir(proof, &self.dir).is_err() {
            return;
        }
        let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if easyhub_fsio::write(proof, &temp, json).is_ok() && easyhub_fsio::rename(proof, &temp, &path).is_err() {
            let _ = easyhub_fsio::remove_file(proof, &temp);
        }
    }

    /// `sweepStaleSnapshotScopes`: removes the scope files not written for 30 days. Run once at
    /// start, as a maintenance-lane job; resolves when it has run. Best effort as in Node: a lane
    /// that cannot take the job (full, wedged, cancelled) leaves the stale files for the next start.
    pub async fn sweep_stale(&self, lane: MaintenanceIo, now: SystemTime) {
        let dir = self.dir.clone();
        match lane.submit_wait(&CancellationToken::new(), move |lane| sweep_dir(lane, &dir, now)).await {
            Ok(job) => {
                if job.await.is_err() {
                    tracing::warn!("[read-snapshots] the stale-scope sweep did not run");
                }
            }
            Err(error) => tracing::warn!(?error, "[read-snapshots] the stale-scope sweep did not run"),
        }
    }
}

impl SnapshotPersist for FileSnapshotPersist {
    fn load(&self, lane: &InLane<DurabilityIo>, scope: &str) -> Option<String> {
        self.load_on(lane, scope)
    }

    /// The scope keys of the files on disk (each file's name without `.json`).
    fn scopes(&self, lane: &InLane<DurabilityIo>) -> Vec<String> {
        self.scopes_on(lane)
    }

    /// Writes beside the file and renames over it, so a reader never sees half a file. `None` removes it.
    fn save(&self, lane: &InLane<DurabilityIo>, scope: &str, json: Option<&str>) {
        self.save_on(lane, scope, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_round_trips_and_an_empty_one_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSnapshotPersist::new(dir.path());
        assert_eq!(store.load_on(&easyhub_fsio::Unlaned, "s/1"), None);
        store.save_on(&easyhub_fsio::Unlaned, "s/1", Some("{\"a\":1}"));
        assert_eq!(store.load_on(&easyhub_fsio::Unlaned, "s/1").as_deref(), Some("{\"a\":1}"));
        assert!(easyhub_fsio::is_file(&easyhub_fsio::Unlaned, &dir.path().join("read-snapshots").join("s_1.json")));
        assert_eq!(store.scopes_on(&easyhub_fsio::Unlaned), ["s_1"]);
        store.save_on(&easyhub_fsio::Unlaned, "s/1", None);
        assert_eq!(store.load_on(&easyhub_fsio::Unlaned, "s/1"), None);
        assert!(store.scopes_on(&easyhub_fsio::Unlaned).is_empty());
    }

    #[test]
    fn the_file_name_follows_node() {
        assert_eq!(file_name("a b/ü.c-d_e"), "a_b__.c-d_e.json");
        assert_eq!(file_name(&"x".repeat(300)).len(), 200 + ".json".len());
    }

    #[tokio::test]
    async fn only_scopes_older_than_thirty_days_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSnapshotPersist::new(dir.path());
        store.save_on(&easyhub_fsio::Unlaned, "new", Some("{}"));
        // The old scope's file is made through the temp file's handle, which carries the mtime.
        let (old, path) = tempfile::Builder::new().prefix("old-").suffix(".json").tempfile_in(dir.path().join("read-snapshots")).unwrap().keep().unwrap();
        easyhub_fsio::File::from_std(old).set_modified(&easyhub_fsio::Unlaned, SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60)).unwrap();
        let old = path.file_stem().unwrap().to_str().unwrap().to_owned();
        store.sweep_stale(easyhub_rt::testing::tokens().maintenance_io, SystemTime::now()).await;
        assert_eq!(store.load_on(&easyhub_fsio::Unlaned, &old), None);
        assert!(store.load_on(&easyhub_fsio::Unlaned, "new").is_some());
    }
}

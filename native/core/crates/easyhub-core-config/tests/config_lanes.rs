//! The config service runs its own file work on the io lanes: reads on interactive, writes on
//! durability. A recording backend sees which lane every job was submitted to. This is its own
//! test binary because the executor backend is installed once per process.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use easyhub_core_api::mock::MockStatePublisher;
use easyhub_core_config::config::Config;
use easyhub_core_config::config::ConfigLanes;
use easyhub_core_config::user_data::Env;
use easyhub_core_config::user_data::UserData;
use easyhub_protocol::ConfigWriteMode;
use easyhub_rt::Backend;
use easyhub_rt::LaneFull;
use easyhub_rt::LaneKind;
use easyhub_rt::QueuedJob;
use easyhub_rt::TaskClass;
use easyhub_rt::ThreadKind;
use serde_json::json;

#[derive(Default)]
struct Recording {
    lanes: Mutex<Vec<LaneKind>>,
}

impl Recording {
    fn take(&self) -> Vec<LaneKind> {
        std::mem::take(&mut *self.lanes.lock().unwrap())
    }
}

/// Newtype so the test keeps a handle on the recorder after the backend is installed.
struct Backing(Arc<Recording>);

impl Backend for Backing {
    fn handle(&self, _class: TaskClass) -> tokio::runtime::Handle {
        tokio::runtime::Handle::current()
    }

    fn record_poll(&self, _task: &'static str, _class: TaskClass, _elapsed: Duration) {}

    fn submit(&self, job: QueuedJob) -> Result<(), LaneFull> {
        self.0.lanes.lock().unwrap().push(job.lane());
        job.run();
        Ok(())
    }

    fn enter_thread(&self, _kind: ThreadKind) {}
}

#[tokio::test]
async fn reads_run_on_the_interactive_lane_and_writes_on_the_durability_lane() {
    let recording = Arc::new(Recording::default());
    let tokens = easyhub_rt::install(Arc::new(Backing(recording.clone()))).unwrap();
    let lanes = ConfigLanes { read: tokens.interactive_io, write: tokens.durability_io };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("easyhub-config.json");

    // The guard's jobs are part of what is counted, so its environment is this test's own: backups on, under a home
    // of its own (`EASYHUB_SKIP_USER_DATA_BACKUP` in the process environment would remove the guard's jobs).
    let home = dir.path().join("home");
    let user_data = Arc::new(UserData::new(Env::new(|_| None, Some(home)), || 0, || "instance".to_owned(), |_| {}));
    let (config, _) = Config::open_guarded(&path, Arc::new(MockStatePublisher::default()), lanes, user_data).await.unwrap();
    // A missing file asks the user-data guard (marker, backups: disk checks) whether the dir lost its config.
    assert_eq!(recording.take(), [LaneKind::InteractiveIo, LaneKind::DurabilityIo], "open reads, then the guard looks");

    config.write("desktop.keepAwake", json!(false), ConfigWriteMode::Replace).await.unwrap();
    assert_eq!(recording.take(), [LaneKind::DurabilityIo], "a write persists");

    // A write that changes nothing still takes the writer, so it is a durability job too.
    config.write("desktop.keepAwake", json!(false), ConfigWriteMode::Replace).await.unwrap();
    assert_eq!(recording.take(), [LaneKind::DurabilityIo]);

    // A reload reads on interactive, the guard checks the dir's marker on durability, then the install runs on durability.
    config.reload().await.unwrap();
    assert_eq!(recording.take(), [LaneKind::InteractiveIo, LaneKind::DurabilityIo, LaneKind::DurabilityIo]);

    // Reads of the loaded document are memory loads and submit nothing.
    assert!(!config.desktop_settings().keep_awake);
    assert!(recording.take().is_empty());
}

#![allow(clippy::disallowed_methods, reason = "test setup: reads and hand-edits the config file on the test thread")]
use super::*;
use std::time::Duration;

// On a marked runtime, as the other composed tests outside the runner: on the macOS runner this test was killed after 60 s with
// nothing said past the composition (release gate run 44959677392), so neither its body's steps nor its runtime's end were placed.
#[test]
fn a_hand_edit_of_the_config_file_reaches_the_composed_core() {
    crate::compose_test_support::on_marked_runtime(the_hand_edit_reaches_the_core());
}

async fn the_hand_edit_reaches_the_core() {
    let tokens = easyhub_rt::testing::tokens();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let stop = easyhub_rt::CancellationToken::new();
    let core = easyhub_rt::time::timeout(
        Duration::from_secs(60),
        compose(
            &tokens,
            tests::config_without_postgres(
                &data,
                dir.path(),
                crate::daemon_log::DaemonLog::new(data.join("daemon.log"), tokens.maintenance_io, stop.clone()),
                stop,
                "the config watch test must not install PostgreSQL",
            ),
        ),
    )
    .await
    .expect("composition did not complete within 60 seconds")
    .unwrap();
    let config = core.real.config.clone();
    let mut changes = config.changes();
    let passes = config.watch_passes();
    // Wait for boot's background agent-greeting baseline write (`agents.greeted`) to land before
    // simulating an unlocked hand edit, so its read-modify-write cannot race with and overwrite
    // the edit on disk.
    easyhub_rt::time::timeout(Duration::from_secs(30), async {
        while config.get("agents.greeted").is_none() {
            changes.changed().await.expect("the config outlives the startup wait");
        }
    })
    .await
    .expect("boot agent-greeting baseline did not settle within 30 seconds");
    let passes_before = *passes.borrow();
    // The hand edit, made after the composition returned: what the file holds (nothing yet on a fresh profile) plus one key,
    // saved in place as an editor saves it.
    let file = crate::compose_flip::config_file(&data);
    let mut doc = match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes).unwrap(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(error) => panic!("reading {}: {error}", file.display()),
    };
    doc.insert("watchProbe".into(), serde_json::json!("edited by hand"));
    std::fs::write(&file, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    let edited = std::time::Instant::now();
    eprintln!("[config-watch] the file is edited; the wait for its adoption begins");
    let adopted = easyhub_rt::time::timeout(Duration::from_secs(30), async {
        while config.get("watchProbe") != Some(serde_json::json!("edited by hand")) {
            changes.changed().await.expect("the config outlives the wait");
        }
    })
    .await;
    eprintln!("[config-watch] the wait ended after {:?} (adopted: {}); the stop begins", edited.elapsed(), adopted.is_ok());
    easyhub_rt::time::timeout(Duration::from_secs(30), core.stop("config watch test")).await.expect("the core stopped within 30 seconds");
    eprintln!("[config-watch] the stop ended {:?} after the edit", edited.elapsed());
    // A failed wait says which step is missing: no pass of the watch (the OS never told the watch), a pass that adopted nothing (the
    // reload), or an edit another writer overwrote (the file no longer holds the key).
    let passed = *passes.borrow() - passes_before;
    let on_disk = std::fs::read_to_string(&file).map_or_else(|error| format!("unreadable: {error}"), |text| text.contains("watchProbe").to_string());
    assert!(
        adopted.is_ok(),
        "the hand edit never reached the composed core's document: the watch ran {passed} reload passes since the edit; the file holds the key: {on_disk}"
    );
}

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use easyhub_core_api::mock::MockStatePublisher;
use serde_json::json;

use super::*;
use crate::config::ConfigLanes;

fn lanes() -> ConfigLanes {
    let tokens = easyhub_rt::testing::tokens();
    ConfigLanes { read: tokens.interactive_io, write: tokens.durability_io }
}

async fn heard(changes: &mut tokio::sync::watch::Receiver<u64>) -> bool {
    easyhub_rt::time::timeout(Duration::from_secs(10), changes.changed()).await.is_ok()
}

/// An edit another process makes reaches the document without a call to `reload`; an unparsable
/// save keeps the document; the completed save is heard again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_external_edit_reaches_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("easyhub-config.json");
    fs::write(&path, r#"{"agent":{"a":1}}"#).unwrap();
    let (config, _) = Config::open(&path, Arc::new(MockStatePublisher::default()), lanes()).await.unwrap();
    let mut changes = config.changes();
    let _watch = ConfigWatcher::start(config.clone()).unwrap();

    fs::write(dir.path().join("other.json"), "{}").unwrap();
    fs::write(&path, r#"{"agent":{"a":2}}"#).unwrap();
    assert!(heard(&mut changes).await, "the edit was not heard");
    assert_eq!(config.get("agent.a"), Some(json!(2)));

    fs::write(&path, "{ half typed").unwrap();
    easyhub_rt::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(config.get("agent.a"), Some(json!(2)), "an unparsable save keeps the document");

    fs::write(&path, r#"{"agent":{"a":3}}"#).unwrap();
    assert!(heard(&mut changes).await, "the completed save was not heard");
    assert_eq!(config.get("agent.a"), Some(json!(3)));
}

/// What a test waits for the poll: its interval, twice, and a margin for the pass itself.
const POLL_WAIT: Duration = Duration::from_secs(5);

async fn started_without_file_events(path: &std::path::Path) -> (Config, ConfigWatcher) {
    let (config, _) = Config::open(path, Arc::new(MockStatePublisher::default()), lanes()).await.unwrap();
    let watch = ConfigWatcher::start(config.clone()).unwrap();
    // No file event reaches the watch from here on: only the poll can tell it of a change.
    watch.watcher.unwatch(WATCH_ID);
    (config, watch)
}

/// An edit no file event reported is adopted by the poll's stamp, and a deleted then recreated file is each a change of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_poll_adopts_an_edit_no_file_event_reported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("easyhub-config.json");
    fs::write(&path, r#"{"agent":{"a":1}}"#).unwrap();
    let (config, _watch) = started_without_file_events(&path).await;
    let mut changes = config.changes();
    let mut passes = config.watch_passes();

    fs::write(&path, r#"{"agent":{"a":22}}"#).unwrap();
    assert!(easyhub_rt::time::timeout(POLL_WAIT, changes.changed()).await.is_ok(), "the poll did not hear the edit");
    assert_eq!(config.get("agent.a"), Some(json!(22)));

    // The deletion is a pass of its own, not an edit the poll skips.
    let _ = passes.borrow_and_update();
    fs::remove_file(&path).unwrap();
    assert!(easyhub_rt::time::timeout(POLL_WAIT, passes.changed()).await.is_ok(), "the poll did not hear the deletion");
    fs::write(&path, r#"{"agent":{"a":3}}"#).unwrap();
    assert!(
        easyhub_rt::time::timeout(POLL_WAIT, async {
            while config.get("agent.a") != Some(json!(3)) {
                changes.changed().await.unwrap();
            }
        })
        .await
        .is_ok(),
        "the poll did not hear the recreated file"
    );
}

/// Nothing changed, nothing reloads: after the one catch-up pass of its first tick, the poll of an untouched file raises no pass
/// over two intervals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_poll_reloads_nothing_while_the_files_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("easyhub-config.json");
    fs::write(&path, r#"{"agent":{"a":1}}"#).unwrap();
    let (config, _watch) = started_without_file_events(&path).await;
    let mut passes = config.watch_passes();
    assert!(easyhub_rt::time::timeout(POLL_WAIT, passes.changed()).await.is_ok(), "the first tick made no catch-up pass");
    let after_catch_up = *passes.borrow_and_update();
    assert!(easyhub_rt::time::timeout(POLL_WAIT, passes.changed()).await.is_err(), "an untouched file was reloaded");
    assert_eq!(*passes.borrow(), after_catch_up);
}

/// An edit a file event delivered moves the stamp the poll compares with, so the poll adds no second pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_the_events_delivered_is_not_reloaded_again_by_the_poll() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("easyhub-config.json");
    fs::write(&path, r#"{"agent":{"a":1}}"#).unwrap();
    let (config, _) = Config::open(&path, Arc::new(MockStatePublisher::default()), lanes()).await.unwrap();
    let _watch = ConfigWatcher::start(config.clone()).unwrap();
    let mut passes = config.watch_passes();

    fs::write(&path, r#"{"agent":{"a":2}}"#).unwrap();
    assert!(easyhub_rt::time::timeout(Duration::from_secs(10), passes.changed()).await.is_ok(), "the edit was not heard");
    let after_edit = *passes.borrow_and_update();
    easyhub_rt::time::sleep(POLL_WAIT).await;
    assert_eq!(*passes.borrow(), after_edit, "the poll reloaded an edit the events had delivered");
}

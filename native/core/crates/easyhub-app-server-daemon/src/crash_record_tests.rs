use super::*;

// The recorder's ends (panic, fatal boot error, exit code, kill, abort) are replayed through the real binary's start-up:
// easyhub-cli/tests/crash_record_replay.rs.
#[test]
fn an_exit_is_described_as_node_describes_it() {
    assert_eq!(describe_exit(Some(0)), "exited normally (code 0)");
    assert_eq!(describe_exit(Some(7)), "exited with code 7");
    assert_eq!(describe_exit(Some(0xC000_013Au32 as i32)), "terminated by Ctrl+C / console close (STATUS_CONTROL_C_EXIT 0xC000013A)");
    assert_eq!(describe_exit(None), "exit not observed");
    assert!(is_capture_record("daemon-20260915-064900-123-0a9f.json"));
    assert!(!is_capture_record("daemon-20260915-064900-123-0a9f.err.log"));
    assert!(!is_capture_record("daemon-2026091-064900-123-0a9f.json"));
}

#[test]
fn recorder_locates_writes_atomically_and_reconciles_lost_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let older = dir.path().join("daemon-20260915-064900-100-0a01.json");
    let newer = dir.path().join("daemon-20260915-064901-100-0a02.json");
    let lost = dir.path().join("daemon-20260915-064800-100-0a03.json");
    let alive = dir.path().join("daemon-20260915-064801-100-0a04.json");
    let write_json = |path: &Path, body: Value| {
        easyhub_fsio::write(&Unlaned, path, serde_json::to_vec(&body).unwrap()).unwrap();
    };
    write_json(&older, json!({ "kind": "easyhub-daemon-crash-capture", "pid": 4242 }));
    write_json(&newer, json!({ "kind": "easyhub-daemon-crash-capture", "pid": 4242 }));
    write_json(&lost, json!({ "kind": "easyhub-daemon-crash-capture", "pid": 9001 }));
    write_json(&alive, json!({ "kind": "easyhub-daemon-crash-capture", "pid": 9002 }));

    assert_eq!(find_capture_record_for(dir.path(), 4242), Some(newer.clone()));

    let recorder = ExitRecorder::new(dir.path().to_path_buf(), 4242, 1_000);
    recorder.wait_for_sidecar(std::time::Duration::from_millis(50));
    assert!(recorder.write("shutdown: clean", Some(0), None, None, 2_500));

    let updated = read_record(&newer).expect("updated sidecar");
    assert_eq!(updated["exitCode"], json!(0));
    assert_eq!(updated["exitReason"], json!("shutdown: clean"));
    assert_eq!(updated["daemonExit"]["uptimeMs"], json!(1_500));
    assert!(!easyhub_fsio::exists(&Unlaned, newer.with_extension(format!("json.{}.tmp", std::process::id()))).unwrap());

    // Waiting for a sidecar that never appears exercises the bounded sleep loop and returns cleanly.
    let missing = ExitRecorder::new(dir.path().to_path_buf(), 7777, 1_000);
    missing.wait_for_sidecar(std::time::Duration::from_millis(25));
    assert!(!missing.write("never", Some(1), None, None, 2_000));

    let marked = reconcile_lost(dir.path(), 4242, &|pid| pid == 9002, 3_000);
    assert_eq!(marked, 1, "only the dead peer without an exit record is reconciled");
    let reconciled = read_record(&lost).expect("reconciled sidecar");
    assert!(reconciled["exitReason"].as_str().is_some_and(|r| r.starts_with("unrecorded-termination:")));
    assert!(reconciled.get("exitReconciledAt").and_then(Value::as_str).is_some());
    assert!(read_record(&alive).expect("alive sidecar").get("exitReason").is_none());
}

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

use super::fence::{Unconfirmed, WorkerFence, watch_unconfirmed};
use super::protocol::{
    GRANT_FILE, INCOMPLETE, Identity, Launch, admission_request, authenticated_body, dotnet_ticks, missing_response, new_token, pipe_message, read_response,
    response_text, same_identity, sha256_hex, token_valid,
};
use super::worker::{InputControl, Relay, live_parent, stop_reason, supervise_wait};
use crate::platform::windows::native::Process;
use crate::platform::{ELEVATED_GRANT_LINE as GRANT_LINE, ELEVATED_REVOKE_LINE as REVOKE_LINE};

const WORKER: Identity = Identity { pid: 4242, created: 133_750_000_000_000_000 };
const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEF_-0123456789";

struct FakeInput {
    polls: usize,
    stopped: bool,
    acknowledges: bool,
}
impl InputControl for FakeInput {
    fn exited(&mut self) -> Result<bool, String> {
        self.polls += 1;
        Ok(self.stopped && self.acknowledges && self.polls >= 3)
    }
    fn stop(&mut self) {
        self.stopped = true;
    }
}

#[test]
fn cancellation_waits_for_actual_child_exit_before_allowing_cleanup() {
    let mut child = FakeInput { polls: 0, stopped: false, acknowledges: true };
    let answer = supervise_wait(&mut child, || Some("privileged_worker_cancelled".into()), || Duration::ZERO, || {});
    assert_eq!(answer.unwrap(), Some("privileged_worker_cancelled".into()));
    assert!(child.stopped && child.polls >= 3);
}

#[test]
fn an_unacknowledged_kill_cannot_become_a_stop_receipt() {
    let mut child = FakeInput { polls: 0, stopped: false, acknowledges: false };
    let clock = std::cell::Cell::new(0);
    let answer = supervise_wait(&mut child, || Some("privileged_worker_cancelled".into()), || Duration::from_secs(clock.get()), || clock.set(clock.get() + 1));
    assert_eq!(answer.unwrap_err(), "privileged_worker_cleanup_unconfirmed");
    assert!(child.stopped);
}

#[test]
fn the_input_request_carries_the_launch_token_and_a_non_object_line_passes_through() {
    let object = String::from_utf8(admission_request(r#"{"id":5}"#, TOKEN)).unwrap();
    let parsed: Value = serde_json::from_str(object.trim()).unwrap();
    assert_eq!((parsed["id"].as_i64(), parsed["admission_token"].as_str()), (Some(5), Some(TOKEN)));
    assert!(object.ends_with('\n'));
    assert_eq!(admission_request("not json", TOKEN), b"not json\n");
}

#[test]
fn a_pipe_message_yields_its_request_marker_and_ledger_or_is_refused() {
    let message = json!({"request": {"id": 9}, "inputMarker": "77", "inactiveLedger": "C:\\ledger.txt"});
    let (request, id, marker, ledger) = pipe_message(&message).unwrap();
    assert_eq!((request["id"].as_i64(), id, marker, ledger), (Some(9), 9, 77, "C:\\ledger.txt"));
    assert_eq!(pipe_message(&json!({"request": 3})).unwrap_err(), "privileged worker request is not an object");
    assert_eq!(pipe_message(&json!({"request": {"id": 9}, "inputMarker": "x", "inactiveLedger": "l"})).unwrap_err(), INCOMPLETE);
    assert_eq!(pipe_message(&json!({"request": {"id": 9}, "inputMarker": "7", "inactiveLedger": ""})).unwrap_err(), INCOMPLETE);
}

fn sample_launch() -> Launch {
    Launch {
        dir: PathBuf::from(r"C:\Temp\easyhub-elevated-x"),
        token: TOKEN.into(),
        request_sha256: "00ff".repeat(16),
        marker: Some(77),
        ledger: Some(PathBuf::from(r"C:\Users\a b\ledger.txt")),
        parent: Identity { pid: 100, created: 5 },
    }
}

/// The program's split of a command line: quotes group, then drop.
fn split(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut current, mut quoted) = (String::new(), false);
    for character in line.chars() {
        match character {
            '"' => quoted = !quoted,
            ' ' if !quoted => parts.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    parts.push(current);
    parts
}

fn envelope(id: i64) -> Value {
    json!({ "id": id, "ok": true, "result": { "text": "typed" } })
}

#[test]
fn sha256_matches_the_known_digest() {
    assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn process_time_conversion_preserves_ticks_and_refuses_unknown_identity() {
    assert_eq!(dotnet_ticks(0), None);
    assert_eq!(dotnet_ticks(-1), None);
    assert_eq!(dotnet_ticks(1), Some(504_911_232_000_000_001));
    assert_eq!(dotnet_ticks(133_750_000_000_000_000), Some(638_661_232_000_000_000));
    assert_eq!(dotnet_ticks(i64::MAX), None);
}

#[test]
fn a_retained_handle_to_an_exited_parent_is_not_a_live_parent() {
    assert!(live_parent(WORKER, WORKER, true));
    assert!(!live_parent(WORKER, WORKER, false));
    assert!(!live_parent(WORKER, Identity { created: WORKER.created + 1, ..WORKER }, true));
    assert!(!live_parent(WORKER, Identity { created: 0, ..WORKER }, true));
}

#[test]
fn authenticated_worker_error_and_failure_envelopes_are_not_fabricated_successes() {
    let cleanup = json!({"worker_error":"privileged_worker_cleanup_unconfirmed: input held"});
    assert_eq!(authenticated_body(&response_text(TOKEN, WORKER, &cleanup), TOKEN, WORKER, 4).unwrap(), cleanup);
    let refusal = json!({"id":4,"ok":false,"error":"computer_policy_expired"});
    assert_eq!(authenticated_body(&response_text(TOKEN, WORKER, &refusal), TOKEN, WORKER, 4).unwrap(), refusal);
    assert!(authenticated_body(&response_text(TOKEN, WORKER, &refusal), TOKEN, WORKER, 5).is_err());
}

#[test]
fn a_new_token_has_the_accepted_shape_and_is_never_repeated() {
    let (first, second) = (new_token().unwrap(), new_token().unwrap());
    assert!(token_valid(&first) && first.len() == 43);
    assert_ne!(first, second);
}

#[test]
fn a_token_must_be_long_and_url_safe() {
    assert!(token_valid(TOKEN));
    assert!(!token_valid("short"));
    assert!(!token_valid(&format!("{TOKEN}+")));
    assert!(!token_valid(&format!("{TOKEN} ")));
    assert!(!token_valid(""));
}

#[test]
fn the_command_line_round_trips_through_the_parser() {
    let launch = sample_launch();
    // The first part is the mode, which main.rs has already consumed.
    let args = split(&launch.command_line());
    assert_eq!(args[0], "--elevated-request");
    assert_eq!(Launch::parse(&args[1..]).unwrap(), launch);
}

#[test]
fn a_launch_without_its_token_hash_or_parent_is_refused() {
    let args = split(&sample_launch().command_line())[1..].to_vec();
    for name in ["--token", "--sha256", "--parent"] {
        let at = args.iter().position(|arg| arg == name).unwrap();
        let mut broken = args.clone();
        broken.drain(at..at + 2);
        assert_eq!(Launch::parse(&broken).unwrap_err(), INCOMPLETE);
    }
    let mut malformed = args.clone();
    let at = malformed.iter().position(|arg| arg == "--token").unwrap();
    malformed[at + 1] = "short".into();
    assert_eq!(Launch::parse(&malformed).unwrap_err(), "privileged worker token is malformed");
}

#[test]
fn identity_needs_the_same_process_and_a_creation_time_that_agrees() {
    assert!(same_identity(WORKER, WORKER));
    assert!(!same_identity(WORKER, Identity { pid: 1, ..WORKER }));
    assert!(!same_identity(WORKER, Identity { created: WORKER.created + 1, ..WORKER }));
    // An unreadable creation time leaves the id to decide.
    assert!(same_identity(Identity { created: 0, ..WORKER }, WORKER));
}

#[test]
fn a_response_from_the_started_worker_with_its_token_is_accepted() {
    let text = response_text(TOKEN, WORKER, &envelope(9));
    let result = read_response(&text, TOKEN, WORKER, 9).unwrap();
    assert_eq!(result.get("text"), Some(&json!("typed")));
}

#[test]
fn a_response_is_rejected_for_a_wrong_token_identity_or_id() {
    let text = response_text(TOKEN, WORKER, &envelope(9));
    assert_eq!(read_response(&text, "another-token", WORKER, 9).unwrap_err(), "privileged_worker_rejected: response authentication failed");
    let other = Identity { pid: 7, ..WORKER };
    assert_eq!(read_response(&text, TOKEN, other, 9).unwrap_err(), "privileged_worker_rejected: response identity mismatch");
    assert_eq!(read_response(&text, TOKEN, WORKER, 10).unwrap_err(), "privileged_worker_rejected: response id mismatch");
    assert_eq!(read_response(TOKEN, TOKEN, WORKER, 9).unwrap_err(), "privileged_worker_rejected: response identity mismatch");
}

#[test]
fn a_workers_refusal_and_the_hosts_own_error_keep_their_text() {
    let refusal = response_text(TOKEN, WORKER, &json!({ "worker_error": "no way" }));
    assert_eq!(read_response(&refusal, TOKEN, WORKER, 9).unwrap_err(), "privileged_worker_failed: no way");
    let failed = response_text(TOKEN, WORKER, &json!({ "id": 9, "ok": false, "error": "window_id is stale" }));
    assert_eq!(read_response(&failed, TOKEN, WORKER, 9).unwrap_err(), "window_id is stale");
}

#[test]
fn a_missing_response_is_classified_by_the_exit_code() {
    assert_eq!(missing_response(1223), "privileged_worker_cancelled: UAC consent was declined");
    assert_eq!(missing_response(0), "privileged_worker_unavailable: elevated worker returned no response");
    assert_eq!(missing_response(3), "privileged_worker_launcher_failed: elevated worker exited with code 3");
}

#[test]
fn a_worker_stops_on_the_deadline_a_cancel_file_or_a_lost_parent() {
    let now = Instant::now();
    let later = now + Duration::from_secs(5);
    assert_eq!(stop_reason(now, later, false, true), None);
    assert!(stop_reason(later, later, false, true).is_some());
    assert!(stop_reason(now, later, true, true).is_some());
    assert!(stop_reason(now, later, false, false).is_some());
}

fn fence_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("easyhub-fence-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A process this test controls: it runs until its standard input closes.
fn controlled_child() -> (std::process::Child, Process) {
    let child = std::process::Command::new("findstr.exe").arg("x").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
    let process = Process::open(child.id(), (PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).0).unwrap();
    (child, process)
}

/// A token of its own for each test: the admission section's name is made from it.
fn token(name: &str) -> String {
    format!("{TOKEN}-{name}-{}", std::process::id())
}

/// Off during the UAC prompt: the revocation closes the worker's word at once, and the worker that finishes launching
/// afterwards is never granted (a late grant stays closed); its child maps the closed word and admits nothing.
#[test]
fn a_worker_that_finishes_launching_after_off_is_never_granted() {
    let dir = fence_dir("late");
    let token = token("late");
    let scope = crate::port::Scope::open(1);
    let fence = Arc::new(WorkerFence::new(dir.clone(), token.clone()).unwrap());
    assert!(scope.fence(fence.clone()));
    assert_eq!(scope.revoke().unfinished, 0, "nothing granted, nothing admitted");
    let (mut child, process) = controlled_child();
    assert!(!fence.adopt_and_grant(process).1, "the late start gets no grant");
    assert!(!dir.join(GRANT_FILE).exists());
    let worker = crate::port::Scope::shared(1, Box::new(crate::port::windows::shared::open(&token).unwrap()));
    assert!(!worker.grant());
    assert!(worker.check().is_err());
    drop(child.stdin.take());
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(dir);
}

/// The supervisor suspended (no relay runs): the parent's closure alone closes the child's admission, the snapshot counts
/// the child's call admitted just before (that one may still run), and its continuation cannot.
#[test]
fn the_parent_closes_the_child_without_its_supervisor() {
    let dir = fence_dir("suspended");
    let token = token("suspended");
    let scope = crate::port::Scope::open(1);
    let fence = Arc::new(WorkerFence::new(dir.clone(), token.clone()).unwrap());
    assert!(scope.fence(fence.clone()));
    let (mut child, process) = controlled_child();
    assert!(fence.adopt_and_grant(process).1);
    let worker = crate::port::Scope::shared(1, Box::new(crate::port::windows::shared::open(&token).unwrap()));
    let fake = crate::port::fake::FakePort::new(&worker);
    let pause = crate::port::fake::Pause::new();
    *fake.driver.inside.lock().unwrap() = Some(pause.clone());
    std::thread::scope(|threads| {
        // Admitted, then paused before it enters the API.
        let call = threads.spawn(|| fake.act_handed_over("click"));
        pause.reached.wait();
        assert_eq!(scope.revoke().unfinished, 1, "the child's admitted call is in the parent's snapshot");
        pause.resume.wait();
        assert_eq!(call.join().unwrap(), Ok(()), "that one call may run");
    });
    assert_eq!(fake.act("after"), Err(crate::port::REVOKED.to_string()), "its continuation cannot");
    assert_eq!(fake.driver.log(), ["click"]);
    assert_eq!(crate::port::Endpoint::cleanup(&*fence), crate::port::Cleanup::Pending);
    drop(child.stdin.take());
    let _ = child.wait();
    assert_eq!(crate::port::Endpoint::cleanup(&*fence), crate::port::Cleanup::Unconfirmed, "ended without a report");
    let _ = std::fs::remove_dir_all(dir);
}

/// The relay only wakes: the grant line once, the revoke line once (the cancel file counts), and the child's latest report
/// handed to the launcher, which reads it as the worker's cleanup.
#[test]
fn the_relay_wakes_the_child_and_hands_its_report_on() {
    let dir = fence_dir("relay");
    let token = token("relay");
    let fence = WorkerFence::new(dir.clone(), token.clone()).unwrap();
    let (mut child, process) = controlled_child();
    assert!(fence.adopt_and_grant(process).1);
    let (control, controls) = std::sync::mpsc::channel();
    let mut relay = Relay { dir: &dir, token: &token, granted: false, revoked: false, reported: None };
    relay.relay(&control, None);
    assert_eq!(controls.try_iter().collect::<Vec<_>>(), [GRANT_LINE]);
    crate::port::Endpoint::close(&fence);
    relay.relay(&control, Some(r#"{"cleanup":"pending"}"#.into()));
    assert_eq!(controls.try_iter().collect::<Vec<_>>(), [REVOKE_LINE]);
    assert_eq!(crate::port::Endpoint::cleanup(&fence), crate::port::Cleanup::Pending);
    relay.relay(&control, Some(r#"{"cleanup":"complete"}"#.into()));
    assert_eq!(crate::port::Endpoint::cleanup(&fence), crate::port::Cleanup::Complete);
    drop(child.stdin.take());
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(dir);
}

/// A supervisor whose stop went unconfirmed stays observed after `launch` returned: a later child report is published as the
/// scope's updated report, and so is its exit (no authenticated answer: unconfirmed); its directory is then removed.
#[test]
fn an_unconfirmed_stop_is_observed_until_its_end_and_each_change_is_published() {
    use crate::port::Cleanup;
    let dir = fence_dir("unconfirmed");
    let token = token("unconfirmed");
    let scope = crate::port::Scope::open(1);
    let fence = Arc::new(WorkerFence::new(dir.clone(), token.clone()).unwrap());
    assert!(scope.fence(fence.clone()));
    let (mut child, process) = controlled_child();
    assert!(fence.adopt_and_grant(process).1);
    scope.revoke();
    assert!(scope.release_held(), "this side holds nothing; the worker's own holds are its own");
    let (published, reports) = std::sync::mpsc::channel();
    scope.on_report(move |report| {
        let _ = published.send(report.cleanup);
    });
    assert_eq!(scope.report().cleanup, Cleanup::Pending, "the supervisor is live and said nothing");
    let tail = Unconfirmed { dir: dir.clone(), token: token.clone(), ledger: None, worker: Identity { pid: child.id(), created: 0 }, id: 1, reported: None };
    let watcher = {
        let (fence, scope) = (fence.clone(), scope.clone());
        std::thread::spawn(move || watch_unconfirmed(&fence, &tail, || scope.notify()))
    };
    let (control, _controls) = std::sync::mpsc::channel();
    let mut relay = Relay { dir: &dir, token: &token, granted: true, revoked: true, reported: None };
    relay.relay(&control, Some(r#"{"cleanup":"complete"}"#.into()));
    assert_eq!(reports.recv().unwrap(), Cleanup::Complete, "the later child report is published");
    drop(child.stdin.take());
    let _ = child.wait();
    let last = reports.iter().find(|cleanup| *cleanup == Cleanup::Unconfirmed);
    assert_eq!(last, Some(Cleanup::Unconfirmed), "its exit, without an authenticated answer, is published as unconfirmed");
    watcher.join().unwrap();
    assert!(!dir.exists(), "its directory is removed once its end is settled");
    assert_eq!(scope.report().cleanup, Cleanup::Unconfirmed);
}

/// The fence's cache at a worker's end holds Complete only on positive evidence. A worker that answered and whose child
/// reported its cleanup complete, its directory removed as the launcher does, then Off: complete. One that exited without
/// that report, or whose answer was a worker failure: unconfirmed, also after its directory is gone.
#[test]
fn a_worker_end_is_complete_only_on_a_child_report_and_an_answer() {
    let ended = |name: &str, report: Option<&str>, answered: bool| {
        let dir = fence_dir(name);
        let token = token(name);
        let scope = crate::port::Scope::open(1);
        let fence = Arc::new(WorkerFence::new(dir.clone(), token.clone()).unwrap());
        assert!(scope.fence(fence.clone()));
        let (mut child, process) = controlled_child();
        assert!(fence.adopt_and_grant(process).1);
        if let Some(report) = report {
            let (control, _controls) = std::sync::mpsc::channel();
            let mut relay = Relay { dir: &dir, token: &token, granted: true, revoked: true, reported: None };
            relay.relay(&control, Some(report.into()));
        }
        drop(child.stdin.take());
        let _ = child.wait();
        fence.ended(answered);
        std::fs::remove_dir_all(&dir).unwrap();
        scope.revoke();
        assert!(scope.release_held());
        scope.report().cleanup
    };
    use crate::port::Cleanup;
    assert_eq!(ended("clean", Some(r#"{"cleanup":"complete"}"#), true), Cleanup::Complete);
    assert_eq!(ended("silent", None, true), Cleanup::Unconfirmed, "an exit without the child's report");
    assert_eq!(ended("failed", Some(r#"{"cleanup":"complete"}"#), false), Cleanup::Unconfirmed, "a worker failure");
    assert_eq!(ended("pending", Some(r#"{"cleanup":"pending"}"#), true), Cleanup::Unconfirmed, "ended while still pending");
}

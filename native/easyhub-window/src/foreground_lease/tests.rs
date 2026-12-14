use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::thread::sleep;
use std::time::Duration;

use super::owner::RECENT_LEASES;
use super::*;

const UNLOCK_TRUE: u32 = 0;
const UNLOCK_FALSE: u32 = 1;
const UNLOCK_FAILS: u32 = 2;

/// What the test tells the stand-in, and what the thread did with it.
#[derive(Default)]
struct Shared {
    locks: AtomicU32,
    unlocks: AtomicU32,
    unlock_calls: AtomicU32,
    lock_refused: AtomicU32,
    /// How long a lock call takes.
    lock_sleep_ms: AtomicU32,
    unlock_mode: AtomicU32,
    clock_fails: AtomicU32,
    lock_at: Mutex<f64>,
    unlock_at: Mutex<f64>,
}

struct Fake {
    shared: Arc<Shared>,
    start: Instant,
}

impl Fake {
    fn now_ms(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * 1000.0
    }
}

impl Native for Fake {
    fn now(&self) -> std::result::Result<f64, String> {
        if self.shared.clock_fails.load(SeqCst) == 1 {
            return Err("QueryPerformanceCounter failed".to_owned());
        }
        Ok(self.now_ms())
    }
    fn foreground_process_id(&self) -> std::result::Result<u32, String> {
        Ok(4242)
    }
    fn lock(&self) -> std::result::Result<Call, String> {
        if self.shared.lock_refused.load(SeqCst) == 1 {
            return Ok(Call { ok: false, error: 5 });
        }
        sleep(Duration::from_millis(u64::from(self.shared.lock_sleep_ms.load(SeqCst))));
        *self.shared.lock_at.lock().unwrap() = self.now_ms();
        self.shared.locks.fetch_add(1, SeqCst);
        Ok(Call { ok: true, error: 0 })
    }
    fn unlock(&self) -> std::result::Result<Call, String> {
        self.shared.unlock_calls.fetch_add(1, SeqCst);
        match self.shared.unlock_mode.load(SeqCst) {
            UNLOCK_FAILS => Err("LockSetForegroundWindow failed".to_owned()),
            UNLOCK_FALSE => Ok(Call { ok: false, error: 5 }),
            _ => {
                *self.shared.unlock_at.lock().unwrap() = self.now_ms();
                self.shared.unlocks.fetch_add(1, SeqCst);
                Ok(Call { ok: true, error: 0 })
            }
        }
    }
}

struct Rig {
    thread: LeaseThread,
    shared: Arc<Shared>,
    events: mpsc::Receiver<Released>,
    started: Instant,
}

fn rig() -> Rig {
    let shared = Arc::new(Shared::default());
    let (events_out, events) = mpsc::channel();
    let started = Instant::now();
    let fake = Fake { shared: shared.clone(), start: started };
    let thread = LeaseThread::start(fake, move |released| {
        let _ = events_out.send(released);
    })
    .unwrap();
    Rig { thread, shared, events, started }
}

impl Rig {
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    fn acquire(&self, instance: u32, action: u32, seq: u32, hold_ms: u32) -> Answer {
        self.acquire_by(instance, action, seq, hold_ms, self.now() + 250.0)
    }

    fn acquire_by(&self, instance: u32, action: u32, seq: u32, hold_ms: u32, answer_by: f64) -> Answer {
        self.thread.request(Request { instance, pid: 321, action, seq, hold_ms, answer_by }).unwrap()
    }

    fn release(&self, instance: u32, action: u32, seq: u32, lease: u32) {
        self.thread.end(End { instance, action, seq, lease }).unwrap();
    }

    fn event(&self) -> Released {
        self.events.recv_timeout(Duration::from_secs(5)).expect("no event")
    }
}

fn text(facts: &Facts, key: &str) -> String {
    match facts.get(key) {
        Some(Fact::Text(text)) => text.clone(),
        other => panic!("fact {key}: {other:?}"),
    }
}

fn number(facts: &Facts, key: &str) -> f64 {
    match facts.get(key) {
        Some(Fact::Num(value)) => *value,
        Some(Fact::Int(value)) => *value as f64,
        other => panic!("fact {key}: {other:?}"),
    }
}

#[test]
fn a_lease_ends_at_its_deadline_on_the_lease_thread() {
    let rig = rig();
    let answer = rig.acquire(1, 7, 1, 250);
    assert_eq!(answer.answer, "locked");
    assert!(answer.holding);
    assert_eq!(rig.shared.unlocks.load(SeqCst), 0);
    // Nothing but the thread's own timer ends it.
    let ended = rig.event();
    assert_eq!((ended.outcome, ended.reply, ended.lease), ("released", false, answer.lease));
    assert!(!ended.holding);
    let hold = answer.deadline_at - *rig.shared.lock_at.lock().unwrap();
    assert!((249.99..251.0).contains(&hold), "deadline {hold} ms after the lock");
    let late = *rig.shared.unlock_at.lock().unwrap() - answer.deadline_at;
    assert!((-0.01..50.0).contains(&late), "unlocked {late} ms after the deadline");
    let facts = ended.facts.unwrap();
    assert_eq!(text(&facts, "release"), "released");
    assert_eq!(text(&facts, "released_by"), "deadline");
    assert_eq!(number(&facts, "foreground_pid"), 4242.0);
    assert_eq!(number(&facts, "worker_pid"), 321.0);
    let held = number(&facts, "held_ms");
    assert!((250.0..300.0).contains(&held), "held {held}");
    assert!(facts.get("expired_at").is_some());
}

#[test]
fn a_lease_holds_at_most_a_second_whatever_was_asked() {
    let rig = rig();
    let answer = rig.acquire(1, 7, 1, 60_000);
    assert_eq!(answer.answer, "locked");
    let held = answer.deadline_at - *rig.shared.lock_at.lock().unwrap();
    assert!((999.9..1001.0).contains(&held), "{held}");
    rig.release(1, 7, 1, answer.lease);
    assert_eq!(rig.event().outcome, "released");
}

#[test]
fn a_release_names_its_own_lease_and_a_stale_one_leaves_a_newer_lease_alone() {
    let rig = rig();
    let first = rig.acquire(1, 7, 1, 100).lease;
    rig.release(1, 7, 1, first);
    let ended = rig.event();
    assert_eq!((ended.lease, ended.outcome, ended.reply), (first, "released", true));
    assert_eq!(text(&ended.facts.unwrap(), "released_by"), "worker");
    let second = rig.acquire(1, 7, 2, 1_000);
    assert_eq!(second.answer, "locked");
    // The first lease's release once more, and the newer request naming the old lease.
    rig.release(1, 7, 1, first);
    let again = rig.event();
    assert_eq!((again.lease, again.outcome, again.reply), (first, "released", true));
    rig.release(1, 7, 2, first);
    let stale = rig.event();
    assert_eq!((stale.lease, stale.outcome, stale.reply), (first, "none", true));
    assert!(stale.facts.is_none());
    assert_eq!(rig.shared.unlocks.load(SeqCst), 1, "the newer lease still holds the lock");
    assert!(stale.holding);
    // Another worker's or action's release does not end it either, and lease 0 names none.
    rig.release(2, 7, 2, 0);
    assert_eq!(rig.event().outcome, "none");
    rig.release(1, 8, 2, 0);
    assert_eq!(rig.event().outcome, "none");
    rig.release(1, 7, 2, 0);
    let ended = rig.event();
    assert_eq!((ended.lease, ended.outcome), (second.lease, "released"));
    assert_eq!(rig.shared.unlocks.load(SeqCst), 2);
}

#[test]
fn a_release_that_arrives_while_the_unlock_is_retried_is_answered_with_its_outcome() {
    let rig = rig();
    rig.shared.unlock_mode.store(UNLOCK_FALSE, SeqCst);
    let lease = rig.acquire(1, 7, 1, 1_000).lease;
    rig.release(1, 7, 1, lease);
    // The first unlock is not proven: the end is still being retried.
    rig.release(1, 7, 1, lease);
    let ended = rig.event();
    assert_eq!((ended.lease, ended.outcome, ended.reply), (lease, "unknown", true));
    assert_eq!(rig.shared.unlock_calls.load(SeqCst), 4);
}

#[test]
fn a_request_whose_worker_stopped_waiting_is_refused_before_any_lock_is_taken() {
    let rig = rig();
    let answer = rig.acquire_by(1, 7, 1, 100, rig.now() - 1.0);
    assert_eq!((answer.answer, answer.lease), ("expired", 0));
    assert_eq!(rig.shared.locks.load(SeqCst), 0);
    assert_eq!(text(&answer.facts, "answer"), "expired");
    assert!(!answer.holding);
}

#[test]
fn a_lock_taken_too_late_for_the_worker_is_ended_at_once_and_answered_expired() {
    let rig = rig();
    // The lock call outlasts the worker's wait.
    rig.shared.lock_sleep_ms.store(60, SeqCst);
    let answer = rig.acquire_by(1, 7, 1, 100, rig.now() + 20.0);
    assert_eq!((answer.answer, answer.lease, answer.deadline_at), ("expired", 1, 0.0));
    assert_eq!(text(&answer.facts, "answer"), "expired");
    assert_eq!(text(&answer.facts, "released_by"), "expired");
    assert_eq!(rig.shared.locks.load(SeqCst), 1);
    assert_eq!(rig.shared.unlocks.load(SeqCst), 1);
    assert!(!answer.holding);
    assert_eq!(rig.event().outcome, "released");
}

#[test]
fn a_lock_windows_refuses_is_refused_with_its_error() {
    let rig = rig();
    rig.shared.lock_refused.store(1, SeqCst);
    let answer = rig.acquire(1, 7, 1, 100);
    assert_eq!((answer.answer, answer.lease), ("refused", 0));
    assert_eq!(number(&answer.facts, "error"), 5.0);
    assert!(!answer.holding);
    // The request that was refused took nothing: its release says so.
    rig.release(1, 7, 1, 0);
    assert_eq!(rig.event().outcome, "none");
}

#[test]
fn a_second_request_is_busy_while_a_lease_holds_the_lock() {
    let rig = rig();
    let first = rig.acquire(1, 7, 1, 1_000);
    assert_eq!(first.answer, "locked");
    let second = rig.acquire(2, 8, 1, 1_000);
    assert_eq!((second.answer, second.lease), ("busy", 0));
    assert_eq!(rig.shared.locks.load(SeqCst), 1);
    rig.release(1, 7, 1, first.lease);
    assert_eq!(rig.event().outcome, "released");
}

#[test]
fn a_clock_that_fails_before_any_lock_is_unavailable_with_its_reason() {
    let rig = rig();
    rig.shared.clock_fails.store(1, SeqCst);
    let answer = rig.acquire(1, 7, 1, 100);
    assert_eq!((answer.answer, answer.lease), ("unavailable", 0));
    assert_eq!(text(&answer.facts, "reason"), "the lease clock failed");
    assert_eq!(rig.shared.locks.load(SeqCst), 0);
}

#[test]
fn an_unlock_that_is_not_proven_is_retried_never_reported_released_and_holds_off_new_leases() {
    let rig = rig();
    // A false unlock: Windows may have lifted the lock already, so it is unknown.
    rig.shared.unlock_mode.store(UNLOCK_FALSE, SeqCst);
    let unknown = rig.acquire(1, 7, 1, 1_000).lease;
    rig.release(1, 7, 1, unknown);
    // Asked while the unlock is still being retried.
    let held_off = rig.acquire(2, 8, 1, 1_000);
    assert_eq!((held_off.answer, held_off.lease), ("quarantined", 0));
    assert!(held_off.holding);
    let ended = rig.event();
    assert_eq!((ended.lease, ended.outcome, ended.reply), (unknown, "unknown", true));
    assert_eq!(rig.shared.unlock_calls.load(SeqCst), 4, "the unlock was tried again");
    let facts = ended.facts.unwrap();
    assert_eq!((text(&facts, "release"), number(&facts, "unlock_attempts")), ("unknown".to_owned(), 4.0));
    assert_eq!(facts.get("unlock_errors"), Some(&Fact::List(vec![Fact::Int(5), Fact::Int(5), Fact::Int(5), Fact::Int(5)])));
    // Once those retries settle, a lock Windows grants may begin a new lease.
    rig.shared.unlock_mode.store(UNLOCK_TRUE, SeqCst);
    let next = rig.acquire(2, 8, 2, 1_000);
    assert_eq!(next.answer, "locked");
    rig.release(2, 8, 2, next.lease);
    assert_eq!(rig.event().outcome, "released");
}

#[test]
fn unlock_calls_that_fail_outright_are_failed_and_no_lease_starts_until_one_answers() {
    let rig = rig();
    rig.shared.unlock_mode.store(UNLOCK_FAILS, SeqCst);
    let failing = rig.acquire(1, 7, 3, 1_000).lease;
    rig.release(1, 7, 3, failing);
    let ended = rig.event();
    assert_eq!((ended.lease, ended.outcome, ended.reply), (failing, "failed", true));
    assert!(ended.holding);
    assert_eq!(ended.facts.unwrap().get("unlock_errors").cloned(), Some(Fact::List(vec![Fact::from("LockSetForegroundWindow failed"); 4])));
    let held_off = rig.acquire(2, 8, 4, 1_000);
    assert_eq!(held_off.answer, "quarantined");
    rig.shared.unlock_mode.store(UNLOCK_TRUE, SeqCst);
    // The retry a second after the failure answers: the lease is then resolved.
    let resolved = rig.event();
    assert_eq!((resolved.lease, resolved.outcome, resolved.reply), (failing, "failed", false));
    assert!(!resolved.holding);
    assert_eq!(text(&resolved.facts.unwrap(), "resolved"), "released");
    // A release asked after that gets the end's own account.
    rig.release(1, 7, 3, failing);
    assert_eq!(rig.event().outcome, "failed");
    let next = rig.acquire(2, 8, 5, 1_000);
    assert_eq!(next.answer, "locked");
    assert!(rig.events.try_recv().is_err(), "no other event");
}

#[test]
fn a_clock_that_fails_at_the_deadline_still_ends_the_lease_and_the_thread_lives_on() {
    let rig = rig();
    assert_eq!(rig.acquire(1, 7, 1, 100).answer, "locked");
    // From here every clock read fails, and the unlock is unproven.
    rig.shared.clock_fails.store(1, SeqCst);
    rig.shared.unlock_mode.store(UNLOCK_FALSE, SeqCst);
    let ended = rig.event();
    assert_eq!(ended.outcome, "unknown");
    let facts = ended.facts.unwrap();
    assert_eq!((text(&facts, "released_by"), number(&facts, "unlock_attempts")), ("deadline".to_owned(), 4.0));
    assert!(text(&facts, "clock_error").contains("QueryPerformanceCounter failed"));
    // With the clock back the thread answers the next request.
    rig.shared.clock_fails.store(0, SeqCst);
    rig.shared.unlock_mode.store(UNLOCK_TRUE, SeqCst);
    assert_eq!(rig.acquire(2, 8, 1, 100).answer, "locked");
}

#[test]
fn a_worker_that_is_gone_ends_its_lease_and_is_forgotten() {
    let rig = rig();
    let lease = rig.acquire(1, 7, 1, 1_000).lease;
    let other = rig.acquire(2, 7, 1, 1_000);
    assert_eq!(other.answer, "busy");
    // A gone worker that holds nothing changes nothing.
    rig.thread.gone(2).unwrap();
    rig.thread.gone(1).unwrap();
    let ended = rig.event();
    assert_eq!((ended.lease, ended.outcome, ended.reply), (lease, "released", false));
    assert_eq!(text(&ended.facts.unwrap(), "released_by"), "worker_gone");
    // Its ended lease is forgotten: a late release names nothing.
    rig.release(1, 7, 1, lease);
    assert_eq!(rig.event().outcome, "none");
}

#[test]
fn only_the_latest_ended_leases_are_remembered() {
    let rig = rig();
    for seq in 1..=(RECENT_LEASES as u32 + 1) {
        let lease = rig.acquire(1, 7, seq, 1_000).lease;
        rig.release(1, 7, seq, lease);
        assert_eq!(rig.event().outcome, "released");
    }
    rig.release(1, 7, 1, 0);
    assert_eq!(rig.event().outcome, "none");
    rig.release(1, 7, 2, 0);
    assert_eq!(rig.event().outcome, "released");
}

#[test]
fn dispose_reports_how_the_thread_ended_the_lock() {
    let none = rig();
    assert_eq!(none.thread.dispose(), "none");

    let failing = rig();
    assert_eq!(failing.acquire(1, 7, 1, 1_000).answer, "locked");
    failing.shared.unlock_mode.store(UNLOCK_FAILS, SeqCst);
    let shared = failing.shared.clone();
    assert_eq!(failing.thread.dispose(), "failed");
    assert_eq!(shared.unlock_calls.load(SeqCst), 4);

    let unproven = rig();
    unproven.shared.unlock_mode.store(UNLOCK_FALSE, SeqCst);
    assert_eq!(unproven.acquire(1, 7, 1, 1_000).answer, "locked");
    assert_eq!(unproven.thread.dispose(), "unknown");

    let clean = rig();
    assert_eq!(clean.acquire(1, 7, 1, 1_000).answer, "locked");
    let shared = clean.shared.clone();
    assert_eq!(clean.thread.dispose(), "released");
    assert_eq!(shared.unlocks.load(SeqCst), 1);
}

#[test]
fn a_thread_whose_handle_is_dropped_unlocks_on_its_way_out() {
    let rig = rig();
    assert_eq!(rig.acquire(1, 7, 1, 1_000).answer, "locked");
    let Rig { thread, shared, .. } = rig;
    drop(thread);
    let until = Instant::now() + Duration::from_secs(5);
    while shared.unlocks.load(SeqCst) == 0 && Instant::now() < until {
        sleep(Duration::from_millis(5));
    }
    assert_eq!(shared.unlocks.load(SeqCst), 1);
}

#[test]
fn facts_are_json_with_their_text_escaped() {
    let mut facts = Facts::default();
    facts.set("answer", "locked");
    facts.set("lease", 3u32);
    facts.set("held_ms", 250.5);
    facts.set("reason", "a \"quoted\"\nreason\\");
    facts.push("unlock_errors", Fact::Int(0));
    facts.push("unlock_errors", Fact::from("failed"));
    facts.set_time("expired_at", None);
    assert_eq!(
        facts.to_json(),
        "{\"answer\":\"locked\",\"lease\":3,\"held_ms\":250.5,\"reason\":\"a \\\"quoted\\\"\\nreason\\\\\",\"unlock_errors\":[0,\"failed\"]}"
    );
    let released = Released { holding: false, instance: 1, action: 7, seq: 2, lease: 0, outcome: "none", reply: true, facts: None };
    assert_eq!(released.to_json(), "{\"holding\":false,\"instance\":1,\"action\":7,\"seq\":2,\"lease\":0,\"outcome\":\"none\",\"reply\":true,\"facts\":null}");
}

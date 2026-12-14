//! Lease state machine owned exclusively by the dedicated lease thread.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::facts::{Fact, Facts, json_text, round};
use super::native::Native;

/// No lease holds every other app's foreground changes for longer.
const MAX_HOLD_MS: f64 = 1000.0;
/// Delays before each further attempt of one unlock that did not succeed.
const UNLOCK_RETRY_MS: [u64; 3] = [10, 20, 40];
/// While unlock calls keep failing outright, one more is tried this often.
const FAILED_RETRY_MS: u64 = 1000;
/// Ended leases kept to answer a release that arrives after the end.
pub(super) const RECENT_LEASES: usize = 64;

/// An acquire request of one worker: its own number, process, action and
/// sequence; how long it asks the lock held; and the instant (on the
/// performance counter) after which it no longer waits for the answer.
#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub instance: u32,
    pub pid: u32,
    pub action: u32,
    pub seq: u32,
    pub hold_ms: u32,
    pub answer_by: f64,
}

/// A release request. `lease` 0 names no lease: the request alone says which.
#[derive(Clone, Copy, Debug)]
pub struct End {
    pub instance: u32,
    pub action: u32,
    pub seq: u32,
    pub lease: u32,
}

/// The answer to an acquire request. `answer` is one of unavailable, busy,
/// expired, refused, locked, quarantined. `holding`: the thread may still hold
/// the lock (a lease, or an unlock it has not proven) after the answer.
#[derive(Clone, Debug)]
pub struct Answer {
    pub holding: bool,
    pub lease: u32,
    pub answer: &'static str,
    pub deadline_at: f64,
    pub facts: Facts,
}

/// The end of a lease. `outcome` is released, unknown or failed, or none for a
/// release that names nothing this thread took. `reply`: a worker asked for
/// the release and is waiting for it.
#[derive(Clone, Debug)]
pub struct Released {
    pub holding: bool,
    pub instance: u32,
    pub action: u32,
    pub seq: u32,
    pub lease: u32,
    pub outcome: &'static str,
    pub reply: bool,
    pub facts: Option<Facts>,
}

impl Released {
    pub fn to_json(&self) -> String {
        let mut outcome = String::new();
        json_text(self.outcome, &mut outcome);
        format!(
            "{{\"holding\":{},\"instance\":{},\"action\":{},\"seq\":{},\"lease\":{},\"outcome\":{},\"reply\":{},\"facts\":{}}}",
            self.holding,
            self.instance,
            self.action,
            self.seq,
            self.lease,
            outcome,
            self.reply,
            self.facts.as_ref().map_or_else(|| "null".to_owned(), Facts::to_json),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unlock {
    Released,
    Unknown,
    Failed,
}

impl Unlock {
    fn as_str(self) -> &'static str {
        match self {
            Unlock::Released => "released",
            Unlock::Unknown => "unknown",
            Unlock::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Retry {
    at: Instant,
    /// The number of the attempt this retry makes (an ending lease's unlock).
    retries: usize,
}

#[derive(Clone, Debug)]
struct Held {
    id: u32,
    instance: u32,
    action: u32,
    seq: u32,
    acquired_at: f64,
    deadline_at: f64,
    facts: Facts,
    /// When the deadline is due on this thread's own timer.
    timer: Option<Instant>,
    retry: Option<Retry>,
    reply_wanted: bool,
    release: Option<Unlock>,
    unlock_attempts: i64,
}

impl Held {
    fn owned_by(&self, end: &End) -> bool {
        self.instance == end.instance && self.action == end.action && self.seq == end.seq && (end.lease == 0 || end.lease == self.id)
    }
}

/// The clock, which no step that holds or ends a lock may die of: a call that
/// fails gives nothing, recorded on the lease's facts when there is one, and a
/// deadline read that way counts as reached, so a failing clock ends a lease
/// rather than keeping it.
fn clock(native: &dyn Native, facts: Option<&mut Facts>) -> Option<f64> {
    match native.now() {
        Ok(value) => Some(value),
        Err(error) => {
            if let Some(facts) = facts {
                facts.set("clock_error", error);
            }
            None
        }
    }
}

pub(super) struct Owner<N: Native> {
    native: N,
    emit: Box<dyn Fn(Released) + Send>,
    generation: u32,
    /// The lease holding the lock.
    lease: Option<Held>,
    /// A lease whose unlock is still being tried; no new lease starts meanwhile.
    ending: Option<Held>,
    /// A lease whose unlock calls all failed outright; retried until one answers.
    failed: Option<Held>,
    recent: VecDeque<((u32, u32, u32), Held)>,
}

impl<N: Native> Owner<N> {
    pub(super) fn new(native: N, emit: Box<dyn Fn(Released) + Send>) -> Self {
        Self { native, emit, generation: 0, lease: None, ending: None, failed: None, recent: VecDeque::new() }
    }

    /// Whether this thread may still hold the lock: a lease, or an unlock not proven.
    fn holding(&self) -> bool {
        self.lease.is_some() || self.ending.is_some() || self.failed.is_some()
    }

    fn facts_of(&self, id: u32) -> Option<Facts> {
        [&self.lease, &self.ending, &self.failed]
            .into_iter()
            .flatten()
            .chain(self.recent.iter().map(|(_, held)| held))
            .find(|held| held.id == id)
            .map(|held| held.facts.clone())
    }

    pub(super) fn acquire(&mut self, request: &Request) -> Answer {
        let mut facts = Facts::default();
        facts.set("lease", 0u32);
        facts.set("host_pid", std::process::id());
        facts.set("worker_pid", request.pid);
        let mut answer = "unavailable";
        let mut lease = 0;
        let mut deadline_at = 0.0;
        match clock(&self.native, None) {
            None => facts.set("reason", "the lease clock failed"),
            Some(received_at) => {
                facts.set("received_at", round(received_at));
                facts.set("answer_by", round(request.answer_by));
                if self.ending.is_some() || self.failed.is_some() {
                    answer = "quarantined";
                } else if self.lease.is_some() {
                    answer = "busy";
                } else if received_at >= request.answer_by {
                    // The worker stopped waiting: a lock taken now would protect nothing.
                    answer = "expired";
                } else {
                    let taken = self.native.foreground_process_id().map(|pid| facts.set("foreground_pid", pid)).and_then(|()| self.native.lock());
                    match taken {
                        Err(reason) => facts.set("reason", reason),
                        Ok(call) if !call.ok => {
                            answer = "refused";
                            facts.set("error", call.error);
                        }
                        Ok(_) => {
                            self.generation += 1;
                            lease = self.generation;
                            facts.set("lease", lease);
                            (answer, deadline_at) = self.hold(request, lease, received_at, facts.clone());
                        }
                    }
                }
            }
        }
        // A taken lease keeps the facts of its own, which its end may have added to.
        let facts = match lease {
            0 => {
                facts.set("answer", answer);
                facts
            }
            id => self.facts_of(id).unwrap_or(facts),
        };
        Answer { holding: self.holding(), lease, answer, deadline_at, facts }
    }

    /// A lock was taken: the lease begins, and ends at once when it was taken
    /// too late for the worker or with no clock to bound it. Immutable from
    /// here: no later request extends it.
    fn hold(&mut self, request: &Request, id: u32, received_at: f64, facts: Facts) -> (&'static str, f64) {
        let mut held = Held {
            id,
            instance: request.instance,
            action: request.action,
            seq: request.seq,
            acquired_at: received_at,
            deadline_at: received_at,
            facts,
            timer: None,
            retry: None,
            reply_wanted: false,
            release: None,
            unlock_attempts: 0,
        };
        let acquired = clock(&self.native, Some(&mut held.facts));
        if let Some(acquired) = acquired {
            held.acquired_at = acquired;
        }
        held.deadline_at = held.acquired_at + MAX_HOLD_MS.min(f64::from(request.hold_ms));
        held.facts.set("acquired_at", round(held.acquired_at));
        held.facts.set("deadline_at", round(held.deadline_at));
        match acquired {
            Some(acquired) if acquired < request.answer_by => {
                held.facts.set("answer", "locked");
                let deadline_at = held.deadline_at;
                self.schedule(&mut held);
                self.lease = Some(held);
                ("locked", deadline_at)
            }
            _ => {
                held.facts.set("answer", "expired");
                self.end(held, "expired");
                ("expired", 0.0)
            }
        }
    }

    /// A timer may fire a little early or late; one that fires early waits out the rest.
    fn schedule(&self, held: &mut Held) {
        let delay = match clock(&self.native, Some(&mut held.facts)) {
            None => 0,
            Some(now) => (held.deadline_at - now).ceil().max(0.0) as u64,
        };
        held.timer = Some(Instant::now() + Duration::from_millis(delay));
    }

    fn deadline_due(&mut self) {
        let Some(mut held) = self.lease.take() else { return };
        held.timer = None;
        let now = clock(&self.native, Some(&mut held.facts));
        if now.is_some_and(|now| now < held.deadline_at) {
            self.schedule(&mut held);
            self.lease = Some(held);
            return;
        }
        held.facts.set_time("expired_at", now);
        self.end(held, "deadline");
    }

    fn end(&mut self, mut held: Held, by: &'static str) {
        held.timer = None;
        held.facts.set("released_by", by);
        let requested_at = clock(&self.native, Some(&mut held.facts));
        held.facts.set_time("unlock_requested_at", requested_at);
        held.facts.set("unlock_attempts", 0i64);
        self.ending = Some(held);
        self.attempt(0);
    }

    fn unlock_once(&self, held: &mut Held) -> Unlock {
        held.unlock_attempts += 1;
        held.facts.set("unlock_attempts", held.unlock_attempts);
        match self.native.unlock() {
            Ok(call) => {
                held.facts.push("unlock_errors", Fact::from(if call.ok { 0 } else { call.error }));
                if call.ok { Unlock::Released } else { Unlock::Unknown }
            }
            Err(error) => {
                held.facts.push("unlock_errors", Fact::from(error));
                Unlock::Failed
            }
        }
    }

    /// A false unlock says this process no longer holds the lock, which may be
    /// Windows having lifted it: that is no proof the lease ended here, so it is
    /// reported as unknown, never as released. A call that cannot be made is failed.
    fn attempt(&mut self, retries: usize) {
        let Some(mut held) = self.ending.take() else { return };
        held.retry = None;
        let outcome = self.unlock_once(&mut held);
        if outcome != Unlock::Released && retries < UNLOCK_RETRY_MS.len() {
            held.retry = Some(Retry { at: Instant::now() + Duration::from_millis(UNLOCK_RETRY_MS[retries]), retries: retries + 1 });
            self.ending = Some(held);
            return;
        }
        self.finish(held, outcome);
    }

    fn finish(&mut self, mut held: Held, outcome: Unlock) {
        let ended_at = clock(&self.native, Some(&mut held.facts));
        held.release = Some(outcome);
        held.facts.set("release", outcome.as_str());
        held.facts.set_time("ended_at", ended_at);
        if let Some(ended_at) = ended_at {
            held.facts.set("held_ms", round(ended_at - held.acquired_at));
            held.facts.set("late_ms", round(ended_at - held.deadline_at));
        }
        held.retry = None;
        // A new lease can only begin with a lock Windows grants while no lock is
        // held, so after an unknown end it may; after failed calls it waits for an
        // unlock call that answers at all.
        if outcome == Unlock::Failed {
            let mut again = held.clone();
            again.retry = Some(Retry { at: Instant::now() + Duration::from_millis(FAILED_RETRY_MS), retries: 0 });
            self.failed = Some(again);
        }
        self.remember(held.clone());
        let released = self.released(&held, outcome.as_str(), held.reply_wanted);
        (self.emit)(released);
    }

    fn remember(&mut self, held: Held) {
        let key = (held.instance, held.action, held.seq);
        self.recent.retain(|(known, _)| *known != key);
        self.recent.push_back((key, held));
        if self.recent.len() > RECENT_LEASES {
            self.recent.pop_front();
        }
    }

    fn released(&self, held: &Held, outcome: &'static str, reply: bool) -> Released {
        Released {
            holding: self.holding(),
            instance: held.instance,
            action: held.action,
            seq: held.seq,
            lease: held.id,
            outcome,
            reply,
            facts: Some(held.facts.clone()),
        }
    }

    fn retry_failed(&mut self) {
        let Some(mut held) = self.failed.take() else { return };
        held.retry = None;
        let outcome = self.unlock_once(&mut held);
        if outcome == Unlock::Failed {
            held.retry = Some(Retry { at: Instant::now() + Duration::from_millis(FAILED_RETRY_MS), retries: 0 });
            self.failed = Some(held);
            return;
        }
        let resolved_at = clock(&self.native, Some(&mut held.facts));
        held.facts.set("resolved", outcome.as_str());
        held.facts.set_time("resolved_at", resolved_at);
        // The ended lease the worker may still ask about carries the same account.
        if let Some((_, recent)) = self.recent.iter_mut().find(|(_, recent)| recent.id == held.id) {
            recent.facts = held.facts.clone();
        }
        let released = self.released(&held, held.release.map_or("none", Unlock::as_str), false);
        (self.emit)(released);
    }

    /// Only the request that took a lease ends it: the same worker, action and
    /// sequence, and the lease itself when the worker knows it. An older
    /// request's release gets its own lease's outcome and leaves a newer lease alone.
    pub(super) fn release(&mut self, end: &End) {
        if self.lease.as_ref().is_some_and(|held| held.owned_by(end)) {
            if let Some(mut held) = self.lease.take() {
                held.reply_wanted = true;
                let requested_at = clock(&self.native, Some(&mut held.facts));
                held.facts.set_time("release_requested_at", requested_at);
                self.end(held, "worker");
            }
            return;
        }
        if let Some(held) = self.ending.as_mut().filter(|held| held.owned_by(end)) {
            held.reply_wanted = true;
            return;
        }
        let key = (end.instance, end.action, end.seq);
        let ended = self.recent.iter().find(|(known, held)| *known == key && held.owned_by(end));
        if let Some((_, held)) = ended {
            let released = self.released(held, held.release.map_or("none", Unlock::as_str), true);
            (self.emit)(released);
            return;
        }
        // Nothing this request took holds the lock: it was refused or never answered.
        (self.emit)(Released {
            holding: self.holding(),
            instance: end.instance,
            action: end.action,
            seq: end.seq,
            lease: end.lease,
            outcome: "none",
            reply: true,
            facts: None,
        });
    }

    pub(super) fn gone(&mut self, instance: u32) {
        if self.lease.as_ref().is_some_and(|held| held.instance == instance) {
            if let Some(held) = self.lease.take() {
                self.end(held, "worker_gone");
            }
        }
        self.recent.retain(|(_, held)| held.instance != instance);
    }

    /// The app is going away: one bounded round of unlock calls, then the true
    /// end state, which the caller unlocks itself unless this says released or none.
    pub(super) fn dispose(&mut self) -> &'static str {
        let held = self.lease.take().or(self.ending.take()).or(self.failed.take());
        let Some(mut held) = held else { return "none" };
        let mut outcome = Unlock::Failed;
        for _ in 0..=UNLOCK_RETRY_MS.len() {
            outcome = self.unlock_once(&mut held);
            if outcome == Unlock::Released {
                break;
            }
        }
        outcome.as_str()
    }

    /// The earliest timer of a lease: its deadline, or the retry of an unlock.
    pub(super) fn next_timer(&self) -> Option<Instant> {
        let deadline = self.lease.as_ref().and_then(|held| held.timer);
        let retry = |held: &Option<Held>| held.as_ref().and_then(|held| held.retry).map(|retry| retry.at);
        [deadline, retry(&self.ending), retry(&self.failed)].into_iter().flatten().min()
    }

    pub(super) fn timers_due(&mut self) {
        let now = Instant::now();
        if self.lease.as_ref().and_then(|held| held.timer).is_some_and(|at| at <= now) {
            self.deadline_due();
        }
        if let Some(retry) = self.ending.as_ref().and_then(|held| held.retry).filter(|retry| retry.at <= now) {
            self.attempt(retry.retries);
        }
        if self.failed.as_ref().and_then(|held| held.retry).is_some_and(|retry| retry.at <= now) {
            self.retry_failed();
        }
    }
}

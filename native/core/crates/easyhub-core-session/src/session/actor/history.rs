//! History, fork, init and settings-follow actor messages.

use super::*;

/// A header change computed on the actor over a copy of the header as projected, awaiting its outside reads there.
pub type AwaitingHeaderUpdate =
    Box<dyn FnOnce(easyhub_store::schema::record::Header) -> futures::future::BoxFuture<'static, easyhub_store::schema::record::HeaderChange> + Send>;

/// What waits on a scheduled compaction: the requests asked meanwhile, in arrival order, and
/// whether the settled turn's Goal continues.
pub(in crate::session) struct AfterCompaction {
    pub(super) waiting: Vec<Waiting>,
    pub(super) goal_active: bool,
}

/// One thing the scheduled compaction holds: a request, or an admitted retry turn (Node's
/// `retryFailedTurn` enqueues it and its `runtime.ask` waits on the gate like any ask).
pub(in crate::session) enum Waiting {
    Request(Box<CoreRequest>, Waiter),
    /// The idle plan of a person's clear ([`Inbox::ForkPlan`]).
    Plan(oneshot::Sender<Result<ForkSource, CoreError>>),
    Retry(Box<super::super::quota_lane::RetryTurn>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoryRevision {
    pub(super) log_id: String,
    pub(super) end: u64,
    pub(super) revision: u64,
}

pub(crate) struct ForkSource {
    pub revision: HistoryRevision,
    pub header: Header,
    pub active_input: Option<easyhub_core_api::ids::ItemId>,
    /// The gate held this plan and holds the thread's turns for its clear ([`Waiting::Plan`]) until this is dropped.
    pub _hold: Option<ClearHold>,
}

/// A clear the gate released is under way: dropped when it ended, however it ended, an answer nobody read included.
pub(crate) struct ClearHold(pub(super) mpsc::UnboundedSender<JobDone>);

impl Drop for ClearHold {
    fn drop(&mut self) {
        let _ = self.0.send(JobDone::ClearSettled);
    }
}

pub(crate) struct RewindPreview {
    pub revision: HistoryRevision,
    pub item: easyhub_core_api::ids::ItemId,
    pub text: String,
}

pub(in crate::session) fn history_conflict() -> CoreError {
    CoreError::PreconditionFailed {
        precondition: easyhub_core_api::error::Precondition::Revision {
            expected: "unchanged history".into(),
            actual: "history changed or has pending writes".into(),
        },
    }
}

/// The task that waits on a checkout's HEAD watch: ended (and the follow left) when dropped.
pub(super) struct HeadTask(pub(super) tokio::task::JoinHandle<()>);

impl Drop for HeadTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What `shouldRunGoalContinuation` read for a Goal entry.
pub(crate) enum GoalCheck {
    /// A closeout: the runtime's Goal now (`refreshGoalState`).
    Status(Option<Goal>),
    /// A continuation: the runtime's decision now (`continuationDecision`).
    Decision(easyhub_core_goal::goal::Continuation),
}

/// A turn whose input row's facts are being read (`start_run_with`).
/// A turn start waiting for the failed turn's provenance (`failedTurnProvenance`, `ask-session.mjs:199`).
pub(crate) struct RetryWait {
    pub(super) input: TurnInput,
    pub(super) body: Value,
    pub(super) op_ref: Option<OpRef>,
    pub(super) reply: Option<Effect>,
    pub(super) prompt: Option<String>,
    pub(super) wake: bool,
    pub(super) provenance: Option<Value>,
    pub(super) prior: Option<super::super::quota_lane::Prior>,
    pub(super) work: WorkRef,
}

pub(crate) struct InitCreate {
    pub session: Record,
    pub tx: Option<Waiter>,
    pub value: Value,
    /// What the tool seed opened; kept once the `session` record is durable, abandoned if it fails.
    pub seed: Option<super::super::seams::SeededThread>,
    /// The settings counter followed from when the creation began (`CreateSpec::settings`).
    pub settings: Option<SettingsFollow>,
    /// A heir Node creates in memory whatever its save does (`inheritSession`): answered and held on a failed barrier.
    pub kept: bool,
}

/// What the actor does first.
pub(crate) enum Init {
    /// A new thread: its `session` record, answered with `value` once durable.
    Create(Box<InitCreate>),
    /// An opened log: interrupted runs and their approvals are recovered (P §5.2, §8.2); the
    /// ops its scope fenced are refused from the start (P §9.4).
    /// `ready` is told once the recovery is saved (or failed): the opener returns the thread only then.
    Open { fenced: Vec<String>, ready: oneshot::Sender<()> },
}

/// A thread's follow of the settings counter (`SettingsChanges`): the count already behind the thread when it began is not its
/// own (a Node session's router counts the announcements delivered after it exists).
pub(crate) struct SettingsFollow {
    pub(super) changes: watch::Receiver<u64>,
    pub(super) seen: u64,
    pub(super) shown: super::super::turn_ops::ShownSender,
}

impl SettingsFollow {
    /// Follows `changes` from now: what the counter holds is behind the thread.
    pub(crate) fn begin(feed: super::super::turn_ops::SettingsFeed) -> Self {
        let super::super::turn_ops::SettingsFeed { mut changes, shown } = feed;
        let seen = *changes.borrow_and_update();
        shown.send_replace(seen);
        Self { changes, seen, shown }
    }

    /// Reports the announcements read so far as shown: the thread's state that counts them is published.
    pub(super) fn shown(&self) {
        self.shown.send_if_modified(|shown| std::mem::replace(shown, self.seen) != self.seen);
    }

    /// The announcements since the last one read, however many the counter moved while the thread was busy; None once the configuration is gone.
    pub(super) async fn announced(&mut self) -> Option<u64> {
        self.changes.changed().await.ok()?;
        let count = *self.changes.borrow_and_update();
        let announced = count - self.seen;
        self.seen = count;
        Some(announced)
    }
}

/// The announcements the thread's counter holds beyond what it has read; never ready for a thread without one (or once the configuration is gone).
pub(super) async fn settings_changed(follow: &mut Option<SettingsFollow>) -> Option<u64> {
    match follow {
        Some(follow) => follow.announced().await,
        None => std::future::pending().await,
    }
}

/// The header change `normalizeStaleCompactingStage` makes: a `compaction` whose `lastStage` is `compacting`, or
/// whose `inProgress` is `true`, with `lastStage: 'interrupted'`, `inProgress: false` and `lastCheckedAt: now`;
/// `None` for any other header.
pub(crate) fn stale_compacting_change(header: &easyhub_store::schema::record::Header, now: i64) -> Option<HeaderChange> {
    let compaction = header.get("compaction")?.as_object()?;
    if compaction.get("lastStage").and_then(Value::as_str) != Some("compacting") && compaction.get("inProgress") != Some(&Value::Bool(true)) {
        return None;
    }
    let mut next = compaction.clone();
    next.insert("lastStage".into(), json!("interrupted"));
    next.insert("inProgress".into(), json!(false));
    next.insert("lastCheckedAt".into(), json!(now));
    let mut set = serde_json::Map::new();
    set.insert("compaction".into(), Value::Object(next));
    Some(HeaderChange { set, ..Default::default() })
}

use super::common::*;
use super::*;

/// Node's `searchIoAdmission` (`tool-workload-gates.mjs`, `search-admission.mjs`): broad searches (a `--files` walk, a fuzzy
/// find, a bulk grep) take turns in the process, and the others wait behind them, session by session
/// (`createOwnerFairGate`: a free turn goes round the sessions that wait, not to the oldest waiter). Node holds one turn,
/// its one search server on a single-threaded host; the core's many sessions run [`broad_search_limit`] at once, and no
/// session is handed the last free turn while another session waits.
static BROAD_SEARCH: std::sync::LazyLock<easyhub_rt::OwnerGate> = std::sync::LazyLock::new(|| easyhub_rt::OwnerGate::with_limit(broad_search_limit()));

/// The broad searches that run at once: the cores the OS reports, at least 2 (as the content search's
/// `SchedulerConfig::from_env` derives its `total`, the places the searches run in); `EASYHUB_BROAD_SEARCH_MAX_INFLIGHT`
/// above 0 replaces it, within 1..=16. 1 is Node's one at a time.
fn broad_search_limit() -> usize {
    let available = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::env::var("EASYHUB_BROAD_SEARCH_MAX_INFLIGHT")
        .ok()
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .map_or_else(|| available.max(2), |n| n.clamp(1, 16))
}

/// The process's broad-search gate, for tests that hold its turns or set its limit.
#[cfg(test)]
pub(in crate::fs) fn broad_search_gate() -> &'static easyhub_rt::OwnerGate {
    &BROAD_SEARCH
}

/// What a tool call's broad searches waited for admission and ran, summed over the call ([`with_broad_times`]).
#[derive(Default)]
struct BroadTimes {
    /// The call's id, tool and session, from its first broad search.
    call: Option<(String, String, String)>,
    searches: u64,
    wait_ms: u64,
    run_ms: u64,
}

tokio::task_local! {
    static BROAD_TIMES: std::cell::RefCell<BroadTimes>;
}

/// A tool call that may run broad searches: its answer's local-search telemetry (`meta.localSearchTelemetry`, the trace
/// row's `local_search`) gets `broad_searches`, `broad_wait_ms` (the time they waited for their turns, a refused one's
/// whole wait included) and `broad_run_ms` (the time they ran once admitted), so a slow call tells waiting from running.
/// Node has no such keys; they are the core's own, beside Node's `broad_admissions`/`broad_admission_wait_ms`.
///
/// Every outcome, a refusal or a cancel included, is also told to the process trace (target `broad_search`, with the
/// call's id, tool and session), since a failed call's trace row carries no telemetry of its tool.
pub(in crate::fs) async fn with_broad_times(call: impl Future<Output = ToolOutcome>) -> ToolOutcome {
    let (times, outcome) = BROAD_TIMES
        .scope(std::cell::RefCell::new(BroadTimes::default()), async {
            let outcome = call.await;
            (BROAD_TIMES.with(|times| times.take()), outcome)
        })
        .await;
    if times.searches == 0 {
        return outcome;
    }
    let (call, tool, session) = times.call.as_ref().map_or(("", "", ""), |(call, tool, session)| (call.as_str(), tool.as_str(), session.as_str()));
    let result = match &outcome {
        Ok(_) => "ok",
        Err(e) if matches!(e.code, ToolErrorCode::Cancelled) => "cancelled",
        Err(_) => "failed",
    };
    tracing::info!(
        target: "broad_search",
        call_id = call,
        tool,
        session,
        result,
        searches = times.searches,
        wait_ms = times.wait_ms,
        run_ms = times.run_ms,
        "broad search admission wait and run"
    );
    let mut output = outcome?;
    let meta = output.meta.get_or_insert_with(|| JsonValue::Object(serde_json::Map::new()));
    if let Some(meta) = meta.as_object_mut() {
        let telemetry = meta.entry(LOCAL_SEARCH_META).or_insert_with(|| JsonValue::Object(serde_json::Map::new()));
        if let Some(telemetry) = telemetry.as_object_mut() {
            telemetry.insert("broad_searches".to_owned(), times.searches.into());
            telemetry.insert("broad_wait_ms".to_owned(), times.wait_ms.into());
            telemetry.insert("broad_run_ms".to_owned(), times.run_ms.into());
        }
    }
    Ok(output)
}

/// Adds one broad search of `ctx`'s call, its wait and run, to the call's [`BroadTimes`]; outside [`with_broad_times`]
/// there is none to add to.
fn record_broad_times(ctx: &ToolContext, wait_ms: u64, run_ms: u64) {
    let _ = BROAD_TIMES.try_with(|times| {
        let mut sum = times.borrow_mut();
        sum.call.get_or_insert_with(|| (ctx.call_id.as_str().to_owned(), ctx.tool.clone(), ctx.thread_id.as_str().to_owned()));
        sum.searches += 1;
        sum.wait_ms = sum.wait_ms.saturating_add(wait_ms);
        sum.run_ms = sum.run_ms.saturating_add(run_ms);
    });
}

/// A tree listing's walk (`list` with `mode: "tree"`), as `work` given its budget: a broad search, admitted and bounded
/// as a deep list's inventory is ([`broad_listing`]).
pub(in crate::fs) async fn broad_tree<T, W: Future<Output = Result<T, ToolError>>>(ctx: &ToolContext, work: impl FnOnce(u64) -> W) -> Result<T, ToolError> {
    broad_search(ctx, BROAD_REFUSALS[1], work).await
}

/// The gate's owner key of a call. Node's is the session id of the loop that ran the tool (`executeTool`'s
/// `callerSessionId`, `runWithToolExecutionOwner`, tool-execution-owner.mjs), which is the thread id here: a sub-agent's
/// run has its own session and so its own thread, never its parent's; the core keys a session by its thread id, so a
/// session's threads are the owners its sessions are in Node. A call with no session is `anonymous`, and the key is trimmed and cut at 240
/// characters (owner-fair-gate.mjs `run`).
fn gate_owner(thread: &str) -> String {
    let owner: String = thread.trim().chars().take(240).collect();
    if owner.is_empty() { "anonymous".to_owned() } else { owner }
}

/// The broad searches running and waiting on [`BROAD_SEARCH`], so a refusal can say what the search waited behind.
static BROAD_RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static BROAD_WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A count held for as long as the value lives.
struct Counted(&'static std::sync::atomic::AtomicUsize);

impl Counted {
    fn new(count: &'static std::sync::atomic::AtomicUsize) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// How a broad search came by its turn, and how long its work then ran.
pub(in crate::fs) struct Turn {
    /// It waited behind another search. Node tells such a search's admission to whichever call was running when the
    /// turn was handed over (`onAdmit` runs in the dispatching call's context), so it is not the search's own to report.
    pub queued: bool,
    /// From the turn to the work's end (the wait before it goes to the call's [`BroadTimes`]).
    pub ran_ms: u64,
}
/// `work`, a broad search whose hard timeout is worded `kind` (`BROAD_REFUSALS`: a file inventory's, a fuzzy search's or a
/// content search's), run in its turn on the process's one broad-search gate, for the session of the call.
/// The search's budget (`SearchDeadlines`, native-search-client.mjs `requestNativeWithRestart`) covers the wait and the
/// work: a turn not had within it is refused (the gate's `waitTimeoutMs` is the budget left at the call, its whole
/// budget here as no setup is spent), and the work has what the wait left, at least 1 ms
/// (`searchRemainingMs`), before the search's hard timeout (`requestNative`). A cancel ends the wait, or the work and
/// its turn with it; the turn is released as the work ends, however it ends.
pub(super) async fn broad_search<T, W: Future<Output = Result<T, ToolError>>>(
    ctx: &ToolContext,
    kind: &str,
    work: impl FnOnce(u64) -> W,
) -> Result<T, ToolError> {
    broad_search_turn(ctx, kind, work).await.map(|(out, _)| out)
}
/// As [`broad_search`], with how the turn came and went; `work` is given the budget left, in ms.
pub(in crate::fs) async fn broad_search_turn<T, W: Future<Output = Result<T, ToolError>>>(
    ctx: &ToolContext,
    kind: &str,
    work: impl FnOnce(u64) -> W,
) -> Result<(T, Turn), ToolError> {
    let budget = SearchDeadlines::of(ctx).hard_ms;
    let queued = easyhub_rt::time::Instant::now();
    // What it queues behind, as it queued: by the time the budget ends, a holder with the same budget may have ended too.
    let ahead = (BROAD_RUNNING.load(std::sync::atomic::Ordering::SeqCst), BROAD_WAITING.load(std::sync::atomic::Ordering::SeqCst));
    let waiting = Counted::new(&BROAD_WAITING);
    let waited = easyhub_rt::Scope::new()
        .cancel(&ctx.cancel)
        .within(Duration::from_millis(budget))
        .run(BROAD_SEARCH.enter(&gate_owner(ctx.thread_id.as_str()), &ctx.cancel))
        .await;
    let elapsed_ms = |since: easyhub_rt::time::Instant| u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
    let turn = match waited {
        easyhub_rt::Scoped::Done(Ok(turn)) => turn,
        easyhub_rt::Scoped::Done(Err(easyhub_rt::GateCancelled)) | easyhub_rt::Scoped::Cancelled => {
            record_broad_times(ctx, elapsed_ms(queued), 0);
            return Err(cancelled());
        }
        easyhub_rt::Scoped::DeadlineExceeded => {
            record_broad_times(ctx, elapsed_ms(queued), 0);
            // Facts the model can act on: how long it waited and behind how many (it never started, so nothing ran).
            let (running, queued_behind) = ahead;
            return Err(refusal(format!(
                "{}waited {budget}ms for admission behind {running} running and {queued_behind} queued broad searches",
                BROAD_REFUSALS[0]
            )));
        }
    };
    drop(waiting);
    let running = Counted::new(&BROAD_RUNNING);
    let queued_behind_others = turn.queued();
    let waited_ms = elapsed_ms(queued);
    let admitted = easyhub_rt::time::Instant::now();
    let left = budget.saturating_sub(waited_ms).max(1);
    let ran = easyhub_rt::Scope::new().cancel(&ctx.cancel).within(Duration::from_millis(left)).run(work(left)).await;
    // The run ends with the work, before the turn is handed on.
    let ran_ms = elapsed_ms(admitted);
    drop(turn);
    drop(running);
    let turn = Turn { queued: queued_behind_others, ran_ms };
    record_broad_times(ctx, waited_ms, ran_ms);
    match ran {
        easyhub_rt::Scoped::Done(out) => out.map(|out| (out, turn)),
        easyhub_rt::Scoped::Cancelled => Err(cancelled()),
        easyhub_rt::Scoped::DeadlineExceeded => Err(refusal(format!("{kind}{left}ms remaining budget."))),
    }
}

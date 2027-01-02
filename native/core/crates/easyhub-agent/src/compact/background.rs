//! Non-blocking background compaction state machine.
//!
//! Starts preparing a handoff summary ahead of the auto-compact trigger using the cached
//! prompt prefix while letting the session continue running past the trigger. When the
//! background summary completes, its compacted transcript is atomically spliced with any
//! messages appended while the summary ran. Only if pressure approaches the hard model
//! window limit does the loop wait briefly before falling back to synchronous compaction.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::env::CompactError;
use crate::env::CompactOutput;
use crate::env::CompactRequest;
use crate::env::CompactTrigger;
use crate::env::Compactor;
use crate::message::AgentMessage;

// WHY: begins background summary preparation at 80% of the trigger so the cached prefix
// is still warm and the summary finishes before hard model limits are approached.
pub const PREPARE_AHEAD_RATIO: f64 = 0.80;
// WHY: waits briefly for an in-flight background summary only when pressure reaches 95%
// of the hard context window, avoiding unnecessary blocking on normal turns.
pub const HARD_LIMIT_WAIT_RATIO: f64 = 0.95;
// WHY: caps how long a turn near the hard model limit waits for an in-flight background
// summary before falling back to synchronous compaction.
pub const DEFAULT_HARD_LIMIT_WAIT: Duration = Duration::from_secs(15);

/// Result of atomically splicing a completed background compaction onto the live transcript.
pub struct SwappedCompaction {
    pub messages: Vec<AgentMessage>,
    pub output: CompactOutput,
    pub appended_tail_len: usize,
}

struct InFlight {
    base_len: usize,
    cancel: CancellationToken,
    handle: JoinHandle<Result<CompactOutput, CompactError>>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.handle.abort();
    }
}

/// Manages one optional in-flight background compaction job for a running turn.
pub struct BackgroundCompaction {
    in_flight: Option<InFlight>,
    hard_limit_wait: Duration,
}

impl Default for BackgroundCompaction {
    fn default() -> Self {
        Self { in_flight: None, hard_limit_wait: DEFAULT_HARD_LIMIT_WAIT }
    }
}

impl BackgroundCompaction {
    pub fn with_hard_limit_wait(hard_limit_wait: Duration) -> Self {
        Self { in_flight: None, hard_limit_wait }
    }

    pub fn is_running(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Returns whether pressure has crossed the prepare-ahead lead threshold.
    pub fn should_prepare_ahead(pressure_tokens: u64, trigger_tokens: u64) -> bool {
        if trigger_tokens == 0 {
            return false;
        }
        let lead = ((trigger_tokens as f64) * PREPARE_AHEAD_RATIO).ceil().max(1.0) as u64;
        pressure_tokens >= lead
    }

    /// Returns whether pressure is close enough to the hard model limit to warrant waiting briefly.
    pub fn near_hard_limit(pressure_tokens: u64, hard_limit_tokens: u64) -> bool {
        if hard_limit_tokens == 0 {
            return false;
        }
        let ceiling = ((hard_limit_tokens as f64) * HARD_LIMIT_WAIT_RATIO).floor().max(1.0) as u64;
        pressure_tokens >= ceiling
    }

    /// Starts preparing a background compaction over a snapshot of `messages` if none is running.
    pub fn start(
        &mut self,
        compactor: Arc<dyn Compactor>,
        messages: Vec<AgentMessage>,
        budget_tokens: u64,
        pii_redaction: Option<crate::compact::pii::PiiRedactionConfig>,
        parent_cancel: &CancellationToken,
    ) -> bool {
        if self.in_flight.is_some() || messages.is_empty() {
            return false;
        }
        let base_len = messages.len();
        let cancel = parent_cancel.child_token();
        let child = cancel.clone();
        let handle = easyhub_rt::spawn("agent.background-compact", easyhub_rt::TaskClass::Work, async move {
            let request = CompactRequest {
                messages: &messages,
                budget_tokens,
                trigger: CompactTrigger::Auto,
                require_reduction: true,
                reference_latest_attachments: false,
                active_turn: true,
                latest_user_prefix: "",
                pii_redaction: pii_redaction.as_ref(),
            };
            tokio::select! {
                biased;
                () = child.cancelled() => Err(CompactError::Aborted),
                res = compactor.compact(request) => res,
            }
        });
        self.in_flight = Some(InFlight { base_len, cancel, handle });
        true
    }

    /// Cancels and discards any in-flight background compaction (for example after a transcript
    /// rewrite or rewind invalidated the snapshot prefix).
    pub fn discard(&mut self) {
        self.in_flight = None;
    }

    /// Non-blockingly checks if the background compaction finished and atomically splices any
    /// messages appended since the snapshot was taken onto the compacted transcript.
    pub async fn try_swap_ready(&mut self, current_messages: &[AgentMessage]) -> Option<Result<SwappedCompaction, CompactError>> {
        let finished = self.in_flight.as_ref().is_some_and(|job| job.handle.is_finished());
        if !finished {
            return None;
        }
        let job = self.in_flight.take()?;
        Some(finish_swap(job, current_messages).await)
    }

    /// Waits up to `hard_limit_wait` for an in-flight background compaction when approaching the
    /// hard model window limit. Returns `None` if no job was running or if it did not finish in time.
    pub async fn wait_briefly_near_hard_limit(
        &mut self,
        current_messages: &[AgentMessage],
        cancel: &CancellationToken,
    ) -> Option<Result<SwappedCompaction, CompactError>> {
        let job = self.in_flight.as_mut()?;
        if !job.handle.is_finished() {
            let deadline = self.hard_limit_wait;
            let waited = tokio::select! {
                biased;
                () = cancel.cancelled() => return Some(Err(CompactError::Aborted)),
                res = easyhub_rt::time::timeout(deadline, &mut job.handle) => res,
            };
            let job = self.in_flight.take()?;
            return match waited {
                Ok(Ok(outcome)) => Some(splice_outcome(outcome, job.base_len, current_messages)),
                Ok(Err(join_err)) => Some(Err(CompactError::Failed(format!("background compaction task failed: {join_err}")))),
                Err(_) => None,
            };
        }
        let job = self.in_flight.take()?;
        Some(finish_swap(job, current_messages).await)
    }
}

async fn finish_swap(mut job: InFlight, current_messages: &[AgentMessage]) -> Result<SwappedCompaction, CompactError> {
    let base_len = job.base_len;
    let outcome = match (&mut job.handle).await {
        Ok(outcome) => outcome,
        Err(err) => return Err(CompactError::Failed(format!("background compaction task failed: {err}"))),
    };
    splice_outcome(outcome, base_len, current_messages)
}

fn splice_outcome(outcome: Result<CompactOutput, CompactError>, base_len: usize, current_messages: &[AgentMessage]) -> Result<SwappedCompaction, CompactError> {
    let output = outcome?;
    if output.skipped {
        return Ok(SwappedCompaction { messages: current_messages.to_vec(), output, appended_tail_len: 0 });
    }
    let mut spliced = output.messages.clone();
    let tail = current_messages.get(base_len..).unwrap_or(&[]);
    let appended_tail_len = tail.len();
    spliced.extend_from_slice(tail);
    Ok(SwappedCompaction { messages: spliced, output, appended_tail_len })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::CompactOutput;
    use async_trait::async_trait;

    struct FakeCompactor {
        delay: Duration,
        summary_text: String,
    }

    #[async_trait]
    impl Compactor for FakeCompactor {
        fn estimate_tokens(&self, messages: &[AgentMessage]) -> u64 {
            messages.len() as u64 * 100
        }
        async fn reduces(&self, _: &CompactRequest<'_>) -> bool {
            true
        }
        async fn compact(&self, _: CompactRequest<'_>) -> Result<CompactOutput, CompactError> {
            if !self.delay.is_zero() {
                easyhub_rt::time::sleep(self.delay).await;
            }
            Ok(CompactOutput {
                messages: vec![AgentMessage::user(&self.summary_text)],
                usage: None,
                input_excludes_cache: false,
                dropped_count: 2,
                dropped: None,
                skipped: false,
                pipeline_ms: 5.0,
                summary_ms: Some(4.0),
                summary_route: None,
            })
        }
    }

    #[tokio::test]
    async fn background_compaction_swaps_atomically_preserving_tail_messages() {
        easyhub_rt::testing::tokens();
        let mut bg = BackgroundCompaction::default();
        let compactor: Arc<dyn Compactor> = Arc::new(FakeCompactor { delay: Duration::from_millis(10), summary_text: "handoff summary".into() });
        let initial = vec![AgentMessage::user("m1"), AgentMessage::assistant("a1", vec![])];
        let cancel = CancellationToken::new();
        assert!(bg.start(compactor, initial.clone(), 1_000, None, &cancel));
        assert!(bg.is_running());

        // Session continues past trigger and appends new messages while compaction runs.
        let mut live = initial;
        live.push(AgentMessage::user("follow-up while compacting"));

        // Wait until finished and swap in atomically.
        let swapped = loop {
            if let Some(res) = bg.try_swap_ready(&live).await {
                break res.expect("background swap succeeds");
            }
            easyhub_rt::time::sleep(Duration::from_millis(5)).await;
        };
        assert!(!bg.is_running());
        assert_eq!(swapped.appended_tail_len, 1);
        assert_eq!(swapped.messages.len(), 2);
        assert_eq!(swapped.messages[0].text(), "handoff summary");
        assert_eq!(swapped.messages[1].text(), "follow-up while compacting");
    }

    #[test]
    fn lead_and_hard_limit_thresholds_behave_accurately() {
        assert!(!BackgroundCompaction::should_prepare_ahead(79_999, 100_000));
        assert!(BackgroundCompaction::should_prepare_ahead(80_000, 100_000));
        assert!(!BackgroundCompaction::near_hard_limit(94_999, 100_000));
        assert!(BackgroundCompaction::near_hard_limit(95_000, 100_000));
    }
}

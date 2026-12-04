//! The retry rows of the Google providers, as data (PW §4.2). The
//! shared verdict function reads them; nothing here retries.

use std::time::Duration;

use easyhub_core_api::domain::retry::AdviceCombine;
use easyhub_core_api::domain::retry::AdviceRule;
use easyhub_core_api::domain::retry::Backoff;
use easyhub_core_api::domain::retry::Jitter;
use easyhub_core_api::domain::retry::JitterMode;
use easyhub_core_api::domain::retry::JitterStage;
use easyhub_core_api::domain::retry::RetryPolicy;
use easyhub_core_api::domain::retry::RetryRow;
use easyhub_core_api::domain::retry::RetrySchedule;

const fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn ladder(steps: &[u64]) -> Backoff {
    Backoff::Ladder(steps.iter().copied().map(secs).collect())
}

pub(super) const GEMINI_RETRY_ADVICE_LIMIT: Duration = secs(300);

/// Gemini API and Vertex AI (`gemini-retry-policy.mjs`): ten attempts opening
/// the request, then four attempts for a stream that dies after it opened.
/// A server wait over 300 s ends recovery on both.
pub fn gemini() -> RetryPolicy {
    let mut policy = RetryPolicy::codex_default();
    policy.request = RetryRow::single(RetrySchedule {
        max_retries: 9,
        backoff: ladder(&[5, 10, 20, 30]),
        jitter: Jitter::symmetric(0.3),
        advice: AdviceRule {
            combine: AdviceCombine::Floor,
            ceiling: Some(GEMINI_RETRY_ADVICE_LIMIT),
            jitter: Jitter { ratio: 0.2, mode: JitterMode::Positive },
            jitter_stage: JitterStage::Wait,
            ..AdviceRule::honored_in_full()
        },
    });
    policy.midstream = RetryRow::single(RetrySchedule {
        max_retries: 3,
        backoff: Backoff::Exponential { base: secs(1) },
        jitter: Jitter::NONE,
        advice: AdviceRule { ceiling: Some(GEMINI_RETRY_ADVICE_LIMIT), ..AdviceRule::honored_in_full() },
    });
    // A status-only 499 (client closed the request) is retried.
    policy.status.retry_499 = true;
    policy.final_on_exhaust = true;
    policy
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyhub_core_api::domain::conformance::check_retry_policy;

    #[test]
    fn rows_are_well_formed() {
        check_retry_policy(&gemini());
    }
}

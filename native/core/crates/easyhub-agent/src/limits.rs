//! A turn's caps: tool calls, a wrap-up time, tool-calling rounds, and
//! cumulative token budgets. A call past a tool/time cap is answered without
//! running; once a tool/time/round cap is reached the model is told once to
//! reply and every later request forbids tool use. A token budget warns once at
//! its soft threshold (deferred to the next request boundary so `tool_call_id`
//! pairing stays intact) and hard-stops by stripping unexecuted tool calls with
//! `Termination::TokenCapped`.

use easyhub_core_api::domain::provider::Usage;

use crate::message::AgentMessage;
use crate::message::Source;
use crate::message::ToolKind;

const NOTICE: &str = "[easyhub-runtime] This turn has reached its tool-call or time limit: no further tool call runs. Reply now with your final answer from what you already have.";
const REFUSAL: &str = "[turn-limit] This turn has reached its tool-call or time limit; this call was not run. Reply now without tools.";

// WHY: 80% gives the model one clean wrap-up turn before the 100% hard stop
// strips tool calls, matching the reference token-budget policy.
pub const DEFAULT_TOKEN_WARN_PERCENT: u8 = 80;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnLimits {
    pub max_tool_calls: Option<u64>,
    /// Epoch milliseconds.
    pub wrap_up_at_ms: Option<i64>,
    pub max_tool_rounds: Option<u64>,
    /// Cumulative input token budget across provider requests in this turn/run.
    pub max_input_tokens: Option<u64>,
    /// Cumulative output token budget across provider requests in this turn/run.
    pub max_output_tokens: Option<u64>,
    /// Cumulative total (`input + output`) token budget across provider requests in this turn/run.
    pub max_total_tokens: Option<u64>,
    /// Soft-warning percentage (`1..=99`); defaults to [`DEFAULT_TOKEN_WARN_PERCENT`].
    pub token_warn_percent: Option<u8>,
}

impl TurnLimits {
    /// Whether any cumulative token budget axis is configured.
    pub fn has_token_budget(&self) -> bool {
        self.max_input_tokens.is_some() || self.max_output_tokens.is_some() || self.max_total_tokens.is_some()
    }

    /// Whether a cap requires the batch to wait for full turn accounting before
    /// executing calls (prevents eager streaming dispatch from running past a cap).
    pub fn has_eager_blocking_cap(&self) -> bool {
        self.max_tool_calls.is_some() || self.wrap_up_at_ms.is_some() || self.has_token_budget()
    }
}

/// Which cumulative token axis triggered a soft warning or hard stop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokenBudgetAxis {
    Input,
    Output,
    Total,
}

impl TokenBudgetAxis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Total => "total",
        }
    }
}

/// Details of the most-consumed configured token budget axis.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TokenBudgetHit {
    pub axis: TokenBudgetAxis,
    pub used: u64,
    pub limit: u64,
    pub percent: u64,
}

/// Outcome of checking cumulative run usage against [`TurnLimits`] token caps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokenBudgetStatus {
    WithinBudget,
    SoftWarning(TokenBudgetHit),
    HardStop(TokenBudgetHit),
}

/// Evaluates cumulative `usage` against configured token budgets using exact
/// integer cross-multiplication (no floating-point rounding or overflow).
pub fn evaluate_token_budget(limits: Option<&TurnLimits>, usage: Option<&Usage>, input_excludes_cache: bool) -> TokenBudgetStatus {
    let (Some(limits), Some(usage)) = (limits, usage) else {
        return TokenBudgetStatus::WithinBudget;
    };
    if !limits.has_token_budget() {
        return TokenBudgetStatus::WithinBudget;
    }
    let input_used = if input_excludes_cache {
        usage.input_tokens.saturating_add(usage.cache_read_tokens).saturating_add(usage.cache_write_tokens)
    } else {
        usage.input_tokens
    };
    let output_used = usage.output_tokens;
    let total_used = input_used.saturating_add(output_used);
    if total_used == 0 {
        return TokenBudgetStatus::WithinBudget;
    }

    let candidates = [
        limits.max_total_tokens.map(|limit| (TokenBudgetAxis::Total, total_used, limit)),
        limits.max_input_tokens.map(|limit| (TokenBudgetAxis::Input, input_used, limit)),
        limits.max_output_tokens.map(|limit| (TokenBudgetAxis::Output, output_used, limit)),
    ];

    let mut highest: Option<(TokenBudgetAxis, u64, u64)> = None;
    for (axis, used, limit) in candidates.into_iter().flatten() {
        let replace = match highest {
            None => true,
            Some((_, best_used, best_limit)) => {
                if limit == 0 {
                    best_limit != 0 || used > best_used
                } else if best_limit == 0 {
                    false
                } else {
                    u128::from(used) * u128::from(best_limit) > u128::from(best_used) * u128::from(limit)
                }
            }
        };
        if replace {
            highest = Some((axis, used, limit));
        }
    }

    let Some((axis, used, limit)) = highest else {
        return TokenBudgetStatus::WithinBudget;
    };

    let percent = if limit == 0 {
        100
    } else {
        let pct = (u128::from(used) * 100) / u128::from(limit);
        u64::try_from(pct).unwrap_or(u64::MAX)
    };
    let hit = TokenBudgetHit { axis, used, limit, percent };
    if used >= limit {
        return TokenBudgetStatus::HardStop(hit);
    }
    let warn_pct = u128::from(limits.token_warn_percent.unwrap_or(DEFAULT_TOKEN_WARN_PERCENT).clamp(1, 99));
    if u128::from(used) * 100 >= u128::from(limit) * warn_pct {
        return TokenBudgetStatus::SoftWarning(hit);
    }
    TokenBudgetStatus::WithinBudget
}

/// Model-visible soft warning injected before the next model request (after all
/// tool results of the current batch are committed).
pub fn token_budget_warning_text(hit: TokenBudgetHit) -> String {
    format!(
        "[easyhub-runtime] [token-budget] You have used {} of your {} {} token budget ({}%). Wrap up your current work and produce a final answer. Avoid starting new tool calls unless strictly necessary.",
        hit.used,
        hit.limit,
        hit.axis.as_str(),
        hit.percent
    )
}

/// Deterministic notice appended to the terminal response when the token budget
/// hard stop strips tool calls and ends the turn.
pub fn token_budget_exceeded_text(hit: TokenBudgetHit) -> String {
    format!(
        "[easyhub-runtime] [token-budget] The {} token usage ({}) reached the safety limit ({}). Stopping tool execution and returning results collected so far.",
        hit.axis.as_str(),
        hit.used,
        hit.limit
    )
}

/// How many calls of the next batch may run.
pub fn calls_allowed(limits: Option<&TurnLimits>, noticed: bool, tool_calls_total: u64, now_ms: i64) -> u64 {
    let Some(limits) = limits else {
        return u64::MAX;
    };
    if noticed || limits.wrap_up_at_ms.is_some_and(|at| now_ms >= at) {
        return 0;
    }
    match limits.max_tool_calls {
        Some(max) => max.saturating_sub(tool_calls_total),
        None => u64::MAX,
    }
}

/// The answer to a call a cap kept from running.
pub fn refusal(call_id: &str) -> AgentMessage {
    AgentMessage::tool_text(call_id, REFUSAL, ToolKind::Error)
}

/// After a tool batch, once a cap is reached: the one-time notice. `None`
/// while the turn is within its caps.
pub fn notice_if_reached(limits: Option<&TurnLimits>, tool_calls_total: u64, iterations: u64, now_ms: i64) -> Option<AgentMessage> {
    let limits = limits?;
    let within_calls = limits.max_tool_calls.is_none_or(|max| tool_calls_total < max);
    let within_time = limits.wrap_up_at_ms.is_none_or(|at| now_ms < at);
    let within_rounds = limits.max_tool_rounds.is_none_or(|max| iterations < max);
    if within_calls && within_time && within_rounds {
        return None;
    }
    Some(AgentMessage::sourced(Source::TurnLimit, NOTICE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(input_tokens: u64, output_tokens: u64) -> Usage {
        Usage { input_tokens, output_tokens, ..Usage::default() }
    }

    #[test]
    fn caps_answer_calls_unrun_and_notice_once_reached() {
        let limits = TurnLimits { max_tool_calls: Some(3), ..TurnLimits::default() };
        assert_eq!(calls_allowed(Some(&limits), false, 1, 0), 2);
        assert_eq!(calls_allowed(Some(&limits), true, 1, 0), 0);
        assert_eq!(calls_allowed(None, false, 9, 0), u64::MAX);
        assert!(notice_if_reached(Some(&limits), 2, 1, 0).is_none());
        let notice = notice_if_reached(Some(&limits), 3, 1, 0).unwrap();
        assert_eq!(notice.source, Some(Source::TurnLimit));
        let timed = TurnLimits { wrap_up_at_ms: Some(10), ..TurnLimits::default() };
        assert_eq!(calls_allowed(Some(&timed), false, 0, 10), 0);
    }

    #[test]
    fn token_budget_evaluates_soft_warning_and_hard_stop_across_axes() {
        let limits = TurnLimits { max_input_tokens: Some(1_000), max_output_tokens: Some(500), max_total_tokens: Some(2_000), ..TurnLimits::default() };
        assert!(limits.has_token_budget());
        assert!(limits.has_eager_blocking_cap());

        // Below 80% on all axes.
        assert_eq!(evaluate_token_budget(Some(&limits), Some(&usage(700, 399)), false), TokenBudgetStatus::WithinBudget);

        // Output axis hits 80% (400 / 500) before input or total.
        assert_eq!(
            evaluate_token_budget(Some(&limits), Some(&usage(500, 400)), false),
            TokenBudgetStatus::SoftWarning(TokenBudgetHit { axis: TokenBudgetAxis::Output, used: 400, limit: 500, percent: 80 })
        );

        // Input axis hits 100% -> HardStop wins over lower-fraction axes.
        assert_eq!(
            evaluate_token_budget(Some(&limits), Some(&usage(1_000, 100)), false),
            TokenBudgetStatus::HardStop(TokenBudgetHit { axis: TokenBudgetAxis::Input, used: 1_000, limit: 1_000, percent: 100 })
        );

        // Total axis triggers when input & output stay within individual caps.
        let total_only = TurnLimits { max_total_tokens: Some(1_000), token_warn_percent: Some(75), ..TurnLimits::default() };
        assert_eq!(
            evaluate_token_budget(Some(&total_only), Some(&usage(500, 250)), false),
            TokenBudgetStatus::SoftWarning(TokenBudgetHit { axis: TokenBudgetAxis::Total, used: 750, limit: 1_000, percent: 75 })
        );
        assert_eq!(
            evaluate_token_budget(Some(&total_only), Some(&usage(600, 450)), false),
            TokenBudgetStatus::HardStop(TokenBudgetHit { axis: TokenBudgetAxis::Total, used: 1_050, limit: 1_000, percent: 105 })
        );
    }

    #[test]
    fn token_budget_handles_cache_excluded_input_zero_limit_and_large_values() {
        // Anthropic-style cache-excluded input includes cache read/write tokens.
        let cached = Usage { input_tokens: 100, cache_read_tokens: 700, cache_write_tokens: 100, output_tokens: 50, ..Usage::default() };
        let limits = TurnLimits { max_input_tokens: Some(1_000), ..TurnLimits::default() };
        assert_eq!(
            evaluate_token_budget(Some(&limits), Some(&cached), true),
            TokenBudgetStatus::SoftWarning(TokenBudgetHit { axis: TokenBudgetAxis::Input, used: 900, limit: 1_000, percent: 90 })
        );
        assert_eq!(evaluate_token_budget(Some(&limits), Some(&cached), false), TokenBudgetStatus::WithinBudget);

        // Explicit zero budget fails closed on any non-zero usage without dividing by zero.
        let zero_cap = TurnLimits { max_total_tokens: Some(0), ..TurnLimits::default() };
        assert_eq!(
            evaluate_token_budget(Some(&zero_cap), Some(&usage(1, 0)), false),
            TokenBudgetStatus::HardStop(TokenBudgetHit { axis: TokenBudgetAxis::Total, used: 1, limit: 0, percent: 100 })
        );
        assert_eq!(evaluate_token_budget(Some(&zero_cap), Some(&usage(0, 0)), false), TokenBudgetStatus::WithinBudget);

        // Large values never overflow u128 cross-multiplication.
        let huge = TurnLimits { max_total_tokens: Some(u64::MAX), ..TurnLimits::default() };
        assert_eq!(
            evaluate_token_budget(Some(&huge), Some(&usage(u64::MAX / 2, u64::MAX / 2)), false),
            TokenBudgetStatus::SoftWarning(TokenBudgetHit { axis: TokenBudgetAxis::Total, used: u64::MAX - 1, limit: u64::MAX, percent: 99 })
        );
    }
}

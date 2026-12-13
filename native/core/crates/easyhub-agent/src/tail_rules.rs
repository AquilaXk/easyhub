//! Tail reminder rules: short per-model,
//! per-language nudges appended to the very end of an outgoing request, fresh
//! on every request and never stored as a message of their own. The assistant
//! turn a request produces keeps its reminder text (`AgentMessage::turn_reminder`);
//! how a provider places the reminder on the wire (`splitTailReminder`, the
//! `clear_at` system message) is its codec's.

use std::sync::LazyLock;

use regex::Regex;

use crate::env::TailReminder;

/// The session's role in a rule's `role` tag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TailRole {
    Lead,
    /// Agent mode.
    Bot,
    /// Agent-owned session.
    Worker,
}

impl TailRole {
    fn name(self) -> &'static str {
        match self {
            Self::Lead => "lead",
            Self::Bot => "bot",
            Self::Worker => "worker",
        }
    }
}

/// The response language block of the session.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TailLanguage {
    pub id: String,
    pub name: String,
}

/// A rule: all given tags must hold, an omitted tag matches anything.
pub struct TailRule {
    pub id: &'static str,
    pub provider: &'static [&'static str],
    pub model: &'static [&'static str],
    pub language: &'static [&'static str],
    pub role: &'static [&'static str],
    /// May use `{language}`.
    pub text: &'static str,
}

/// The built-in rules every session's requests are matched against.
///
/// Claude Opus 5.5 drifts into English in long agentic turns, where English tool results sit between the user's
/// message and its answer. Naming user-facing text alone, conditionally or not, did not reach the short notes between
/// tool calls, which stayed English: the rule names them.
pub const TAIL_REMINDER_RULES: &[TailRule] = &[TailRule {
    id: "opus-5-5-language",
    provider: &[],
    model: &["claude-opus-5-5"],
    language: &["ko", "ja", "zh-Hans", "zh-Hant", "es", "fr", "de", "pt", "ru", "it", "vi", "th", "id", "hi", "ar", "tr", "pl", "nl", "uk"],
    role: &["lead", "bot"],
    text: "Write all user-facing text in {language}, including the short notes between tool calls.",
}];

/// A provider id's family, for rules written against the family.
fn provider_family(provider: &str) -> Option<&'static str> {
    matches!(provider, "anthropic-oauth" | "anthropic").then_some("anthropic")
}

struct Folds {
    at_date: Regex,
    bedrock: Regex,
    variant: Regex,
    version: Regex,
    date: Regex,
    thinking: Regex,
}

static FOLDS: LazyLock<Folds> = LazyLock::new(|| {
    let re = |pattern: &str| Regex::new(pattern).expect("fixed pattern");
    Folds {
        at_date: re("@[^\\n\\r\u{2028}\u{2029}]*$"),
        bedrock: re("-v[0-9]+:[0-9]+$"),
        variant: re(":[^/]*$"),
        version: re("-v[0-9]+$"),
        date: re("-[0-9]{8}$"),
        thinking: re("-thinking$"),
    }
});

/// `anthropic/claude-opus-5.5`, `claude-opus-5-5-20260101`,
/// `us.anthropic.claude-opus-5-5-v1:0`, `claude-opus-5-5-thinking` →
/// `claude-opus-5-5`.
pub fn model_family_id(model: &str) -> String {
    let folded = crate::text_only::js_trim(model).to_lowercase().replace('.', "-");
    let id = match folded.find("claude-") {
        Some(at) => &folded[at..],
        None => &folded[folded.rfind('/').map_or(0, |i| i + 1)..],
    };
    let folds = &*FOLDS;
    let mut id = id.to_owned();
    for fold in [&folds.at_date, &folds.bedrock, &folds.variant, &folds.version, &folds.date, &folds.thinking] {
        id = fold.replace(&id, "").into_owned();
    }
    id
}

/// What a rule is matched against.
#[derive(Clone, Debug)]
pub struct TailContext {
    pub provider: String,
    pub language: Option<TailLanguage>,
    pub role: TailRole,
}

fn rule_matches(rule: &TailRule, context: &TailContext, model: &str) -> bool {
    let family = provider_family(&context.provider);
    if !rule.provider.is_empty() && !rule.provider.iter().any(|p| *p == context.provider || family == Some(*p)) {
        return false;
    }
    if !rule.model.is_empty() && !rule.model.contains(&model_family_id(model).as_str()) {
        return false;
    }
    if !rule.language.is_empty() && !context.language.as_ref().is_some_and(|l| rule.language.contains(&l.id.as_str())) {
        return false;
    }
    rule.role.is_empty() || rule.role.contains(&context.role.name())
}

/// The joined text of every matching rule wrapped as one system-reminder, or
/// `None` (`matchTailReminder`).
pub fn match_tail_reminder(context: &TailContext, model: &str, rules: &[TailRule]) -> Option<String> {
    let name = context.language.as_ref().map_or("", |l| l.name.as_str());
    let texts: Vec<String> = rules.iter().filter(|rule| rule_matches(rule, context, model)).map(|rule| rule.text.replace("{language}", name)).collect();
    (!texts.is_empty()).then(|| format!("<system-reminder>{}</system-reminder>", texts.join("\n")))
}

/// The session's tail reminder source: `rules` ([`TAIL_REMINDER_RULES`] for a
/// session) against the session's provider, language and role.
pub struct RuleTailReminder {
    pub context: TailContext,
    pub rules: &'static [TailRule],
}

impl TailReminder for RuleTailReminder {
    fn text(&self, model: &str) -> Option<String> {
        match_tail_reminder(&self.context, model, self.rules)
    }

    fn role(&self) -> Option<TailRole> {
        Some(self.context.role)
    }
}

// WHY: Default silence threshold (5 silent tool steps without user-visible text) matches the
// interactive progress cadence before nudging the model to report status.
pub const DEFAULT_SILENCE_MAX_STEPS: u32 = 5;
// WHY: Default silence duration (60 seconds) bounds long silent tool phases even when step count is low.
pub const DEFAULT_SILENCE_MAX_MS: i64 = 60_000;
// WHY: Caps progress nudges per run so the tail reminder never nags repeatedly on long autonomous tasks.
pub const DEFAULT_SILENCE_MAX_NUDGES: u32 = 3;

/// One-sentence progress nudge appended to the ephemeral tail reminder when the silence budget triggers.
pub const SILENCE_PROGRESS_NUDGE: &str =
    "Give the user a brief one-sentence progress update on what you have found and what you are doing next before continuing tool calls.";

/// Opt-in configuration for [`SilenceBudget`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SilenceBudgetConfig {
    /// Consecutive tool-only turns without user-visible text before nudging (`0` disables step trigger).
    pub max_silent_steps: u32,
    /// Elapsed milliseconds without user-visible text before nudging (`<= 0` disables time trigger).
    pub max_silent_ms: i64,
    /// Maximum number of nudges injected in one run (`0` disables nudging).
    pub max_nudges: u32,
}

impl Default for SilenceBudgetConfig {
    fn default() -> Self {
        Self { max_silent_steps: DEFAULT_SILENCE_MAX_STEPS, max_silent_ms: DEFAULT_SILENCE_MAX_MS, max_nudges: DEFAULT_SILENCE_MAX_NUDGES }
    }
}

/// Tracks silent tool-execution stretches inside a single [`crate::Run`] and emits a one-sentence
/// ephemeral tail reminder nudge without spending an extra LLM turn.
#[derive(Clone, Debug)]
pub struct SilenceBudget {
    config: SilenceBudgetConfig,
    disabled: bool,
    silent_steps: u32,
    anchor_ms: Option<i64>,
    nudges_sent: u32,
}

impl SilenceBudget {
    /// Creates a new silence budget tracker. Worker and hidden sessions must pass `disabled = true`.
    pub fn new(config: SilenceBudgetConfig, disabled: bool) -> Self {
        Self { config, disabled, silent_steps: 0, anchor_ms: None, nudges_sent: 0 }
    }

    /// Anchors the elapsed-time clock on the first send of a run.
    pub fn arm_if_unarmed(&mut self, now_ms: i64) {
        if !self.disabled {
            self.anchor_ms.get_or_insert(now_ms);
        }
    }

    /// Updates counters after a model turn settles.
    pub fn note_assistant_turn(&mut self, has_visible_text: bool, has_tool_calls: bool, now_ms: i64) {
        if self.disabled {
            return;
        }
        if has_visible_text {
            self.silent_steps = 0;
            self.anchor_ms = Some(now_ms);
        } else if has_tool_calls {
            self.silent_steps = self.silent_steps.saturating_add(1);
            self.anchor_ms.get_or_insert(now_ms);
        } else {
            self.anchor_ms.get_or_insert(now_ms);
        }
    }

    /// Returns whether the next outgoing request should carry a progress nudge.
    pub fn should_nudge(&self, now_ms: i64) -> bool {
        if self.disabled || self.nudges_sent >= self.config.max_nudges {
            return false;
        }
        let steps_reached = self.config.max_silent_steps > 0 && self.silent_steps >= self.config.max_silent_steps;
        let elapsed_reached = self.config.max_silent_ms > 0 && self.anchor_ms.is_some_and(|anchor| now_ms.saturating_sub(anchor) >= self.config.max_silent_ms);
        steps_reached || elapsed_reached
    }

    /// Consumes a progress nudge if due, immediately re-arming both the silent step counter and
    /// elapsed-time anchor at dispatch time (`now_ms`).
    pub fn take_nudge(&mut self, now_ms: i64) -> Option<&'static str> {
        self.arm_if_unarmed(now_ms);
        if !self.should_nudge(now_ms) {
            return None;
        }
        self.silent_steps = 0;
        self.anchor_ms = Some(now_ms);
        self.nudges_sent = self.nudges_sent.saturating_add(1);
        Some(SILENCE_PROGRESS_NUDGE)
    }

    pub fn nudges_sent(&self) -> u32 {
        self.nudges_sent
    }

    pub fn silent_steps(&self) -> u32 {
        self.silent_steps
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }
}

fn unwrap_reminder_tag(text: &str) -> &str {
    let trimmed = text.trim();
    trimmed.strip_prefix("<system-reminder>").and_then(|inner| inner.strip_suffix("</system-reminder>")).unwrap_or(trimmed)
}

/// Combines a standing rule tail reminder (which may already be wrapped in `<system-reminder>`)
/// with one-shot ephemeral tail snippets into a single `<system-reminder>...</system-reminder>` block.
pub fn merge_tail_reminders(base: Option<&str>, extras: &[&str]) -> Option<String> {
    if extras.iter().all(|s| s.trim().is_empty()) {
        return base.map(str::to_owned);
    }
    let mut parts: Vec<&str> = Vec::with_capacity(extras.len() + usize::from(base.is_some()));
    if let Some(base) = base {
        let inner = unwrap_reminder_tag(base).trim();
        if !inner.is_empty() {
            parts.push(inner);
        }
    }
    for extra in extras {
        let trimmed = unwrap_reminder_tag(extra).trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    (!parts.is_empty()).then(|| format!("<system-reminder>{}</system-reminder>", parts.join("\n")))
}

/// Opt-in configuration for the one-shot ephemeral turn meter appended to the outgoing
/// tail reminder (`[runtime] turn N | context X/Y (P%) | cache H% | ...`).
/// Never persisted into transcript history or `assistant.turn_reminder`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnMeterConfig {
    pub enabled: bool,
    /// Optional model context window in tokens for `context X/Y (P%)`.
    pub context_window: Option<u64>,
    /// Optional maximum turn count for `turn N/M`.
    pub max_turns: Option<u32>,
}

/// Snapshot of runtime counters formatted into one ephemeral turn meter line.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnMeterReading {
    pub turn: u32,
    pub max_turns: Option<u32>,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub cache_read_tokens: u64,
    pub cache_denominator_tokens: u64,
    pub tool_calls_total: u64,
}

/// Formats a compact, cache-friendly ephemeral turn meter line for the outgoing tail reminder:
/// `[runtime] turn N | context X/Y (P%) | cache H% | tools T`.
pub fn format_turn_meter(reading: &TurnMeterReading) -> String {
    let turn_part = match reading.max_turns.filter(|m| *m > 0) {
        Some(max) => format!("turn {}/{max}", reading.turn),
        None => format!("turn {}", reading.turn),
    };
    let context_part = match (reading.context_tokens, reading.context_window.filter(|w| *w > 0)) {
        (Some(used), Some(window)) => {
            let pct = used.saturating_mul(100).checked_div(window).unwrap_or(0).min(100);
            format!("context {used}/{window} ({pct}%)")
        }
        (Some(used), None) => format!("context {used}"),
        (None, Some(window)) => format!("context ?/{window}"),
        (None, None) => "context n/a".to_owned(),
    };
    let cache_part = if reading.cache_denominator_tokens > 0 {
        let pct = reading.cache_read_tokens.saturating_mul(100).checked_div(reading.cache_denominator_tokens).unwrap_or(0).min(100);
        format!("cache {pct}%")
    } else {
        "cache n/a".to_owned()
    };
    format!("[runtime] {turn_part} | {context_part} | {cache_part} | tools {}", reading.tool_calls_total)
}

#[cfg(test)]
mod turn_meter_tests {
    use super::*;

    #[test]
    fn formats_turn_meter_with_context_percentage_and_cache_hit_rate() {
        let full = format_turn_meter(&TurnMeterReading {
            turn: 3,
            max_turns: Some(20),
            context_tokens: Some(40_000),
            context_window: Some(200_000),
            cache_read_tokens: 85_000,
            cache_denominator_tokens: 100_000,
            tool_calls_total: 4,
        });
        assert_eq!(full, "[runtime] turn 3/20 | context 40000/200000 (20%) | cache 85% | tools 4");

        let cold = format_turn_meter(&TurnMeterReading { turn: 1, ..TurnMeterReading::default() });
        assert_eq!(cold, "[runtime] turn 1 | context n/a | cache n/a | tools 0");
    }
}

#[cfg(test)]
mod silence_budget_tests {
    use super::*;

    #[test]
    fn silence_budget_triggers_at_step_or_elapsed_threshold_rearms_and_caps_at_max() {
        let mut budget = SilenceBudget::new(SilenceBudgetConfig::default(), false);
        assert_eq!(budget.take_nudge(1_000), None, "first send arms clock without nudging");

        // 4 silent steps under 60s -> no nudge.
        for step in 1..=4 {
            budget.note_assistant_turn(false, true, 1_000 + step * 5_000);
            assert_eq!(budget.take_nudge(1_000 + step * 5_000), None, "step {step} below threshold");
        }
        // 5th silent step -> fires nudge #1 and immediately re-arms counter & timer.
        budget.note_assistant_turn(false, true, 26_000);
        assert_eq!(budget.take_nudge(26_000), Some(SILENCE_PROGRESS_NUDGE));
        assert_eq!(budget.nudges_sent(), 1);
        assert_eq!(budget.silent_steps(), 0);
        assert_eq!(budget.take_nudge(26_000), None, "re-armed immediately at dispatch");

        // Time threshold (60s since re-arm at 26_000 -> 86_000) fires nudge #2 even with 0 silent steps.
        assert_eq!(budget.take_nudge(85_999), None);
        assert_eq!(budget.take_nudge(86_000), Some(SILENCE_PROGRESS_NUDGE));
        assert_eq!(budget.nudges_sent(), 2);

        // Visible text resets both silent steps and elapsed anchor.
        for _ in 0..4 {
            budget.note_assistant_turn(false, true, 90_000);
        }
        budget.note_assistant_turn(true, true, 100_000);
        assert_eq!(budget.silent_steps(), 0);
        assert_eq!(budget.take_nudge(159_999), None);

        // 3rd nudge fires at 160_000, reaching max_nudges=3.
        assert_eq!(budget.take_nudge(160_000), Some(SILENCE_PROGRESS_NUDGE));
        assert_eq!(budget.nudges_sent(), 3);

        // After 3 nudges, neither steps nor elapsed time fires again.
        for _ in 0..10 {
            budget.note_assistant_turn(false, true, 500_000);
        }
        assert_eq!(budget.take_nudge(500_000), None);
        assert_eq!(budget.nudges_sent(), 3);
    }

    #[test]
    fn disabled_silence_budget_never_nudges() {
        let mut budget = SilenceBudget::new(SilenceBudgetConfig::default(), true);
        assert!(budget.is_disabled());
        for i in 0..10 {
            budget.note_assistant_turn(false, true, i * 100_000);
        }
        assert_eq!(budget.take_nudge(1_000_000), None);
        assert_eq!(budget.nudges_sent(), 0);
    }

    #[test]
    fn merge_tail_reminders_preserves_base_and_combines_ephemeral_extras() {
        let base = "<system-reminder>Write in Korean.</system-reminder>";
        assert_eq!(merge_tail_reminders(Some(base), &[]), Some(base.to_owned()));
        assert_eq!(merge_tail_reminders(None, &[]), None);
        assert_eq!(
            merge_tail_reminders(Some(base), &[SILENCE_PROGRESS_NUDGE]),
            Some(format!("<system-reminder>Write in Korean.\n{SILENCE_PROGRESS_NUDGE}</system-reminder>"))
        );
        assert_eq!(merge_tail_reminders(None, &[SILENCE_PROGRESS_NUDGE]), Some(format!("<system-reminder>{SILENCE_PROGRESS_NUDGE}</system-reminder>")));
    }
}

//! Multi-stretch compaction, bounded additive running summary, verbatim rule tracking,
//! quota strike coalescing, store-before-adopt durability, and live-answering session fork.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use super::redact::redact_raw_secret_string;
use crate::env::CompactError;
use crate::message::AgentMessage;

/// Fallback compaction summary model for Antigravity sessions without a configured Maintainer.
pub const ANTIGRAVITY_FALLBACK_SUMMARY_MODEL: &str = "gemini-helium";

/// Default maximum UTF-16/char size of the bounded running summary.
pub const DEFAULT_RUNNING_SUMMARY_MAX_CHARS: usize = 8_000;

/// One rule assertion or lift observed in a conversation batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleEvent {
    /// Stable normalized identifier for the rule (for matching lifts and re-assertions).
    pub key: String,
    /// Exact verbatim wording quoted when the rule is asserted.
    pub verbatim_quote: String,
    /// `true` when the rule is asserted/re-asserted; `false` when lifted/cancelled.
    pub active: bool,
    /// Strictly increasing position in the conversation/batch.
    pub seq: u64,
}

/// Resolves active rules across one batch or sequence of events:
/// - Active rules are quoted verbatim (redacted for sensitive values).
/// - A rule given and lifted within one batch is dropped.
/// - A rule re-asserted after being lifted stands from that point on.
/// - Nothing said before a rule cancels it (lifts before any assertion are ignored).
pub fn resolve_active_rules(prior_active: &[(String, String)], batch_events: &[RuleEvent]) -> Vec<(String, String)> {
    let mut state: HashMap<String, Option<String>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut prior_keys: HashSet<String> = HashSet::new();

    for (key, quote) in prior_active {
        let cleaned = redact_raw_secret_string(quote.trim());
        if !key.trim().is_empty() && !cleaned.is_empty() {
            prior_keys.insert(key.clone());
            order.push(key.clone());
            state.insert(key.clone(), Some(cleaned));
        }
    }

    let mut sorted = batch_events.to_vec();
    sorted.sort_by_key(|event| event.seq);

    for event in sorted {
        let key = event.key.trim();
        if key.is_empty() {
            continue;
        }
        if event.active {
            let quote = redact_raw_secret_string(event.verbatim_quote.trim());
            if quote.is_empty() {
                continue;
            }
            if !state.contains_key(key) {
                order.push(key.to_owned());
            }
            state.insert(key.to_owned(), Some(quote));
        } else if let Some(slot) = state.get_mut(key) {
            // Only cancels a rule that was already asserted prior to this event;
            // nothing said before a rule can cancel a later assertion.
            if slot.is_some() {
                *slot = None;
            }
        }
    }

    // Drop any rule that was both introduced and lifted within the batch (or lifted from prior).
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for key in order {
        if !seen.insert(key.clone()) {
            continue;
        }
        if let Some(Some(quote)) = state.get(&key) {
            result.push((key, quote.clone()));
        } else if !prior_keys.contains(&key) {
            // Introduced and lifted within the same batch -> completely dropped.
        }
    }
    result
}

/// Formats active rules verbatim in quoted form.
pub fn format_quoted_rules(rules: &[(String, String)]) -> String {
    if rules.is_empty() {
        return String::new();
    }
    let mut out = String::from("## Active Rules (Verbatim)\n");
    for (key, quote) in rules {
        let safe_quote = redact_raw_secret_string(quote.trim());
        out.push_str(&format!("- [{key}] \"{safe_quote}\"\n"));
    }
    out.trim_end().to_owned()
}

/// One atomic unit inside the running summary (never reworded once kept).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryUnit {
    pub id: String,
    pub text: String,
}

/// Parses model-supplied drop unit IDs from any common list format:
/// JSON array, comma/semicolon list, markdown bullets (`-`, `*`, `•`), numbered lists (`1.`, `2)`),
/// or backtick-wrapped tokens. Recognizes empty / `"none"` as empty set.
pub fn parse_drop_unit_ids(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") || trimmed == "[]" {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |candidate: &str| {
        let token = candidate.trim().trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '[' | ']' | '(' | ')' | ',' | ';')).trim();
        if !token.is_empty()
            && !token.eq_ignore_ascii_case("none")
            && !token.eq_ignore_ascii_case("drop")
            && !token.eq_ignore_ascii_case("drop:")
            && seen.insert(token.to_owned())
        {
            out.push(token.to_owned());
        }
    };

    // Attempt JSON array parse first (including inside fenced code block).
    let json_candidate = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.trim().strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if json_candidate.starts_with('[')
        && let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json_candidate)
    {
        for item in items {
            if let Some(id) = item.as_str() {
                push(id);
            } else if let Some(n) = item.as_u64() {
                push(&n.to_string());
            }
        }
        return out;
    }

    for line in trimmed.lines() {
        let mut s = line.trim();
        if s.is_empty() || s.starts_with("```") {
            continue;
        }
        // Strip leading markdown bullets or numbered list prefixes (`- `, `* `, `• `, `1. `, `2) `).
        if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("• ")) {
            s = rest.trim();
        } else {
            let digits = s.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0
                && let Some(rest) = s[digits..].strip_prefix(". ").or_else(|| s[digits..].strip_prefix(") "))
            {
                s = rest.trim();
            }
        }
        // Strip optional leading label like `drop:` or `units:`.
        if let Some((head, tail)) = s.split_once(':')
            && matches!(head.trim().to_ascii_lowercase().as_str(), "drop" | "drops" | "remove" | "units" | "ids")
        {
            s = tail.trim();
        }
        for part in s.split([',', ';']) {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            // Take the first token if a model appended a short rationale after ` - ` or ` (`
            let id_only = part.split(" - ").next().unwrap_or(part).split(" (").next().unwrap_or(part);
            push(id_only);
        }
    }
    out
}

/// One compacted stretch recap covering a bounded range of messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StretchRecap {
    pub stretch_id: String,
    pub start_index: usize,
    pub end_index_exclusive: usize,
    pub recap: String,
}

/// Bounded running summary: grows strictly by additive merge, drops only whole units named
/// by the model without rewording kept units, and redacts sensitive values throughout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningSummary {
    pub units: Vec<SummaryUnit>,
    pub active_rules: Vec<(String, String)>,
    pub max_chars: usize,
}

impl Default for RunningSummary {
    fn default() -> Self {
        Self { units: Vec::new(), active_rules: Vec::new(), max_chars: DEFAULT_RUNNING_SUMMARY_MAX_CHARS }
    }
}

impl RunningSummary {
    pub fn with_max_chars(max_chars: usize) -> Self {
        Self { max_chars: max_chars.max(128), ..Self::default() }
    }

    /// Applies additive merge:
    /// 1. Drops whole units named in `model_drop_list` (parsed from any format).
    /// 2. Preserves every remaining existing unit verbatim (never reworded).
    /// 3. Appends redacted new units while staying within `self.max_chars`, evicting oldest
    ///    non-rule units whole if needed so no unit is silently reworded or torn.
    /// 4. Updates verbatim quoted active rules via `resolve_active_rules`.
    pub fn merge_additive(&mut self, model_drop_list: &str, new_units: Vec<SummaryUnit>, rule_events: &[RuleEvent]) {
        let drop_ids: HashSet<String> = parse_drop_unit_ids(model_drop_list).into_iter().collect();
        self.units.retain(|unit| !drop_ids.contains(&unit.id));

        let mut existing_ids: HashSet<String> = self.units.iter().map(|u| u.id.clone()).collect();
        for unit in new_units {
            let id = unit.id.trim().to_owned();
            let redacted_text = redact_raw_secret_string(unit.text.trim());
            if id.is_empty() || redacted_text.is_empty() || drop_ids.contains(&id) || !existing_ids.insert(id.clone()) {
                continue;
            }
            self.units.push(SummaryUnit { id, text: redacted_text });
        }

        self.active_rules = resolve_active_rules(&self.active_rules, rule_events);

        // Keep rendered summary within stated max_chars by dropping oldest whole units first.
        while self.units.len() > 1 && self.render().chars().count() > self.max_chars {
            self.units.remove(0);
        }
    }

    /// Renders the bounded running summary with redacted unit text and verbatim quoted rules.
    pub fn render(&self) -> String {
        let mut parts = Vec::new();
        if !self.units.is_empty() {
            let mut body = String::from("## Running History\n");
            for unit in &self.units {
                let safe = redact_raw_secret_string(&unit.text);
                body.push_str(&format!("- [{}] {safe}\n", unit.id));
            }
            parts.push(body.trim_end().to_owned());
        }
        let rules = format_quoted_rules(&self.active_rules);
        if !rules.is_empty() {
            parts.push(rules);
        }
        parts.join("\n\n")
    }
}

/// Multi-stretch compaction state: one bounded running summary + per-stretch recaps +
/// verbatim newest turns + archive of cut words kept stored and readable.
#[derive(Clone, Debug, Default)]
pub struct MultiStretchState {
    pub running_summary: RunningSummary,
    pub stretches: Vec<StretchRecap>,
    pub verbatim_tail: Vec<AgentMessage>,
    pub cut_words_archive: Vec<String>,
}

impl MultiStretchState {
    /// Adds a redacted stretch recap and stores any cut text so cut words remain readable.
    pub fn push_stretch(&mut self, stretch_id: impl Into<String>, start_index: usize, end_index_exclusive: usize, recap: &str, cut_words: Vec<String>) {
        let redacted_recap = redact_raw_secret_string(recap.trim());
        self.stretches.push(StretchRecap { stretch_id: stretch_id.into(), start_index, end_index_exclusive, recap: redacted_recap });
        for cut in cut_words {
            let redacted = redact_raw_secret_string(&cut);
            if !redacted.is_empty() {
                self.cut_words_archive.push(redacted);
            }
        }
    }

    /// Produces a fork/copy snapshot of a live-answering session carrying its compaction
    /// plus every live message appended up to the end.
    pub fn live_fork_snapshot(&self, live_appended_tail: &[AgentMessage]) -> Self {
        let mut forked = self.clone();
        forked.verbatim_tail.extend(live_appended_tail.iter().cloned());
        forked
    }
}

/// Reads ONLY the messages covered by the requested recap range `[start, end)`,
/// avoiding unnecessary reads of already-compacted history or the verbatim recent tail.
pub fn read_recap_covered_messages(all_messages: &[AgentMessage], start: usize, end_exclusive: usize) -> &[AgentMessage] {
    let clamped_start = start.min(all_messages.len());
    let clamped_end = end_exclusive.min(all_messages.len()).max(clamped_start);
    &all_messages[clamped_start..clamped_end]
}

/// Coalesces simultaneous quota refusals within a concurrent batch window into a single strike.
#[derive(Clone, Debug)]
pub struct QuotaStrikeTracker {
    strikes: u32,
    coalesce_window: Duration,
    last_strike_at: Option<Instant>,
    active_batch_id: Option<String>,
}

impl QuotaStrikeTracker {
    pub fn new(coalesce_window: Duration) -> Self {
        Self { strikes: 0, coalesce_window, last_strike_at: None, active_batch_id: None }
    }

    /// Records a quota refusal. Simultaneous refusals sharing `batch_id` or arriving within
    /// `coalesce_window` count as ONE strike.
    pub fn record_refusal(&mut self, now: Instant, batch_id: Option<&str>) -> u32 {
        if let Some(batch) = batch_id
            && self.active_batch_id.as_deref() == Some(batch)
        {
            return self.strikes;
        }
        if let Some(last) = self.last_strike_at
            && now.saturating_duration_since(last) <= self.coalesce_window
        {
            if let Some(batch) = batch_id {
                self.active_batch_id = Some(batch.to_owned());
            }
            return self.strikes;
        }
        self.strikes += 1;
        self.last_strike_at = Some(now);
        self.active_batch_id = batch_id.map(str::to_owned);
        self.strikes
    }

    pub fn strikes(&self) -> u32 {
        self.strikes
    }

    pub fn reset(&mut self) {
        self.strikes = 0;
        self.last_strike_at = None;
        self.active_batch_id = None;
    }
}

/// Durable persistence sink for store-before-adopt compaction commits.
#[async_trait]
pub trait CompactionDurableStore: Send + Sync {
    async fn persist_compaction(&self, state: &MultiStretchState) -> Result<(), String>;
}

/// Outcome of attempting store-before-adopt compaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdoptOutcome {
    /// Stored durably first and then adopted into live state.
    Adopted,
    /// Durable write or summary failed, but the live conversation still fits the window;
    /// live state remains untouched and the turn survives.
    SurvivedUnchanged { reason: String },
}

/// Stores the candidate compaction durably BEFORE adopting it into `live_state`.
/// If the durable write fails (or summary generation failed with `candidate == Err`), and the
/// current conversation still fits `context_window_tokens`, live state stays untouched and the
/// caller survives cleanly without aborting the session.
pub async fn store_then_adopt_compaction(
    store: &dyn CompactionDurableStore,
    live_state: &mut MultiStretchState,
    candidate: Result<MultiStretchState, CompactError>,
    current_tokens: u64,
    context_window_tokens: u64,
) -> Result<AdoptOutcome, CompactError> {
    let still_fits = context_window_tokens > 0 && current_tokens <= context_window_tokens;
    let next_state = match candidate {
        Ok(state) => state,
        Err(err) => {
            if still_fits {
                return Ok(AdoptOutcome::SurvivedUnchanged { reason: format!("summary unavailable while conversation fits: {err:?}") });
            }
            return Err(err);
        }
    };
    match store.persist_compaction(&next_state).await {
        Ok(()) => {
            *live_state = next_state;
            Ok(AdoptOutcome::Adopted)
        }
        Err(write_err) => {
            if still_fits {
                Ok(AdoptOutcome::SurvivedUnchanged { reason: format!("compaction durable write failed while conversation fits: {write_err}") })
            } else {
                Err(CompactError::Failed(format!("compaction durable write failed: {write_err}")))
            }
        }
    }
}

/// Returns `true` when `provider` names an Antigravity session route.
pub fn is_antigravity_provider(provider: &str) -> bool {
    let lower = provider.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "acp-antigravity" | "acp_antigravity" | "acp-antigravity-cli" | "antigravity")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn quoted_rules_lifecycle_handles_lift_reassert_and_prior_statements() {
        let events = vec![
            // Nothing said before a rule cancels it.
            RuleEvent { key: "lang".into(), verbatim_quote: String::new(), active: false, seq: 1 },
            RuleEvent { key: "lang".into(), verbatim_quote: "Reply in Korean only.".into(), active: true, seq: 2 },
            // Rule given and lifted in the same batch is dropped.
            RuleEvent { key: "temp".into(), verbatim_quote: "Use JSON only.".into(), active: true, seq: 3 },
            RuleEvent { key: "temp".into(), verbatim_quote: String::new(), active: false, seq: 4 },
            // Rule lifted and re-asserted stands from there on.
            RuleEvent { key: "tests".into(), verbatim_quote: "Run cargo nextest.".into(), active: true, seq: 5 },
            RuleEvent { key: "tests".into(), verbatim_quote: String::new(), active: false, seq: 6 },
            RuleEvent { key: "tests".into(), verbatim_quote: "Always run cargo nextest before commit.".into(), active: true, seq: 7 },
        ];
        let active = resolve_active_rules(&[], &events);
        assert_eq!(
            active,
            vec![("lang".to_owned(), "Reply in Korean only.".to_owned()), ("tests".to_owned(), "Always run cargo nextest before commit.".to_owned()),]
        );
        let rendered = format_quoted_rules(&active);
        assert!(rendered.contains("\"Reply in Korean only.\""));
        assert!(rendered.contains("\"Always run cargo nextest before commit.\""));
        assert!(!rendered.contains("Use JSON only."));
    }

    #[test]
    fn parse_drop_unit_ids_accepts_json_bullets_numbered_and_comma_lists() {
        assert_eq!(parse_drop_unit_ids(r#"["u1", "u2"]"#), vec!["u1", "u2"]);
        assert_eq!(parse_drop_unit_ids("```json\n[\"u3\", \"u4\"]\n```"), vec!["u3", "u4"]);
        assert_eq!(parse_drop_unit_ids("- u1 - obsolete\n* `u2`\n• u3"), vec!["u1", "u2", "u3"]);
        assert_eq!(parse_drop_unit_ids("1. u5\n2) u6 (superseded)"), vec!["u5", "u6"]);
        assert_eq!(parse_drop_unit_ids("drop: u7, u8; u9"), vec!["u7", "u8", "u9"]);
        assert!(parse_drop_unit_ids("none").is_empty());
    }

    #[test]
    fn running_summary_merges_additively_redacts_secrets_and_never_rewords_kept_units() {
        let mut summary = RunningSummary::with_max_chars(400);
        summary.merge_additive(
            "",
            vec![
                SummaryUnit { id: "u1".into(), text: "Initial setup with api_key=sk-1234567890abcdef".into() },
                SummaryUnit { id: "u2".into(), text: "Exact kept phrasing must stay verbatim.".into() },
            ],
            &[RuleEvent { key: "r1".into(), verbatim_quote: "Never commit token=ghp_1234567890abcdef123456.".into(), active: true, seq: 1 }],
        );
        assert_eq!(summary.units.len(), 2);
        assert!(!summary.render().contains("sk-1234567890abcdef"));
        assert!(!summary.render().contains("ghp_1234567890abcdef123456"));
        assert!(summary.render().contains("[redacted]"));

        // Drop u1 via bullet list; u2 must remain byte-for-byte identical.
        summary.merge_additive("- u1", vec![SummaryUnit { id: "u3".into(), text: "Added third unit.".into() }], &[]);
        assert_eq!(summary.units.len(), 2);
        assert_eq!(summary.units[0], SummaryUnit { id: "u2".into(), text: "Exact kept phrasing must stay verbatim.".into() });
        assert_eq!(summary.units[1].id, "u3");
    }

    #[test]
    fn quota_strike_coalesces_simultaneous_refusals_to_one_strike() {
        let mut tracker = QuotaStrikeTracker::new(Duration::from_secs(2));
        let t0 = Instant::now();
        assert_eq!(tracker.record_refusal(t0, Some("batch-1")), 1);
        assert_eq!(tracker.record_refusal(t0 + Duration::from_millis(50), Some("batch-1")), 1);
        assert_eq!(tracker.record_refusal(t0 + Duration::from_millis(100), None), 1);
        assert_eq!(tracker.record_refusal(t0 + Duration::from_secs(5), Some("batch-2")), 2);
    }

    #[tokio::test]
    async fn store_before_adopt_survives_write_and_summary_failure_when_still_fits() {
        struct ToggleStore {
            fail: AtomicBool,
            writes: AtomicUsize,
        }
        #[async_trait]
        impl CompactionDurableStore for ToggleStore {
            async fn persist_compaction(&self, _state: &MultiStretchState) -> Result<(), String> {
                self.writes.fetch_add(1, Ordering::SeqCst);
                if self.fail.load(Ordering::SeqCst) { Err("disk full".into()) } else { Ok(()) }
            }
        }

        let store = ToggleStore { fail: AtomicBool::new(true), writes: AtomicUsize::new(0) };
        let mut live = MultiStretchState::default();
        live.verbatim_tail.push(AgentMessage::user("keep me"));

        let mut next = MultiStretchState::default();
        next.push_stretch("s1", 0, 1, "recap of stretch 1 with password=secretvalue", vec!["cut words kept readable".into()]);
        assert!(!next.stretches[0].recap.contains("secretvalue"));

        // Write fails while conversation still fits -> survives unchanged.
        let out = store_then_adopt_compaction(&store, &mut live, Ok(next.clone()), 10_000, 100_000).await.unwrap();
        assert!(matches!(out, AdoptOutcome::SurvivedUnchanged { .. }));
        assert_eq!(live.stretches.len(), 0);
        assert_eq!(live.verbatim_tail.len(), 1);

        // Summary unreachable while conversation still fits -> survives unchanged.
        let out = store_then_adopt_compaction(&store, &mut live, Err(CompactError::Failed("unreachable".into())), 10_000, 100_000).await.unwrap();
        assert!(matches!(out, AdoptOutcome::SurvivedUnchanged { .. }));

        // Write succeeds -> stored durably then adopted, and live fork carries compaction + live tail.
        store.fail.store(false, Ordering::SeqCst);
        let out = store_then_adopt_compaction(&store, &mut live, Ok(next), 10_000, 100_000).await.unwrap();
        assert_eq!(out, AdoptOutcome::Adopted);
        assert_eq!(live.stretches.len(), 1);
        assert_eq!(live.cut_words_archive, vec!["cut words kept readable"]);

        let forked = live.live_fork_snapshot(&[AgentMessage::assistant("in-flight answer", Vec::new())]);
        assert_eq!(forked.stretches.len(), 1);
        assert_eq!(forked.verbatim_tail.len(), 1);
    }

    #[test]
    fn recap_reader_slices_only_covered_messages() {
        let msgs = vec![AgentMessage::user("m0"), AgentMessage::user("m1"), AgentMessage::user("m2"), AgentMessage::user("m3")];
        let covered = read_recap_covered_messages(&msgs, 1, 3);
        assert_eq!(covered.len(), 2);
        assert_eq!(covered[0].text(), "m1");
        assert_eq!(covered[1].text(), "m2");
    }
}

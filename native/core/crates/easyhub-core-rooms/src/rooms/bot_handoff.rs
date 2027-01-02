//! Bot bidirectional handoff chains, default limit 10, human-reply unblock,
//! schedule/webhook once-only report-back across restarts, and full-text outbound approval helpers.

use std::collections::{HashMap, HashSet};

use easyhub_js::{slice_utf16, utf16_len};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Default bot-to-bot handoff limit (`desktop.botHandoffLimit`).
pub const DEFAULT_BOT_HANDOFF_LIMIT: u32 = 10;

/// Metadata preserved on cross-session and bot-to-bot messages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossSessionSenderMeta {
    pub sender_bot_id: Option<String>,
    pub sender_session_id: String,
    pub sender_display_name: Option<String>,
    pub origin_kind: String,
}

/// Tracks a bot-to-bot handoff chain with bidirectional reply/ask support and human-reply unblocking.
#[derive(Clone, Debug)]
pub struct BotHandoffChain {
    limit: u32,
    hops: u32,
    /// Maps `worker_bot -> giver_bot` so a bot can reply to or ask back the bot that gave it work.
    work_giver: HashMap<String, String>,
    blocked_at_limit: bool,
}

impl Default for BotHandoffChain {
    fn default() -> Self {
        Self::new(DEFAULT_BOT_HANDOFF_LIMIT)
    }
}

impl BotHandoffChain {
    pub fn new(limit: u32) -> Self {
        Self { limit: limit.max(1), hops: 0, work_giver: HashMap::new(), blocked_at_limit: false }
    }

    pub fn limit(&self) -> u32 {
        self.limit
    }

    pub fn hops(&self) -> u32 {
        self.hops
    }

    pub fn is_blocked(&self) -> bool {
        self.blocked_at_limit
    }

    /// Returns `true` when `from_bot` is replying to or asking the bot that gave it work.
    pub fn is_bidirectional_reply(&self, from_bot: &str, to_bot: &str) -> bool {
        self.work_giver.get(from_bot).is_some_and(|giver| giver == to_bot)
    }

    /// Records a handoff from `from_bot` to `to_bot`.
    /// - Rejects self-handoff.
    /// - Allows bidirectional reply/ask back to the bot that delegated work to `from_bot`.
    /// - Enforces `self.limit` (default `10`), marking `blocked_at_limit = true` when exceeded.
    pub fn record_handoff(&mut self, from_bot: &str, to_bot: &str) -> Result<u32, String> {
        let from = from_bot.trim();
        let to = to_bot.trim();
        if from.is_empty() || to.is_empty() {
            return Err("handoff requires non-empty sender and target bot ids".to_owned());
        }
        if from == to {
            return Err("a bot cannot hand off work to itself".to_owned());
        }
        if self.blocked_at_limit || self.hops >= self.limit {
            self.blocked_at_limit = true;
            return Err(format!("Bot-to-bot chain limit ({}) reached; waiting for human reply in the sending chat.", self.limit));
        }
        self.hops += 1;
        // Only record new giver relationship when this is not already a bidirectional reply back.
        if !self.is_bidirectional_reply(from, to) {
            self.work_giver.insert(to.to_owned(), from.to_owned());
        }
        Ok(self.hops)
    }

    /// Called when a human replies in the sending chat: resets the hop counter and unblocks a bot
    /// stopped at the handoff limit.
    pub fn on_human_reply_in_sending_chat(&mut self) {
        self.hops = 0;
        self.blocked_at_limit = false;
    }
}

/// Persisted schedule/webhook report-back tracker guaranteeing each trigger run reports back
/// at most ONCE within configured run limits across daemon restarts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleWebhookReportTracker {
    pub reported_run_keys: HashSet<String>,
    pub reports_per_routine: HashMap<String, u32>,
}

impl ScheduleWebhookReportTracker {
    /// Deserializes persisted report-back state across a daemon restart (fail-safe to empty on invalid bytes).
    pub fn from_json_bytes(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    /// Serializes report-back state for durable persistence across restarts.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Attempts to claim the single report-back slot for `(routine_id, run_id)` within `max_runs`.
    /// Returns `true` once; returns `false` on duplicate reports or once `max_runs` is reached.
    pub fn try_claim_report_back(&mut self, routine_id: &str, run_id: &str, max_runs: u32) -> bool {
        let key = format!("{routine_id}:{run_id}");
        if self.reported_run_keys.contains(&key) {
            return false;
        }
        let count = self.reports_per_routine.get(routine_id).copied().unwrap_or(0);
        if max_runs > 0 && count >= max_runs {
            return false;
        }
        self.reported_run_keys.insert(key);
        self.reports_per_routine.insert(routine_id.to_owned(), count + 1);
        true
    }
}

/// Routine intermediate tool steps skipped for approval inside a bot's own chat.
pub fn should_skip_bot_own_chat_approval(in_bot_own_chat: bool, action_kind: &str) -> bool {
    if !in_bot_own_chat {
        return false;
    }
    matches!(action_kind.trim().to_ascii_lowercase().as_str(), "read" | "list" | "glob" | "grep" | "search" | "inspect" | "routine_intermediate")
}

/// Formats a bot own-chat outbound approval payload, showing full editable text up to `limit_utf16`
/// and explicitly reporting `omittedLength` whenever truncation occurs (omitting the extra key when
/// untruncated to keep the wire schema strictly backward-compatible).
pub fn build_bot_outbound_approval(category: &str, target: &str, full_text: &str, limit_utf16: usize, sender: Option<&CrossSessionSenderMeta>) -> Value {
    let total_units = utf16_len(full_text);
    let shown = if total_units > limit_utf16 { slice_utf16(full_text, limit_utf16) } else { full_text.to_owned() };
    let omitted = total_units.saturating_sub(utf16_len(&shown));

    let mut outbound = Map::new();
    outbound.insert("category".into(), json!(category));
    outbound.insert("target".into(), json!(target));
    outbound.insert("payload".into(), json!(shown));
    outbound.insert("editable".into(), json!(["payload"]));
    if omitted > 0 {
        outbound.insert("omittedLength".into(), json!(omitted));
    }

    let mut card = Map::new();
    card.insert("kind".into(), json!("outbound"));
    card.insert("outbound".into(), Value::Object(outbound));
    if let Some(meta) = sender
        && let Ok(val) = serde_json::to_value(meta)
    {
        card.insert("senderMeta".into(), val);
    }
    Value::Object(card)
}

/// Answer parsed from an asking card, supporting standard option selection, free-text own-words
/// answers (`ownWords` / `freeText`), and inline secret-slot token input (`secretSlot` /
/// `secretToken`), while staying backward-compatible with legacy `{ "answer": "..." }` payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskingCardAnswer {
    pub selected_option: Option<String>,
    pub own_words: Option<String>,
    pub secret_slot: Option<(String, String)>,
}

pub fn parse_asking_card_answer(payload: &Value) -> AskingCardAnswer {
    let selected_option =
        payload.get("selectedOption").or_else(|| payload.get("answer")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let own_words =
        payload.get("ownWords").or_else(|| payload.get("freeText")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let secret_slot = payload.get("secretSlot").and_then(Value::as_object).and_then(|slot| {
        let name = slot.get("name").or_else(|| slot.get("slot")).and_then(Value::as_str)?.trim();
        let token = slot.get("token").or_else(|| slot.get("value")).and_then(Value::as_str)?.trim();
        (!name.is_empty() && !token.is_empty()).then(|| (name.to_owned(), token.to_owned()))
    });
    AskingCardAnswer { selected_option, own_words, secret_slot }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bidirectional_handoff_default_limit_10_and_human_reply_unblock() {
        let mut chain = BotHandoffChain::default();
        assert_eq!(chain.limit(), 10);

        // Bot A gives work to Bot B; Bot B can reply/ask Bot A back bidirectionally.
        assert_eq!(chain.record_handoff("bot-a", "bot-b").unwrap(), 1);
        assert!(chain.is_bidirectional_reply("bot-b", "bot-a"));
        assert_eq!(chain.record_handoff("bot-b", "bot-a").unwrap(), 2);

        for i in 3..=10 {
            let (from, to) = if i % 2 == 1 { ("bot-a", "bot-b") } else { ("bot-b", "bot-a") };
            assert_eq!(chain.record_handoff(from, to).unwrap(), i);
        }
        assert!(chain.record_handoff("bot-a", "bot-b").is_err());
        assert!(chain.is_blocked());

        // Human reply in the sending chat unblocks the bot stopped at the limit.
        chain.on_human_reply_in_sending_chat();
        assert!(!chain.is_blocked());
        assert_eq!(chain.record_handoff("bot-a", "bot-b").unwrap(), 1);
    }

    #[test]
    fn schedule_webhook_report_back_survives_restart_and_reports_once_within_limits() {
        let mut tracker = ScheduleWebhookReportTracker::default();
        assert!(tracker.try_claim_report_back("sched-1", "run-1", 2));
        assert!(!tracker.try_claim_report_back("sched-1", "run-1", 2));
        let bytes = tracker.to_json_bytes().unwrap();

        let mut reloaded = ScheduleWebhookReportTracker::from_json_bytes(&bytes);
        assert!(!reloaded.try_claim_report_back("sched-1", "run-1", 2), "must not double-report after restart");
        assert!(reloaded.try_claim_report_back("sched-1", "run-2", 2));
        assert!(!reloaded.try_claim_report_back("sched-1", "run-3", 2), "respects run limit");
    }

    #[test]
    fn bot_own_chat_approval_shows_full_editable_text_omitted_length_sender_meta_and_asking_card() {
        assert!(should_skip_bot_own_chat_approval(true, "routine_intermediate"));
        assert!(!should_skip_bot_own_chat_approval(true, "outbound"));

        let sender = CrossSessionSenderMeta {
            sender_bot_id: Some("bot-writer".into()),
            sender_session_id: "sess_writer".into(),
            sender_display_name: Some("Writer".into()),
            origin_kind: "bot".into(),
        };
        let full = build_bot_outbound_approval("email", "team@example.com", "Full body text", 100, Some(&sender));
        assert_eq!(full["outbound"]["payload"], "Full body text");
        assert_eq!(full["outbound"]["editable"], json!(["payload"]));
        assert!(full["outbound"].get("omittedLength").is_none());
        assert_eq!(full["senderMeta"]["senderBotId"], "bot-writer");

        let trunc = build_bot_outbound_approval("email", "team@example.com", "0123456789abcdef", 10, None);
        assert_eq!(trunc["outbound"]["payload"], "0123456789");
        assert_eq!(trunc["outbound"]["omittedLength"], 6);

        let parsed = parse_asking_card_answer(&json!({
            "ownWords": "Use staging instead",
            "secretSlot": { "name": "DEPLOY_TOKEN", "token": "tok_inline_123" }
        }));
        assert_eq!(parsed.own_words.as_deref(), Some("Use staging instead"));
        assert_eq!(parsed.secret_slot, Some(("DEPLOY_TOKEN".into(), "tok_inline_123".into())));
    }
}

//! ACP correctness and lifecycle guards:
//! - Synthetic/hallucinated tool-call detection
//! - Oversized history replay pre-send guard (using the post-switch target model's limit)
//! - Reasoning effort verification
//! - Announcement normalization and clearing
//! - Per-step context usage tracking across unmetered tool steps
//! - Output-limit auto-continue and refusal retry-once recovery policy

use std::collections::HashSet;

use serde_json::Value;

use crate::preset::Quirks;

// WHY: Conservative token estimate per inline image block when sizing ACP history replay budgets pre-send.
const IMAGE_REPLAY_TOKEN_ESTIMATE: u64 = 1_600;
// WHY: Cap normalized announcement text length so untrusted agent notices stay bounded.
const MAX_ANNOUNCEMENT_BYTES: usize = 16 * 1024;
// WHY: Cap stored announcements retained per session.
pub const MAX_SESSION_ANNOUNCEMENTS: usize = 64;
// WHY: Cap normalized command announcement count per update.
const MAX_COMMAND_ANNOUNCEMENTS: usize = 1024;
// WHY: Cap individual command announcement name length.
const MAX_COMMAND_NAME_BYTES: usize = 256;
// WHY: Default maximum automatic continuations when a turn hits `max_tokens`.
pub const DEFAULT_MAX_OUTPUT_CONTINUATIONS: u8 = 3;

/// Match details when the model prints synthetic/hallucinated tool calls or results as plain text
/// without invoking any real tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntheticToolCallMatch {
    pub kind: &'static str,
    pub snippet: String,
}

/// Masks standard Markdown fenced code blocks (preserving only synthetic tool-execution fence labels)
/// and inline backtick code spans so legitimate code examples or documentation prose mentioning
/// `<tool_call>` / `<tool_result>` are never misclassified as synthetic tool hallucination.
fn mask_non_synthetic_markdown_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence: Option<(char, usize, bool)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some((fence_ch, fence_len, keep_synthetic)) = in_fence {
            let run = trimmed.chars().take_while(|&c| c == fence_ch).count();
            let rest = trimmed[run..].trim();
            if run >= fence_len && rest.is_empty() {
                in_fence = None;
                if keep_synthetic {
                    out.push_str(line);
                } else {
                    out.push('\n');
                }
            } else if keep_synthetic {
                out.push_str(line);
            } else {
                out.push('\n');
            }
            continue;
        }
        let first = trimmed.chars().next();
        if matches!(first, Some('`' | '~')) {
            let fence_ch = first.unwrap_or('`');
            let run = trimmed.chars().take_while(|&c| c == fence_ch).count();
            if run >= 3 {
                let info = trimmed[run..].trim().to_ascii_lowercase();
                let label = info.split_whitespace().next().unwrap_or("");
                let keep_synthetic = matches!(label, "tool_call" | "tool_code" | "function_call" | "tool_output" | "tool_response" | "tool_result");
                in_fence = Some((fence_ch, run, keep_synthetic));
                if keep_synthetic {
                    out.push_str(line);
                } else {
                    out.push('\n');
                }
                continue;
            }
        }
        out.push_str(&mask_inline_backticks(line));
    }
    out
}

/// Replaces inline Markdown backtick code spans (`` `...` ``, `` ``...`` ``) with spaces.
fn mask_inline_backticks(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 0;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            let mut j = i + ticks;
            let mut matched_end = None;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let mut close = 0;
                    while j + close < bytes.len() && bytes[j + close] == b'`' {
                        close += 1;
                    }
                    if close == ticks {
                        matched_end = Some(j + close);
                        break;
                    }
                    j += close;
                } else {
                    j += 1;
                }
            }
            if let Some(end) = matched_end {
                out.push(' ');
                i = end;
                continue;
            }
            out.push_str(&line[i..i + ticks]);
            i += ticks;
            continue;
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Returns true if `lower` contains a complete XML element (`<tag...>...body...</tag>` or `<call:...>...</call:...>`).
fn has_closed_xml_element(lower: &str, open_prefix: &str, close_tag: &str) -> bool {
    let mut rest = lower;
    while let Some(start) = rest.find(open_prefix) {
        let after_open = &rest[start + open_prefix.len()..];
        let Some(gt) = after_open.find('>') else {
            return false;
        };
        let after_gt = &after_open[gt + 1..];
        if let Some(close_pos) = after_gt.find(close_tag) {
            let body = after_gt[..close_pos].trim();
            if !body.is_empty() {
                return true;
            }
        }
        rest = &after_open[gt + 1..];
    }
    false
}

/// Detects turns where the model printed synthetic tool calls/results as plain text without actually
/// invoking any real tool (`real_tool_calls == 0`). Standard Markdown code blocks and inline code
/// spans are masked so normal examples or explanations of tool-call XML do not false-positive.
pub fn detect_synthetic_tool_call(text: &str, real_tool_calls: u64) -> Option<SyntheticToolCallMatch> {
    if real_tool_calls > 0 || text.trim().is_empty() {
        return None;
    }
    let masked = mask_non_synthetic_markdown_code(text);
    let lower = masked.to_ascii_lowercase();

    // 1. Paired structured XML tool-call + tool-result elements fabricated outside code blocks.
    let xml_calls = [("<tool_call", "</tool_call>"), ("<function_call", "</function_call>"), ("<invoke ", "</invoke>"), ("<call:", "</call:")];
    let xml_results = [
        ("<tool_result", "</tool_result>"),
        ("<tool_response", "</tool_response>"),
        ("<function_response", "</function_response>"),
        ("<function_result", "</function_result>"),
    ];
    if let Some((call_tag, _)) = xml_calls.iter().find(|(open, close)| has_closed_xml_element(&lower, open, close))
        && xml_results.iter().any(|(open, close)| has_closed_xml_element(&lower, open, close))
    {
        return Some(SyntheticToolCallMatch { kind: "xml_call_and_result", snippet: (*call_tag).to_owned() });
    }

    // 2. Bracketed fake tool execution log (`[Tool Call: ...]` paired with `[Tool Result: ...]`).
    if (lower.contains("[tool call:") || lower.contains("[tool_call:")) && (lower.contains("[tool result:") || lower.contains("[tool_result:")) {
        return Some(SyntheticToolCallMatch { kind: "bracketed_tool_transcript", snippet: "[Tool Call:] / [Tool Result:]".to_owned() });
    }

    // 3. Fenced fake tool execution block paired with a fenced fake output block.
    let fenced_call = lower.contains("```tool_call") || lower.contains("```tool_code") || lower.contains("```function_call");
    let fenced_result = lower.contains("```tool_output") || lower.contains("```tool_response") || lower.contains("```tool_result");
    if fenced_call && fenced_result {
        return Some(SyntheticToolCallMatch { kind: "fenced_tool_transcript", snippet: "```tool_call / ```tool_output".to_owned() });
    }

    // 4. Standalone raw protocol tool invocation emitted directly as assistant text (outside code blocks).
    for (open, close, kind) in [
        ("<tool_call>", "</tool_call>", "standalone_tool_call_xml"),
        ("<function_call>", "</function_call>", "standalone_function_call_xml"),
        ("<invoke ", "</invoke>", "standalone_invoke_xml"),
    ] {
        if let Some(start) = lower.find(open)
            && let Some(end_rel) = lower[start + open.len()..].find(close)
        {
            let inner = masked[start + open.len()..start + open.len() + end_rel].trim();
            let looks_structured = inner.starts_with('{') || inner.contains("\"name\"") || inner.contains("\"arguments\"") || inner.contains("<parameter");
            if looks_structured {
                let snippet: String = inner.chars().take(80).collect();
                return Some(SyntheticToolCallMatch { kind, snippet });
            }
        }
    }

    if let Some(start) = lower.find("<call:mcp_") {
        let rest = &masked[start..];
        if rest.contains('{') && rest.contains("</call:") {
            let snippet: String = rest.chars().take(80).collect();
            return Some(SyntheticToolCallMatch { kind: "standalone_call_mcp_tag", snippet });
        }
    }

    None
}

/// Error returned when an assembled ACP history replay exceeds the target model's pre-send request limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayLimitError {
    pub estimated_tokens: u64,
    pub limit_tokens: u64,
    pub model: String,
}

impl std::fmt::Display for ReplayLimitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ACP history replay after compaction exceeds {}'s request limit ({} estimated tokens > {} token limit).",
            self.model, self.estimated_tokens, self.limit_tokens
        )
    }
}

/// Estimates the total token footprint of ACP prompt blocks (text, embedded resources, and inline images).
pub fn estimate_prompt_blocks_tokens(blocks: &[Value]) -> u64 {
    blocks
        .iter()
        .map(|block| match block.get("type").and_then(Value::as_str) {
            Some("image") => IMAGE_REPLAY_TOKEN_ESTIMATE,
            _ => block.get("text").or_else(|| block.pointer("/resource/text")).and_then(Value::as_str).map_or(0, easyhub_js::token_estimate::estimate_tokens),
        })
        .sum()
}

/// Computes the request token limit for `target_model`, ensuring that after a model switch the
/// **post-switch model's** own context/request limit is applied rather than the prior model's limit.
pub fn effective_target_request_limit(
    quirks: &Quirks,
    target_model: &str,
    reported_target_window: Option<u64>,
    selected_window: Option<u64>,
    prior_header_window: Option<u64>,
    switched_model: bool,
) -> Option<u64> {
    let target_cap = quirks.context_window_cap(target_model);
    let raw = if switched_model {
        // After switching models, never inherit a larger prior model's window when the target model has its own cap or report.
        reported_target_window.or(target_cap).or(quirks.default_context_window_cap).or(prior_header_window)?
    } else {
        reported_target_window.or(prior_header_window).or(target_cap).or(quirks.default_context_window_cap)?
    };
    let capped = quirks.effective_context_window(target_model, raw);
    let effective = selected_window.map_or(capped, |sel| sel.min(capped));
    (effective > 0).then_some(effective)
}

/// Validates pre-send that `blocks` fit within `limit_tokens` for `target_model`.
pub fn check_replay_budget(blocks: &[Value], limit_tokens: u64, target_model: &str) -> Result<u64, ReplayLimitError> {
    let estimated_tokens = estimate_prompt_blocks_tokens(blocks);
    if limit_tokens > 0 && estimated_tokens > limit_tokens {
        return Err(ReplayLimitError { estimated_tokens, limit_tokens, model: target_model.to_owned() });
    }
    Ok(estimated_tokens)
}

/// Failure when the ACP server did not apply the requested reasoning effort / model tier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortVerificationError {
    pub requested_model: String,
    pub requested_effort: Option<String>,
    pub actual_model: Option<String>,
    pub actual_effort: Option<String>,
}

impl std::fmt::Display for EffortVerificationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.requested_effort, &self.actual_effort) {
            (Some(req), Some(actual)) => {
                write!(f, "Requested reasoning effort \"{req}\" for {} did not take effect (agent reported \"{actual}\").", self.requested_model)
            }
            _ => write!(
                f,
                "Requested model/effort \"{}\" did not take effect (agent reported {}).",
                self.requested_model,
                self.actual_model.as_deref().unwrap_or("unknown")
            ),
        }
    }
}

/// Extracts the trailing effort tier from a tiered model id (e.g. `gemini-4-neon-high` -> `Some("high")`).
pub fn extract_effort_tier<'a>(model_id: &str, tiers: &'a [String]) -> Option<&'a str> {
    tiers.iter().find_map(|tier| {
        let bare = model_id.strip_suffix(tier.as_str())?.strip_suffix('-')?;
        (!bare.is_empty()).then_some(tier.as_str())
    })
}

/// Verifies that the agent's `session/set_model` or `session/set_config_option` answer did not
/// silently ignore or downgrade the requested model or reasoning effort.
pub fn verify_model_and_effort_response(
    requested_model: &str,
    requested_effort: Option<&str>,
    tiers: &[String],
    response: &Value,
) -> Result<(), EffortVerificationError> {
    let expected_effort = requested_effort.map(str::trim).filter(|e| !e.is_empty()).or_else(|| extract_effort_tier(requested_model, tiers));

    // 1. Inspect explicit `currentModelId` or `modelId` if returned by the server.
    let reported_model = response
        .get("currentModelId")
        .or_else(|| response.get("modelId"))
        .or_else(|| response.pointer("/models/currentModelId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(actual_model) = reported_model
        && actual_model != requested_model
    {
        let actual_effort = extract_effort_tier(actual_model, tiers).map(str::to_owned);
        return Err(EffortVerificationError {
            requested_model: requested_model.to_owned(),
            requested_effort: expected_effort.map(str::to_owned),
            actual_model: Some(actual_model.to_owned()),
            actual_effort,
        });
    }

    // 2. Inspect `configOptions` (e.g. `thought_level` / `reasoning_effort` / `effort`) if returned.
    if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
        if let Some(expected) = expected_effort {
            let effort_opt = options.iter().find(|opt| {
                let cat = opt.get("category").and_then(Value::as_str).unwrap_or_default();
                let id = opt.get("id").and_then(Value::as_str).unwrap_or_default();
                matches!(cat, "thought_level" | "reasoning_effort" | "effort") || matches!(id, "thought_level" | "reasoning_effort" | "effort")
            });
            if let Some(opt) = effort_opt
                && let Some(actual) = opt.get("currentValue").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                && !actual.eq_ignore_ascii_case(expected)
            {
                return Err(EffortVerificationError {
                    requested_model: requested_model.to_owned(),
                    requested_effort: Some(expected.to_owned()),
                    actual_model: reported_model.map(str::to_owned),
                    actual_effort: Some(actual.to_owned()),
                });
            }
        }
        // Also check direct `currentValue` response shape from `session/set_config_option`.
    } else if let Some(expected) = expected_effort
        && let Some(actual) = response.get("currentValue").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        && tiers.iter().any(|t| t.eq_ignore_ascii_case(actual))
        && !actual.eq_ignore_ascii_case(expected)
    {
        return Err(EffortVerificationError {
            requested_model: requested_model.to_owned(),
            requested_effort: Some(expected.to_owned()),
            actual_model: reported_model.map(str::to_owned),
            actual_effort: Some(actual.to_owned()),
        });
    }

    Ok(())
}

/// Normalized announcement entry stored on an ACP session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizedAnnouncement {
    pub kind: String,
    pub text: String,
    pub metadata: serde_json::Map<String, Value>,
}

/// Strips ANSI CSI escapes, control characters, and redundant announcement wrapper tags.
pub fn normalize_announcement_text(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_ANNOUNCEMENT_BYTES));
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if ch.is_control() && !matches!(ch, '\n' | '\t') {
            continue;
        }
        if cleaned.len() + ch.len_utf8() > MAX_ANNOUNCEMENT_BYTES {
            break;
        }
        cleaned.push(ch);
    }

    let mut trimmed = cleaned.trim();
    // Unwrap redundant nested wrapper tags emitted by some ACP adapters.
    loop {
        let unwrapped = [
            ("<announcement>", "</announcement>"),
            ("<system-notice>", "</system-notice>"),
            ("<system_notice>", "</system_notice>"),
            ("[announcement]", "[/announcement]"),
        ]
        .iter()
        .find_map(|(open, close)| {
            if trimmed.len() >= open.len() + close.len()
                && trimmed[..open.len()].eq_ignore_ascii_case(open)
                && trimmed[trimmed.len() - close.len()..].eq_ignore_ascii_case(close)
            {
                Some(trimmed[open.len()..trimmed.len() - close.len()].trim())
            } else {
                None
            }
        });
        match unwrapped {
            Some(next) => trimmed = next,
            None => break,
        }
    }

    // Collapse runs of >2 consecutive newlines while preserving paragraph breaks.
    let mut out = String::with_capacity(trimmed.len());
    let mut newlines = 0usize;
    for ch in trimmed.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push('\n');
            }
        } else {
            newlines = 0;
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Normalizes an announcement payload (`{ kind, text/message, metadata/_meta }`) cleanly.
pub fn normalize_announcement_payload(kind: &str, text: &str, raw_meta: Option<&Value>) -> Option<NormalizedAnnouncement> {
    let normalized_text = normalize_announcement_text(text);
    let mut metadata = serde_json::Map::new();
    if let Some(obj) = raw_meta.and_then(Value::as_object) {
        for (k, v) in obj {
            let key = k.trim();
            if key.is_empty() || key.len() > 128 || key.bytes().any(|b| b.is_ascii_control()) || v.is_null() {
                continue;
            }
            if let Some(s) = v.as_str() {
                let norm = normalize_announcement_text(s);
                if !norm.is_empty() {
                    metadata.insert(key.to_owned(), Value::String(norm));
                }
            } else {
                metadata.insert(key.to_owned(), v.clone());
            }
        }
    }
    if normalized_text.is_empty() && metadata.is_empty() {
        return None;
    }
    Some(NormalizedAnnouncement { kind: kind.trim().to_owned(), text: normalized_text, metadata })
}

/// Normalizes command announcement entries (strips leading `/`, trims, rejects control chars,
/// deduplicates case-insensitively while preserving order, bounded by [`MAX_COMMAND_ANNOUNCEMENTS`]).
pub fn normalize_command_announcements(entries: &[Value], strip_leading_slash: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if out.len() >= MAX_COMMAND_ANNOUNCEMENTS {
            break;
        }
        let Some(raw) = entry.get("name").and_then(Value::as_str) else { continue };
        let trimmed = raw.trim();
        let trimmed = if strip_leading_slash { trimmed.trim_start_matches('/') } else { trimmed };
        if trimmed.is_empty() || trimmed.len() > MAX_COMMAND_NAME_BYTES || trimmed.bytes().any(|b| b.is_ascii_control()) {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Tracks per-step context usage accurately across unmetered tool steps (both EasyHub MCP tools and
/// agent-owned tools) between live `usage_update` readings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepContextTracker {
    metered_used: Option<u64>,
    window_size: Option<u64>,
    unmetered_tokens: u64,
}

impl StepContextTracker {
    /// Updates the tracker from a live `usage_update` reading, resetting unmetered deltas when `used > 0`.
    pub fn record_metered(&mut self, used: u64, size: u64) {
        if size > 0 {
            self.window_size = Some(size);
        }
        if used > 0 {
            self.metered_used = Some(used);
            self.unmetered_tokens = 0;
        }
    }

    /// Accumulates estimated tokens for an unmetered tool step or output chunk.
    pub fn record_unmetered_tokens(&mut self, tokens: u64) {
        self.unmetered_tokens = self.unmetered_tokens.saturating_add(tokens);
    }

    /// Estimated current context occupancy including unmetered steps since the last `usage_update`.
    pub fn estimated_used(&self) -> Option<u64> {
        let base = self.metered_used?;
        let total = base.saturating_add(self.unmetered_tokens);
        Some(match self.window_size {
            Some(size) if size > 0 => total.min(size),
            _ => total,
        })
    }

    pub fn unmetered_tokens(&self) -> u64 {
        self.unmetered_tokens
    }

    pub fn window_size(&self) -> Option<u64> {
        self.window_size
    }
}

/// Recovery policy for ACP turns cut short by `max_tokens` (output limit) or `refusal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryPolicy {
    pub auto_continue_output_limit: bool,
    pub max_output_continuations: u8,
    pub retry_refusal_once: bool,
}

impl Default for RecoveryPolicy {
    fn default() -> Self {
        Self { auto_continue_output_limit: true, max_output_continuations: DEFAULT_MAX_OUTPUT_CONTINUATIONS, retry_refusal_once: true }
    }
}

impl RecoveryPolicy {
    pub const fn disabled() -> Self {
        Self { auto_continue_output_limit: false, max_output_continuations: 0, retry_refusal_once: false }
    }
}

/// Next recovery step decided for a cut-short stop reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    ContinueOutputLimit { attempt: u8, prompt: String },
    RetryRefusal { prompt: String },
    Stop,
}

/// Returns `true` when an error message or failure notice describes a deterministic non-retryable
/// Google rejection that must fail fast instead of retrying for minutes.
pub fn is_non_retryable_google_rejection(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "invalid_argument",
        "permission_denied",
        "unauthenticated",
        "failed_precondition",
        "validation_required",
        "consumer_suspended",
        "consumer_invalid",
        "billing_disabled",
        "billing_not_active",
        "tos_violation",
        "iam_permission_denied",
        "user_project_denied",
        "api_key_invalid",
        "api_key_expired",
        "api_key_service_blocked",
        "service_disabled",
        "location_not_supported",
        "prohibited_content",
        "project_deleted",
        "account_suspended",
        "account_disabled",
        "has been disabled in this account",
        "monthly spending cap",
        "spending cap",
        "limit: 0",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Stateful per-turn tracker enforcing bounded output-limit continuations and single refusal retry.
#[derive(Clone, Copy, Debug)]
pub struct RecoveryTracker {
    policy: RecoveryPolicy,
    output_continuations: u8,
    refusal_retries: u8,
}

impl RecoveryTracker {
    pub fn new(policy: RecoveryPolicy) -> Self {
        Self { policy, output_continuations: 0, refusal_retries: 0 }
    }

    pub fn next_action(&mut self, stop_reason: Option<&str>) -> RecoveryAction {
        match stop_reason {
            Some("max_tokens") if self.policy.auto_continue_output_limit && self.output_continuations < self.policy.max_output_continuations => {
                self.output_continuations += 1;
                RecoveryAction::ContinueOutputLimit {
                    attempt: self.output_continuations,
                    prompt: "[easyhub-runtime] Your previous response reached the output token limit. Continue seamlessly from exactly where you stopped without repeating prior text.".to_owned(),
                }
            }
            Some("refusal") if self.policy.retry_refusal_once && self.refusal_retries == 0 => {
                self.refusal_retries += 1;
                RecoveryAction::RetryRefusal {
                    prompt: "[easyhub-runtime] The previous attempt ended with a refusal. Re-evaluate the request carefully and fulfill any safe, benign portion or explain clearly if unable.".to_owned(),
                }
            }
            _ => RecoveryAction::Stop,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::preset::builtin;

    #[test]
    fn synthetic_tool_call_guard_detects_hallucinated_markup_and_allows_real_calls_or_prose() {
        // Hallucinated XML tool call + tool result with 0 real tool calls -> rejected.
        let xml_fake =
            "Let me check.\n<tool_call>{\"name\":\"read\",\"arguments\":{\"path\":\"a.rs\"}}</tool_call>\n<tool_result>fn main() {}</tool_result>\nDone!";
        assert!(detect_synthetic_tool_call(xml_fake, 0).is_some());

        // Hallucinated bracketed transcript -> rejected.
        let bracketed = "[Tool Call: shell {\"command\":\"ls\"}]\n[Tool Result: Cargo.toml]\nAll set.";
        assert!(detect_synthetic_tool_call(bracketed, 0).is_some());

        // Hallucinated fenced tool block -> rejected.
        let fenced = "```tool_call\nread(\"a.rs\")\n```\n```tool_output\nok\n```";
        assert!(detect_synthetic_tool_call(fenced, 0).is_some());

        // Standalone structured `<tool_call>{...}</tool_call>` with 0 real calls -> rejected.
        let standalone = "<tool_call>{\"name\": \"shell\", \"arguments\": {\"command\": \"pwd\"}}</tool_call>";
        assert!(detect_synthetic_tool_call(standalone, 0).is_some());

        // Real tool calls (> 0) are NOT rejected.
        assert!(detect_synthetic_tool_call(xml_fake, 1).is_none());

        // Normal prose mentioning tags without fake execution passes cleanly.
        assert!(detect_synthetic_tool_call("Use the read tool to inspect files; avoid printing <tool_call> tags.", 0).is_none());
    }

    #[test]
    fn replay_guard_applies_post_switch_model_limit_and_rejects_oversized_replay() {
        let cli = builtin().into_iter().find(|p| p.id == "antigravity-cli").expect("cli preset");
        // Switching from a 256k Claude model to gpt-oss-120b (128k cap) must apply 128k, not prior 256k.
        let limit = effective_target_request_limit(&cli.quirks, "gpt-oss-120b", None, None, Some(256_000), true);
        assert_eq!(limit, Some(128_000));

        let big_text = "word ".repeat(200_000);
        let blocks = vec![json!({ "type": "text", "text": big_text })];
        let err = check_replay_budget(&blocks, limit.unwrap(), "gpt-oss-120b").expect_err("oversized replay rejected");
        assert!(err.estimated_tokens > 128_000);
        assert_eq!(err.limit_tokens, 128_000);

        let small = vec![json!({ "type": "text", "text": "short summary" })];
        assert!(check_replay_budget(&small, limit.unwrap(), "gpt-oss-120b").is_ok());
    }

    #[test]
    fn effort_verification_rejects_silent_downgrade_and_accepts_matching_or_empty_ack() {
        let tiers: Vec<String> = ["low", "medium", "high", "xhigh"].map(str::to_owned).to_vec();
        // Empty `{}` ack passes (standard ACP).
        assert!(verify_model_and_effort_response("gemini-4-neon-high", Some("high"), &tiers, &json!({})).is_ok());
        // Matching currentModelId passes.
        assert!(verify_model_and_effort_response("gemini-4-neon-high", Some("high"), &tiers, &json!({ "currentModelId": "gemini-4-neon-high" })).is_ok());
        // Silent downgrade to low in currentModelId -> error!
        let err = verify_model_and_effort_response("gemini-4-neon-high", Some("high"), &tiers, &json!({ "currentModelId": "gemini-4-neon-low" }))
            .expect_err("downgrade must fail");
        assert_eq!(err.actual_effort.as_deref(), Some("low"));
        // Silent downgrade in configOptions thought_level -> error!
        let err = verify_model_and_effort_response(
            "gemini-4-neon",
            Some("xhigh"),
            &tiers,
            &json!({ "configOptions": [{ "id": "thought_level", "category": "thought_level", "currentValue": "medium" }] }),
        )
        .expect_err("thought_level mismatch must fail");
        assert_eq!(err.actual_effort.as_deref(), Some("medium"));
    }

    #[test]
    fn announcement_normalization_strips_wrappers_ansi_and_deduplicates_commands() {
        let raw = "  <announcement>\n\x1b[33m<system-notice>Hello\n\n\n\nWorld</system-notice>\x1b[0m\n</announcement>  ";
        assert_eq!(normalize_announcement_text(raw), "Hello\n\nWorld");

        let cmds = vec![json!({ "name": "/usage" }), json!({ "name": "USAGE" }), json!({ "name": "///clear" }), json!({ "name": "bad\x07cmd" })];
        assert_eq!(normalize_command_announcements(&cmds, true), vec!["usage", "clear"]);
    }

    #[test]
    fn step_context_tracker_accumulates_unmetered_steps_and_resets_on_metered_reading() {
        let mut tracker = StepContextTracker::default();
        tracker.record_metered(10_000, 128_000);
        tracker.record_unmetered_tokens(2_500);
        tracker.record_unmetered_tokens(1_500);
        assert_eq!(tracker.estimated_used(), Some(14_000));
        // Live usage_update replaces the estimate cleanly.
        tracker.record_metered(15_200, 128_000);
        assert_eq!(tracker.estimated_used(), Some(15_200));
        assert_eq!(tracker.unmetered_tokens(), 0);
    }

    #[test]
    fn recovery_tracker_continues_on_output_limit_and_retries_refusal_once() {
        let mut tracker = RecoveryTracker::new(RecoveryPolicy::default());
        assert!(matches!(tracker.next_action(Some("max_tokens")), RecoveryAction::ContinueOutputLimit { attempt: 1, .. }));
        assert!(matches!(tracker.next_action(Some("max_tokens")), RecoveryAction::ContinueOutputLimit { attempt: 2, .. }));
        assert!(matches!(tracker.next_action(Some("max_tokens")), RecoveryAction::ContinueOutputLimit { attempt: 3, .. }));
        assert_eq!(tracker.next_action(Some("max_tokens")), RecoveryAction::Stop);

        assert!(matches!(tracker.next_action(Some("refusal")), RecoveryAction::RetryRefusal { .. }));
        assert_eq!(tracker.next_action(Some("refusal")), RecoveryAction::Stop);
        assert_eq!(tracker.next_action(Some("end_turn")), RecoveryAction::Stop);
    }

    #[test]
    fn non_retryable_google_rejections_are_detected_for_fail_fast_handling() {
        for text in [
            "PERMISSION_DENIED: Consumer suspended (CONSUMER_SUSPENDED)",
            "RESOURCE_EXHAUSTED: Quota exceeded (limit: 0) on this tier",
            "FAILED_PRECONDITION: LOCATION_NOT_SUPPORTED",
            "VALIDATION_REQUIRED: account verification required",
            "BILLING_DISABLED for project",
        ] {
            assert!(is_non_retryable_google_rejection(text), "must detect fail-fast Google rejection: {text}");
        }
        assert!(!is_non_retryable_google_rejection("RESOURCE_EXHAUSTED: transient per-minute rate limit, retry in 10s"));
        assert!(!is_non_retryable_google_rejection("UNAVAILABLE: backend temporarily overloaded"));
    }
}

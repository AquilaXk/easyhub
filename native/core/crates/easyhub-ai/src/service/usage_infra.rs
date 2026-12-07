//! Shared usage-source infrastructure primitives used by [`super::api_usage`] and
//! [`super::oauth_usage`]:
//! - `Retry-After` parsing and bounded exponential `retryAt` backoff.
//! - Passive response-header observation (`observe_usage_headers`) for rate-limit / quota headers.
//! - Snapshot merging for passively observed quota windows.

use chrono::DateTime;
use serde_json::Map;
use serde_json::Value;

use super::usage_normalize::jn;
use super::usage_normalize::round;

// WHY: Cap raw HTTP response body bytes accepted by usage endpoints (Fail-Closed).
pub const MAX_USAGE_RESPONSE_BYTES: usize = 1024 * 1024;
// WHY: Initial backoff duration after a transient or 429 failure without a `Retry-After` header.
pub const BASE_RETRY_BACKOFF_MS: i64 = 15_000;
// WHY: Upper bound on any `retryAt` backoff (including untrusted `Retry-After` headers).
pub const MAX_RETRY_BACKOFF_MS: i64 = 15 * 60_000;
// WHY: Bound scanned response headers during passive observation.
pub const MAX_OBSERVED_HEADERS: usize = 128;
// WHY: Bound individual observed header value lengths.
const MAX_HEADER_VALUE_BYTES: usize = 256;

/// Tracks `retryAt` backoff state for one provider or account slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetryBackoffState {
    pub consecutive_failures: u32,
    pub retry_at_ms: Option<i64>,
}

impl RetryBackoffState {
    pub fn is_backing_off(&self, now_ms: i64) -> bool {
        self.retry_at_ms.is_some_and(|retry_at| now_ms < retry_at)
    }

    pub fn retry_at(&self) -> Option<i64> {
        self.retry_at_ms
    }

    /// Records a transient/429 failure and computes the next bounded `retryAt` timestamp.
    pub fn record_failure(&mut self, now_ms: i64, retry_after_ms: Option<i64>) -> i64 {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay_ms = match retry_after_ms.filter(|ms| *ms > 0) {
            Some(explicit) => explicit.min(MAX_RETRY_BACKOFF_MS),
            None => {
                let shift = self.consecutive_failures.saturating_sub(1).min(8);
                BASE_RETRY_BACKOFF_MS.saturating_mul(1_i64 << shift).min(MAX_RETRY_BACKOFF_MS)
            }
        };
        let retry_at = now_ms.saturating_add(delay_ms);
        self.retry_at_ms = Some(retry_at);
        retry_at
    }

    /// Clears backoff state after a successful reading.
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.retry_at_ms = None;
    }
}

/// Parses an HTTP `Retry-After` header value (delta seconds or RFC 2822 date) into bounded
/// milliseconds from `now_ms`.
pub fn parse_retry_after_ms(headers: &[(String, String)], now_ms: i64) -> Option<i64> {
    let raw = find_header(headers, "retry-after")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_HEADER_VALUE_BYTES {
        return None;
    }
    if let Ok(seconds) = trimmed.parse::<u64>() {
        let ms = i64::try_from(seconds.saturating_mul(1_000)).unwrap_or(MAX_RETRY_BACKOFF_MS);
        return Some(ms.clamp(1_000, MAX_RETRY_BACKOFF_MS));
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        let delta = dt.timestamp_millis().saturating_sub(now_ms);
        if delta > 0 {
            return Some(delta.clamp(1_000, MAX_RETRY_BACKOFF_MS));
        }
    }
    None
}

/// Result of passively inspecting HTTP response headers for rate-limit / quota telemetry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObservedHeaderUsage {
    pub quota_windows: Vec<Value>,
    pub retry_after_ms: Option<i64>,
}

impl ObservedHeaderUsage {
    pub fn is_empty(&self) -> bool {
        self.quota_windows.is_empty() && self.retry_after_ms.is_none()
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().take(MAX_OBSERVED_HEADERS).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).filter(|v| v.len() <= MAX_HEADER_VALUE_BYTES)
}

fn parse_f64_header(headers: &[(String, String)], name: &str) -> Option<f64> {
    find_header(headers, name)?.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn parse_reset_ms(raw: Option<&str>) -> Option<i64> {
    let text = raw?.trim();
    if text.is_empty() || text.len() > MAX_HEADER_VALUE_BYTES {
        return None;
    }
    if let Ok(num) = text.parse::<f64>()
        && num.is_finite()
        && num > 0.0
    {
        let ms = if num < 10_000_000_000.0 { num * 1_000.0 } else { num };
        return Some(ms.round() as i64);
    }
    DateTime::parse_from_rfc3339(text).ok().map(|dt| dt.timestamp_millis())
}

fn build_window(label: &str, used_pct: f64, reset_at: Option<i64>) -> Value {
    let mut obj = Map::new();
    obj.insert("label".into(), Value::String(label.to_owned()));
    obj.insert("usedPct".into(), jn(round(used_pct.clamp(0.0, 100.0), 2)));
    if let Some(reset) = reset_at {
        obj.insert("resetAt".into(), Value::from(reset));
    }
    obj.insert("source".into(), Value::String("response-headers".into()));
    Value::Object(obj)
}

/// Passively extracts quota windows and `retry-after` hints from ordinary provider API/OAuth
/// response headers without issuing a separate usage HTTP poll.
pub fn observe_usage_headers(headers: &[(String, String)], now_ms: i64) -> ObservedHeaderUsage {
    let mut out = ObservedHeaderUsage { quota_windows: Vec::new(), retry_after_ms: parse_retry_after_ms(headers, now_ms) };

    // Anthropic unified subscription/OAuth headers (utilization is 0.0..=1.0).
    for (label, util_hdr, reset_hdr) in [
        ("5H", "anthropic-ratelimit-unified-5h-utilization", "anthropic-ratelimit-unified-5h-reset"),
        ("7D", "anthropic-ratelimit-unified-7d-utilization", "anthropic-ratelimit-unified-7d-reset"),
    ] {
        if let Some(util) = parse_f64_header(headers, util_hdr) {
            let pct = if util <= 1.0 { util * 100.0 } else { util };
            let reset = parse_reset_ms(find_header(headers, reset_hdr));
            out.quota_windows.push(build_window(label, pct, reset));
        }
    }

    // Codex / OpenAI unified quota headers (percentage 0..=100).
    for (label, pct_hdr, reset_hdr) in
        [("5H", "x-codex-primary-used-percent", "x-codex-primary-reset-at"), ("7D", "x-codex-secondary-used-percent", "x-codex-secondary-reset-at")]
    {
        if let Some(pct) = parse_f64_header(headers, pct_hdr) {
            let reset = parse_reset_ms(find_header(headers, reset_hdr));
            out.quota_windows.push(build_window(label, pct, reset));
        }
    }

    // Generic OpenAI/Anthropic/OpenRouter remaining vs limit headers (only if no unified windows were present).
    if out.quota_windows.is_empty() {
        for (label, limit_hdr, rem_hdr, reset_hdr) in [
            ("Requests", "x-ratelimit-limit-requests", "x-ratelimit-remaining-requests", "x-ratelimit-reset-requests"),
            ("Tokens", "x-ratelimit-limit-tokens", "x-ratelimit-remaining-tokens", "x-ratelimit-reset-tokens"),
            ("Requests", "anthropic-ratelimit-requests-limit", "anthropic-ratelimit-requests-remaining", "anthropic-ratelimit-requests-reset"),
            ("Tokens", "anthropic-ratelimit-tokens-limit", "anthropic-ratelimit-tokens-remaining", "anthropic-ratelimit-tokens-reset"),
        ] {
            if let (Some(limit), Some(remaining)) = (parse_f64_header(headers, limit_hdr), parse_f64_header(headers, rem_hdr))
                && limit > 0.0
                && remaining >= 0.0
            {
                let used_pct = ((limit - remaining) / limit) * 100.0;
                let reset = parse_reset_ms(find_header(headers, reset_hdr));
                out.quota_windows.push(build_window(label, used_pct, reset));
            }
        }
    }

    out
}

/// Merges passively observed quota windows into an existing snapshot (or constructs a fresh
/// header-observed snapshot when none exists yet).
pub fn merge_observed_windows(existing: Option<&Value>, provider: &str, windows: &[Value], now_ms: i64) -> Value {
    let mut doc = existing.and_then(Value::as_object).cloned().unwrap_or_default();
    doc.entry("provider".to_owned()).or_insert_with(|| Value::String(provider.to_owned()));
    doc.entry("source".to_owned()).or_insert_with(|| Value::String("response-headers".into()));
    doc.insert("cachedAt".to_owned(), Value::from(now_ms));

    let mut merged: Vec<Value> = doc.get("quotaWindows").and_then(Value::as_array).cloned().unwrap_or_default();
    for observed in windows {
        let label = observed.get("label").and_then(Value::as_str).unwrap_or("");
        if let Some(slot) = merged.iter_mut().find(|row| row.get("label").and_then(Value::as_str) == Some(label)) {
            *slot = observed.clone();
        } else {
            merged.push(observed.clone());
        }
    }
    doc.insert("quotaWindows".to_owned(), Value::Array(merged));
    Value::Object(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_backoff_uses_retry_after_and_caps_exponential_growth() {
        let mut state = RetryBackoffState::default();
        assert!(!state.is_backing_off(1_000));

        // Explicit Retry-After is honored and clamped.
        let retry_at = state.record_failure(1_000, Some(30_000));
        assert_eq!(retry_at, 31_000);
        assert!(state.is_backing_off(30_999));
        assert!(!state.is_backing_off(31_000));

        // Huge untrusted Retry-After is clamped to MAX_RETRY_BACKOFF_MS.
        let clamped = parse_retry_after_ms(&[("Retry-After".into(), "999999999".into())], 1_000);
        assert_eq!(clamped, Some(MAX_RETRY_BACKOFF_MS));

        // Exponential growth caps at MAX_RETRY_BACKOFF_MS and resets on success.
        let mut exp = RetryBackoffState::default();
        assert_eq!(exp.record_failure(0, None), BASE_RETRY_BACKOFF_MS);
        assert_eq!(exp.record_failure(0, None), BASE_RETRY_BACKOFF_MS * 2);
        for _ in 0..16 {
            assert!(exp.record_failure(0, None) <= MAX_RETRY_BACKOFF_MS);
        }
        exp.record_success();
        assert_eq!(exp.consecutive_failures, 0);
        assert_eq!(exp.retry_at(), None);
    }

    #[test]
    fn observes_anthropic_codex_and_generic_rate_limit_headers() {
        let headers = vec![
            ("anthropic-ratelimit-unified-5h-utilization".into(), "0.42".into()),
            ("anthropic-ratelimit-unified-5h-reset".into(), "1700003600".into()),
            ("Retry-After".into(), "12".into()),
        ];
        let observed = observe_usage_headers(&headers, 1_700_000_000_000);
        assert_eq!(observed.retry_after_ms, Some(12_000));
        assert_eq!(observed.quota_windows.len(), 1);
        assert_eq!(observed.quota_windows[0]["label"], "5H");
        assert_eq!(observed.quota_windows[0]["usedPct"], 42.0);
        assert_eq!(observed.quota_windows[0]["resetAt"], 1_700_003_600_000_i64);

        let generic = vec![("x-ratelimit-limit-requests".into(), "100".into()), ("x-ratelimit-remaining-requests".into(), "25".into())];
        let g = observe_usage_headers(&generic, 1_000);
        assert_eq!(g.quota_windows.len(), 1);
        assert_eq!(g.quota_windows[0]["label"], "Requests");
        assert_eq!(g.quota_windows[0]["usedPct"], 75.0);
    }
}

//! Automatic quota fallback, chunk-safe quota-exhaustion notice detection, in-progress turn work
//! handover, and cache-aware fallback stickiness (including unloaded worker resume preservation).

use std::collections::HashMap;

use easyhub_protocol::ThreadId;
use serde_json::Value;
use serde_json::json;

use crate::preset::Quirks;

// WHY: Session header key preserving an active fallback across unloaded worker restarts/resumes.
pub const FALLBACK_SESSION_KEY: &str = "acpFallback";
// WHY: Default prompt-cache warm window (5 minutes) during which a working fallback stays sticky even after primary reset.
pub const DEFAULT_CACHE_WARM_TTL_MS: i64 = 5 * 60 * 1000;
// WHY: Upper bound on buffered candidate notice bytes held before flushing so streaming latency stays bounded.
const MAX_QUOTA_NOTICE_BUFFER_BYTES: usize = 4096;
// WHY: Default fallback block duration when a quota notice gives no explicit reset timestamp (15 minutes).
const DEFAULT_FALLBACK_BLOCK_MS: i64 = 15 * 60 * 1000;

/// Target fallback route (provider + model + optional effort).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackRoute {
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
}

impl FallbackRoute {
    pub fn to_json(&self) -> Value {
        json!({
            "provider": self.provider,
            "model": self.model,
            "effort": self.effort,
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let provider = value.get("provider")?.as_str()?.trim().to_owned();
        let model = value.get("model")?.as_str()?.trim().to_owned();
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        let effort = value.get("effort").and_then(Value::as_str).map(str::trim).filter(|e| !e.is_empty()).map(str::to_owned);
        Some(Self { provider, model, effort })
    }
}

/// Reason a turn stays on a fallback route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackReason {
    /// Primary model is currently quota-exhausted and has not yet reset or refilled.
    PrimaryBlocked,
    /// Primary model has reset/refilled, but this session's fallback prompt cache is still warm.
    WarmCacheSticky,
    /// Resumed an unloaded worker that already had an active fallback session.
    UnloadedWorkerPreserved,
}

/// Routing verdict for a session/turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    UsePrimary,
    UseFallback { route: FallbackRoute, reason: FallbackReason },
}

/// Persisted per-session fallback state so resuming an unloaded worker preserves its active fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFallbackState {
    pub primary_provider: String,
    pub primary_model: String,
    pub fallback: FallbackRoute,
    pub primary_reset_at_ms: Option<i64>,
    pub last_used_at_ms: i64,
    pub cache_warm_until_ms: i64,
    pub cache_ttl_ms: i64,
    pub unloaded: bool,
}

impl SessionFallbackState {
    pub fn to_json(&self) -> Value {
        json!({
            "primaryProvider": self.primary_provider,
            "primaryModel": self.primary_model,
            "fallback": self.fallback.to_json(),
            "primaryResetAtMs": self.primary_reset_at_ms,
            "lastUsedAtMs": self.last_used_at_ms,
            "cacheWarmUntilMs": self.cache_warm_until_ms,
            "cacheTtlMs": self.cache_ttl_ms,
            "unloaded": self.unloaded,
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            primary_provider: value.get("primaryProvider")?.as_str()?.trim().to_owned(),
            primary_model: value.get("primaryModel")?.as_str()?.trim().to_owned(),
            fallback: FallbackRoute::from_json(value.get("fallback")?)?,
            primary_reset_at_ms: value.get("primaryResetAtMs").and_then(Value::as_i64),
            last_used_at_ms: value.get("lastUsedAtMs").and_then(Value::as_i64).unwrap_or(0),
            cache_warm_until_ms: value.get("cacheWarmUntilMs").and_then(Value::as_i64).unwrap_or(0),
            cache_ttl_ms: value.get("cacheTtlMs").and_then(Value::as_i64).filter(|v| *v > 0).unwrap_or(DEFAULT_CACHE_WARM_TTL_MS),
            unloaded: value.get("unloaded").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// Request parameters for activating a quota fallback route.
#[derive(Clone, Debug)]
pub struct FallbackActivation<'a> {
    pub thread: Option<&'a ThreadId>,
    pub primary_provider: &'a str,
    pub primary_model: &'a str,
    pub fallback: FallbackRoute,
    pub reset_at_ms: Option<i64>,
    pub now_ms: i64,
    pub cache_ttl_ms: Option<i64>,
}

/// Active route-level fallback redirecting NEW sessions away from an exhausted primary until reset/refill.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActivePrimaryFallback {
    fallback: FallbackRoute,
    reset_at_ms: i64,
    activated_at_ms: i64,
    cache_ttl_ms: i64,
}

/// Tracks configured fallback routes, active primary quota fallbacks (for new sessions), and
/// per-session cache-warm stickiness (including preservation across unloaded worker resume).
#[derive(Clone, Debug, Default)]
pub struct FallbackTracker {
    /// Configured fallback route by `(primary_provider, primary_model)` (or `(primary_provider, "*")`).
    configured: HashMap<(String, String), FallbackRoute>,
    /// Active quota-exhausted primary blocks steering new sessions onto the fallback until reset.
    active_primaries: HashMap<(String, String), ActivePrimaryFallback>,
    /// Per-thread active fallback sessions (preserved across `unloaded` / `release_idle`).
    sessions: HashMap<ThreadId, SessionFallbackState>,
}

impl FallbackTracker {
    /// Registers the fallback route for `(primary_provider, primary_model)` (use `"*"` for a provider-wide default).
    pub fn configure(&mut self, primary_provider: impl Into<String>, primary_model: impl Into<String>, fallback: FallbackRoute) {
        self.configured.insert((primary_provider.into(), primary_model.into()), fallback);
    }

    /// Looks up the configured fallback route for `(primary_provider, primary_model)`.
    pub fn configured_for(&self, primary_provider: &str, primary_model: &str) -> Option<FallbackRoute> {
        self.configured
            .get(&(primary_provider.to_owned(), primary_model.to_owned()))
            .or_else(|| self.configured.get(&(primary_provider.to_owned(), "*".to_owned())))
            .cloned()
    }

    /// Activates quota fallback for `(primary_provider, primary_model)` on `thread` (if any) and for
    /// all new sessions until `reset_at_ms` (or a default window if no reset time was given).
    pub fn activate(&mut self, activation: FallbackActivation<'_>) -> SessionFallbackState {
        let FallbackActivation { thread, primary_provider, primary_model, fallback, reset_at_ms, now_ms, cache_ttl_ms } = activation;
        let ttl = cache_ttl_ms.filter(|v| *v > 0).unwrap_or(DEFAULT_CACHE_WARM_TTL_MS);
        let effective_reset = reset_at_ms.filter(|&r| r > now_ms).unwrap_or(now_ms + DEFAULT_FALLBACK_BLOCK_MS);
        self.active_primaries.insert(
            (primary_provider.to_owned(), primary_model.to_owned()),
            ActivePrimaryFallback { fallback: fallback.clone(), reset_at_ms: effective_reset, activated_at_ms: now_ms, cache_ttl_ms: ttl },
        );
        let session_state = SessionFallbackState {
            primary_provider: primary_provider.to_owned(),
            primary_model: primary_model.to_owned(),
            fallback,
            primary_reset_at_ms: Some(effective_reset),
            last_used_at_ms: now_ms,
            cache_warm_until_ms: now_ms + ttl,
            cache_ttl_ms: ttl,
            unloaded: false,
        };
        if let Some(thread) = thread {
            self.sessions.insert(thread.clone(), session_state.clone());
        }
        session_state
    }

    /// Refreshes the warm prompt cache deadline for `thread`'s active fallback session after a turn or cache hit.
    pub fn record_cache_activity(&mut self, thread: &ThreadId, now_ms: i64) {
        if let Some(state) = self.sessions.get_mut(thread) {
            state.last_used_at_ms = now_ms;
            state.cache_warm_until_ms = now_ms + state.cache_ttl_ms;
            state.unloaded = false;
        }
    }

    /// Marks `thread` as unloaded while preserving its active fallback state for transparent resume.
    pub fn mark_unloaded(&mut self, thread: &ThreadId) {
        if let Some(state) = self.sessions.get_mut(thread) {
            state.unloaded = true;
        }
    }

    /// Drops `thread`'s fallback state when the thread is permanently closed/deleted.
    pub fn forget_thread(&mut self, thread: &ThreadId) {
        self.sessions.remove(thread);
    }

    /// Returns `thread`'s active fallback state (if any).
    pub fn session_state(&self, thread: &ThreadId) -> Option<&SessionFallbackState> {
        self.sessions.get(thread)
    }

    /// Immediately clears a primary route's quota block (e.g. after live quota refill unblocking)
    /// so NEW sessions use the primary right away, while existing sessions with a warm fallback cache
    /// remain sticky until their cache cools.
    pub fn clear_primary_block(&mut self, primary_provider: &str, primary_model: Option<&str>) {
        match primary_model {
            Some(model) => {
                self.active_primaries.remove(&(primary_provider.to_owned(), model.to_owned()));
                for state in self.sessions.values_mut() {
                    if state.primary_provider == primary_provider && state.primary_model == model {
                        state.primary_reset_at_ms = None;
                    }
                }
            }
            None => {
                self.active_primaries.retain(|(provider, _), _| provider != primary_provider);
                for state in self.sessions.values_mut() {
                    if state.primary_provider == primary_provider {
                        state.primary_reset_at_ms = None;
                    }
                }
            }
        }
    }

    /// Decides whether `thread` (or a new session when `thread` is `None`) should run on the primary
    /// route or stay on/start on the fallback route.
    pub fn resolve(
        &mut self,
        thread: Option<&ThreadId>,
        primary_provider: &str,
        primary_model: &str,
        persisted_session: Option<&SessionFallbackState>,
        now_ms: i64,
    ) -> RouteDecision {
        // Hydrate an unloaded worker's persisted fallback state when returning to memory.
        if let (Some(thread), Some(persisted)) = (thread, persisted_session)
            && !self.sessions.contains_key(thread)
            && persisted.primary_provider == primary_provider
            && persisted.primary_model == primary_model
        {
            let mut hydrated = persisted.clone();
            hydrated.unloaded = true;
            self.sessions.insert(thread.clone(), hydrated);
        }

        let primary_still_blocked =
            self.active_primaries.get(&(primary_provider.to_owned(), primary_model.to_owned())).filter(|active| active.reset_at_ms > now_ms).cloned();

        // 1. Existing session already on a working fallback.
        if let Some(thread) = thread
            && let Some(state) = self.sessions.get(thread).cloned()
            && state.primary_provider == primary_provider
            && state.primary_model == primary_model
        {
            let session_blocked = primary_still_blocked.is_some() || state.primary_reset_at_ms.is_some_and(|reset| reset > now_ms);
            if session_blocked {
                return RouteDecision::UseFallback { route: state.fallback, reason: FallbackReason::PrimaryBlocked };
            }
            // Primary reset/refilled: keep using the working fallback while its prompt cache is warm
            // or while resuming an unloaded worker that still has a warm/preserved fallback context.
            if now_ms < state.cache_warm_until_ms {
                let reason = if state.unloaded { FallbackReason::UnloadedWorkerPreserved } else { FallbackReason::WarmCacheSticky };
                return RouteDecision::UseFallback { route: state.fallback, reason };
            }
            if state.unloaded {
                // Preserve the active fallback across the unload boundary even after wall time passes,
                // clearing `unloaded` only once the worker explicitly moves back after a cold idle turn.
                if let Some(entry) = self.sessions.get_mut(thread) {
                    entry.unloaded = false;
                }
                return RouteDecision::UseFallback { route: state.fallback, reason: FallbackReason::UnloadedWorkerPreserved };
            }
            // Primary is open and fallback cache is cold: return cleanly to primary.
            self.sessions.remove(thread);
            return RouteDecision::UsePrimary;
        }

        // 2. New session on a currently blocked primary: start directly on the fallback until reset.
        if let Some(active) = primary_still_blocked {
            let state = SessionFallbackState {
                primary_provider: primary_provider.to_owned(),
                primary_model: primary_model.to_owned(),
                fallback: active.fallback.clone(),
                primary_reset_at_ms: Some(active.reset_at_ms),
                last_used_at_ms: now_ms,
                cache_warm_until_ms: now_ms + active.cache_ttl_ms,
                cache_ttl_ms: active.cache_ttl_ms,
                unloaded: false,
            };
            if let Some(thread) = thread {
                self.sessions.insert(thread.clone(), state);
            }
            return RouteDecision::UseFallback { route: active.fallback, reason: FallbackReason::PrimaryBlocked };
        }

        // Prune expired primary entry if present.
        self.active_primaries.remove(&(primary_provider.to_owned(), primary_model.to_owned()));
        RouteDecision::UsePrimary
    }
}

/// Summary of one completed tool call accumulated before a mid-turn quota fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedToolWork {
    pub tool_name: String,
    pub summary: String,
}

/// Accumulated in-progress turn work handed over when switching to a fallback model mid-turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnWorkSnapshot {
    pub partial_text: String,
    pub completed_tools: Vec<CompletedToolWork>,
}

impl TurnWorkSnapshot {
    pub fn is_empty(&self) -> bool {
        self.partial_text.trim().is_empty() && self.completed_tools.is_empty()
    }
}

/// Builds the handover prompt for a fallback model so it continues the in-progress turn without
/// repeating work already completed on the primary model.
pub fn build_fallback_handoff_prompt(original_blocks: &[Value], snapshot: &TurnWorkSnapshot, primary_model: &str) -> Vec<Value> {
    let mut blocks = Vec::new();
    let mut handoff = format!(
        "[easyhub-runtime] The primary model ({primary_model}) reached its quota limit during this turn. Continue and complete the user's request below."
    );
    if !snapshot.completed_tools.is_empty() {
        handoff.push_str("\n\nAlready-completed tool work (do not repeat unnecessarily):");
        for item in &snapshot.completed_tools {
            let summary = item.summary.trim();
            if summary.is_empty() {
                handoff.push_str(&format!("\n- {}", item.tool_name));
            } else {
                handoff.push_str(&format!("\n- {}: {}", item.tool_name, summary));
            }
        }
    }
    if !snapshot.partial_text.trim().is_empty() {
        handoff.push_str("\n\nPartial output already drafted before quota limit:\n");
        handoff.push_str(snapshot.partial_text.trim());
    }
    blocks.push(json!({ "type": "text", "text": handoff }));
    blocks.extend(original_blocks.iter().cloned());
    blocks
}

/// Detects quota/rate-limit exhaustion wording in failure notices, RPC errors, or tool errors.
pub fn is_quota_exhaustion_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("resource_exhausted")
        || lower.contains("quota exceeded")
        || lower.contains("quota exhausted")
        || lower.contains("quota limit")
        || lower.contains("usage limit reached")
        || lower.contains("rate limit exceeded")
        || lower.contains("rate_limit_exceeded")
        || lower.contains("too many requests")
        || lower.contains("capacity exhausted")
        || lower.contains("out of quota")
        || lower.contains("limit reached for this model")
        || lower.contains("(code 429)")
        || lower.contains("status 429")
        || lower.contains("http 429")
}

/// Result of feeding one streamed text chunk into [`QuotaNoticeBuffer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkScan {
    /// Text safe to stream immediately to the user surface (may be empty while buffering a candidate notice).
    Emit(String),
    /// A complete failure/quota notice was captured before any of it reached the user surface.
    CapturedNotice { emit_before: String, notice: String, is_quota: bool },
}

#[derive(Clone, Debug)]
struct CapturedNoticeState {
    raw: String,
    is_quota: bool,
    prefixed_by_mark: bool,
}

/// Incrementally buffers potential failure/quota notices across split stream chunks BEFORE emitting
/// broken output to the user surface.
#[derive(Clone, Debug, Default)]
pub struct QuotaNoticeBuffer {
    pending: String,
    captured: Option<CapturedNoticeState>,
    emitted_any_text: bool,
}

impl QuotaNoticeBuffer {
    /// Feeds `chunk` into the buffer, returning either safe text to emit now or a captured notice.
    pub fn push(&mut self, quirks: &Quirks, chunk: &str) -> ChunkScan {
        if chunk.is_empty() {
            return ChunkScan::Emit(String::new());
        }
        let mut emit_before = String::new();
        // If we already captured a notice earlier and new non-empty text arrives after it:
        // - A marked quota notice stays captured (absorbing trailing notice tail).
        // - An unprefixed candidate or non-quota notice followed by further prose is normal reply text
        //   (e.g., an assistant discussing gRPC `RESOURCE_EXHAUSTED` or HTTP 429) and MUST be flushed!
        if let Some(prev) = self.captured.take() {
            if prev.is_quota && prev.prefixed_by_mark {
                self.captured = Some(prev);
                return ChunkScan::Emit(String::new());
            }
            emit_before.push_str(&prev.raw);
            self.emitted_any_text = true;
        }

        self.pending.push_str(chunk);

        if let Some(mark) = quirks.failure_mark.as_deref() {
            let prefix = format!("\n{mark} ");
            // Fast path: check if a failure notice starts somewhere inside `self.pending`.
            if let Some(notice_start) = find_potential_notice_start(&self.pending, mark) {
                if notice_start > 0 {
                    emit_before.push_str(&self.pending[..notice_start]);
                    self.pending.drain(..notice_start);
                    if !emit_before.trim().is_empty() {
                        self.emitted_any_text = true;
                    }
                }
                // Check if `self.pending` now holds a complete `\n<mark> <msg>\n`.
                if let Some(said) = quirks.failure_notice(&self.pending) {
                    let is_quota = is_quota_exhaustion_text(&said);
                    let raw = std::mem::take(&mut self.pending);
                    self.captured = Some(CapturedNoticeState { raw, is_quota, prefixed_by_mark: true });
                    return ChunkScan::CapturedNotice { emit_before, notice: said, is_quota };
                }
                // Check if a complete line ended with `\n` and is a notice (even if followed by nothing or trailing bytes).
                if let Some(after_prefix) = self.pending.strip_prefix(&prefix)
                    && let Some(nl) = after_prefix.find('\n')
                {
                    let line_end = prefix.len() + nl + 1;
                    let candidate = &self.pending[..line_end];
                    if let Some(said) = quirks.failure_notice(candidate) {
                        let is_quota = is_quota_exhaustion_text(&said);
                        let raw = self.pending[..line_end].to_owned();
                        self.pending.drain(..line_end);
                        self.captured = Some(CapturedNoticeState { raw, is_quota, prefixed_by_mark: true });
                        return ChunkScan::CapturedNotice { emit_before, notice: said, is_quota };
                    }
                }
                // Still a valid prefix of `\n<mark> <msg>\n` within byte cap -> keep buffering!
                if self.pending.len() <= MAX_QUOTA_NOTICE_BUFFER_BYTES && could_become_failure_notice(&self.pending, mark) {
                    return ChunkScan::Emit(emit_before);
                }
            }
        }

        // Only catch raw unprefixed quota notices when NO normal reply text has been emitted yet
        // (anchored at the very start of the reply) so normal prose mentioning `RESOURCE_EXHAUSTED`
        // or `quota exceeded` is never swallowed or misclassified.
        if !self.emitted_any_text && emit_before.trim().is_empty() && is_anchored_raw_quota_prefix(&self.pending) {
            if is_quota_exhaustion_text(&self.pending) && self.pending.ends_with('\n') {
                let notice = self.pending.trim().to_owned();
                let raw = std::mem::take(&mut self.pending);
                self.captured = Some(CapturedNoticeState { raw, is_quota: true, prefixed_by_mark: false });
                return ChunkScan::CapturedNotice { emit_before, notice, is_quota: true };
            }
            if self.pending.len() <= MAX_QUOTA_NOTICE_BUFFER_BYTES && !self.pending.contains('\n') {
                return ChunkScan::Emit(emit_before);
            }
        }

        emit_before.push_str(&std::mem::take(&mut self.pending));
        if !emit_before.trim().is_empty() {
            self.emitted_any_text = true;
        }
        ChunkScan::Emit(emit_before)
    }

    /// Flushes any buffered non-quota text when non-text events (tool calls, reasoning, plan) arrive.
    pub fn flush_non_quota(&mut self) -> String {
        let mut out = String::new();
        if let Some(prev) = self.captured.take() {
            if prev.is_quota && prev.prefixed_by_mark {
                self.captured = Some(prev);
            } else {
                out.push_str(&prev.raw);
            }
        }
        if !self.pending.is_empty() {
            out.push_str(&std::mem::take(&mut self.pending));
        }
        if !out.trim().is_empty() {
            self.emitted_any_text = true;
        }
        out
    }

    /// Finishes the turn: returns `(captured_notice, is_quota, trailing_text_to_emit)`.
    /// Marked failure notices (`quirks.failure_mark`) with explicit quota wording are reported as quota
    /// failures; unprefixed raw quota notices and non-quota failure notices are only treated as failures
    /// when `has_usage` is false (unbilled error) so normal billed prose is never misclassified.
    pub fn finish(&mut self, quirks: &Quirks, has_usage: bool) -> (Option<String>, bool, String) {
        if let Some(prev) = self.captured.take() {
            let mut trailing = std::mem::take(&mut self.pending);
            if prev.is_quota && prev.prefixed_by_mark {
                let msg = quirks.failure_notice(&prev.raw).unwrap_or_else(|| prev.raw.trim().to_owned());
                return (Some(msg), true, String::new());
            }
            if prev.is_quota && !prev.prefixed_by_mark && !has_usage && !self.emitted_any_text && trailing.trim().is_empty() {
                return (Some(prev.raw.trim().to_owned()), true, String::new());
            }
            if !has_usage
                && trailing.is_empty()
                && let Some(msg) = quirks.failure_notice(&prev.raw)
            {
                let is_quota = is_quota_exhaustion_text(&msg);
                return (Some(msg), is_quota, String::new());
            }
            let mut combined = prev.raw;
            combined.push_str(&trailing);
            trailing.clear();
            return (None, false, combined);
        }
        let pending = std::mem::take(&mut self.pending);
        if !pending.is_empty() {
            let trimmed = pending.trim();
            if let Some(mark) = quirks.failure_mark.as_deref()
                && let Some(rest) = trimmed.strip_prefix(mark).and_then(|s| s.strip_prefix(' '))
                && !rest.trim().is_empty()
                && !rest.contains('\n')
                && (is_quota_exhaustion_text(rest) || !has_usage)
            {
                return (Some(rest.trim().to_owned()), is_quota_exhaustion_text(rest), String::new());
            }
            if !self.emitted_any_text && !has_usage && is_anchored_raw_quota_prefix(trimmed) && is_quota_exhaustion_text(trimmed) {
                return (Some(trimmed.to_owned()), true, String::new());
            }
        }
        (None, false, pending)
    }

    /// Returns whether a confirmed quota-exhaustion notice has been detected.
    pub fn detected_quota_notice(&self) -> Option<&str> {
        self.captured.as_ref().filter(|c| c.is_quota && (c.prefixed_by_mark || !self.emitted_any_text)).map(|c| c.raw.as_str())
    }
}

fn find_potential_notice_start(buf: &str, mark: &str) -> Option<usize> {
    let full_prefix = format!("\n{mark} ");
    if let Some(pos) = buf.find(&full_prefix) {
        return Some(pos);
    }
    // Check if the tail of `buf` is a prefix of `full_prefix` (e.g. `"\n"` or `"\n⚠"` or `"\n⚠"` partial UTF-8 char).
    for (idx, _) in buf.char_indices() {
        let tail = &buf[idx..];
        if full_prefix.starts_with(tail) {
            return Some(idx);
        }
    }
    None
}

fn could_become_failure_notice(buf: &str, mark: &str) -> bool {
    let full_prefix = format!("\n{mark} ");
    if full_prefix.starts_with(buf) {
        return true;
    }
    if let Some(after) = buf.strip_prefix(&full_prefix) {
        // Still on the same single line waiting for the closing `\n`.
        return !after.contains('\n');
    }
    false
}

/// Anchored check: true only when the start of the unbilled reply begins with (or is a strict
/// partial prefix of) a raw standalone quota error line.
fn is_anchored_raw_quota_prefix(buf: &str) -> bool {
    let trimmed = buf.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const PREFIXES: [&str; 4] = ["error: resource_exhausted", "resource_exhausted", "quota exceeded", "quota exhausted"];
    PREFIXES.iter().any(|prefix| lower.starts_with(prefix) || (prefix.starts_with(&lower) && lower.len() >= 6))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::builtin;

    fn cli_quirks() -> Quirks {
        builtin().into_iter().find(|p| p.id == "antigravity-cli").expect("cli preset").quirks
    }

    #[test]
    fn split_chunk_quota_notice_is_captured_before_emitting_broken_output() {
        let quirks = cli_quirks();
        let mut buf = QuotaNoticeBuffer::default();
        let mut emitted = String::new();

        // Notice split across 5 chunks after normal text.
        for chunk in ["Hello!", "\n", "⚠", " Quota exceeded", " for gemini-4-neon (code 429)\n"] {
            match buf.push(&quirks, chunk) {
                ChunkScan::Emit(text) => emitted.push_str(&text),
                ChunkScan::CapturedNotice { emit_before, notice, is_quota } => {
                    emitted.push_str(&emit_before);
                    assert!(is_quota, "must classify as quota exhaustion: {notice}");
                    assert!(notice.contains("Quota exceeded"), "{notice}");
                }
            }
        }
        assert_eq!(emitted, "Hello!", "broken quota notice text must never leak to user surface");
        let (notice, is_quota, trailing) = buf.finish(&quirks, false);
        assert!(is_quota);
        assert!(notice.as_deref().is_some_and(|n| n.contains("Quota exceeded")));
        assert!(trailing.is_empty());
    }

    #[test]
    fn fallback_tracker_keeps_warm_cache_sticky_and_preserves_unloaded_worker() {
        let mut tracker = FallbackTracker::default();
        let primary_provider = "acp-antigravity";
        let primary_model = "gemini-4-neon";
        let fb = FallbackRoute { provider: "acp-antigravity-cli".into(), model: "claude-sonnet-5-5".into(), effort: Some("high".into()) };
        tracker.configure(primary_provider, primary_model, fb.clone());

        let now = 1_700_000_000_000;
        let reset = now + 600_000; // resets in 10 minutes
        let t1 = ThreadId::from("thread-1");
        let t2 = ThreadId::from("thread-2");

        // Activate fallback on thread-1 due to quota exhaustion.
        let persisted = tracker.activate(FallbackActivation {
            thread: Some(&t1),
            primary_provider,
            primary_model,
            fallback: fb.clone(),
            reset_at_ms: Some(reset),
            now_ms: now,
            cache_ttl_ms: Some(300_000),
        });

        // New session thread-2 starts directly on the fallback before reset.
        assert_eq!(
            tracker.resolve(Some(&t2), primary_provider, primary_model, None, now + 60_000),
            RouteDecision::UseFallback { route: fb.clone(), reason: FallbackReason::PrimaryBlocked }
        );

        // Thread-1 keeps using fallback at now + 500_000, refreshing warm cache until now + 800_000.
        tracker.record_cache_activity(&t1, now + 500_000);

        // At now + 650_000 (AFTER primary reset at now + 600_000):
        // - Thread-1 stays on fallback because its prompt cache is still warm until now + 800_000!
        assert_eq!(
            tracker.resolve(Some(&t1), primary_provider, primary_model, None, now + 650_000),
            RouteDecision::UseFallback { route: fb.clone(), reason: FallbackReason::WarmCacheSticky }
        );
        // - Brand-new thread-3 (no warm fallback cache) returns to primary!
        let t3 = ThreadId::from("thread-3");
        assert_eq!(tracker.resolve(Some(&t3), primary_provider, primary_model, None, now + 650_000), RouteDecision::UsePrimary);

        // Once thread-1's fallback cache cools (now + 850_000), thread-1 returns to primary.
        assert_eq!(tracker.resolve(Some(&t1), primary_provider, primary_model, None, now + 850_000), RouteDecision::UsePrimary);

        // Unloaded worker resume preserves active fallback even after restart via persisted header state.
        let t4 = ThreadId::from("thread-4");
        let roundtrip = SessionFallbackState::from_json(&persisted.to_json()).expect("roundtrip");
        let mut fresh_tracker = FallbackTracker::default();
        assert_eq!(
            fresh_tracker.resolve(Some(&t4), primary_provider, primary_model, Some(&roundtrip), now + 650_000),
            RouteDecision::UseFallback { route: fb, reason: FallbackReason::UnloadedWorkerPreserved }
        );
    }

    #[test]
    fn fallback_handoff_prompt_preserves_accumulated_work() {
        let original = vec![json!({ "type": "text", "text": "Fix the bug in parser.rs" })];
        let snap = TurnWorkSnapshot {
            partial_text: "I located the off-by-one bug in parser.rs.".into(),
            completed_tools: vec![CompletedToolWork { tool_name: "read".into(), summary: "read parser.rs lines 1-50".into() }],
        };
        let prompt = build_fallback_handoff_prompt(&original, &snap, "gemini-4-neon");
        assert_eq!(prompt.len(), 2);
        let handoff = prompt[0]["text"].as_str().unwrap();
        assert!(handoff.contains("gemini-4-neon"));
        assert!(handoff.contains("read parser.rs lines 1-50"));
        assert!(handoff.contains("off-by-one bug"));
        assert_eq!(prompt[1]["text"], "Fix the bug in parser.rs");
    }
}

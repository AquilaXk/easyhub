//! Bounded nested tool call recorder (`NestedCallRecorder`) for `codemode` execution:
//! tracks UI events tagged with `parentToolCallId` and aggregates nested token/cost usage
//! while enforcing strict memory bounds (`maxCalls=256`, `maxArgBytesPerCall=8 KiB`,
//! `maxArgBytesTotal=32 KiB`, `maxErrorChars=500`).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Instant;

use easyhub_protocol::ToolCallId;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;

use crate::protocol::WorkerError;
use crate::protocol::WorkerErrorCode;

// WHY: Hard cap on nested tool calls per codemode run to bound latency, UI payload, and memory.
pub const DEFAULT_MAX_CALLS: usize = 256;
// WHY: Caps recorded argument preview per nested call at 8 KiB.
pub const DEFAULT_MAX_ARG_BYTES_PER_CALL: usize = 8 * 1024;
// WHY: Caps cumulative recorded argument bytes across all nested calls in one run at 32 KiB.
pub const DEFAULT_MAX_ARG_BYTES_TOTAL: usize = 32 * 1024;
// WHY: Caps recorded error string length per nested call at 500 Unicode scalar characters.
pub const DEFAULT_MAX_ERROR_CHARS: usize = 500;

/// Configuration bounds for [`NestedCallRecorder`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RecorderLimits {
    pub max_calls: usize,
    pub max_arg_bytes_per_call: usize,
    pub max_arg_bytes_total: usize,
    pub max_error_chars: usize,
}

impl Default for RecorderLimits {
    fn default() -> Self {
        Self {
            max_calls: DEFAULT_MAX_CALLS,
            max_arg_bytes_per_call: DEFAULT_MAX_ARG_BYTES_PER_CALL,
            max_arg_bytes_total: DEFAULT_MAX_ARG_BYTES_TOTAL,
            max_error_chars: DEFAULT_MAX_ERROR_CHARS,
        }
    }
}

/// Token and USD cost usage aggregated across nested calls (e.g. nested `agent`/`explore`/MCP calls).
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NestedUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

impl NestedUsage {
    pub fn is_empty(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_write_tokens == 0
            && self.total_tokens == 0
            && self.cost_usd == 0.0
    }

    /// Accumulates `other` using saturating integer addition and finite non-negative USD addition.
    pub fn add(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(other.cache_write_tokens);
        let delta_total = if other.total_tokens > 0 {
            other.total_tokens
        } else {
            other.input_tokens.saturating_add(other.output_tokens).saturating_add(other.cache_read_tokens).saturating_add(other.cache_write_tokens)
        };
        self.total_tokens = self.total_tokens.saturating_add(delta_total);
        if other.cost_usd.is_finite() && other.cost_usd > 0.0 {
            self.cost_usd += other.cost_usd;
        }
    }

    /// Extracts optional nested token/cost usage reported in a nested tool's `ToolOutput.meta`.
    pub fn from_tool_meta(meta: Option<&Value>) -> Option<Self> {
        let obj = meta?.as_object()?;
        let usage_obj = obj.get("usage").and_then(Value::as_object).or_else(|| obj.get("nestedUsage").and_then(Value::as_object)).unwrap_or(obj);
        let u64_field = |keys: &[&str]| keys.iter().find_map(|k| usage_obj.get(*k).and_then(Value::as_u64)).unwrap_or(0);
        let input_tokens = u64_field(&["inputTokens", "input_tokens", "promptTokens", "prompt_tokens"]);
        let output_tokens = u64_field(&["outputTokens", "output_tokens", "completionTokens", "completion_tokens"]);
        let cache_read_tokens = u64_field(&["cacheReadTokens", "cache_read_tokens", "cacheReadInputTokens"]);
        let cache_write_tokens = u64_field(&["cacheWriteTokens", "cache_write_tokens", "cacheCreationInputTokens"]);
        let total_tokens = u64_field(&["totalTokens", "total_tokens"]);
        let cost_usd = ["costUsd", "cost_usd", "totalCostUsd", "cost"]
            .iter()
            .find_map(|k| usage_obj.get(*k).or_else(|| obj.get(*k)).and_then(Value::as_f64))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        let parsed = Self { input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, total_tokens, cost_usd };
        (!parsed.is_empty()).then_some(parsed)
    }
}

/// Lifecycle UI event emitted for each nested `tools.<id>` call, correlated via `parentToolCallId`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum NestedCallEvent {
    #[serde(rename_all = "camelCase")]
    Started { parent_tool_call_id: String, call_id: String, tool: String, args: String, args_truncated: bool },
    #[serde(rename_all = "camelCase")]
    Finished {
        parent_tool_call_id: String,
        call_id: String,
        tool: String,
        is_error: bool,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<NestedUsage>,
    },
}

/// Non-blocking sink notified whenever a nested call starts or finishes.
pub trait NestedCallObserver: Send + Sync {
    fn on_event(&self, event: NestedCallEvent);
}

/// One bounded nested call entry retained for UI metadata inspection.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NestedCallRecord {
    pub parent_tool_call_id: String,
    pub call_id: String,
    pub tool: String,
    pub args: String,
    pub args_truncated: bool,
    pub finished: bool,
    pub is_error: bool,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<NestedUsage>,
}

/// Aggregated snapshot of all nested calls recorded during a `codemode` execution.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NestedCallSummary {
    pub parent_tool_call_id: String,
    pub total_calls: usize,
    pub failed_calls: usize,
    pub arg_bytes_recorded: usize,
    pub nested_usage: NestedUsage,
    pub calls: Vec<NestedCallRecord>,
}

/// Token handed back by [`NestedCallRecorder::begin_call`] and consumed by [`NestedCallRecorder::finish_call`].
pub struct NestedCallToken {
    index: usize,
    call_id: String,
    tool: String,
    started_at: Instant,
}

impl NestedCallToken {
    pub fn call_id(&self) -> &str {
        &self.call_id
    }
}

struct RecorderState {
    next_seq: usize,
    arg_bytes_recorded: usize,
    nested_usage: NestedUsage,
    calls: Vec<NestedCallRecord>,
}

/// Thread-safe, bounded nested call recorder correlated to one parent `codemode` tool call.
pub struct NestedCallRecorder {
    parent_tool_call_id: String,
    limits: RecorderLimits,
    observer: Option<Arc<dyn NestedCallObserver>>,
    state: Mutex<RecorderState>,
}

impl NestedCallRecorder {
    pub fn new(parent_tool_call_id: &ToolCallId, limits: RecorderLimits, observer: Option<Arc<dyn NestedCallObserver>>) -> Self {
        Self {
            parent_tool_call_id: parent_tool_call_id.as_str().to_owned(),
            limits,
            observer,
            state: Mutex::new(RecorderState { next_seq: 0, arg_bytes_recorded: 0, nested_usage: NestedUsage::default(), calls: Vec::new() }),
        }
    }

    pub fn parent_tool_call_id(&self) -> &str {
        &self.parent_tool_call_id
    }

    /// Admits and records the start of a nested call. Fails closed when `max_calls` is reached.
    pub fn begin_call(&self, tool: &str, args: &Value) -> Result<NestedCallToken, WorkerError> {
        let serialized_args = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_owned());
        let event = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.calls.len() >= self.limits.max_calls {
                return Err(WorkerError::new(
                    WorkerErrorCode::ToolCallLimitExceeded,
                    format!("nested tool call limit reached ({} calls)", self.limits.max_calls),
                ));
            }
            state.next_seq += 1;
            let seq = state.next_seq;
            let call_id = format!("{}:nested:{seq}", self.parent_tool_call_id);
            let remaining_total = self.limits.max_arg_bytes_total.saturating_sub(state.arg_bytes_recorded);
            let per_call_budget = self.limits.max_arg_bytes_per_call.min(remaining_total);
            let (bounded_args, args_truncated) = truncate_utf8_bytes(&serialized_args, per_call_budget);
            state.arg_bytes_recorded = state.arg_bytes_recorded.saturating_add(bounded_args.len());

            let index = state.calls.len();
            state.calls.push(NestedCallRecord {
                parent_tool_call_id: self.parent_tool_call_id.clone(),
                call_id: call_id.clone(),
                tool: tool.to_owned(),
                args: bounded_args.clone(),
                args_truncated,
                finished: false,
                is_error: false,
                duration_ms: 0,
                error: None,
                usage: None,
            });
            (
                NestedCallToken { index, call_id: call_id.clone(), tool: tool.to_owned(), started_at: Instant::now() },
                NestedCallEvent::Started {
                    parent_tool_call_id: self.parent_tool_call_id.clone(),
                    call_id,
                    tool: tool.to_owned(),
                    args: bounded_args,
                    args_truncated,
                },
            )
        };
        if let Some(observer) = &self.observer {
            observer.on_event(event.1);
        }
        Ok(event.0)
    }

    /// Completes a previously started nested call, bounding error chars and aggregating usage.
    pub fn finish_call(&self, token: NestedCallToken, is_error: bool, error: Option<&str>, usage: Option<NestedUsage>) {
        let duration_ms = token.started_at.elapsed().as_millis() as u64;
        let bounded_error = error.map(|msg| truncate_chars(msg, self.limits.max_error_chars));
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(usage) = &usage {
                state.nested_usage.add(usage);
            }
            if let Some(record) = state.calls.get_mut(token.index) {
                record.finished = true;
                record.is_error = is_error;
                record.duration_ms = duration_ms;
                record.error = bounded_error.clone();
                record.usage = usage;
            }
        }
        if let Some(observer) = &self.observer {
            observer.on_event(NestedCallEvent::Finished {
                parent_tool_call_id: self.parent_tool_call_id.clone(),
                call_id: token.call_id,
                tool: token.tool,
                is_error,
                duration_ms,
                error: bounded_error,
                usage,
            });
        }
    }

    /// Records additional nested token/cost usage directly into the aggregate total.
    pub fn record_usage(&self, usage: NestedUsage) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.nested_usage.add(&usage);
    }

    /// Produces a deterministic, bounded summary of all recorded nested calls.
    pub fn summary(&self) -> NestedCallSummary {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let failed_calls = state.calls.iter().filter(|c| c.is_error).count();
        NestedCallSummary {
            parent_tool_call_id: self.parent_tool_call_id.clone(),
            total_calls: state.calls.len(),
            failed_calls,
            arg_bytes_recorded: state.arg_bytes_recorded,
            nested_usage: state.nested_usage,
            calls: state.calls.clone(),
        }
    }

    /// Builds the `ToolOutput.meta` payload (carried to UI items, never model text).
    pub fn to_meta_json(&self) -> Value {
        let summary = self.summary();
        json!({ "codemode": summary })
    }
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    if max_bytes == 0 {
        return (String::new(), true);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    input.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CollectObserver(Mutex<Vec<NestedCallEvent>>);

    impl NestedCallObserver for CollectObserver {
        fn on_event(&self, event: NestedCallEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[test]
    fn enforces_max_calls_arg_byte_caps_error_char_cap_and_usage_aggregation() {
        let observer = Arc::new(CollectObserver(Mutex::new(Vec::new())));
        let parent = ToolCallId::from("call-parent-1");
        let recorder = NestedCallRecorder::new(&parent, RecorderLimits::default(), Some(observer.clone()));

        // Oversized per-call argument (> 8 KiB) is truncated at 8 KiB.
        let big_arg = json!({ "blob": "a".repeat(20_000) });
        let tok1 = recorder.begin_call("read", &big_arg).expect("call 1");
        let long_err = "e".repeat(900);
        recorder.finish_call(
            tok1,
            true,
            Some(&long_err),
            Some(NestedUsage { input_tokens: 100, output_tokens: 50, cache_read_tokens: 20, cache_write_tokens: 0, total_tokens: 170, cost_usd: 0.0025 }),
        );

        // Next four 8 KiB calls saturate the 32 KiB total arg budget; the 5th gets 0 arg bytes.
        for _ in 0..4 {
            let tok = recorder.begin_call("grep", &big_arg).expect("budget call");
            recorder.finish_call(
                tok,
                false,
                None,
                Some(NestedUsage { input_tokens: 10, output_tokens: 5, cache_read_tokens: 0, cache_write_tokens: 0, total_tokens: 0, cost_usd: 0.0005 }),
            );
        }

        let summary = recorder.summary();
        assert_eq!(summary.parent_tool_call_id, "call-parent-1");
        assert_eq!(summary.total_calls, 5);
        assert_eq!(summary.failed_calls, 1);
        assert!(summary.calls[0].args.len() <= DEFAULT_MAX_ARG_BYTES_PER_CALL);
        assert!(summary.calls[0].args_truncated);
        assert_eq!(summary.calls[0].error.as_deref().map(|s| s.chars().count()), Some(DEFAULT_MAX_ERROR_CHARS));
        assert!(summary.arg_bytes_recorded <= DEFAULT_MAX_ARG_BYTES_TOTAL);
        assert!(summary.calls[4].args.is_empty());
        assert!(summary.calls[4].args_truncated);
        assert_eq!(summary.nested_usage.input_tokens, 140);
        assert_eq!(summary.nested_usage.output_tokens, 70);
        assert_eq!(summary.nested_usage.total_tokens, 230);
        assert!((summary.nested_usage.cost_usd - 0.0045).abs() < 1e-9);

        let events = observer.0.lock().unwrap();
        assert_eq!(events.len(), 10);
        assert!(matches!(&events[0], NestedCallEvent::Started { parent_tool_call_id, .. } if parent_tool_call_id == "call-parent-1"));
        assert!(matches!(&events[1], NestedCallEvent::Finished { parent_tool_call_id, is_error: true, .. } if parent_tool_call_id == "call-parent-1"));
    }

    #[test]
    fn refuses_call_beyond_256_max_calls_fail_closed() {
        let parent = ToolCallId::from("call-cap");
        let recorder = NestedCallRecorder::new(&parent, RecorderLimits::default(), None);
        for _ in 0..DEFAULT_MAX_CALLS {
            let tok = recorder.begin_call("list", &json!({})).expect("within limit");
            recorder.finish_call(tok, false, None, None);
        }
        let err = recorder.begin_call("list", &json!({})).err().expect("257th call must fail closed");
        assert_eq!(err.code, WorkerErrorCode::ToolCallLimitExceeded);
    }

    #[test]
    fn extracts_usage_from_tool_meta_ignoring_nan() {
        let meta = json!({ "usage": { "inputTokens": 42, "outputTokens": 18, "costUsd": 0.001 } });
        let parsed = NestedUsage::from_tool_meta(Some(&meta)).expect("parsed");
        assert_eq!(parsed.input_tokens, 42);
        assert_eq!(parsed.output_tokens, 18);
        assert!((parsed.cost_usd - 0.001).abs() < 1e-12);

        let mut acc = NestedUsage::default();
        acc.add(&NestedUsage { cost_usd: f64::NAN, ..Default::default() });
        acc.add(&NestedUsage { cost_usd: f64::INFINITY, ..Default::default() });
        acc.add(&NestedUsage { cost_usd: -5.0, ..Default::default() });
        assert_eq!(acc.cost_usd, 0.0);
    }
}

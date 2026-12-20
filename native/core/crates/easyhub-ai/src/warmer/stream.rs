//! The warm's SSE stream (`providers/anthropic-cache-warm.mjs` `readCacheWarmStream`): read until
//! the usage is known and the first content block starts (the prefix was read and the cache
//! refreshed before any content), or until the message ends. Usage reaches `on_usage` as it
//! arrives, so a warm that fails after the provider accepted it is still accounted.

use easyhub_core_api::domain::provider::{ProviderError, TransportFault};
use serde_json::Value;

use crate::providers::anthropic::errors::classify_stream_error;
use crate::transport::link::BodyStream;

pub use easyhub_core_api::domain::cache_warm::{WarmFailure, WarmUsage};

fn reported_cost(value: &Value) -> Option<f64> {
    if value.is_null() || value.as_str().is_some_and(|s| easyhub_js::js_trim(s).is_empty()) {
        return None;
    }
    let n = easyhub_js::to_number(value);
    (n.is_finite() && n >= 0.0).then_some(n)
}

/// `updateTurnUsage(usage, raw)`: an omitted field keeps the earlier report, an explicit zero
/// replaces it.
fn update_usage(usage: &mut WarmUsage, raw: &Value) {
    let present = |value: Option<&Value>| value.filter(|v| !v.is_null()).map(easyhub_js::to_number);
    if let Some(v) = present(raw.get("input_tokens")) {
        usage.input = v;
    }
    if let Some(v) = present(raw.get("output_tokens")) {
        usage.output = v;
        usage.output_known = true;
    }
    if let Some(v) = present(raw.get("cache_read_input_tokens")) {
        usage.cached = v;
    }
    if let Some(v) = present(raw.get("cache_creation_input_tokens")) {
        usage.cache_write = v;
    }
    if let Some(v) = present(raw.get("cache_creation").and_then(|c| c.get("ephemeral_1h_input_tokens"))) {
        usage.cache_write_1h = Some(v);
    }
    if let Some(cost) = raw.get("cost").and_then(reported_cost) {
        usage.cost_usd = Some(cost);
    }
    usage.prompt_tokens = Some(usage.input + usage.cached + usage.cache_write);
}

/// `TextDecoder` in stream mode: a character split across chunks is held until it completes.
#[derive(Default)]
struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    out.push_str(text);
                    self.pending.clear();
                    return out;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&self.pending[..valid]));
                    match error.error_len() {
                        Some(bad) => {
                            out.push('\u{fffd}');
                            self.pending.drain(..valid + bad);
                        }
                        None => {
                            self.pending.drain(..valid);
                            return out;
                        }
                    }
                }
            }
        }
    }
}

/// JavaScript truthiness of a parsed value.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}

/// `_anthropicSseError(event, { display: 'Anthropic cache warm' })`'s text.
fn sse_error_text(event: &Value) -> String {
    let payload = event.get("error").filter(|e| e.is_object() || e.is_array()).unwrap_or(event);
    let truthy = |value: Option<&'_ Value>| -> Option<Value> { value.filter(|v| js_truthy(v)).cloned() };
    let kind = truthy(payload.get("type")).or_else(|| truthy(event.get("type"))).map_or_else(|| "error".to_owned(), |v| easyhub_js::value_to_string(&v));
    let message = truthy(payload.get("message")).map_or_else(|| "Anthropic SSE error".to_owned(), |v| easyhub_js::value_to_string(&v));
    format!("Anthropic cache warm SSE error {kind}: {message}")
}

/// How a read ended badly: the text and the classified error of an SSE error event.
type Ended = (String, Option<ProviderError>);

/// _anthropicSseError: the event's wire status and type, worded for the warm.
fn sse_error(event: &Value) -> Ended {
    let message = sse_error_text(event);
    let mut error = classify_stream_error(event);
    error.message.clone_from(&message);
    (message, Some(error))
}

/// Reads a warm's response body. `on_chunk` hears every chunk that did not end the read (the idle
/// watchdog); a failure carries `usage` as reported before it (`None` when none was).
pub async fn read_cache_warm_stream(
    body: &mut dyn BodyStream,
    on_usage: &mut (dyn FnMut(&WarmUsage) + Send),
    on_chunk: &mut (dyn FnMut(bool) + Send),
) -> Result<WarmUsage, WarmFailure> {
    let mut usage = WarmUsage::default();
    let mut reported = false;
    match read_frames(body, &mut usage, &mut reported, on_usage, on_chunk).await {
        Ok(()) => Ok(usage),
        Err((message, error)) => Err(WarmFailure { message, error, usage: reported.then_some(usage) }),
    }
}

async fn read_frames(
    body: &mut dyn BodyStream,
    usage: &mut WarmUsage,
    reported: &mut bool,
    on_usage: &mut (dyn FnMut(&WarmUsage) + Send),
    on_chunk: &mut (dyn FnMut(bool) + Send),
) -> Result<(), Ended> {
    let mut decoder = Utf8Stream::default();
    let mut buffer = String::new();
    let mut report = |raw: Option<&Value>, usage: &mut WarmUsage, reported: &mut bool| {
        let Some(raw) = raw.filter(|r| r.is_object() || r.is_array()) else { return };
        update_usage(usage, raw);
        *reported = true;
        on_usage(usage);
    };
    loop {
        let chunk = match body.next().await {
            None => return Ok(()),
            Some(Ok(bytes)) => bytes,
            Some(Err(fault)) => return Err((fault_text(&fault), None)),
        };
        let mut scan_start = if buffer.ends_with('\n') { buffer.len() - 1 } else { buffer.len() };
        buffer.push_str(&decoder.push(&chunk));
        let mut consumed = 0usize;
        while let Some(rel_cut) = buffer[scan_start..].find("\n\n") {
            let cut = scan_start + rel_cut;
            let frame = &buffer[consumed..cut];
            consumed = cut + 2;
            scan_start = consumed;
            let data = frame.split('\n').filter_map(|line| line.strip_prefix("data:").map(easyhub_js::js_trim_start)).collect::<Vec<_>>().join("\n");
            if data.is_empty() {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(&data) else { continue };
            if event.is_null() {
                return Err(("Cannot read properties of null (reading 'type')".to_owned(), None));
            }
            let errored = event.get("type").and_then(Value::as_str) == Some("error") || event.get("error").is_some_and(js_truthy);
            if errored {
                return Err(sse_error(&event));
            }
            match event.get("type").and_then(Value::as_str) {
                Some("message_start") => report(event.get("message").and_then(|m| m.get("usage")), usage, reported),
                Some("message_delta") => report(event.get("usage"), usage, reported),
                // The prefix was read (and the cache refreshed) before any content, or the message ended. The rest of the
                // one-token answer is already on its way: read off once the body is let go, not cancelled.
                Some("content_block_start") if *reported => {
                    body.drain_on_drop();
                    return Ok(());
                }
                Some("message_stop") => {
                    body.drain_on_drop();
                    return Ok(());
                }
                _ => {}
            }
        }
        if consumed > 0 {
            buffer.drain(..consumed);
        }
        on_chunk(*reported);
    }
}

fn fault_text(fault: &TransportFault) -> String {
    format!("The stream failed: {fault}")
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use async_trait::async_trait;

    use super::*;

    struct ChunkStream {
        chunks: VecDeque<bytes::Bytes>,
        drained: bool,
    }

    #[async_trait]
    impl BodyStream for ChunkStream {
        async fn next(&mut self) -> Option<Result<bytes::Bytes, TransportFault>> {
            self.chunks.pop_front().map(Ok)
        }

        fn drain_on_drop(&mut self) {
            self.drained = true;
        }
    }

    #[tokio::test]
    async fn multi_frame_single_chunk_and_split_delimiter_report_all_usage_and_drain_on_stop() {
        let mut first = String::new();
        for _ in 0..32 {
            first.push_str("data: {\"type\":\"ping\"}\n\n");
        }
        first.push_str("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"cache_read_input_tokens\":10}}}\n");
        let second = "\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":2,\"cache_creation_input_tokens\":3}}\n\ndata: {\"type\":\"content_block_start\"}\n\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":99}}\n\n";
        let mut body = ChunkStream { chunks: VecDeque::from([bytes::Bytes::from(first), bytes::Bytes::from_static(second.as_bytes())]), drained: false };
        let mut usage_events = 0usize;
        let mut chunk_events = 0usize;
        let usage = read_cache_warm_stream(&mut body, &mut |_| usage_events += 1, &mut |_| chunk_events += 1).await.expect("warm stream succeeds");
        assert!(body.drained);
        assert_eq!(usage_events, 2);
        assert_eq!(chunk_events, 1);
        assert_eq!(usage.input, 5.0);
        assert_eq!(usage.cached, 10.0);
        assert_eq!(usage.cache_write, 3.0);
        assert_eq!(usage.output, 2.0);
    }
}

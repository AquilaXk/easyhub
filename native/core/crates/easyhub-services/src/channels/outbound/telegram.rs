//! Telegram outbound IM channel via Bot API long-polling (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/telegram.py` (MIT; see `NOTICE.md`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    ChannelError, ChannelUnavailable, DEFAULT_CHANNEL_BACKOFF, DEFAULT_CHANNEL_HTTP_TIMEOUT, DeliveryReceipt, InboundChannelEvent, InboundEventSink,
    MAX_CHANNEL_BACKOFF, OutboundChannel, OutboundMessage, WorkerSlot, build_channel_http_client, classify_channel_send_error, read_bounded_response,
    validate_http_base_url_with, wait_backoff_or_cancel,
};

// WHY: Telegram Bot API caps plain sendMessage text at 4096 UTF-16 code units.
pub const TELEGRAM_MAX_MESSAGE_LENGTH: usize = 4096;

// WHY: Caps long-polling HTTP timeout so stop() cancels cleanly within daemon shutdown budgets.
pub const TELEGRAM_POLL_TIMEOUT_SECS: u64 = 25;

// WHY: Default Bot API base URL; overridable in tests for offline mock verification.
pub const TELEGRAM_DEFAULT_API_BASE: &str = "https://api.telegram.org";

#[derive(Clone, PartialEq, Eq)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub poll_interval: Duration,
    pub poll_timeout_secs: u64,
    pub allowed_chat_ids: Vec<String>,
    /// Explicit test-only opt-in permitting plaintext loopback `http` Bot API URLs.
    pub allow_insecure_loopback: bool,
}

impl std::fmt::Debug for TelegramConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramConfig")
            .field("bot_token", &"[REDACTED]")
            .field("api_base_url", &self.api_base_url)
            .field("http_timeout", &self.http_timeout)
            .field("poll_interval", &self.poll_interval)
            .field("poll_timeout_secs", &self.poll_timeout_secs)
            .field("allowed_chat_ids", &self.allowed_chat_ids)
            .field("allow_insecure_loopback", &self.allow_insecure_loopback)
            .finish()
    }
}

impl TelegramConfig {
    pub fn new(bot_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            api_base_url: TELEGRAM_DEFAULT_API_BASE.to_owned(),
            http_timeout: DEFAULT_CHANNEL_HTTP_TIMEOUT,
            poll_interval: Duration::from_millis(250),
            poll_timeout_secs: TELEGRAM_POLL_TIMEOUT_SECS,
            allowed_chat_ids: Vec::new(),
            allow_insecure_loopback: false,
        }
    }

    pub fn validate(&self) -> Result<(), ChannelError> {
        let token = self.bot_token.as_str();
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b'\\' | b'?' | b'#' | b'%')) {
            return Err(ChannelError::InvalidConfig("telegram bot_token must be non-empty, trimmed, and URL-path safe"));
        }
        if self.http_timeout.is_zero() || self.poll_interval.is_zero() {
            return Err(ChannelError::InvalidConfig("telegram timeouts and poll_interval must be non-zero"));
        }
        validate_http_base_url_with(
            &self.api_base_url,
            self.allow_insecure_loopback,
            "telegram api_base_url must use https (or http loopback when allow_insecure_loopback is enabled)",
        )?;
        Ok(())
    }
}

/// Splits `text` into chunks fitting within `max_utf16_units` UTF-16 code units (Telegram's unit).
pub fn split_utf16_chunks(text: &str, max_utf16_units: usize) -> Vec<String> {
    if text.is_empty() || max_utf16_units == 0 {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut units = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let width = ch.len_utf16();
        if units + width > max_utf16_units && byte_idx > start {
            chunks.push(text[start..byte_idx].to_owned());
            start = byte_idx;
            units = 0;
        }
        units += width;
    }
    if start < text.len() {
        chunks.push(text[start..].to_owned());
    }
    chunks
}

/// Telegram long-polling outbound adapter requiring no inbound webhook or public IP.
pub struct TelegramOutboundChannel {
    config: TelegramConfig,
    client: reqwest::Client,
    poll_client: reqwest::Client,
    sink: Option<Arc<dyn InboundEventSink>>,
    slot: WorkerSlot,
}

impl TelegramOutboundChannel {
    pub fn new(config: TelegramConfig) -> Result<Self, ChannelError> {
        Self::new_with_sink(config, None)
    }

    pub fn new_with_sink(config: TelegramConfig, sink: Option<Arc<dyn InboundEventSink>>) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        let poll_timeout = config.http_timeout.max(Duration::from_secs(config.poll_timeout_secs.saturating_add(5)));
        let poll_client = build_channel_http_client(poll_timeout)?;
        Ok(Self { config, client, poll_client, sink, slot: WorkerSlot::new() })
    }

    fn endpoint(&self, method: &str) -> String {
        telegram_endpoint(&self.config.api_base_url, &self.config.bot_token, method)
    }

    /// Executes one long-polling `getUpdates` probe to verify Bot API connectivity.
    pub async fn poll_once(&self, offset: Option<i64>) -> Result<Vec<Value>, ChannelError> {
        poll_telegram_updates(&self.client, &self.endpoint("getUpdates"), offset, 0).await
    }
}

fn telegram_endpoint(api_base_url: &str, bot_token: &str, method: &str) -> String {
    let base = api_base_url.trim_end_matches('/');
    format!("{base}/bot{bot_token}/{method}")
}

async fn poll_telegram_updates(client: &reqwest::Client, url: &str, offset: Option<i64>, timeout_secs: u64) -> Result<Vec<Value>, ChannelError> {
    let mut payload = json!({ "timeout": timeout_secs });
    if let Some(off) = offset
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("offset".to_owned(), json!(off));
    }
    let response = client.post(url).json(&payload).send().await.map_err(|err| classify_channel_send_error("telegram", &err, "getUpdates transport failed"))?;
    let status = response.status().as_u16();
    let body = read_bounded_response("telegram", response).await?;
    if status == 429 {
        let retry_after = parse_telegram_retry_after(&body).unwrap_or(5);
        return Err(ChannelError::RateLimited { channel: "telegram", retry_after_secs: retry_after });
    }
    if status != 200 {
        return Err(ChannelError::PlatformRejected { channel: "telegram", status, detail: "getUpdates failed".to_owned() });
    }
    let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
        channel: "telegram",
        status,
        detail: "invalid JSON response".to_owned(),
    })?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ChannelError::PlatformRejected { channel: "telegram", status, detail: "API returned ok=false".to_owned() });
    }
    Ok(parsed.get("result").and_then(Value::as_array).cloned().unwrap_or_default())
}

fn json_id_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_telegram_update(update: &Value, allowed_chat_ids: &[String]) -> Option<(i64, Option<InboundChannelEvent>)> {
    let update_id = update.get("update_id")?.as_i64()?;
    let msg = update.get("message").or_else(|| update.get("edited_message"));
    let Some(msg) = msg else {
        return Some((update_id, None));
    };
    if msg.get("from").and_then(|f| f.get("is_bot")).and_then(Value::as_bool) == Some(true) {
        return Some((update_id, None));
    }
    let Some(chat_id) = msg.get("chat").and_then(|c| c.get("id")).and_then(json_id_string) else {
        return Some((update_id, None));
    };
    // Fail closed when allowlist is empty or unmatched.
    if allowed_chat_ids.is_empty() || !allowed_chat_ids.iter().any(|allowed| allowed == &chat_id) {
        return Some((update_id, None));
    }
    let Some(text) = msg.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned) else {
        return Some((update_id, None));
    };
    let sender_id = msg.get("from").and_then(|f| f.get("id")).and_then(json_id_string).unwrap_or_else(|| chat_id.clone());
    let message_id = msg.get("message_id").and_then(json_id_string).unwrap_or_else(|| update_id.to_string());
    let thread_ts = msg.get("message_thread_id").and_then(json_id_string);
    Some((update_id, Some(InboundChannelEvent { channel: "telegram".to_owned(), chat_id, thread_ts, sender_id, message_id, text })))
}

async fn process_telegram_updates(
    updates: &[Value],
    offset: &mut Option<i64>,
    allowed_chat_ids: &[String],
    sink: Option<&Arc<dyn InboundEventSink>>,
    cancel: &CancellationToken,
) {
    for update in updates {
        if cancel.is_cancelled() {
            break;
        }
        let Some((update_id, event)) = parse_telegram_update(update, allowed_chat_ids) else {
            continue;
        };
        let next = update_id.saturating_add(1);
        *offset = Some(offset.map_or(next, |prev| prev.max(next)));
        if let (Some(event), Some(sink)) = (event, sink)
            && let Err(err) = sink.dispatch(event).await
        {
            tracing::warn!(channel = "telegram", error = %err, "inbound event sink rejected update");
        }
    }
}

fn parse_telegram_retry_after(body: &[u8]) -> Option<u64> {
    let parsed: Value = serde_json::from_slice(body).ok()?;
    parsed.get("parameters")?.get("retry_after")?.as_u64()
}

#[async_trait]
impl OutboundChannel for TelegramOutboundChannel {
    fn name(&self) -> &'static str {
        "telegram"
    }

    fn is_running(&self) -> bool {
        self.slot.is_running()
    }

    async fn start(&self) -> Result<(), ChannelError> {
        let Some(expected_gen) = self.slot.begin_start() else {
            return Ok(());
        };
        // Verify outbound long-polling path before marking the channel live, preserving any initial updates.
        let initial_updates = self.poll_once(None).await?;
        let poll_client = self.poll_client.clone();
        let url = self.endpoint("getUpdates");
        let poll_interval = self.config.poll_interval;
        let poll_timeout_secs = self.config.poll_timeout_secs;
        let allowed_chat_ids = self.config.allowed_chat_ids.clone();
        let sink = self.sink.clone();

        self.slot.finish_start_task_with(
            "telegram",
            expected_gen,
            || {},
            move |cancel, _| async move {
                let mut offset: Option<i64> = None;
                process_telegram_updates(&initial_updates, &mut offset, &allowed_chat_ids, sink.as_ref(), &cancel).await;
                let mut backoff = DEFAULT_CHANNEL_BACKOFF;
                loop {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let result = tokio::select! {
                        () = cancel.cancelled() => break,
                        res = poll_telegram_updates(&poll_client, &url, offset, poll_timeout_secs) => res,
                    };
                    match result {
                        Ok(updates) => {
                            backoff = DEFAULT_CHANNEL_BACKOFF;
                            if updates.is_empty() {
                                tokio::select! {
                                    () = cancel.cancelled() => break,
                                    () = easyhub_rt::time::sleep(poll_interval) => {}
                                }
                            } else {
                                process_telegram_updates(&updates, &mut offset, &allowed_chat_ids, sink.as_ref(), &cancel).await;
                            }
                        }
                        Err(ChannelError::RateLimited { retry_after_secs, .. }) => {
                            let wait = Duration::from_secs(retry_after_secs).min(MAX_CHANNEL_BACKOFF);
                            let mut one_shot = wait;
                            if !wait_backoff_or_cancel(&cancel, &mut one_shot, MAX_CHANNEL_BACKOFF).await {
                                break;
                            }
                        }
                        Err(err) => {
                            tracing::warn!(channel = "telegram", error = %err, "getUpdates loop failed; backing off");
                            if !wait_backoff_or_cancel(&cancel, &mut backoff, MAX_CHANNEL_BACKOFF).await {
                                break;
                            }
                        }
                    }
                }
            },
        )
    }

    async fn stop(&self, timeout: Duration) -> Result<(), ChannelError> {
        self.slot.stop("telegram", timeout).await
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError> {
        if !self.is_running() {
            return Err(ChannelError::Unavailable(ChannelUnavailable::new("telegram", "channel is not running")));
        }
        if msg.chat_id.trim().is_empty() {
            return Err(ChannelError::PlatformRejected { channel: "telegram", status: 400, detail: "chat_id must be non-empty".to_owned() });
        }
        let chunks = split_utf16_chunks(&msg.text, TELEGRAM_MAX_MESSAGE_LENGTH);
        if chunks.is_empty() {
            return Ok(DeliveryReceipt { channel: "telegram", chunks_sent: 0, platform_message_ids: Vec::new() });
        }
        let mut ids = Vec::with_capacity(chunks.len());
        for chunk in &chunks {
            let mut payload = json!({
                "chat_id": msg.chat_id,
                "text": chunk,
            });
            if let Some(thread_ts) = msg.thread_ts.as_deref().and_then(|t| t.parse::<i64>().ok())
                && let Some(obj) = payload.as_object_mut()
            {
                obj.insert("message_thread_id".to_owned(), json!(thread_ts));
            }
            let response = self
                .client
                .post(self.endpoint("sendMessage"))
                .json(&payload)
                .send()
                .await
                .map_err(|err| classify_channel_send_error("telegram", &err, "sendMessage transport failed"))?;
            let status = response.status().as_u16();
            let body = read_bounded_response("telegram", response).await?;
            if status == 429 {
                let retry_after = parse_telegram_retry_after(&body).unwrap_or(5);
                return Err(ChannelError::RateLimited { channel: "telegram", retry_after_secs: retry_after });
            }
            if status != 200 {
                return Err(ChannelError::PlatformRejected { channel: "telegram", status, detail: "sendMessage rejected".to_owned() });
            }
            let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
                channel: "telegram",
                status,
                detail: "invalid sendMessage JSON".to_owned(),
            })?;
            if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(ChannelError::PlatformRejected { channel: "telegram", status, detail: "sendMessage ok=false".to_owned() });
            }
            let msg_id = parsed.get("result").and_then(|r| r.get("message_id")).and_then(Value::as_i64).map(|n| n.to_string()).unwrap_or_default();
            ids.push(msg_id);
        }
        Ok(DeliveryReceipt { channel: "telegram", chunks_sent: chunks.len(), platform_message_ids: ids })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Request, Response, StatusCode};
    use hyper_util::rt::TokioIo;
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    async fn start_mock_telegram() -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                tokio::spawn(async move {
                    let svc = service_fn(|req: Request<hyper::body::Incoming>| async move {
                        let path = req.uri().path().to_owned();
                        let (status, body) = if path.ends_with("/getUpdates") {
                            (StatusCode::OK, r#"{"ok":true,"result":[]}"#)
                        } else if path.ends_with("/sendMessage") {
                            (StatusCode::OK, r#"{"ok":true,"result":{"message_id":777}}"#)
                        } else {
                            (StatusCode::NOT_FOUND, r#"{"ok":false}"#)
                        };
                        Ok::<_, hyper::Error>(
                            Response::builder().status(status).header("content-type", "application/json").body(Full::new(Bytes::from(body))).unwrap(),
                        )
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn utf16_chunking_counts_surrogate_pairs_accurately() {
        // Each emoji takes 2 UTF-16 code units.
        let emojis = "😀".repeat(5);
        let chunks = split_utf16_chunks(&emojis, 4);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0], "😀😀");
        assert_eq!(chunks[1], "😀😀");
        assert_eq!(chunks[2], "😀");
    }

    #[tokio::test]
    async fn telegram_adapter_polls_sends_and_stops_cleanly_against_local_mock() {
        let (base_url, server_handle) = start_mock_telegram().await;
        let mut cfg = TelegramConfig::new("123456:TEST_TOKEN");
        cfg.api_base_url = base_url;
        cfg.allow_insecure_loopback = true;
        let channel = TelegramOutboundChannel::new(cfg).unwrap();

        // Stopped channel fails with ChannelUnavailable (retry budget untouched).
        let msg = OutboundMessage { channel_name: "telegram".into(), chat_id: "999".into(), text: "Hello Telegram".into(), ..OutboundMessage::default() };
        let err = channel.send(&msg).await.unwrap_err();
        assert!(err.is_unavailable());
        assert!(!err.should_consume_retry_budget());

        channel.start().await.expect("start");
        assert!(channel.is_running());

        let receipt = channel.send(&msg).await.expect("send");
        assert_eq!(receipt.chunks_sent, 1);
        assert_eq!(receipt.platform_message_ids, vec!["777"]);

        channel.stop(Duration::from_secs(2)).await.expect("stop");
        assert!(!channel.is_running());
        server_handle.abort();

        // Untrimmed, backslash-injected, or zero-timeout configs rejected; Debug masks bot_token.
        for bad in ["123456:TEST_TOKEN\r\n", r"123456:abc\evil", "123456:tok%2f"] {
            assert!(matches!(TelegramConfig::new(bad).validate(), Err(ChannelError::InvalidConfig(_))), "expected rejection for {bad:?}");
        }
        let mut zero_cfg = TelegramConfig::new("123456:TEST_TOKEN");
        zero_cfg.poll_interval = Duration::ZERO;
        assert!(matches!(zero_cfg.validate(), Err(ChannelError::InvalidConfig(_))));
        let dbg_cfg = format!("{:?}", TelegramConfig::new("123456:SUPER_SECRET_BOT"));
        assert!(!dbg_cfg.contains("SUPER_SECRET_BOT"));
        assert!(dbg_cfg.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn telegram_inbound_loop_advances_offset_enforces_allowlist_and_cancels_cleanly() {
        use std::sync::Mutex;

        struct CollectingSink(Mutex<Vec<InboundChannelEvent>>, tokio::sync::Notify);

        #[async_trait]
        impl InboundEventSink for CollectingSink {
            async fn dispatch(&self, event: InboundChannelEvent) -> Result<(), String> {
                self.0.lock().unwrap().push(event);
                self.1.notify_waiters();
                Ok(())
            }
        }

        let seen_offsets: Arc<Mutex<Vec<Option<i64>>>> = Arc::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let offsets_ref = Arc::clone(&seen_offsets);
        let server = tokio::spawn(async move {
            let mut poll_round = 0usize;
            for _ in 0..16 {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                let offsets_ref = Arc::clone(&offsets_ref);
                let round = poll_round;
                poll_round += 1;
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                        let offsets_ref = Arc::clone(&offsets_ref);
                        async move {
                            let body_bytes = http_body_util::BodyExt::collect(req.into_body()).await.map(|c| c.to_bytes()).unwrap_or_default();
                            let req_json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                            let offset = req_json.get("offset").and_then(Value::as_i64);
                            offsets_ref.lock().unwrap().push(offset);

                            let result = if round == 0 {
                                // Initial poll returns empty so loop proceeds to background poll #1.
                                json!([])
                            } else if offset.is_none() {
                                json!([
                                    { "update_id": 10, "message": { "message_id": 1, "from": { "id": 11, "is_bot": false }, "chat": { "id": 999 }, "text": "disallowed chat" } },
                                    { "update_id": 11, "message": { "message_id": 2, "from": { "id": 12, "is_bot": true }, "chat": { "id": 1001 }, "text": "bot msg ignored" } },
                                    { "update_id": 12, "message": { "message_id": 3, "from": { "id": 13, "is_bot": false }, "chat": { "id": 1001 }, "text": "hello allowed" } }
                                ])
                            } else if offset == Some(13) {
                                json!([
                                    { "update_id": 15, "message": { "message_id": 4, "message_thread_id": 77, "from": { "id": 14, "is_bot": false }, "chat": { "id": 1001 }, "text": "follow up" } }
                                ])
                            } else {
                                json!([])
                            };
                            let resp = json!({ "ok": true, "result": result }).to_string();
                            Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(resp)))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });

        // Empty allowlist must fail closed and drop everything.
        let mut cfg_empty = TelegramConfig::new("123456:TEST_TOKEN");
        cfg_empty.api_base_url = format!("http://{addr}");
        cfg_empty.allow_insecure_loopback = true;
        cfg_empty.poll_interval = Duration::from_millis(10);
        cfg_empty.poll_timeout_secs = 0;
        let sink_empty = Arc::new(CollectingSink(Mutex::default(), tokio::sync::Notify::new()));
        let ch_empty = TelegramOutboundChannel::new_with_sink(cfg_empty, Some(sink_empty.clone())).unwrap();
        ch_empty.start().await.unwrap();
        easyhub_rt::time::sleep(Duration::from_millis(60)).await;
        ch_empty.stop(Duration::from_secs(2)).await.unwrap();
        assert!(sink_empty.0.lock().unwrap().is_empty(), "empty allowlist must fail closed");

        // Non-loopback or non-opted-in http api_base_url must fail closed.
        let mut cfg_no_loopback = TelegramConfig::new("123456:TEST_TOKEN");
        cfg_no_loopback.api_base_url = format!("http://{addr}");
        assert!(matches!(cfg_no_loopback.validate(), Err(ChannelError::InvalidConfig(_))));
        let mut cfg_remote_http = TelegramConfig::new("123456:TEST_TOKEN");
        cfg_remote_http.api_base_url = "http://api.telegram.org".to_owned();
        cfg_remote_http.allow_insecure_loopback = true;
        assert!(matches!(cfg_remote_http.validate(), Err(ChannelError::InvalidConfig(_))));

        // Allowlist ["1001"] delivers ONLY "hello allowed" + "follow up" while advancing offset 13 -> 16.
        let mut cfg = TelegramConfig::new("123456:TEST_TOKEN");
        cfg.api_base_url = format!("http://{addr}");
        cfg.allow_insecure_loopback = true;
        cfg.poll_interval = Duration::from_millis(10);
        cfg.poll_timeout_secs = 0;
        cfg.allowed_chat_ids = vec!["1001".to_owned()];
        let sink = Arc::new(CollectingSink(Mutex::default(), tokio::sync::Notify::new()));
        let ch = TelegramOutboundChannel::new_with_sink(cfg, Some(sink.clone())).unwrap();
        ch.start().await.unwrap();
        easyhub_rt::time::timeout(Duration::from_secs(2), async {
            loop {
                if sink.0.lock().unwrap().len() >= 2 {
                    break;
                }
                sink.1.notified().await;
            }
        })
        .await
        .expect("timed out waiting for telegram inbound events");

        ch.stop(Duration::from_secs(2)).await.unwrap();
        assert!(!ch.is_running());
        server.abort();

        let events = sink.0.lock().unwrap().clone();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].text, "hello allowed");
        assert_eq!(events[1].text, "follow up");
        assert_eq!(events[1].thread_ts.as_deref(), Some("77"));
        let recorded = seen_offsets.lock().unwrap().clone();
        assert!(recorded.contains(&Some(13)), "expected offset=13 after update_id=12: {recorded:?}");
        assert!(recorded.contains(&Some(16)), "expected offset=16 after update_id=15: {recorded:?}");
    }
}

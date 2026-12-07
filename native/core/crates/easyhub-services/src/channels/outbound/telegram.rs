//! Telegram outbound IM channel via Bot API long-polling (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/telegram.py` (MIT; see `NOTICE.md`).

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    ChannelError, ChannelUnavailable, DEFAULT_CHANNEL_HTTP_TIMEOUT, DeliveryReceipt, OutboundChannel, OutboundMessage, WorkerSlot, build_channel_http_client,
    classify_channel_send_error, read_bounded_response, validate_http_base_url,
};

// WHY: Telegram Bot API caps plain sendMessage text at 4096 UTF-16 code units.
pub const TELEGRAM_MAX_MESSAGE_LENGTH: usize = 4096;

// WHY: Caps long-polling HTTP timeout so stop() cancels cleanly within daemon shutdown budgets.
pub const TELEGRAM_POLL_TIMEOUT_SECS: u64 = 25;

// WHY: Default Bot API base URL; overridable in tests for offline mock verification.
pub const TELEGRAM_DEFAULT_API_BASE: &str = "https://api.telegram.org";

#[derive(Clone)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub poll_interval: Duration,
}

impl std::fmt::Debug for TelegramConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramConfig")
            .field("bot_token", &"[REDACTED]")
            .field("api_base_url", &self.api_base_url)
            .field("http_timeout", &self.http_timeout)
            .field("poll_interval", &self.poll_interval)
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
        validate_http_base_url(&self.api_base_url, "telegram api_base_url must use http:// or https://")?;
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
    slot: WorkerSlot,
}

impl TelegramOutboundChannel {
    pub fn new(config: TelegramConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        Ok(Self { config, client, slot: WorkerSlot::new() })
    }

    fn endpoint(&self, method: &str) -> String {
        let base = self.config.api_base_url.trim_end_matches('/');
        format!("{base}/bot{}/{method}", self.config.bot_token)
    }

    /// Executes one long-polling `getUpdates` probe to verify Bot API connectivity.
    pub async fn poll_once(&self, offset: Option<i64>) -> Result<Vec<Value>, ChannelError> {
        let mut payload = json!({ "timeout": 0 });
        if let Some(off) = offset
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("offset".to_owned(), json!(off));
        }
        let response = self
            .client
            .post(self.endpoint("getUpdates"))
            .json(&payload)
            .send()
            .await
            .map_err(|err| classify_channel_send_error("telegram", &err, "getUpdates transport failed"))?;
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
        // Verify outbound long-polling path before marking the channel live.
        let _ = self.poll_once(None).await?;
        self.slot.finish_start("telegram", expected_gen, self.config.poll_interval)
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
}

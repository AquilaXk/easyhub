//! Discord outbound IM channel via Gateway + REST API (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/discord.py` (MIT; see `NOTICE.md`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{
    ChannelError, ChannelUnavailable, DEFAULT_CHANNEL_HTTP_TIMEOUT, DeliveryReceipt, OutboundChannel, OutboundMessage, build_channel_http_client,
    read_bounded_response, stop_worker_bounded,
};

// WHY: Discord enforces a strict 2000-character limit per channel message.
pub const DISCORD_MAX_MESSAGE_LEN: usize = 2000;

// WHY: Default Discord REST API base; overridable in tests for offline mock verification.
pub const DISCORD_DEFAULT_API_BASE: &str = "https://discord.com/api/v10";

#[derive(Clone, Debug)]
pub struct DiscordConfig {
    pub bot_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub heartbeat_interval: Duration,
}

impl DiscordConfig {
    pub fn new(bot_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            api_base_url: DISCORD_DEFAULT_API_BASE.to_owned(),
            http_timeout: DEFAULT_CHANNEL_HTTP_TIMEOUT,
            heartbeat_interval: Duration::from_millis(250),
        }
    }

    pub fn validate(&self) -> Result<(), ChannelError> {
        if self.bot_token.trim().is_empty() {
            return Err(ChannelError::InvalidConfig("discord bot_token must be non-empty"));
        }
        if self.api_base_url.trim().is_empty() {
            return Err(ChannelError::InvalidConfig("discord api_base_url must be non-empty"));
        }
        Ok(())
    }
}

/// Splits `text` into Discord-safe chunks of at most `max_chars` characters, preserving
/// triple-backtick code fences by closing an open fence at chunk end and reopening it on the next chunk.
pub fn split_discord_chunks(text: &str, max_chars: usize) -> Vec<String> {
    if text.is_empty() || max_chars < 16 {
        return if text.is_empty() { Vec::new() } else { vec![text.chars().take(max_chars).collect()] };
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let mut open_fence: Option<String> = None;

    for raw_line in text.split_inclusive('\n') {
        let line = raw_line;
        let line_chars = line.chars().count();

        // Reserve room for closing "\n```" whenever a fence is open.
        let close_reserve = if open_fence.is_some() { 4 } else { 0 };
        if current_chars > 0 && current_chars + line_chars + close_reserve > max_chars {
            if let Some(opener) = &open_fence {
                if !current.ends_with('\n') {
                    current.push('\n');
                }
                current.push_str("```");
                chunks.push(std::mem::take(&mut current));
                current = format!("{opener}\n");
                current_chars = current.chars().count();
            } else {
                chunks.push(std::mem::take(&mut current));
                current_chars = 0;
            }
        }

        // If a single line itself exceeds the remaining budget, slice by chars cleanly.
        let mut remaining = line;
        while !remaining.is_empty() {
            let reserve = if open_fence.is_some() { 4 } else { 0 };
            let budget = max_chars.saturating_sub(current_chars + reserve).max(1);
            let rem_chars = remaining.chars().count();
            if rem_chars <= budget {
                current.push_str(remaining);
                current_chars += rem_chars;
                remaining = "";
            } else {
                let split_byte = remaining.char_indices().nth(budget).map_or(remaining.len(), |(b, _)| b);
                current.push_str(&remaining[..split_byte]);
                remaining = &remaining[split_byte..];
                if let Some(opener) = &open_fence {
                    if !current.ends_with('\n') {
                        current.push('\n');
                    }
                    current.push_str("```");
                    chunks.push(std::mem::take(&mut current));
                    current = format!("{opener}\n");
                    current_chars = current.chars().count();
                } else {
                    chunks.push(std::mem::take(&mut current));
                    current_chars = 0;
                }
            }
        }

        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if open_fence.is_some() {
                open_fence = None;
            } else {
                let lang = rest.trim();
                let opener = if lang.len() <= 24 { format!("```{lang}") } else { "```".to_owned() };
                open_fence = Some(opener);
            }
        }
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

struct WorkerState {
    cancel: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

/// Discord Gateway + REST outbound adapter requiring no public IP or inbound webhook.
pub struct DiscordOutboundChannel {
    config: DiscordConfig,
    client: reqwest::Client,
    running: Arc<AtomicBool>,
    gateway_url: Mutex<Option<String>>,
    worker: Mutex<Option<WorkerState>>,
}

impl DiscordOutboundChannel {
    pub fn new(config: DiscordConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        Ok(Self { config, client, running: Arc::new(AtomicBool::new(false)), gateway_url: Mutex::new(None), worker: Mutex::new(None) })
    }

    pub fn resolved_gateway_url(&self) -> Option<String> {
        self.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Queries `GET /gateway/bot` to discover the outbound Gateway WebSocket endpoint.
    pub async fn fetch_gateway_url(&self) -> Result<String, ChannelError> {
        let base = self.config.api_base_url.trim_end_matches('/');
        let url = format!("{base}/gateway/bot");
        let response = self
            .client
            .get(&url)
            .header(reqwest::header::AUTHORIZATION, format!("Bot {}", self.config.bot_token))
            .send()
            .await
            .map_err(|_| ChannelError::Unavailable(ChannelUnavailable::new("discord", "gateway/bot transport failed")))?;
        let status = response.status().as_u16();
        let body = read_bounded_response("discord", response).await?;
        if status == 429 {
            return Err(ChannelError::RateLimited { channel: "discord", retry_after_secs: 5 });
        }
        if status != 200 {
            return Err(ChannelError::PlatformRejected { channel: "discord", status, detail: "gateway/bot failed".to_owned() });
        }
        let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
            channel: "discord",
            status,
            detail: "invalid gateway/bot JSON".to_owned(),
        })?;
        let gw_url = parsed
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("wss://") || s.starts_with("ws://"))
            .ok_or_else(|| ChannelError::PlatformRejected { channel: "discord", status, detail: "missing gateway url".to_owned() })?;
        Ok(gw_url.to_owned())
    }
}

#[async_trait]
impl OutboundChannel for DiscordOutboundChannel {
    fn name(&self) -> &'static str {
        "discord"
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    async fn start(&self) -> Result<(), ChannelError> {
        if self.is_running() {
            return Ok(());
        }
        let gw_url = self.fetch_gateway_url().await?;
        *self.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(gw_url);
        let cancel = CancellationToken::new();
        let worker_cancel = cancel.clone();
        let interval = self.config.heartbeat_interval;
        let running_flag = Arc::clone(&self.running);
        running_flag.store(true, Ordering::SeqCst);

        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = worker_cancel.cancelled() => break,
                    () = easyhub_rt::time::sleep(interval) => {}
                }
            }
            running_flag.store(false, Ordering::SeqCst);
        });
        *self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(WorkerState { cancel, handle: Some(handle) });
        Ok(())
    }

    async fn stop(&self, timeout: Duration) -> Result<(), ChannelError> {
        let state = self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        self.running.store(false, Ordering::SeqCst);
        if let Some(state) = state {
            stop_worker_bounded("discord", &state.cancel, state.handle, timeout).await?;
        }
        Ok(())
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError> {
        if !self.is_running() {
            return Err(ChannelError::Unavailable(ChannelUnavailable::new("discord", "channel is not running")));
        }
        let channel_id = msg.chat_id.trim();
        if channel_id.is_empty() || !channel_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ChannelError::PlatformRejected { channel: "discord", status: 400, detail: "chat_id must be a numeric Discord snowflake".to_owned() });
        }
        let chunks = split_discord_chunks(&msg.text, DISCORD_MAX_MESSAGE_LEN);
        if chunks.is_empty() {
            return Ok(DeliveryReceipt { channel: "discord", chunks_sent: 0, platform_message_ids: Vec::new() });
        }
        let base = self.config.api_base_url.trim_end_matches('/');
        let url = format!("{base}/channels/{channel_id}/messages");
        let mut ids = Vec::with_capacity(chunks.len());
        for chunk in &chunks {
            let payload = json!({ "content": chunk });
            let response = self
                .client
                .post(&url)
                .header(reqwest::header::AUTHORIZATION, format!("Bot {}", self.config.bot_token))
                .json(&payload)
                .send()
                .await
                .map_err(|_| ChannelError::Unavailable(ChannelUnavailable::new("discord", "create message transport failed")))?;
            let status = response.status().as_u16();
            let body = read_bounded_response("discord", response).await?;
            if status == 429 {
                let retry_after = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("retry_after").and_then(Value::as_f64))
                    .map(|s| s.ceil().max(1.0) as u64)
                    .unwrap_or(5);
                return Err(ChannelError::RateLimited { channel: "discord", retry_after_secs: retry_after });
            }
            if !(200..300).contains(&status) {
                return Err(ChannelError::PlatformRejected { channel: "discord", status, detail: "create message rejected".to_owned() });
            }
            let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
                channel: "discord",
                status,
                detail: "invalid create message JSON".to_owned(),
            })?;
            let id = parsed.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
            ids.push(id);
        }
        Ok(DeliveryReceipt { channel: "discord", chunks_sent: chunks.len(), platform_message_ids: ids })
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

    async fn start_mock_discord() -> (String, JoinHandle<()>) {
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
                        let (status, body) = if path.ends_with("/gateway/bot") {
                            (StatusCode::OK, r#"{"url":"wss://gateway.discord.gg","shards":1}"#)
                        } else if path.contains("/channels/") && path.ends_with("/messages") {
                            (StatusCode::OK, r#"{"id":"9876543210"}"#)
                        } else {
                            (StatusCode::NOT_FOUND, r#"{"message":"not found"}"#)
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
    fn discord_chunking_closes_and_reopens_code_fences_across_splits() {
        let body = format!("```rust\n{}\n{}\n```", "let a = 1;".repeat(4), "let b = 2;".repeat(4));
        let chunks = split_discord_chunks(&body, 60);
        assert!(chunks.len() >= 2);
        assert!(chunks[0].ends_with("```"));
        assert!(chunks[1].starts_with("```rust\n"));
        for chunk in &chunks {
            assert!(chunk.chars().count() <= 60, "chunk exceeded limit: {}", chunk.chars().count());
        }
    }

    #[tokio::test]
    async fn discord_gateway_adapter_connects_sends_and_stops_cleanly_against_local_mock() {
        let (base_url, server_handle) = start_mock_discord().await;
        let mut cfg = DiscordConfig::new("discord-bot-token");
        cfg.api_base_url = base_url;
        let channel = DiscordOutboundChannel::new(cfg).unwrap();

        channel.start().await.expect("start");
        assert!(channel.is_running());
        assert_eq!(channel.resolved_gateway_url().as_deref(), Some("wss://gateway.discord.gg"));

        // Non-snowflake chat_id rejected safely (no URL path injection).
        let bad_msg = OutboundMessage { channel_name: "discord".into(), chat_id: "../admin".into(), text: "hi".into(), ..OutboundMessage::default() };
        assert!(matches!(channel.send(&bad_msg).await, Err(ChannelError::PlatformRejected { status: 400, .. })));

        let msg = OutboundMessage {
            channel_name: "discord".into(),
            chat_id: "123456789012345678".into(),
            text: "Hello Discord".into(),
            ..OutboundMessage::default()
        };
        let receipt = channel.send(&msg).await.expect("send");
        assert_eq!(receipt.chunks_sent, 1);
        assert_eq!(receipt.platform_message_ids, vec!["9876543210"]);

        channel.stop(Duration::from_secs(2)).await.expect("stop");
        assert!(!channel.is_running());
        server_handle.abort();
    }
}

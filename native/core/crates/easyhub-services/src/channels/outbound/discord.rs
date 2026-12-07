//! Discord outbound IM channel via Gateway + REST API (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/discord.py` (MIT; see `NOTICE.md`).

use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    ChannelError, ChannelUnavailable, DEFAULT_CHANNEL_HTTP_TIMEOUT, DeliveryReceipt, OutboundChannel, OutboundMessage, WorkerSlot, build_channel_http_client,
    classify_channel_send_error, read_bounded_response, validate_http_base_url, validate_ws_url,
};

// WHY: Discord enforces a strict 2000-character limit per channel message.
pub const DISCORD_MAX_MESSAGE_LEN: usize = 2000;

// WHY: Bounds parsed Discord 429 retry_after floats to a sane 1-hour maximum against hostile servers.
const DISCORD_MAX_RETRY_AFTER_SECS: u64 = 3600;

// WHY: Default Discord REST API base; overridable in tests for offline mock verification.
pub const DISCORD_DEFAULT_API_BASE: &str = "https://discord.com/api/v10";

#[derive(Clone)]
pub struct DiscordConfig {
    pub bot_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub heartbeat_interval: Duration,
}

impl std::fmt::Debug for DiscordConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordConfig")
            .field("bot_token", &"[REDACTED]")
            .field("api_base_url", &self.api_base_url)
            .field("http_timeout", &self.http_timeout)
            .field("heartbeat_interval", &self.heartbeat_interval)
            .finish()
    }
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
        if self.bot_token.is_empty() || !self.bot_token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ChannelError::InvalidConfig("discord bot_token must be non-empty, trimmed, and valid HTTP header ASCII"));
        }
        if self.http_timeout.is_zero() || self.heartbeat_interval.is_zero() {
            return Err(ChannelError::InvalidConfig("discord timeouts and heartbeat_interval must be non-zero"));
        }
        validate_http_base_url(&self.api_base_url, "discord api_base_url must use http:// or https://")?;
        Ok(())
    }
}

fn make_fence_opener(lang: &str, max_chars: usize) -> String {
    let lang_chars = lang.chars().count();
    // Reserve: "```" (3) + lang + "\n" (1) + at least 1 body char + "\n```" (4) <= max_chars.
    if lang_chars <= 24 && lang_chars + 9 <= max_chars { format!("```{lang}") } else { "```".to_owned() }
}

fn flush_discord_chunk(chunks: &mut Vec<String>, current: &mut String, current_chars: &mut usize, open_fence: Option<&str>) {
    if let Some(opener) = open_fence {
        if !current.ends_with('\n') {
            current.push('\n');
        }
        current.push_str("```");
        chunks.push(std::mem::take(current));
        *current = format!("{opener}\n");
        *current_chars = current.chars().count();
    } else {
        chunks.push(std::mem::take(current));
        *current_chars = 0;
    }
}

/// Splits `text` into Discord-safe chunks of at most `max_chars` characters, preserving
/// triple-backtick code fences by closing an open fence at chunk end and reopening it on the next chunk.
pub fn split_discord_chunks(text: &str, max_chars: usize) -> Vec<String> {
    if text.is_empty() || max_chars == 0 {
        return Vec::new();
    }
    if max_chars < 16 {
        let mut plain = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let split_byte = rest.char_indices().nth(max_chars).map_or(rest.len(), |(b, _)| b);
            plain.push(rest[..split_byte].to_owned());
            rest = &rest[split_byte..];
        }
        return plain;
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let mut open_fence: Option<String> = None;

    for line in text.split_inclusive('\n') {
        let line_chars = line.chars().count();
        let trimmed = line.trim();
        let fence_rest = trimmed.strip_prefix("```");
        let is_closing_fence = fence_rest.is_some() && open_fence.is_some();
        let is_opening_fence = fence_rest.is_some() && open_fence.is_none();

        // Closing fence closes the open block itself, so it needs no extra closing reserve;
        // opening fence or content inside an open fence must leave 4 chars for "\n```".
        let close_reserve = if is_closing_fence {
            0
        } else if open_fence.is_some() || is_opening_fence {
            4
        } else {
            0
        };

        if current_chars > 0 && current_chars + line_chars + close_reserve > max_chars {
            if is_closing_fence {
                // Close the chunk cleanly with its closing fence and clear `open_fence` without reopening empty.
                if !current.ends_with('\n') {
                    current.push('\n');
                }
                current.push_str("```");
                chunks.push(std::mem::take(&mut current));
                current_chars = 0;
                open_fence = None;
                continue;
            }
            flush_discord_chunk(&mut chunks, &mut current, &mut current_chars, open_fence.as_deref());
        }

        // If a single line itself exceeds the remaining budget, slice by chars cleanly.
        let mut remaining = line;
        while !remaining.is_empty() {
            let reserve = if is_closing_fence {
                0
            } else if open_fence.is_some() || is_opening_fence {
                4
            } else {
                0
            };
            let mut budget = max_chars.saturating_sub(current_chars + reserve);
            if budget == 0 {
                flush_discord_chunk(&mut chunks, &mut current, &mut current_chars, open_fence.as_deref());
                budget = max_chars.saturating_sub(current_chars + reserve).max(1);
            }
            let rem_chars = remaining.chars().count();
            if rem_chars <= budget {
                current.push_str(remaining);
                current_chars += rem_chars;
                remaining = "";
            } else {
                let split_byte = remaining.char_indices().nth(budget).map_or(remaining.len(), |(b, _)| b);
                current.push_str(&remaining[..split_byte]);
                current_chars += budget;
                remaining = &remaining[split_byte..];
                flush_discord_chunk(&mut chunks, &mut current, &mut current_chars, open_fence.as_deref());
            }
        }

        if let Some(rest) = fence_rest {
            if open_fence.is_some() {
                open_fence = None;
            } else {
                open_fence = Some(make_fence_opener(rest.trim(), max_chars));
            }
        }
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Discord Gateway + REST outbound adapter requiring no public IP or inbound webhook.
pub struct DiscordOutboundChannel {
    config: DiscordConfig,
    client: reqwest::Client,
    gateway_url: Mutex<Option<String>>,
    slot: WorkerSlot,
}

impl DiscordOutboundChannel {
    pub fn new(config: DiscordConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        Ok(Self { config, client, gateway_url: Mutex::new(None), slot: WorkerSlot::new() })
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
            .map_err(|err| classify_channel_send_error("discord", &err, "gateway/bot transport failed"))?;
        let status = response.status().as_u16();
        let header_retry = parse_discord_retry_after_header(response.headers());
        let body = read_bounded_response("discord", response).await?;
        if status == 429 {
            let retry_after = parse_discord_retry_after_body(&body).or(header_retry).unwrap_or(5);
            return Err(ChannelError::RateLimited { channel: "discord", retry_after_secs: retry_after });
        }
        if status != 200 {
            return Err(ChannelError::PlatformRejected { channel: "discord", status, detail: "gateway/bot failed".to_owned() });
        }
        let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
            channel: "discord",
            status,
            detail: "invalid gateway/bot JSON".to_owned(),
        })?;
        let gw_url = parsed.get("url").and_then(Value::as_str).filter(|s| validate_ws_url(s)).ok_or_else(|| ChannelError::PlatformRejected {
            channel: "discord",
            status,
            detail: "missing gateway url".to_owned(),
        })?;
        Ok(gw_url.to_owned())
    }
}

fn parse_discord_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let f = headers.get("retry-after")?.to_str().ok()?.trim().parse::<f64>().ok()?;
    clamp_retry_after(f)
}

fn parse_discord_retry_after_body(body: &[u8]) -> Option<u64> {
    let f = serde_json::from_slice::<Value>(body).ok()?.get("retry_after")?.as_f64()?;
    clamp_retry_after(f)
}

fn clamp_retry_after(secs: f64) -> Option<u64> {
    if !secs.is_finite() || secs <= 0.0 {
        return None;
    }
    Some((secs.ceil() as u64).clamp(1, DISCORD_MAX_RETRY_AFTER_SECS))
}

#[async_trait]
impl OutboundChannel for DiscordOutboundChannel {
    fn name(&self) -> &'static str {
        "discord"
    }

    fn is_running(&self) -> bool {
        self.slot.is_running()
    }

    async fn start(&self) -> Result<(), ChannelError> {
        let Some(expected_gen) = self.slot.begin_start() else {
            return Ok(());
        };
        let gw_url = self.fetch_gateway_url().await?;
        self.slot.finish_start_with("discord", expected_gen, self.config.heartbeat_interval, || {
            *self.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(gw_url);
        })
    }

    async fn stop(&self, timeout: Duration) -> Result<(), ChannelError> {
        self.slot
            .stop_with("discord", timeout, || {
                *self.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            })
            .await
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
                .map_err(|err| classify_channel_send_error("discord", &err, "create message transport failed"))?;
            let status = response.status().as_u16();
            let header_retry = parse_discord_retry_after_header(response.headers());
            let body = read_bounded_response("discord", response).await?;
            if status == 429 {
                let retry_after = parse_discord_retry_after_body(&body).or(header_retry).unwrap_or(5);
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
    use tokio::task::JoinHandle;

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

        // Regression: opening fence right at the chunk edge must NEVER overflow max_chars when closed.
        let edge = format!("{}\n```rust\nlet x = 1;\n```", "a".repeat(51));
        let edge_chunks = split_discord_chunks(&edge, 60);
        for chunk in &edge_chunks {
            assert!(chunk.chars().count() <= 60, "edge chunk exceeded 60: {} ({chunk:?})", chunk.chars().count());
        }

        // Regression: wide language tag with small max_chars must fall back to bare ``` and stay <= max_chars.
        let wide_lang = "```abcdefghijklmnopqrstuvwx\nhello world this is a long line\n```";
        let wide_chunks = split_discord_chunks(wide_lang, 20);
        for chunk in &wide_chunks {
            assert!(chunk.chars().count() <= 20, "wide-lang chunk exceeded 20: {} ({chunk:?})", chunk.chars().count());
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
        assert_eq!(channel.resolved_gateway_url(), None, "stop() must clear cached gateway_url");
        server_handle.abort();

        // Manual Debug masks bot_token; non-ASCII tokens and zero intervals are rejected.
        let dbg_cfg = format!("{:?}", DiscordConfig::new("discord-super-secret"));
        assert!(!dbg_cfg.contains("discord-super-secret"));
        assert!(dbg_cfg.contains("[REDACTED]"));
        assert!(matches!(DiscordConfig::new("discord-한글").validate(), Err(ChannelError::InvalidConfig(_))));
        let mut zero_cfg = DiscordConfig::new("discord-bot-token");
        zero_cfg.heartbeat_interval = Duration::ZERO;
        assert!(matches!(zero_cfg.validate(), Err(ChannelError::InvalidConfig(_))));

        // A concurrent stop() while GET /gateway/bot is in flight MUST leave gateway_url = None.
        let slow_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let slow_addr = slow_listener.local_addr().expect("addr");
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let slow_server = tokio::spawn(async move {
            if let Ok((stream, _)) = slow_listener.accept().await {
                let io = TokioIo::new(stream);
                let entered = Mutex::new(Some(entered_tx));
                let release = Mutex::new(Some(release_rx));
                let svc = service_fn(move |_req: Request<hyper::body::Incoming>| {
                    let tx = entered.lock().unwrap().take();
                    let rx = release.lock().unwrap().take();
                    async move {
                        if let Some(tx) = tx {
                            let _ = tx.send(());
                        }
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                        Ok::<_, hyper::Error>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "application/json")
                                .body(Full::new(Bytes::from(r#"{"url":"wss://stale.gateway.discord.gg","shards":1}"#)))
                                .unwrap(),
                        )
                    }
                });
                let _ = http1::Builder::new().serve_connection(io, svc).await;
            }
        });
        let mut slow_cfg = DiscordConfig::new("discord-bot-token");
        slow_cfg.api_base_url = format!("http://{slow_addr}");
        let race_channel = std::sync::Arc::new(DiscordOutboundChannel::new(slow_cfg).unwrap());
        let start_chan = std::sync::Arc::clone(&race_channel);
        let start_task = tokio::spawn(async move { start_chan.start().await });
        entered_rx.await.expect("server received gateway/bot request");
        race_channel.stop(Duration::from_secs(1)).await.expect("concurrent stop");
        let _ = release_tx.send(());
        let start_res = start_task.await.expect("join start");
        assert!(start_res.is_err(), "start() raced with stop() must fail closed");
        assert!(!race_channel.is_running());
        assert_eq!(race_channel.resolved_gateway_url(), None, "stale start() must NOT populate gateway_url after stop()");
        slow_server.abort();
    }
}

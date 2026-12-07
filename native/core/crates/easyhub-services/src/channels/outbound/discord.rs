//! Discord outbound IM channel via Gateway + REST API (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/discord.py` (MIT; see `NOTICE.md`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

use super::{
    ChannelError, ChannelUnavailable, DEFAULT_CHANNEL_HTTP_TIMEOUT, DeliveryReceipt, InboundChannelEvent, InboundEventSink, MAX_CHANNEL_BACKOFF,
    MAX_CHANNEL_WS_FRAME_BYTES, MIN_CHANNEL_RECONNECT_BACKOFF, OutboundChannel, OutboundMessage, WorkerSlot, build_channel_http_client,
    classify_channel_send_error, connect_channel_ws, read_bounded_response, send_ws_close_bounded, send_ws_msg_bounded, validate_http_base_url_with,
    validate_ws_url_with, wait_backoff_or_cancel,
};

// WHY: Discord enforces a strict 2000-character limit per channel message.
pub const DISCORD_MAX_MESSAGE_LEN: usize = 2000;

// WHY: Default Discord Gateway intents: GUILD_MESSAGES (1<<9) | DIRECT_MESSAGES (1<<12) | MESSAGE_CONTENT (1<<15).
pub const DISCORD_DEFAULT_INTENTS: u64 = (1 << 9) | (1 << 12) | (1 << 15);

// WHY: Bounds parsed Discord 429 retry_after floats to a sane 1-hour maximum against hostile servers.
const DISCORD_MAX_RETRY_AFTER_SECS: u64 = 3600;

// WHY: Default Discord REST API base; overridable in tests for offline mock verification.
pub const DISCORD_DEFAULT_API_BASE: &str = "https://discord.com/api/v10";

#[derive(Clone, PartialEq, Eq)]
pub struct DiscordConfig {
    pub bot_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub intents: u64,
    pub allowed_channel_ids: Vec<String>,
    /// Explicit test-only opt-in permitting plaintext loopback Gateway URLs.
    pub allow_insecure_loopback: bool,
}

impl std::fmt::Debug for DiscordConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordConfig")
            .field("bot_token", &"[REDACTED]")
            .field("api_base_url", &self.api_base_url)
            .field("http_timeout", &self.http_timeout)
            .field("heartbeat_interval", &self.heartbeat_interval)
            .field("intents", &self.intents)
            .field("allowed_channel_ids", &self.allowed_channel_ids)
            .field("allow_insecure_loopback", &self.allow_insecure_loopback)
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
            intents: DISCORD_DEFAULT_INTENTS,
            allowed_channel_ids: Vec::new(),
            allow_insecure_loopback: false,
        }
    }

    pub fn validate(&self) -> Result<(), ChannelError> {
        if self.bot_token.is_empty() || !self.bot_token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ChannelError::InvalidConfig("discord bot_token must be non-empty, trimmed, and valid HTTP header ASCII"));
        }
        if self.http_timeout.is_zero() || self.heartbeat_interval.is_zero() {
            return Err(ChannelError::InvalidConfig("discord timeouts and heartbeat_interval must be non-zero"));
        }
        validate_http_base_url_with(
            &self.api_base_url,
            self.allow_insecure_loopback,
            "discord api_base_url must use https (or http loopback when allow_insecure_loopback is enabled)",
        )?;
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
    gateway_url: Arc<Mutex<Option<String>>>,
    sink: Option<Arc<dyn InboundEventSink>>,
    slot: WorkerSlot,
}

impl DiscordOutboundChannel {
    pub fn new(config: DiscordConfig) -> Result<Self, ChannelError> {
        Self::new_with_sink(config, None)
    }

    pub fn new_with_sink(config: DiscordConfig, sink: Option<Arc<dyn InboundEventSink>>) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        Ok(Self { config, client, gateway_url: Arc::new(Mutex::new(None)), sink, slot: WorkerSlot::new() })
    }

    pub fn resolved_gateway_url(&self) -> Option<String> {
        self.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Queries `GET /gateway/bot` to discover the outbound Gateway WebSocket endpoint.
    pub async fn fetch_gateway_url(&self) -> Result<String, ChannelError> {
        fetch_gateway_url_with(&self.client, &self.config.api_base_url, &self.config.bot_token, self.config.allow_insecure_loopback).await
    }
}

async fn fetch_gateway_url_with(client: &reqwest::Client, api_base_url: &str, bot_token: &str, allow_insecure_loopback: bool) -> Result<String, ChannelError> {
    let base = api_base_url.trim_end_matches('/');
    let url = format!("{base}/gateway/bot");
    let response = client
        .get(&url)
        .header(reqwest::header::AUTHORIZATION, format!("Bot {bot_token}"))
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
    let gw_url = parsed
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| validate_ws_url_with(s, allow_insecure_loopback))
        .ok_or_else(|| ChannelError::PlatformRejected { channel: "discord", status, detail: "missing gateway url".to_owned() })?;
    Ok(gw_url.to_owned())
}

fn with_gateway_query(base_url: &str) -> String {
    match reqwest::Url::parse(base_url) {
        Ok(mut url) => {
            if url.query().is_none() {
                url.set_query(Some("v=10&encoding=json"));
            }
            url.into()
        }
        Err(_) => base_url.to_owned(),
    }
}

fn discord_id_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_discord_message_create(data: &Value, allowed_channel_ids: &[String], self_bot_id: Option<&str>) -> Option<InboundChannelEvent> {
    if data.get("webhook_id").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let author = data.get("author")?;
    if author.get("bot").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let sender_id = author.get("id").and_then(discord_id_str)?;
    if self_bot_id.is_some_and(|bot_id| bot_id == sender_id) {
        return None;
    }
    let channel_id = data.get("channel_id").and_then(discord_id_str)?;
    // Fail closed when allowlist is empty or unmatched.
    if allowed_channel_ids.is_empty() || !allowed_channel_ids.iter().any(|allowed| allowed == &channel_id) {
        return None;
    }
    let text = data.get("content").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_owned();
    let message_id = data.get("id").and_then(discord_id_str).unwrap_or_default();
    let thread_ts = data.get("message_reference").and_then(|r| r.get("message_id")).and_then(discord_id_str);
    Some(InboundChannelEvent { channel: "discord".to_owned(), chat_id: channel_id, thread_ts, sender_id, message_id, text })
}

async fn wait_optional_heartbeat(ticker: Option<&mut easyhub_rt::time::Interval>) {
    match ticker {
        Some(interval) => {
            interval.tick().await;
        }
        None => std::future::pending::<()>().await,
    }
}

struct DiscordLoopParams {
    client: reqwest::Client,
    api_base_url: String,
    bot_token: String,
    intents: u64,
    http_timeout: Duration,
    allow_insecure_loopback: bool,
    allowed_channel_ids: Vec<String>,
    gateway_url: Arc<Mutex<Option<String>>>,
    sink: Option<Arc<dyn InboundEventSink>>,
    initial_url: String,
}

async fn run_discord_gateway_loop(cancel: CancellationToken, params: DiscordLoopParams) {
    let mut next_url = Some(params.initial_url);
    let mut backoff = MIN_CHANNEL_RECONNECT_BACKOFF;

    loop {
        if cancel.is_cancelled() {
            break;
        }
        let gw_base = match next_url.take() {
            Some(url) => url,
            None => {
                let fetched = tokio::select! {
                    () = cancel.cancelled() => break,
                    res = fetch_gateway_url_with(&params.client, &params.api_base_url, &params.bot_token, params.allow_insecure_loopback) => res,
                };
                match fetched {
                    Ok(url) => {
                        *params.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(url.clone());
                        url
                    }
                    Err(err) => {
                        tracing::warn!(channel = "discord", error = %err, "gateway/bot fetch failed; backing off");
                        if !wait_backoff_or_cancel(&cancel, &mut backoff, MAX_CHANNEL_BACKOFF).await {
                            break;
                        }
                        continue;
                    }
                }
            }
        };

        let connect_url = with_gateway_query(&gw_base);
        let ws_stream = match connect_channel_ws(&cancel, &connect_url, params.http_timeout).await {
            Ok(Some(stream)) => stream,
            Ok(None) => break,
            Err(err) => {
                tracing::debug!(channel = "discord", error = %err, "Discord Gateway connect failed; backing off");
                if !wait_backoff_or_cancel(&cancel, &mut backoff, MAX_CHANNEL_BACKOFF).await {
                    break;
                }
                continue;
            }
        };

        let round_started = easyhub_rt::time::Instant::now();
        let (mut write, mut read) = ws_stream.split();
        let mut seq: Option<u64> = None;
        let mut self_bot_id: Option<String> = None;
        let mut identified = false;
        let mut heartbeat_ticker: Option<easyhub_rt::time::Interval> = None;

        loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    send_ws_close_bounded(&mut write).await;
                    return;
                }
                () = wait_optional_heartbeat(heartbeat_ticker.as_mut()) => {
                    let hb = json!({ "op": 1, "d": seq }).to_string();
                    let sent = tokio::select! {
                        biased;
                        () = cancel.cancelled() => {
                            send_ws_close_bounded(&mut write).await;
                            return;
                        }
                        ok = send_ws_msg_bounded(&mut write, WsMessage::Text(hb.into()), params.http_timeout) => ok,
                    };
                    if !sent {
                        break;
                    }
                }
                item = read.next() => {
                    let Some(Ok(frame)) = item else {
                        break;
                    };
                    match frame {
                        WsMessage::Text(txt) => {
                            if txt.len() > MAX_CHANNEL_WS_FRAME_BYTES {
                                send_ws_close_bounded(&mut write).await;
                                break;
                            }
                            let Ok(payload) = serde_json::from_str::<Value>(&txt) else {
                                continue;
                            };
                            if let Some(s) = payload.get("s").and_then(Value::as_u64) {
                                seq = Some(s);
                            }
                            match payload.get("op").and_then(Value::as_u64) {
                                Some(10) => {
                                    let interval_ms = payload
                                        .get("d")
                                        .and_then(|d| d.get("heartbeat_interval"))
                                        .and_then(Value::as_u64)
                                        .unwrap_or(45_000)
                                        .clamp(10, 120_000);
                                    let mut interval = easyhub_rt::time::interval(Duration::from_millis(interval_ms));
                                    interval.set_missed_tick_behavior(easyhub_rt::time::MissedTickBehavior::Delay);
                                    // Consume the immediate first tick so heartbeats fire at +heartbeat_interval.
                                    interval.tick().await;
                                    heartbeat_ticker = Some(interval);
                                    if !identified {
                                        let identify = json!({
                                            "op": 2,
                                            "d": {
                                                "token": params.bot_token,
                                                "intents": params.intents,
                                                "properties": {
                                                    "os": std::env::consts::OS,
                                                    "browser": "easyhub",
                                                    "device": "easyhub"
                                                }
                                            }
                                        })
                                        .to_string();
                                        let sent = tokio::select! {
                                            biased;
                                            () = cancel.cancelled() => {
                                                send_ws_close_bounded(&mut write).await;
                                                return;
                                            }
                                            ok = send_ws_msg_bounded(&mut write, WsMessage::Text(identify.into()), params.http_timeout) => ok,
                                        };
                                        if !sent {
                                            break;
                                        }
                                        identified = true;
                                    }
                                }
                                Some(1) => {
                                    let hb = json!({ "op": 1, "d": seq }).to_string();
                                    let sent = tokio::select! {
                                        biased;
                                        () = cancel.cancelled() => {
                                            send_ws_close_bounded(&mut write).await;
                                            return;
                                        }
                                        ok = send_ws_msg_bounded(&mut write, WsMessage::Text(hb.into()), params.http_timeout) => ok,
                                    };
                                    if !sent {
                                        break;
                                    }
                                }
                                Some(11) => {}
                                Some(7) | Some(9) => {
                                    send_ws_close_bounded(&mut write).await;
                                    break;
                                }
                                Some(0) => {
                                    let event_type = payload.get("t").and_then(Value::as_str);
                                    let data = payload.get("d").unwrap_or(&Value::Null);
                                    if event_type == Some("READY") {
                                        self_bot_id = data.get("user").and_then(|u| u.get("id")).and_then(discord_id_str);
                                    } else if event_type == Some("MESSAGE_CREATE")
                                        && let (Some(event), Some(sink)) =
                                            (parse_discord_message_create(data, &params.allowed_channel_ids, self_bot_id.as_deref()), params.sink.as_ref())
                                        && let Err(err) = sink.dispatch(event).await
                                    {
                                        tracing::warn!(channel = "discord", error = %err, "inbound sink rejected Discord event");
                                    }
                                }
                                _ => {}
                            }
                        }
                        WsMessage::Ping(data) => {
                            let sent = tokio::select! {
                                biased;
                                () = cancel.cancelled() => {
                                    send_ws_close_bounded(&mut write).await;
                                    return;
                                }
                                ok = send_ws_msg_bounded(&mut write, WsMessage::Pong(data), params.http_timeout) => ok,
                            };
                            if !sent {
                                break;
                            }
                        }
                        WsMessage::Close(_) => break,
                        _ => {}
                    }
                }
            }
        }

        if cancel.is_cancelled() {
            break;
        }
        if round_started.elapsed() >= Duration::from_secs(5) {
            backoff = MIN_CHANNEL_RECONNECT_BACKOFF;
        }
        if !wait_backoff_or_cancel(&cancel, &mut backoff, MAX_CHANNEL_BACKOFF).await {
            break;
        }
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
        let params = DiscordLoopParams {
            client: self.client.clone(),
            api_base_url: self.config.api_base_url.clone(),
            bot_token: self.config.bot_token.clone(),
            intents: self.config.intents,
            http_timeout: self.config.http_timeout,
            allow_insecure_loopback: self.config.allow_insecure_loopback,
            allowed_channel_ids: self.config.allowed_channel_ids.clone(),
            gateway_url: Arc::clone(&self.gateway_url),
            sink: self.sink.clone(),
            initial_url: gw_url.clone(),
        };
        self.slot.finish_start_task_with(
            "discord",
            expected_gen,
            || {
                *self.gateway_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(gw_url);
            },
            move |cancel, _| run_discord_gateway_loop(cancel, params),
        )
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
    use futures::SinkExt;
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
        cfg.allow_insecure_loopback = true;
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
        slow_cfg.allow_insecure_loopback = true;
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

    #[tokio::test]
    async fn discord_gateway_identifies_heartbeats_filters_bot_and_allowlist_and_reconnects() {
        struct CollectingSink(Mutex<Vec<InboundChannelEvent>>, tokio::sync::Notify);

        #[async_trait]
        impl InboundEventSink for CollectingSink {
            async fn dispatch(&self, event: InboundChannelEvent) -> Result<(), String> {
                self.0.lock().unwrap().push(event);
                self.1.notify_waiters();
                Ok(())
            }
        }

        let ws_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let ws_addr = ws_listener.local_addr().expect("ws addr");
        let ws_url_str = format!("{}://{ws_addr}", "ws");
        let saw_identify: Arc<Mutex<Option<u64>>> = Arc::default();
        let saw_heartbeat: Arc<Mutex<bool>> = Arc::default();
        let id_ref = Arc::clone(&saw_identify);
        let hb_ref = Arc::clone(&saw_heartbeat);

        let ws_server = tokio::spawn(async move {
            for round in 0..2 {
                let Ok((stream, _)) = ws_listener.accept().await else {
                    break;
                };
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    break;
                };
                ws.send(WsMessage::Text(json!({ "op": 10, "d": { "heartbeat_interval": 25 } }).to_string().into())).await.unwrap();

                let mut identified = false;
                while let Some(Ok(msg)) = ws.next().await {
                    if let WsMessage::Text(txt) = msg
                        && let Ok(v) = serde_json::from_str::<Value>(&txt)
                    {
                        match v.get("op").and_then(Value::as_u64) {
                            Some(2) => {
                                *id_ref.lock().unwrap() = v.pointer("/d/intents").and_then(Value::as_u64);
                                identified = true;
                                ws.send(WsMessage::Text(json!({ "op": 0, "s": 1, "t": "READY", "d": { "user": { "id": "bot-self-99" } } }).to_string().into()))
                                    .await
                                    .unwrap();
                            }
                            Some(1) if identified => {
                                *hb_ref.lock().unwrap() = true;
                                ws.send(WsMessage::Text(json!({ "op": 11 }).to_string().into())).await.unwrap();
                                if round == 0 {
                                    // Bot message -> ignored
                                    ws.send(WsMessage::Text(
                                        json!({
                                            "op": 0, "s": 2, "t": "MESSAGE_CREATE",
                                            "d": { "id": "m1", "channel_id": "7777", "content": "bot text", "author": { "id": "other-bot", "bot": true } }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await
                                    .unwrap();
                                    // Self bot user ID -> ignored
                                    ws.send(WsMessage::Text(
                                        json!({
                                            "op": 0, "s": 3, "t": "MESSAGE_CREATE",
                                            "d": { "id": "m2", "channel_id": "7777", "content": "self text", "author": { "id": "bot-self-99" } }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await
                                    .unwrap();
                                    // Disallowed channel -> ignored
                                    ws.send(WsMessage::Text(
                                        json!({
                                            "op": 0, "s": 4, "t": "MESSAGE_CREATE",
                                            "d": { "id": "m3", "channel_id": "8888", "content": "denied channel", "author": { "id": "user-1" } }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await
                                    .unwrap();
                                    // Allowed human message -> delivered
                                    ws.send(WsMessage::Text(
                                        json!({
                                            "op": 0, "s": 5, "t": "MESSAGE_CREATE",
                                            "d": { "id": "m4", "channel_id": "7777", "content": "discord hello 1", "author": { "id": "user-1" } }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await
                                    .unwrap();
                                    // Op 7 Reconnect -> client reconnects in round 1
                                    ws.send(WsMessage::Text(json!({ "op": 7 }).to_string().into())).await.unwrap();
                                    break;
                                } else {
                                    ws.send(WsMessage::Text(
                                        json!({
                                            "op": 0, "s": 6, "t": "MESSAGE_CREATE",
                                            "d": { "id": "m5", "channel_id": "7777", "content": "discord hello 2", "author": { "id": "user-2" }, "message_reference": { "message_id": "m4" } }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await
                                    .unwrap();
                                    easyhub_rt::time::sleep(Duration::from_secs(2)).await;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        let http_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind http");
        let http_addr = http_listener.local_addr().expect("http addr");
        let gw_url = ws_url_str.clone();
        let http_server = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((stream, _)) = http_listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                let gw = gw_url.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |_req: Request<hyper::body::Incoming>| {
                        let body = json!({ "url": gw, "shards": 1 }).to_string();
                        async move {
                            Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });

        let mut cfg = DiscordConfig::new("discord-bot-token");
        cfg.api_base_url = format!("http://{http_addr}");
        cfg.allowed_channel_ids = vec!["7777".to_owned()];
        cfg.allow_insecure_loopback = true;
        let sink = Arc::new(CollectingSink(Mutex::default(), tokio::sync::Notify::new()));
        let ch = DiscordOutboundChannel::new_with_sink(cfg, Some(sink.clone())).unwrap();
        ch.start().await.expect("start discord gateway");

        easyhub_rt::time::timeout(Duration::from_secs(3), async {
            loop {
                if sink.0.lock().unwrap().len() >= 2 {
                    break;
                }
                sink.1.notified().await;
            }
        })
        .await
        .expect("timed out waiting for discord inbound messages");

        ch.stop(Duration::from_secs(2)).await.expect("stop");
        assert!(!ch.is_running());
        ws_server.abort();
        http_server.abort();

        assert_eq!(*saw_identify.lock().unwrap(), Some(DISCORD_DEFAULT_INTENTS));
        assert!(*saw_heartbeat.lock().unwrap(), "expected Op 1 heartbeat");
        let events = sink.0.lock().unwrap().clone();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].text, "discord hello 1");
        assert_eq!(events[1].text, "discord hello 2");
        assert_eq!(events[1].thread_ts.as_deref(), Some("m4"));
    }

    #[tokio::test]
    async fn discord_bounds_hung_ws_handshake_close_and_enforces_nonzero_reconnect_backoff() {
        // 1. Hung WebSocket handshake cancels promptly within 500ms stop budget.
        let hung_ws = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let hung_ws_addr = hung_ws.local_addr().expect("addr");
        let (ws_accepted_tx, ws_accepted_rx) = tokio::sync::oneshot::channel::<()>();
        let hung_ws_task = tokio::spawn(async move {
            let mut tx = Some(ws_accepted_tx);
            loop {
                let Ok((_stream, _)) = hung_ws.accept().await else {
                    break;
                };
                if let Some(t) = tx.take() {
                    let _ = t.send(());
                }
                easyhub_rt::time::sleep(Duration::from_secs(10)).await;
            }
        });

        let ws_hung_url = format!("{}://{hung_ws_addr}", "ws");
        let http_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind http");
        let http_addr = http_listener.local_addr().expect("http addr");
        let url_clone = ws_hung_url.clone();
        let http_task = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((stream, _)) = http_listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                let url_inner = url_clone.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |_req: Request<hyper::body::Incoming>| {
                        let body = json!({ "url": url_inner, "shards": 1 }).to_string();
                        async move {
                            Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });

        let mut cfg = DiscordConfig::new("discord-bot-token");
        cfg.api_base_url = format!("http://{http_addr}");
        cfg.http_timeout = Duration::from_millis(120);
        cfg.allow_insecure_loopback = true;
        let ch = DiscordOutboundChannel::new(cfg).unwrap();
        ch.start().await.expect("start");
        ws_accepted_rx.await.expect("WS TCP connected");
        ch.stop(Duration::from_millis(500)).await.expect("hung WS handshake must cancel promptly within 500ms");
        hung_ws_task.abort();
        http_task.abort();

        // 2. Repeated Op 7 / Op 9 reconnects enforce non-zero bounded exponential backoff (no spin loop).
        let spin_ws = TcpListener::bind("127.0.0.1:0").await.expect("bind spin ws");
        let spin_ws_addr = spin_ws.local_addr().expect("addr");
        let times: Arc<Mutex<Vec<easyhub_rt::time::Instant>>> = Arc::default();
        let times_ref = Arc::clone(&times);
        let notify = Arc::new(tokio::sync::Notify::new());
        let notify_srv = Arc::clone(&notify);
        let spin_ws_task = tokio::spawn(async move {
            for round in 0..3 {
                let Ok((stream, _)) = spin_ws.accept().await else {
                    break;
                };
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    break;
                };
                times_ref.lock().unwrap().push(easyhub_rt::time::Instant::now());
                notify_srv.notify_waiters();
                let _ = ws.send(WsMessage::Text(json!({ "op": 10, "d": { "heartbeat_interval": 10_000 } }).to_string().into())).await;
                let op = if round == 0 { 7 } else { 9 };
                let _ = ws.send(WsMessage::Text(json!({ "op": op }).to_string().into())).await;
                let _ = ws.close(None).await;
            }
        });

        let spin_ws_url = format!("{}://{spin_ws_addr}", "ws");
        let spin_http = TcpListener::bind("127.0.0.1:0").await.expect("bind spin http");
        let spin_http_addr = spin_http.local_addr().expect("addr");
        let spin_url_clone = spin_ws_url.clone();
        let spin_http_task = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((stream, _)) = spin_http.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                let u = spin_url_clone.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |_req: Request<hyper::body::Incoming>| {
                        let body = json!({ "url": u, "shards": 1 }).to_string();
                        async move {
                            Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });

        let mut spin_cfg = DiscordConfig::new("discord-bot-token");
        spin_cfg.api_base_url = format!("http://{spin_http_addr}");
        spin_cfg.http_timeout = Duration::from_secs(2);
        spin_cfg.allow_insecure_loopback = true;
        let spin_ch = DiscordOutboundChannel::new(spin_cfg).unwrap();
        spin_ch.start().await.expect("start");
        easyhub_rt::time::timeout(Duration::from_secs(3), async {
            loop {
                if times.lock().unwrap().len() >= 3 {
                    break;
                }
                notify.notified().await;
            }
        })
        .await
        .expect("expected 3 gateway connections");
        spin_ch.stop(Duration::from_secs(1)).await.expect("stop");
        spin_ws_task.abort();
        spin_http_task.abort();

        let stamps = times.lock().unwrap().clone();
        let gap1 = stamps[1].duration_since(stamps[0]);
        let gap2 = stamps[2].duration_since(stamps[1]);
        assert!(gap1 >= Duration::from_millis(80), "Op 7 backoff must be >= ~100ms: {gap1:?}");
        assert!(gap2 >= Duration::from_millis(160), "repeated Op 9 must double backoff: {gap2:?}");
    }
}

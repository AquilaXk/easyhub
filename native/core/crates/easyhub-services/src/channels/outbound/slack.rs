//! Slack outbound IM channel via Socket Mode + Web API (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/slack.py` (MIT; see `NOTICE.md`).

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

// WHY: Bounds 429 Retry-After waits inline on outbound workers to 15 seconds.
pub const SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS: u64 = 15;

// WHY: Default Slack Web API root; overridable in tests for offline mock verification.
pub const SLACK_DEFAULT_API_BASE: &str = "https://slack.com/api";

#[derive(Clone, PartialEq, Eq)]
pub struct SlackConfig {
    /// Bot User OAuth token (`xoxb-...`) used for `chat.postMessage`.
    pub bot_token: String,
    /// App-level token (`xapp-...`) used for Socket Mode `apps.connections.open`.
    pub app_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub allowed_channel_ids: Vec<String>,
    /// Explicit test-only opt-in permitting plaintext loopback Socket Mode URLs.
    pub allow_insecure_loopback: bool,
}

impl std::fmt::Debug for SlackConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackConfig")
            .field("bot_token", &"[REDACTED]")
            .field("app_token", &"[REDACTED]")
            .field("api_base_url", &self.api_base_url)
            .field("http_timeout", &self.http_timeout)
            .field("heartbeat_interval", &self.heartbeat_interval)
            .field("allowed_channel_ids", &self.allowed_channel_ids)
            .field("allow_insecure_loopback", &self.allow_insecure_loopback)
            .finish()
    }
}

impl SlackConfig {
    pub fn new(bot_token: impl Into<String>, app_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            app_token: app_token.into(),
            api_base_url: SLACK_DEFAULT_API_BASE.to_owned(),
            http_timeout: DEFAULT_CHANNEL_HTTP_TIMEOUT,
            heartbeat_interval: Duration::from_millis(250),
            allowed_channel_ids: Vec::new(),
            allow_insecure_loopback: false,
        }
    }

    pub fn validate(&self) -> Result<(), ChannelError> {
        if self.bot_token.is_empty() || !self.bot_token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ChannelError::InvalidConfig("slack bot_token must be non-empty, trimmed, and valid HTTP header ASCII"));
        }
        if self.app_token.is_empty() || !self.app_token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ChannelError::InvalidConfig("slack app_token must be non-empty, trimmed, and valid HTTP header ASCII"));
        }
        if self.http_timeout.is_zero() || self.heartbeat_interval.is_zero() {
            return Err(ChannelError::InvalidConfig("slack timeouts and heartbeat_interval must be non-zero"));
        }
        validate_http_base_url_with(
            &self.api_base_url,
            self.allow_insecure_loopback,
            "slack api_base_url must use https (or http loopback when allow_insecure_loopback is enabled)",
        )?;
        Ok(())
    }
}

/// Escapes Slack reserved characters (`&`, `<`, `>`) while preserving line-leading `>`
/// blockquote markers so raw user/model text cannot inject Slack `<@USER>` or `<url|label>` controls.
pub fn escape_slack_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let mut chars = line.chars();
        if let Some(first) = chars.next() {
            match first {
                '>' => out.push('>'),
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                other => out.push(other),
            }
            for ch in chars {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    other => out.push(other),
                }
            }
        }
    }
    out
}

/// Slack Socket Mode outbound adapter requiring no public webhook endpoint.
pub struct SlackOutboundChannel {
    config: SlackConfig,
    client: reqwest::Client,
    socket_url: Arc<Mutex<Option<String>>>,
    sink: Option<Arc<dyn InboundEventSink>>,
    slot: WorkerSlot,
}

impl SlackOutboundChannel {
    pub fn new(config: SlackConfig) -> Result<Self, ChannelError> {
        Self::new_with_sink(config, None)
    }

    pub fn new_with_sink(config: SlackConfig, sink: Option<Arc<dyn InboundEventSink>>) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        Ok(Self { config, client, socket_url: Arc::new(Mutex::new(None)), sink, slot: WorkerSlot::new() })
    }

    pub fn resolved_socket_url(&self) -> Option<String> {
        self.socket_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Calls `apps.connections.open` with `app_token` to obtain a Socket Mode WebSocket URL.
    pub async fn open_socket_mode_url(&self) -> Result<String, ChannelError> {
        open_socket_mode_url_with(&self.client, &self.config.api_base_url, &self.config.app_token, self.config.allow_insecure_loopback).await
    }
}

async fn open_socket_mode_url_with(
    client: &reqwest::Client,
    api_base_url: &str,
    app_token: &str,
    allow_insecure_loopback: bool,
) -> Result<String, ChannelError> {
    let base = api_base_url.trim_end_matches('/');
    let url = format!("{base}/apps.connections.open");
    let response = client
        .post(&url)
        .bearer_auth(app_token)
        .send()
        .await
        .map_err(|err| classify_channel_send_error("slack", &err, "apps.connections.open transport failed"))?;
    let status = response.status().as_u16();
    let retry_after = parse_retry_after_header(response.headers());
    let body = read_bounded_response("slack", response).await?;
    if status == 429 {
        return Err(ChannelError::RateLimited { channel: "slack", retry_after_secs: retry_after.unwrap_or(5).min(SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS) });
    }
    if status != 200 {
        return Err(ChannelError::PlatformRejected { channel: "slack", status, detail: "apps.connections.open failed".to_owned() });
    }
    let parsed: Value =
        serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected { channel: "slack", status, detail: "invalid JSON response".to_owned() })?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ChannelError::PlatformRejected { channel: "slack", status, detail: "apps.connections.open returned ok=false".to_owned() });
    }
    let wss_url = parsed
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| validate_ws_url_with(s, allow_insecure_loopback))
        .ok_or_else(|| ChannelError::PlatformRejected { channel: "slack", status, detail: "missing Socket Mode url".to_owned() })?;
    Ok(wss_url.to_owned())
}

fn parse_slack_event(payload: &Value, allowed_channel_ids: &[String]) -> Option<InboundChannelEvent> {
    let event = payload.get("payload")?.get("event")?;
    if event.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    if event.get("subtype").is_some_and(|v| !v.is_null()) || event.get("bot_id").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let channel = event.get("channel").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_owned();
    // Fail closed when allowlist is empty or unmatched.
    if allowed_channel_ids.is_empty() || !allowed_channel_ids.iter().any(|allowed| allowed == &channel) {
        return None;
    }
    let sender_id = event.get("user").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_owned();
    let text = event.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_owned();
    let message_id = event.get("ts").and_then(Value::as_str).unwrap_or_default().to_owned();
    let thread_ts = event.get("thread_ts").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    Some(InboundChannelEvent { channel: "slack".to_owned(), chat_id: channel, thread_ts, sender_id, message_id, text })
}

struct SlackLoopParams {
    client: reqwest::Client,
    api_base_url: String,
    app_token: String,
    http_timeout: Duration,
    allow_insecure_loopback: bool,
    allowed_channel_ids: Vec<String>,
    socket_url: Arc<Mutex<Option<String>>>,
    sink: Option<Arc<dyn InboundEventSink>>,
    initial_url: String,
}

async fn run_slack_socket_loop(cancel: CancellationToken, params: SlackLoopParams) {
    let mut next_url = Some(params.initial_url);
    let mut backoff = MIN_CHANNEL_RECONNECT_BACKOFF;

    loop {
        if cancel.is_cancelled() {
            break;
        }
        let ws_url = match next_url.take() {
            Some(url) => url,
            None => {
                let opened = tokio::select! {
                    () = cancel.cancelled() => break,
                    res = open_socket_mode_url_with(&params.client, &params.api_base_url, &params.app_token, params.allow_insecure_loopback) => res,
                };
                match opened {
                    Ok(url) => {
                        *params.socket_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(url.clone());
                        url
                    }
                    Err(err) => {
                        tracing::warn!(channel = "slack", error = %err, "Socket Mode URL open failed; backing off");
                        if !wait_backoff_or_cancel(&cancel, &mut backoff, MAX_CHANNEL_BACKOFF).await {
                            break;
                        }
                        continue;
                    }
                }
            }
        };

        let ws_stream = match connect_channel_ws(&cancel, &ws_url, params.http_timeout).await {
            Ok(Some(stream)) => stream,
            Ok(None) => break,
            Err(err) => {
                tracing::debug!(channel = "slack", error = %err, "Socket Mode connect failed; backing off");
                if !wait_backoff_or_cancel(&cancel, &mut backoff, MAX_CHANNEL_BACKOFF).await {
                    break;
                }
                continue;
            }
        };

        let round_started = easyhub_rt::time::Instant::now();
        let (mut write, mut read) = ws_stream.split();
        loop {
            let next_msg = tokio::select! {
                () = cancel.cancelled() => {
                    send_ws_close_bounded(&mut write).await;
                    return;
                }
                msg = read.next() => msg,
            };
            let Some(Ok(frame)) = next_msg else {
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
                    if let Some(envelope_id) = payload.get("envelope_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        let ack = json!({ "envelope_id": envelope_id }).to_string();
                        let sent = tokio::select! {
                            biased;
                            () = cancel.cancelled() => {
                                send_ws_close_bounded(&mut write).await;
                                return;
                            }
                            ok = send_ws_msg_bounded(&mut write, WsMessage::Text(ack.into()), params.http_timeout) => ok,
                        };
                        if !sent {
                            break;
                        }
                    }
                    match payload.get("type").and_then(Value::as_str) {
                        Some("hello") => {}
                        Some("disconnect") => {
                            send_ws_close_bounded(&mut write).await;
                            break;
                        }
                        Some("events_api") => {
                            if let (Some(event), Some(sink)) = (parse_slack_event(&payload, &params.allowed_channel_ids), params.sink.as_ref())
                                && let Err(err) = sink.dispatch(event).await
                            {
                                tracing::warn!(channel = "slack", error = %err, "inbound sink rejected Slack event");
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

fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers.get("retry-after")?.to_str().ok()?.trim().parse::<u64>().ok()
}

#[async_trait]
impl OutboundChannel for SlackOutboundChannel {
    fn name(&self) -> &'static str {
        "slack"
    }

    fn is_running(&self) -> bool {
        self.slot.is_running()
    }

    async fn start(&self) -> Result<(), ChannelError> {
        let Some(expected_gen) = self.slot.begin_start() else {
            return Ok(());
        };
        let wss_url = self.open_socket_mode_url().await?;
        let params = SlackLoopParams {
            client: self.client.clone(),
            api_base_url: self.config.api_base_url.clone(),
            app_token: self.config.app_token.clone(),
            http_timeout: self.config.http_timeout,
            allow_insecure_loopback: self.config.allow_insecure_loopback,
            allowed_channel_ids: self.config.allowed_channel_ids.clone(),
            socket_url: Arc::clone(&self.socket_url),
            sink: self.sink.clone(),
            initial_url: wss_url.clone(),
        };

        self.slot.finish_start_task_with(
            "slack",
            expected_gen,
            || {
                *self.socket_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(wss_url);
            },
            move |cancel, _| run_slack_socket_loop(cancel, params),
        )
    }

    async fn stop(&self, timeout: Duration) -> Result<(), ChannelError> {
        self.slot
            .stop_with("slack", timeout, || {
                *self.socket_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            })
            .await
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError> {
        if !self.is_running() {
            return Err(ChannelError::Unavailable(ChannelUnavailable::new("slack", "channel is not running")));
        }
        if msg.chat_id.trim().is_empty() {
            return Err(ChannelError::PlatformRejected { channel: "slack", status: 400, detail: "chat_id must be non-empty".to_owned() });
        }
        let base = self.config.api_base_url.trim_end_matches('/');
        let url = format!("{base}/chat.postMessage");
        let mut payload = json!({
            "channel": msg.chat_id,
            "text": escape_slack_text(&msg.text),
        });
        if let Some(thread_ts) = msg.thread_ts.as_deref().filter(|s| !s.is_empty())
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("thread_ts".to_owned(), json!(thread_ts));
        }

        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.config.bot_token)
            .json(&payload)
            .send()
            .await
            .map_err(|err| classify_channel_send_error("slack", &err, "chat.postMessage transport failed"))?;
        let status = response.status().as_u16();
        let retry_after = parse_retry_after_header(response.headers());
        let body = read_bounded_response("slack", response).await?;
        if status == 429 {
            return Err(ChannelError::RateLimited { channel: "slack", retry_after_secs: retry_after.unwrap_or(5).min(SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS) });
        }
        if status != 200 {
            return Err(ChannelError::PlatformRejected { channel: "slack", status, detail: "chat.postMessage failed".to_owned() });
        }
        let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
            channel: "slack",
            status,
            detail: "invalid chat.postMessage JSON".to_owned(),
        })?;
        if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(ChannelError::PlatformRejected { channel: "slack", status, detail: "chat.postMessage returned ok=false".to_owned() });
        }
        let ts = parsed.get("ts").and_then(Value::as_str).unwrap_or_default().to_owned();
        Ok(DeliveryReceipt { channel: "slack", chunks_sent: 1, platform_message_ids: vec![ts] })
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
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    async fn start_mock_slack() -> (String, JoinHandle<()>) {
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
                        let (status, body) = if path.ends_with("/apps.connections.open") {
                            (StatusCode::OK, r#"{"ok":true,"url":"wss://wss-primary.slack.com/link/?ticket=abc"}"#)
                        } else if path.ends_with("/chat.postMessage") {
                            (StatusCode::OK, r#"{"ok":true,"ts":"1700000000.000100"}"#)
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
    fn escape_slack_text_neutralizes_mentions_while_preserving_blockquotes() {
        let input = "> quoted line with <@U123> & a > b\nnormal <http://evil|click>";
        let escaped = escape_slack_text(input);
        assert_eq!(escaped, "> quoted line with &lt;@U123&gt; &amp; a &gt; b\nnormal &lt;http://evil|click&gt;");
    }

    #[tokio::test]
    async fn slack_socket_mode_adapter_opens_posts_and_stops_cleanly_against_local_mock() {
        let (base_url, server_handle) = start_mock_slack().await;
        let mut cfg = SlackConfig::new("xoxb-test", "xapp-test");
        cfg.api_base_url = base_url;
        cfg.allow_insecure_loopback = true;
        let channel = SlackOutboundChannel::new(cfg).unwrap();

        channel.start().await.expect("start");
        assert!(channel.is_running());
        assert_eq!(channel.resolved_socket_url().as_deref(), Some("wss://wss-primary.slack.com/link/?ticket=abc"));

        let msg = OutboundMessage {
            channel_name: "slack".into(),
            chat_id: "C12345".into(),
            thread_ts: Some("1700000000.000001".into()),
            text: "Build <ok> & green".into(),
            ..OutboundMessage::default()
        };
        let receipt = channel.send(&msg).await.expect("send");
        assert_eq!(receipt.chunks_sent, 1);
        assert_eq!(receipt.platform_message_ids, vec!["1700000000.000100"]);

        channel.stop(Duration::from_secs(2)).await.expect("stop");
        assert!(!channel.is_running());
        assert_eq!(channel.resolved_socket_url(), None, "stop() must clear cached socket_url");
        server_handle.abort();

        // Manual Debug masks bot_token and app_token; non-ASCII tokens and zero intervals are rejected.
        let dbg_cfg = format!("{:?}", SlackConfig::new("xoxb-secret-bot", "xapp-secret-app"));
        assert!(!dbg_cfg.contains("xoxb-secret-bot"));
        assert!(!dbg_cfg.contains("xapp-secret-app"));
        assert!(dbg_cfg.contains("[REDACTED]"));
        assert!(matches!(SlackConfig::new("xoxb-한글", "xapp-test").validate(), Err(ChannelError::InvalidConfig(_))));
        assert!(matches!(SlackConfig::new("xoxb-test", "xapp-한글").validate(), Err(ChannelError::InvalidConfig(_))));
        let mut zero_cfg = SlackConfig::new("xoxb-test", "xapp-test");
        zero_cfg.http_timeout = Duration::ZERO;
        assert!(matches!(zero_cfg.validate(), Err(ChannelError::InvalidConfig(_))));
    }

    #[tokio::test]
    async fn slack_clamps_429_retry_after_rejects_oversized_response_and_handles_concurrent_start_stop() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let huge_body = "x".repeat(super::super::MAX_CHANNEL_RESPONSE_BYTES + 128);
        let server_handle = tokio::spawn(async move {
            for _ in 0..10 {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                let huge = huge_body.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                        let huge = huge.clone();
                        async move {
                            let path = req.uri().path().to_owned();
                            if path.ends_with("/apps.connections.open") {
                                Ok::<_, hyper::Error>(
                                    Response::builder()
                                        .status(StatusCode::OK)
                                        .header("content-type", "application/json")
                                        .body(Full::new(Bytes::from(r#"{"ok":true,"url":"wss://wss.slack.com/ok"}"#)))
                                        .unwrap(),
                                )
                            } else if path.ends_with("/chat.postMessage") {
                                // First test uses channel "RATE" for 429, "HUGE" for oversized body.
                                let body_bytes = http_body_util::BodyExt::collect(req.into_body()).await.map(|c| c.to_bytes()).unwrap_or_default();
                                if body_bytes.windows(4).any(|w| w == b"HUGE") {
                                    Ok::<_, hyper::Error>(Response::builder().status(StatusCode::OK).body(Full::new(Bytes::from(huge))).unwrap())
                                } else {
                                    Ok::<_, hyper::Error>(
                                        Response::builder()
                                            .status(StatusCode::TOO_MANY_REQUESTS)
                                            .header("retry-after", "120")
                                            .body(Full::new(Bytes::from(r#"{"ok":false}"#)))
                                            .unwrap(),
                                    )
                                }
                            } else {
                                Ok::<_, hyper::Error>(Response::builder().status(StatusCode::NOT_FOUND).body(Full::new(Bytes::from("{}"))).unwrap())
                            }
                        }
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });

        let mut cfg = SlackConfig::new("xoxb-test", "xapp-test");
        cfg.api_base_url = format!("http://{addr}");
        cfg.allow_insecure_loopback = true;
        let channel = Arc::new(SlackOutboundChannel::new(cfg).unwrap());

        // Concurrent start() calls must not leak a duplicate worker.
        let (r1, r2) = tokio::join!(channel.start(), channel.start());
        r1.expect("start 1");
        r2.expect("start 2");
        assert!(channel.is_running());

        // 429 Retry-After: 120 must clamp to SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS (15).
        let rate_msg = OutboundMessage { channel_name: "slack".into(), chat_id: "RATE".into(), text: "hi".into(), ..OutboundMessage::default() };
        let err = channel.send(&rate_msg).await.unwrap_err();
        assert_eq!(err, ChannelError::RateLimited { channel: "slack", retry_after_secs: SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS });

        // Oversized (>256 KiB) platform response rejected fail-closed.
        let huge_msg = OutboundMessage { channel_name: "slack".into(), chat_id: "HUGE".into(), text: "hi".into(), ..OutboundMessage::default() };
        let err = channel.send(&huge_msg).await.unwrap_err();
        assert!(matches!(err, ChannelError::PlatformRejected { detail, .. } if detail.contains("exceeded")));

        channel.stop(Duration::from_secs(2)).await.expect("stop");
        assert!(!channel.is_running());
        assert_eq!(channel.resolved_socket_url(), None, "stop() must clear cached socket_url");
        server_handle.abort();

        // A concurrent stop() while apps.connections.open is in flight MUST leave socket_url = None.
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
                                .body(Full::new(Bytes::from(r#"{"ok":true,"url":"wss://stale.slack.com/ok"}"#)))
                                .unwrap(),
                        )
                    }
                });
                let _ = http1::Builder::new().serve_connection(io, svc).await;
            }
        });
        let mut slow_cfg = SlackConfig::new("xoxb-test", "xapp-test");
        slow_cfg.api_base_url = format!("http://{slow_addr}");
        slow_cfg.allow_insecure_loopback = true;
        let race_channel = Arc::new(SlackOutboundChannel::new(slow_cfg).unwrap());
        let start_chan = Arc::clone(&race_channel);
        let start_task = tokio::spawn(async move { start_chan.start().await });
        entered_rx.await.expect("server received open request");
        race_channel.stop(Duration::from_secs(1)).await.expect("concurrent stop");
        let _ = release_tx.send(());
        let start_res = start_task.await.expect("join start");
        assert!(start_res.is_err(), "start() raced with stop() must fail closed");
        assert!(!race_channel.is_running());
        assert_eq!(race_channel.resolved_socket_url(), None, "stale start() must NOT populate socket_url after stop()");
        slow_server.abort();
    }

    #[tokio::test]
    async fn slack_socket_mode_acks_envelopes_filters_allowlist_and_reconnects_on_disconnect() {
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
        let ws_url_str = format!("{}://{ws_addr}/socket", "ws");
        let acked_ids: Arc<Mutex<Vec<String>>> = Arc::default();
        let acked_ref = Arc::clone(&acked_ids);
        let ack_notify = Arc::new(tokio::sync::Notify::new());
        let ack_notify_srv = Arc::clone(&ack_notify);

        let ws_server = tokio::spawn(async move {
            for round in 0..2 {
                let Ok((stream, _)) = ws_listener.accept().await else {
                    break;
                };
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    break;
                };
                ws.send(WsMessage::Text(json!({ "type": "hello", "num_connections": 1 }).to_string().into())).await.unwrap();
                if round == 0 {
                    // Send disallowed channel (must STILL be acked, NOT dispatched to sink!)
                    ws.send(WsMessage::Text(
                        json!({
                            "envelope_id": "env-deny",
                            "type": "events_api",
                            "payload": { "event": { "type": "message", "channel": "C_DENY", "user": "U1", "text": "secret", "ts": "100.1" } }
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    // Wait for ack of env-deny
                    if let Some(Ok(WsMessage::Text(ack))) = ws.next().await
                        && let Ok(v) = serde_json::from_str::<Value>(&ack)
                        && let Some(id) = v.get("envelope_id").and_then(Value::as_str)
                    {
                        acked_ref.lock().unwrap().push(id.to_owned());
                    }
                    // Send allowed channel message
                    ws.send(WsMessage::Text(
                        json!({
                            "envelope_id": "env-allow-1",
                            "type": "events_api",
                            "payload": { "event": { "type": "message", "channel": "C_ALLOW", "user": "U2", "text": "ping 1", "ts": "100.2", "thread_ts": "100.0" } }
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    if let Some(Ok(WsMessage::Text(ack))) = ws.next().await
                        && let Ok(v) = serde_json::from_str::<Value>(&ack)
                        && let Some(id) = v.get("envelope_id").and_then(Value::as_str)
                    {
                        acked_ref.lock().unwrap().push(id.to_owned());
                    }
                    // Trigger clean disconnect -> client must reconnect on round 1.
                    ws.send(WsMessage::Text(json!({ "type": "disconnect", "reason": "refresh_requested" }).to_string().into())).await.unwrap();
                    let _ = ws.close(None).await;
                } else {
                    ws.send(WsMessage::Text(
                        json!({
                            "envelope_id": "env-allow-2",
                            "type": "events_api",
                            "payload": { "event": { "type": "message", "channel": "C_ALLOW", "user": "U3", "text": "ping 2", "ts": "200.1" } }
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    if let Some(Ok(WsMessage::Text(ack))) = ws.next().await
                        && let Ok(v) = serde_json::from_str::<Value>(&ack)
                        && let Some(id) = v.get("envelope_id").and_then(Value::as_str)
                    {
                        acked_ref.lock().unwrap().push(id.to_owned());
                        ack_notify_srv.notify_waiters();
                    }
                    easyhub_rt::time::sleep(Duration::from_secs(2)).await;
                }
            }
        });

        let http_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind http");
        let http_addr = http_listener.local_addr().expect("http addr");
        let ws_url_for_http = ws_url_str.clone();
        let http_server = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((stream, _)) = http_listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                let ws_url = ws_url_for_http.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |_req: Request<hyper::body::Incoming>| {
                        let body = json!({ "ok": true, "url": ws_url }).to_string();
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

        let mut cfg = SlackConfig::new("xoxb-test", "xapp-test");
        cfg.api_base_url = format!("http://{http_addr}");
        cfg.allowed_channel_ids = vec!["C_ALLOW".to_owned()];
        cfg.allow_insecure_loopback = true;
        let sink = Arc::new(CollectingSink(Mutex::default(), tokio::sync::Notify::new()));
        let ch = SlackOutboundChannel::new_with_sink(cfg, Some(sink.clone())).unwrap();
        ch.start().await.expect("start slack socket mode");

        easyhub_rt::time::timeout(Duration::from_secs(3), async {
            loop {
                let events_ready = sink.0.lock().unwrap().len() >= 2;
                let acks_ready = acked_ids.lock().unwrap().len() >= 3;
                if events_ready && acks_ready {
                    break;
                }
                tokio::select! {
                    () = sink.1.notified() => {},
                    () = ack_notify.notified() => {},
                }
            }
        })
        .await
        .expect("timed out waiting for Slack reconnect + inbound delivery + envelope ack");

        ch.stop(Duration::from_secs(2)).await.expect("stop");
        assert!(!ch.is_running());
        ws_server.abort();
        http_server.abort();

        let acks = acked_ids.lock().unwrap().clone();
        assert_eq!(acks, vec!["env-deny", "env-allow-1", "env-allow-2"]);
        let events = sink.0.lock().unwrap().clone();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].text, "ping 1");
        assert_eq!(events[0].thread_ts.as_deref(), Some("100.0"));
        assert_eq!(events[1].text, "ping 2");
    }

    #[tokio::test]
    async fn slack_bounds_hung_ws_handshake_close_and_enforces_nonzero_disconnect_backoff() {
        // 1. Hung WebSocket handshake stops cleanly within short budget (no 4s StopTimeout).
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
                // Hold TCP socket open without completing HTTP Upgrade.
                easyhub_rt::time::sleep(Duration::from_secs(10)).await;
            }
        });

        let ws_hung_url = format!("{}://{hung_ws_addr}/socket", "ws");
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
                        let body = json!({ "ok": true, "url": url_inner }).to_string();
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

        let mut cfg = SlackConfig::new("xoxb-test", "xapp-test");
        cfg.api_base_url = format!("http://{http_addr}");
        cfg.http_timeout = Duration::from_millis(120);
        cfg.allow_insecure_loopback = true;
        let ch = SlackOutboundChannel::new(cfg).unwrap();
        ch.start().await.expect("start");
        ws_accepted_rx.await.expect("WS TCP connected");
        ch.stop(Duration::from_millis(500)).await.expect("hung WS handshake must cancel promptly within 500ms");
        hung_ws_task.abort();
        http_task.abort();

        // 2. Repeated immediate `disconnect` frames must enforce non-zero bounded backoff (no spin loop).
        let spin_ws = TcpListener::bind("127.0.0.1:0").await.expect("bind spin ws");
        let spin_ws_addr = spin_ws.local_addr().expect("addr");
        let times: Arc<Mutex<Vec<easyhub_rt::time::Instant>>> = Arc::default();
        let times_ref = Arc::clone(&times);
        let notify = Arc::new(tokio::sync::Notify::new());
        let notify_srv = Arc::clone(&notify);
        let spin_ws_task = tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((stream, _)) = spin_ws.accept().await else {
                    break;
                };
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    break;
                };
                times_ref.lock().unwrap().push(easyhub_rt::time::Instant::now());
                notify_srv.notify_waiters();
                let _ = ws.send(WsMessage::Text(json!({ "type": "hello", "num_connections": 1 }).to_string().into())).await;
                let _ = ws.send(WsMessage::Text(json!({ "type": "disconnect", "reason": "warning" }).to_string().into())).await;
                let _ = ws.close(None).await;
            }
        });

        let spin_ws_url = format!("{}://{spin_ws_addr}/socket", "ws");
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
                        let body = json!({ "ok": true, "url": u }).to_string();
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

        let mut spin_cfg = SlackConfig::new("xoxb-test", "xapp-test");
        spin_cfg.api_base_url = format!("http://{spin_http_addr}");
        spin_cfg.http_timeout = Duration::from_secs(2);
        spin_cfg.allow_insecure_loopback = true;
        let spin_ch = SlackOutboundChannel::new(spin_cfg).unwrap();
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
        .expect("expected 3 socket connections");
        spin_ch.stop(Duration::from_secs(1)).await.expect("stop");
        spin_ws_task.abort();
        spin_http_task.abort();

        let stamps = times.lock().unwrap().clone();
        let gap1 = stamps[1].duration_since(stamps[0]);
        let gap2 = stamps[2].duration_since(stamps[1]);
        assert!(gap1 >= Duration::from_millis(80), "first disconnect backoff must be >= ~100ms: {gap1:?}");
        assert!(gap2 >= Duration::from_millis(160), "repeated rapid disconnect must double backoff: {gap2:?}");
    }
}

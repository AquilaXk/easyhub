//! Slack outbound IM channel via Socket Mode + Web API (no public IP required).
//!
//! Design reference: DeerFlow `backend/app/channels/slack.py` (MIT; see `NOTICE.md`).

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

// WHY: Bounds 429 Retry-After waits inline on outbound workers to 15 seconds.
pub const SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS: u64 = 15;

// WHY: Default Slack Web API root; overridable in tests for offline mock verification.
pub const SLACK_DEFAULT_API_BASE: &str = "https://slack.com/api";

#[derive(Clone, Debug)]
pub struct SlackConfig {
    /// Bot User OAuth token (`xoxb-...`) used for `chat.postMessage`.
    pub bot_token: String,
    /// App-level token (`xapp-...`) used for Socket Mode `apps.connections.open`.
    pub app_token: String,
    pub api_base_url: String,
    pub http_timeout: Duration,
    pub heartbeat_interval: Duration,
}

impl SlackConfig {
    pub fn new(bot_token: impl Into<String>, app_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            app_token: app_token.into(),
            api_base_url: SLACK_DEFAULT_API_BASE.to_owned(),
            http_timeout: DEFAULT_CHANNEL_HTTP_TIMEOUT,
            heartbeat_interval: Duration::from_millis(250),
        }
    }

    pub fn validate(&self) -> Result<(), ChannelError> {
        if self.bot_token.trim().is_empty() {
            return Err(ChannelError::InvalidConfig("slack bot_token must be non-empty"));
        }
        if self.app_token.trim().is_empty() {
            return Err(ChannelError::InvalidConfig("slack app_token must be non-empty"));
        }
        if self.api_base_url.trim().is_empty() {
            return Err(ChannelError::InvalidConfig("slack api_base_url must be non-empty"));
        }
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

struct WorkerState {
    cancel: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

/// Slack Socket Mode outbound adapter requiring no public webhook endpoint.
pub struct SlackOutboundChannel {
    config: SlackConfig,
    client: reqwest::Client,
    running: Arc<AtomicBool>,
    socket_url: Mutex<Option<String>>,
    worker: Mutex<Option<WorkerState>>,
}

impl SlackOutboundChannel {
    pub fn new(config: SlackConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        let client = build_channel_http_client(config.http_timeout)?;
        Ok(Self { config, client, running: Arc::new(AtomicBool::new(false)), socket_url: Mutex::new(None), worker: Mutex::new(None) })
    }

    pub fn resolved_socket_url(&self) -> Option<String> {
        self.socket_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Calls `apps.connections.open` with `app_token` to obtain a Socket Mode WebSocket URL.
    pub async fn open_socket_mode_url(&self) -> Result<String, ChannelError> {
        let base = self.config.api_base_url.trim_end_matches('/');
        let url = format!("{base}/apps.connections.open");
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.config.app_token)
            .send()
            .await
            .map_err(|_| ChannelError::Unavailable(ChannelUnavailable::new("slack", "apps.connections.open transport failed")))?;
        let status = response.status().as_u16();
        let retry_after = parse_retry_after_header(response.headers());
        let body = read_bounded_response("slack", response).await?;
        if status == 429 {
            return Err(ChannelError::RateLimited { channel: "slack", retry_after_secs: retry_after.unwrap_or(5).min(SLACK_MAX_OUTBOUND_RETRY_DELAY_SECS) });
        }
        if status != 200 {
            return Err(ChannelError::PlatformRejected { channel: "slack", status, detail: "apps.connections.open failed".to_owned() });
        }
        let parsed: Value = serde_json::from_slice(&body).map_err(|_| ChannelError::PlatformRejected {
            channel: "slack",
            status,
            detail: "invalid JSON response".to_owned(),
        })?;
        if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(ChannelError::PlatformRejected { channel: "slack", status, detail: "apps.connections.open returned ok=false".to_owned() });
        }
        let wss_url = parsed
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("wss://") || s.starts_with("ws://"))
            .ok_or_else(|| ChannelError::PlatformRejected { channel: "slack", status, detail: "missing Socket Mode url".to_owned() })?;
        Ok(wss_url.to_owned())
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
        self.running.load(Ordering::SeqCst)
    }

    async fn start(&self) -> Result<(), ChannelError> {
        if self.is_running() {
            return Ok(());
        }
        let wss_url = self.open_socket_mode_url().await?;
        *self.socket_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(wss_url);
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
            stop_worker_bounded("slack", &state.cancel, state.handle, timeout).await?;
        }
        Ok(())
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError> {
        if !self.is_running() {
            return Err(ChannelError::Unavailable(ChannelUnavailable::new("slack", "channel is not running")));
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
            .map_err(|_| ChannelError::Unavailable(ChannelUnavailable::new("slack", "chat.postMessage transport failed")))?;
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
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Request, Response, StatusCode};
    use hyper_util::rt::TokioIo;
    use tokio::net::TcpListener;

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
        server_handle.abort();
    }
}

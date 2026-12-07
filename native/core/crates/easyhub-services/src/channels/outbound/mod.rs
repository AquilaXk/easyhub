//! Public-IP-free outbound IM channel trait, outbox parking semantics, and Telegram/Slack/Discord adapters.
//!
//! Design reference: DeerFlow `backend/app/channels/{base,telegram,slack,discord}.py` (MIT; see `NOTICE.md`).
//! Clean-room Rust implementation providing:
//! - [`OutboundChannel`] async lifecycle & delivery contract with bounded graceful shutdown.
//! - [`ChannelUnavailable`] error class distinguishing transient local connectivity failures
//!   (which park outbox rows without consuming retry budget) from platform rejections.
//! - [`attachment_delivery_text`] shared partial-failure/unsupported notice guaranteed never
//!   to expose host filesystem paths or raw provider errors.
//! - Outbound-only adapters requiring no public IP: Telegram long-polling, Slack Socket Mode,
//!   and Discord Gateway.

pub mod discord;
pub mod manager;
pub mod slack;
pub mod telegram;

pub use manager::{DiscordEntry, OutboundChannelManager, OutboundChannelsConfig, SlackEntry, TelegramEntry};

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

// WHY: Bounds HTTP API responses from IM platforms to 256 KiB against hostile or runaway endpoints.
pub const MAX_CHANNEL_RESPONSE_BYTES: usize = 256 * 1024;

// WHY: Bounds incoming WebSocket frames from Slack Socket Mode / Discord Gateway to 256 KiB.
pub const MAX_CHANNEL_WS_FRAME_BYTES: usize = MAX_CHANNEL_RESPONSE_BYTES;

// WHY: Default bounded teardown budget keeps channel shutdown inside daemon exit windows.
pub const DEFAULT_CHANNEL_STOP_TIMEOUT: Duration = Duration::from_secs(4);

// WHY: Default HTTP request timeout prevents hung platform sockets from blocking outbox workers.
pub const DEFAULT_CHANNEL_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

// WHY: Initial transient reconnect delay for polling / WebSocket loops before exponential backoff.
pub const DEFAULT_CHANNEL_BACKOFF: Duration = Duration::from_millis(250);

// WHY: Minimum delay after protocol-requested reconnects (disconnect / Op 7 / Op 9) to prevent zero-delay spin loops.
pub const MIN_CHANNEL_RECONNECT_BACKOFF: Duration = Duration::from_millis(100);

// WHY: Bounds WebSocket Close frame writes so broken sockets cannot stall shutdown to StopTimeout.
pub const CHANNEL_WS_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);

// WHY: Bounds exponential reconnect backoff ceiling to 30s so channels recover quickly after outages.
pub const MAX_CHANNEL_BACKOFF: Duration = Duration::from_secs(30);

/// Transient local connectivity outage: the channel cannot accept traffic right now.
///
/// Distinct from a platform rejection of a well-formed send: outbox workers park rows with
/// `count_attempt = false` on this error so a local outage never exhausts the retry budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelUnavailable {
    pub channel: &'static str,
    pub reason: String,
}

impl ChannelUnavailable {
    pub fn new(channel: &'static str, reason: impl Into<String>) -> Self {
        Self { channel, reason: reason.into() }
    }
}

impl std::fmt::Display for ChannelUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "channel '{}' unavailable: {}", self.channel, self.reason)
    }
}

impl std::error::Error for ChannelUnavailable {}

/// Typed error surface for outbound IM channels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelError {
    /// Local transport outage or stopped channel; MUST NOT consume outbox retry budget.
    Unavailable(ChannelUnavailable),
    /// Remote platform rejected a well-formed request (4xx/5xx API error); consumes retry budget.
    PlatformRejected { channel: &'static str, status: u16, detail: String },
    /// Remote platform asked the client to back off (`429 Retry-After`).
    RateLimited { channel: &'static str, retry_after_secs: u64 },
    /// Invalid adapter configuration (missing token, invalid base URL, etc.).
    InvalidConfig(&'static str),
    /// Bounded shutdown expired while a background polling/socket worker was still alive.
    StopTimeout { channel: &'static str, timeout_ms: u64 },
    /// Capability not supported by this channel.
    Unsupported { channel: &'static str, capability: &'static str },
}

impl ChannelError {
    /// Returns `false` for [`ChannelError::Unavailable`] so transient local connectivity
    /// failures park outbox rows without decrementing their retry budget.
    pub const fn should_consume_retry_budget(&self) -> bool {
        match self {
            Self::Unavailable(_) => false,
            Self::PlatformRejected { .. } | Self::RateLimited { .. } | Self::InvalidConfig(_) | Self::StopTimeout { .. } | Self::Unsupported { .. } => true,
        }
    }

    pub const fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(err) => std::fmt::Display::fmt(err, f),
            Self::PlatformRejected { channel, status, detail } => {
                write!(f, "channel '{channel}' rejected request with HTTP {status}: {detail}")
            }
            Self::RateLimited { channel, retry_after_secs } => {
                write!(f, "channel '{channel}' rate limited (retry after {retry_after_secs}s)")
            }
            Self::InvalidConfig(detail) => write!(f, "invalid channel config: {detail}"),
            Self::StopTimeout { channel, timeout_ms } => {
                write!(f, "channel '{channel}' worker did not stop within {timeout_ms}ms")
            }
            Self::Unsupported { channel, capability } => {
                write!(f, "channel '{channel}' does not support {capability}")
            }
        }
    }
}

impl std::error::Error for ChannelError {}

/// Attachment descriptor carried on an [`OutboundMessage`].
///
/// Only the sanitized basename is ever rendered in user-facing delivery notices; host paths
/// stay strictly server-side and are never echoed to external chats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAttachment {
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
}

impl ResolvedAttachment {
    pub fn new(filename: impl Into<String>, mime_type: impl Into<String>, size_bytes: u64) -> Self {
        Self { filename: filename.into(), mime_type: mime_type.into(), size_bytes }
    }

    /// Returns a safe display name stripped of any Unix/Windows directory components and newlines.
    pub fn safe_display_name(&self) -> String {
        let base = self.filename.rsplit(['/', '\\']).next().unwrap_or(&self.filename);
        let collapsed = base.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() { "attachment".to_owned() } else { collapsed }
    }
}

/// Outbound chat reply or notification payload dispatched through an [`OutboundChannel`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutboundMessage {
    pub channel_name: String,
    pub chat_id: String,
    pub thread_ts: Option<String>,
    pub text: String,
    pub attachments: Vec<ResolvedAttachment>,
    pub metadata: BTreeMap<String, String>,
}

/// Verified inbound message emitted by a live outbound channel loop (Telegram/Slack/Discord).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InboundChannelEvent {
    pub channel: String,
    pub chat_id: String,
    pub thread_ts: Option<String>,
    pub sender_id: String,
    pub message_id: String,
    pub text: String,
}

/// Async sink receiving allowlisted inbound channel messages.
#[async_trait]
pub trait InboundEventSink: Send + Sync {
    async fn dispatch(&self, event: InboundChannelEvent) -> Result<(), String>;
}

/// Platform acknowledgment returned after a successful send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub channel: &'static str,
    pub chunks_sent: usize,
    pub platform_message_ids: Vec<String>,
}

/// Public-IP-free IM channel contract (long-polling, Socket Mode, or Gateway).
#[async_trait]
pub trait OutboundChannel: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_running(&self) -> bool;

    fn supports_files(&self) -> bool {
        false
    }

    async fn start(&self) -> Result<(), ChannelError>;

    /// Stops the channel gracefully within `timeout`, returning [`ChannelError::StopTimeout`]
    /// if a background worker remains alive past the bound.
    async fn stop(&self, timeout: Duration) -> Result<(), ChannelError>;

    async fn send(&self, msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError>;

    async fn send_file(&self, _msg: &OutboundMessage, _attachment: &ResolvedAttachment) -> Result<bool, ChannelError> {
        Ok(false)
    }

    async fn send_notification(&self, target: &str, text_markdown: &str) -> Result<DeliveryReceipt, ChannelError> {
        if !self.is_running() {
            return Err(ChannelError::Unavailable(ChannelUnavailable::new(self.name(), "channel is not running")));
        }
        let msg = OutboundMessage {
            channel_name: self.name().to_owned(),
            chat_id: target.to_owned(),
            thread_ts: None,
            text: text_markdown.to_owned(),
            attachments: Vec::new(),
            metadata: BTreeMap::new(),
        };
        self.send(&msg).await
    }
}

/// Formats shared attachment failure or unsupported feedback without host paths or provider errors.
pub fn attachment_delivery_text(msg: &OutboundMessage, failed: &[ResolvedAttachment], unsupported: bool) -> String {
    let locale = msg.metadata.get("locale").map(|s| s.to_ascii_lowercase());
    let first_line = msg.text.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let is_korean = match locale.as_deref() {
        Some(loc) => loc.starts_with("ko"),
        None => first_line.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)),
    };
    let is_chinese = !is_korean
        && match locale.as_deref() {
            Some(loc) => loc.starts_with("zh"),
            None => first_line.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
        };

    if unsupported {
        if is_korean {
            return "이 채널은 파일 첨부 전송을 지원하지 않습니다. EasyHub 대화에서 파일을 다운로드하세요.".to_owned();
        }
        if is_chinese {
            return "当前渠道不支持发送附件。请到 EasyHub 会话下载文件。".to_owned();
        }
        return "This channel does not support sending files. Open the EasyHub conversation to download them.".to_owned();
    }

    let filenames = failed.iter().map(|att| format!("- {}", att.safe_display_name())).collect::<Vec<_>>().join("\n");
    let total = msg.attachments.len();
    let sent = total.saturating_sub(failed.len());

    if is_korean {
        let status = if sent > 0 {
            format!("첨부 파일 {sent}/{total}건을 전송했습니다. 아래 파일은 전송하지 못했습니다:")
        } else {
            "아래 첨부 파일을 이 채팅으로 전송하지 못했습니다:".to_owned()
        };
        return format!("{status}\n{filenames}\n파일은 EasyHub 대화에 그대로 남아 있어 다운로드할 수 있습니다.");
    }
    if is_chinese {
        let status = if sent > 0 { format!("已发送 {sent}/{total} 个附件，以下附件未能发送：") } else { "附件未能发送：".to_owned() };
        return format!("{status}\n{filenames}\n文件仍保留在 EasyHub 会话中，可前往下载。");
    }
    let status =
        if sent > 0 { format!("Sent {sent}/{total} files. These files could not be sent:") } else { "These files could not be sent in this chat:".to_owned() };
    format!("{status}\n{filenames}\nThe files remain available in the EasyHub conversation.")
}

/// Outbox row tracked by a notification delivery worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub id: String,
    pub target: String,
    pub text_markdown: String,
    pub attempts_used: u32,
}

/// Result of one outbox delivery attempt showing whether the retry budget was consumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxDisposition {
    Delivered(DeliveryReceipt),
    /// Channel was transiently unavailable: parked WITHOUT incrementing `attempts_used`.
    ParkedWithoutAttempt {
        attempts_used: u32,
        reason: String,
    },
    /// Platform rejected or rate-limited: attempt counted and retry scheduled.
    RetryScheduled {
        attempts_used: u32,
        retry_after_secs: Option<u64>,
    },
    /// Retry budget exhausted by platform rejections.
    DeadLettered {
        attempts_used: u32,
        detail: String,
    },
}

/// Delivers one outbox row through `channel`, parking without consuming the retry budget on
/// [`ChannelError::Unavailable`].
pub async fn deliver_outbox_row(channel: &dyn OutboundChannel, row: &mut OutboxRow, max_attempts: u32) -> OutboxDisposition {
    match channel.send_notification(&row.target, &row.text_markdown).await {
        Ok(receipt) => OutboxDisposition::Delivered(receipt),
        Err(err) if !err.should_consume_retry_budget() => OutboxDisposition::ParkedWithoutAttempt { attempts_used: row.attempts_used, reason: err.to_string() },
        Err(err) => {
            row.attempts_used = row.attempts_used.saturating_add(1);
            if row.attempts_used >= max_attempts {
                return OutboxDisposition::DeadLettered { attempts_used: row.attempts_used, detail: err.to_string() };
            }
            let retry_after_secs = match err {
                ChannelError::RateLimited { retry_after_secs, .. } => Some(retry_after_secs),
                _ => None,
            };
            OutboxDisposition::RetryScheduled { attempts_used: row.attempts_used, retry_after_secs }
        }
    }
}

/// Validates that an untrimmed channel API base URL parses as `https` (or `http` ONLY when
/// `allow_insecure_loopback` is true and the host is a loopback address), with a host and without
/// whitespace, control characters, userinfo, query strings, or fragments.
pub(crate) fn validate_http_base_url_with(url: &str, allow_insecure_loopback: bool, err_msg: &'static str) -> Result<(), ChannelError> {
    if url.is_empty() || url.chars().any(char::is_whitespace) || has_control_chars(url) {
        return Err(ChannelError::InvalidConfig(err_msg));
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| ChannelError::InvalidConfig(err_msg))?;
    if !parsed.has_host() || !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ChannelError::InvalidConfig(err_msg));
    }
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if allow_insecure_loopback && parsed.host_str().is_some_and(is_loopback_host) => Ok(()),
        _ => Err(ChannelError::InvalidConfig(err_msg)),
    }
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost") || trimmed == "127.0.0.1" || trimmed == "::1"
}

/// Validates that an untrimmed WebSocket URL uses the `wss` scheme (or plain `ws` ONLY when
/// `allow_insecure_loopback` is true and the host is a loopback address), has a host, and
/// contains no whitespace or ASCII control chars.
pub(crate) fn validate_ws_url_with(url: &str, allow_insecure_loopback: bool) -> bool {
    if url.is_empty() || url.chars().any(char::is_whitespace) || has_control_chars(url) {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    match parsed.scheme() {
        "wss" => true,
        "ws" => allow_insecure_loopback && is_loopback_host(host),
        _ => false,
    }
}

pub(crate) fn channel_ws_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_CHANNEL_WS_FRAME_BYTES))
        .max_frame_size(Some(MAX_CHANNEL_WS_FRAME_BYTES))
}

pub(crate) type ChannelWsStream = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) async fn connect_channel_ws(cancel: &CancellationToken, url: &str, handshake_timeout: Duration) -> Result<Option<ChannelWsStream>, String> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Ok(None),
        res = easyhub_rt::time::timeout(
            handshake_timeout,
            tokio_tungstenite::connect_async_with_config(url, Some(channel_ws_config()), false),
        ) => match res {
            Ok(Ok((stream, _))) => Ok(Some(stream)),
            Ok(Err(err)) => Err(err.to_string()),
            Err(_) => Err(format!("WebSocket handshake timed out after {}ms", handshake_timeout.as_millis())),
        },
    }
}

pub(crate) async fn send_ws_msg_bounded<S, E>(write: &mut S, msg: tokio_tungstenite::tungstenite::Message, timeout: Duration) -> bool
where
    S: futures::Sink<tokio_tungstenite::tungstenite::Message, Error = E> + Unpin,
{
    matches!(easyhub_rt::time::timeout(timeout, futures::SinkExt::send(write, msg)).await, Ok(Ok(())))
}

pub(crate) async fn send_ws_close_bounded<S, E>(write: &mut S)
where
    S: futures::Sink<tokio_tungstenite::tungstenite::Message, Error = E> + Unpin,
{
    let _ = send_ws_msg_bounded(write, tokio_tungstenite::tungstenite::Message::Close(None), CHANNEL_WS_CLOSE_TIMEOUT).await;
}

pub(crate) async fn sleep_backoff_or_cancel(cancel: &CancellationToken, delay: Duration) -> bool {
    tokio::select! {
        biased;
        () = cancel.cancelled() => false,
        () = easyhub_rt::time::sleep(delay.max(Duration::from_millis(1))) => true,
    }
}

pub(crate) async fn wait_backoff_or_cancel(cancel: &CancellationToken, backoff: &mut Duration, max_backoff: Duration) -> bool {
    let delay = (*backoff).max(MIN_CHANNEL_RECONNECT_BACKOFF).min(max_backoff);
    *backoff = delay.saturating_mul(2).min(max_backoff);
    sleep_backoff_or_cancel(cancel, delay).await
}

/// Classifies a `reqwest` send failure: builder/non-transport request errors reflect invalid
/// configuration (and consume retry budget), while connect/timeout/body/decode/IO failures
/// remain [`ChannelError::Unavailable`] so outbox rows park without losing retries.
pub(crate) fn classify_channel_send_error(channel: &'static str, err: &reqwest::Error, transport_reason: &'static str) -> ChannelError {
    if err.is_builder() {
        return ChannelError::InvalidConfig("invalid channel HTTP request configuration");
    }
    if err.is_timeout() || err.is_connect() || err.is_body() || err.is_decode() {
        return ChannelError::Unavailable(ChannelUnavailable::new(channel, transport_reason));
    }
    if err.is_request() {
        return ChannelError::InvalidConfig("channel HTTP request rejected by client");
    }
    ChannelError::Unavailable(ChannelUnavailable::new(channel, transport_reason))
}

/// Returns `true` if `value` contains any ASCII control character (`< 0x20` or `0x7F`).
pub(crate) fn has_control_chars(value: &str) -> bool {
    value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

struct WorkerState {
    running: Arc<AtomicBool>,
    cancel: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

/// Race-free background worker lifecycle slot shared by outbound IM channel adapters.
///
/// Tracks a monotonic generation and per-generation `running` flag so a concurrent `stop()`
/// during async startup aborts worker installation fail-closed, an exiting old worker can never
/// clear a newer generation's `running` flag, and dropping the slot aborts any live worker task.
pub(crate) struct WorkerSlot {
    lifecycle_gen: AtomicU64,
    worker: Mutex<Option<WorkerState>>,
}

impl WorkerSlot {
    pub(crate) fn new() -> Self {
        Self { lifecycle_gen: AtomicU64::new(0), worker: Mutex::new(None) }
    }

    pub(crate) fn is_running(&self) -> bool {
        let guard = self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.as_ref().is_some_and(|w| w.running.load(Ordering::SeqCst))
    }

    /// Captures the current lifecycle generation before async bootstrap; returns `None` if already running.
    pub(crate) fn begin_start(&self) -> Option<u64> {
        let guard = self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.as_ref().is_some_and(|w| w.running.load(Ordering::SeqCst)) {
            return None;
        }
        Some(self.lifecycle_gen.load(Ordering::SeqCst))
    }

    /// Atomically installs a real background worker task under the generation lock.
    pub(crate) fn finish_start_task_with<F, Fut>(
        &self,
        channel: &'static str,
        expected_gen: u64,
        on_installed: impl FnOnce(),
        spawn_fn: F,
    ) -> Result<(), ChannelError>
    where
        F: FnOnce(CancellationToken, Arc<AtomicBool>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let mut guard = self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.lifecycle_gen.load(Ordering::SeqCst) != expected_gen {
            return Err(ChannelError::Unavailable(ChannelUnavailable::new(channel, "channel stopped during startup")));
        }
        if guard.as_ref().is_some_and(|w| w.running.load(Ordering::SeqCst)) {
            return Ok(());
        }
        if let Some(old) = guard.take() {
            old.cancel.cancel();
            if let Some(handle) = old.handle {
                handle.abort();
            }
        }
        let cancel = CancellationToken::new();
        let worker_cancel = cancel.clone();
        let running_flag = Arc::new(AtomicBool::new(true));
        let worker_running = Arc::clone(&running_flag);

        on_installed();
        let fut = spawn_fn(worker_cancel, Arc::clone(&worker_running));
        let handle = tokio::spawn(async move {
            fut.await;
            worker_running.store(false, Ordering::SeqCst);
        });
        *guard = Some(WorkerState { running: running_flag, cancel, handle: Some(handle) });
        Ok(())
    }

    pub(crate) async fn stop(&self, channel: &'static str, timeout: Duration) -> Result<(), ChannelError> {
        self.stop_with(channel, timeout, || {}).await
    }

    /// Advances the lifecycle generation, clears `on_stop` state atomically under the lifecycle
    /// lock, and tears down any live worker within `timeout`.
    pub(crate) async fn stop_with(&self, channel: &'static str, timeout: Duration, on_stop: impl FnOnce()) -> Result<(), ChannelError> {
        let state = {
            let mut guard = self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            self.lifecycle_gen.fetch_add(1, Ordering::SeqCst);
            on_stop();
            let state = guard.take();
            if let Some(ref s) = state {
                s.running.store(false, Ordering::SeqCst);
            }
            state
        };
        if let Some(state) = state {
            stop_worker_bounded(channel, &state.cancel, state.handle, timeout).await?;
        }
        Ok(())
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        let state = {
            let mut guard = self.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            self.lifecycle_gen.fetch_add(1, Ordering::SeqCst);
            guard.take()
        };
        if let Some(state) = state {
            state.running.store(false, Ordering::SeqCst);
            state.cancel.cancel();
            if let Some(handle) = state.handle {
                handle.abort();
            }
        }
    }
}

/// Builds a hardened HTTP client with redirects disabled and a bounded request timeout.
pub(crate) fn build_channel_http_client(timeout: Duration) -> Result<reqwest::Client, ChannelError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|_| ChannelError::InvalidConfig("failed to construct HTTP client"))
}

/// Reads a bounded HTTP response body up to [`MAX_CHANNEL_RESPONSE_BYTES`].
pub(crate) async fn read_bounded_response(channel: &'static str, mut response: reqwest::Response) -> Result<Vec<u8>, ChannelError> {
    if let Some(declared) = response.content_length()
        && declared > MAX_CHANNEL_RESPONSE_BYTES as u64
    {
        return Err(ChannelError::PlatformRejected {
            channel,
            status: response.status().as_u16(),
            detail: format!("response exceeded {MAX_CHANNEL_RESPONSE_BYTES} bytes"),
        });
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ChannelError::Unavailable(ChannelUnavailable::new(channel, "response stream failed")))? {
        if body.len().saturating_add(chunk.len()) > MAX_CHANNEL_RESPONSE_BYTES {
            return Err(ChannelError::PlatformRejected {
                channel,
                status: response.status().as_u16(),
                detail: format!("response exceeded {MAX_CHANNEL_RESPONSE_BYTES} bytes"),
            });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Cancels and awaits a channel background worker within `timeout`; aborts and returns
/// [`ChannelError::StopTimeout`] if the task refuses to finish within budget.
pub(crate) async fn stop_worker_bounded(
    channel: &'static str,
    cancel: &CancellationToken,
    handle: Option<JoinHandle<()>>,
    timeout: Duration,
) -> Result<(), ChannelError> {
    cancel.cancel();
    let Some(mut handle) = handle else {
        return Ok(());
    };
    match easyhub_rt::time::timeout(timeout, &mut handle).await {
        Ok(_) => Ok(()),
        Err(_) => {
            handle.abort();
            Err(ChannelError::StopTimeout { channel, timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct UnavailableStub;

    #[async_trait]
    impl OutboundChannel for UnavailableStub {
        fn name(&self) -> &'static str {
            "stub"
        }

        fn is_running(&self) -> bool {
            false
        }

        async fn start(&self) -> Result<(), ChannelError> {
            Ok(())
        }

        async fn stop(&self, _timeout: Duration) -> Result<(), ChannelError> {
            Ok(())
        }

        async fn send(&self, _msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError> {
            Err(ChannelError::Unavailable(ChannelUnavailable::new("stub", "offline")))
        }
    }

    struct RejectingStub;

    #[async_trait]
    impl OutboundChannel for RejectingStub {
        fn name(&self) -> &'static str {
            "reject"
        }

        fn is_running(&self) -> bool {
            true
        }

        async fn start(&self) -> Result<(), ChannelError> {
            Ok(())
        }

        async fn stop(&self, _timeout: Duration) -> Result<(), ChannelError> {
            Ok(())
        }

        async fn send(&self, _msg: &OutboundMessage) -> Result<DeliveryReceipt, ChannelError> {
            Err(ChannelError::PlatformRejected { channel: "reject", status: 400, detail: "bad chat_id".to_owned() })
        }
    }

    #[test]
    fn attachment_delivery_text_never_leaks_host_paths_or_old_brand_names() {
        let att_unix = ResolvedAttachment::new("/Users/alice/private/report 2026.pdf", "application/pdf", 1234);
        let att_win = ResolvedAttachment::new(r"C:\Users\alice\secret\budget.xlsx", "application/vnd.ms-excel", 5678);
        let msg = OutboundMessage {
            channel_name: "telegram".into(),
            chat_id: "123".into(),
            thread_ts: None,
            text: "Here are the files".into(),
            attachments: vec![att_unix.clone(), att_win.clone()],
            metadata: BTreeMap::new(),
        };
        let notice = attachment_delivery_text(&msg, &[att_unix, att_win], false);
        assert!(notice.contains("- report 2026.pdf"));
        assert!(notice.contains("- budget.xlsx"));
        assert!(!notice.contains("/Users/alice"));
        assert!(!notice.contains(r"C:\Users\alice"));
        assert!(notice.contains("EasyHub"));
        assert!(!notice.contains("DeerFlow"));

        // Korean auto-detection + unsupported branch.
        let ko_msg = OutboundMessage { text: "보고서를 보냅니다".into(), ..msg };
        let ko_notice = attachment_delivery_text(&ko_msg, &[], true);
        assert!(ko_notice.contains("지원하지 않습니다"));
        assert!(ko_notice.contains("EasyHub"));
    }

    #[tokio::test]
    async fn channel_unavailable_parks_outbox_without_consuming_retry_budget() {
        let mut row = OutboxRow { id: "row-1".into(), target: "user-1".into(), text_markdown: "Done".into(), attempts_used: 0 };
        for _ in 0..5 {
            let disp = deliver_outbox_row(&UnavailableStub, &mut row, 3).await;
            assert!(matches!(disp, OutboxDisposition::ParkedWithoutAttempt { attempts_used: 0, .. }));
            assert_eq!(row.attempts_used, 0);
        }

        // Platform rejections DO consume retry budget and dead-letter at max_attempts.
        let d1 = deliver_outbox_row(&RejectingStub, &mut row, 2).await;
        assert!(matches!(d1, OutboxDisposition::RetryScheduled { attempts_used: 1, .. }));
        let d2 = deliver_outbox_row(&RejectingStub, &mut row, 2).await;
        assert!(matches!(d2, OutboxDisposition::DeadLettered { attempts_used: 2, .. }));
    }

    #[tokio::test]
    async fn stop_worker_bounded_returns_timeout_for_stuck_worker() {
        let cancel = CancellationToken::new();
        let handle = tokio::spawn(async move {
            // Deliberately ignore cancel token to test bounded teardown.
            easyhub_rt::time::sleep(Duration::from_secs(10)).await;
        });
        let err = stop_worker_bounded("stuck", &cancel, Some(handle), Duration::from_millis(30)).await.unwrap_err();
        assert!(matches!(err, ChannelError::StopTimeout { channel: "stuck", .. }));
    }

    #[tokio::test]
    async fn validates_untrimmed_base_urls_classifies_builder_vs_connect_errors_and_isolates_worker_generations() {
        for bad in [
            " https://api.example.com",
            "https://api.example.com\n",
            "https://api.example.com/a b",
            "https://",
            "https://api.example.com?q=1",
            "https://api.example.com#frag",
            "https://user:pass@api.example.com",
        ] {
            assert!(matches!(validate_http_base_url_with(bad, true, "bad url"), Err(ChannelError::InvalidConfig(_))), "expected rejection for {bad:?}");
        }
        assert!(validate_http_base_url_with("https://api.example.com/v1", false, "bad url").is_ok());
        assert!(validate_http_base_url_with("http://127.0.0.1:8080", false, "bad url").is_err(), "insecure loopback http must fail without opt-in");
        assert!(validate_http_base_url_with("http://127.0.0.1:8080", true, "bad url").is_ok(), "explicit loopback opt-in allows localhost http");
        assert!(validate_http_base_url_with("http://remote.example.com/v1", true, "bad url").is_err(), "non-loopback http must ALWAYS fail closed");
        assert!(!validate_ws_url_with("wss://example.com/path with space", false));
        let loopback_ws = format!("{}://{}:9000/socket", "ws", "127.0.0.1");
        assert!(!validate_ws_url_with(&loopback_ws, false), "insecure loopback ws must stay disabled by default");
        assert!(validate_ws_url_with(&loopback_ws, true), "explicit loopback opt-in allows localhost ws");
        let remote_ws = format!("{}://remote.example.com/socket", "ws");
        assert!(!validate_ws_url_with(&remote_ws, true), "non-loopback insecure ws must ALWAYS fail closed");

        // Builder errors map to InvalidConfig (consumes retry budget); closed-port connect errors map to Unavailable.
        let client = build_channel_http_client(Duration::from_secs(2)).unwrap();
        let builder_err = client.post("http://[::1").send().await.unwrap_err();
        let mapped_builder = classify_channel_send_error("test", &builder_err, "transport failed");
        assert!(matches!(mapped_builder, ChannelError::InvalidConfig(_)));
        assert!(mapped_builder.should_consume_retry_budget());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = listener.local_addr().unwrap();
        drop(listener);
        let connect_err = client.post(format!("http://{closed_addr}/ping")).send().await.unwrap_err();
        let mapped_connect = classify_channel_send_error("test", &connect_err, "transport failed");
        assert!(mapped_connect.is_unavailable());
        assert!(!mapped_connect.should_consume_retry_budget());

        // Per-generation running isolation + Drop cleanup on WorkerSlot.
        let slot = WorkerSlot::new();
        let gen0 = slot.begin_start().unwrap();
        slot.finish_start_task_with("test", gen0, || {}, |c, _| async move { c.cancelled().await }).unwrap();
        assert!(slot.is_running());

        // Advancing generation via stop() prevents a stale start from installing.
        let stale_gen = gen0;
        slot.stop("test", Duration::from_secs(1)).await.unwrap();
        assert!(!slot.is_running());
        let stale_res = slot.finish_start_task_with("test", stale_gen, || {}, |c, _| async move { c.cancelled().await });
        assert!(stale_res.is_err());
        assert!(!slot.is_running());

        // Starting a new generation stays running cleanly and Drop aborts its task.
        let gen1 = slot.begin_start().unwrap();
        slot.finish_start_task_with("test", gen1, || {}, |c, _| async move { c.cancelled().await }).unwrap();
        assert!(slot.is_running());
        drop(slot);
    }
}

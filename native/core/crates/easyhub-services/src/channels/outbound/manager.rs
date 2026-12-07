//! Runtime switch, config parsing, and lifecycle manager for outbound IM channels.
//!
//! All outbound channels (Telegram long-polling, Slack Socket Mode, Discord Gateway) remain
//! disabled by default until `channels.outbound.enabled = true` (or `EASYHUB_OUTBOUND_CHANNELS_ENABLED=true`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::discord::{DISCORD_DEFAULT_INTENTS, DiscordConfig, DiscordOutboundChannel};
use super::slack::{SlackConfig, SlackOutboundChannel};
use super::telegram::{TelegramConfig, TelegramOutboundChannel};
use super::{
    ChannelError, ChannelUnavailable, DEFAULT_CHANNEL_STOP_TIMEOUT, DeliveryReceipt, InboundEventSink, OutboundChannel, OutboundMessage, OutboxDisposition,
    OutboxRow, deliver_outbox_row,
};

fn parse_bool_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn string_list(obj: &serde_json::Map<String, Value>, key: &str) -> Vec<String> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    Value::String(s) => {
                        let trimmed = s.trim();
                        (!trimmed.is_empty()).then(|| trimmed.to_owned())
                    }
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_secret(obj: &serde_json::Map<String, Value>, json_key: &str, env_key: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    match env(env_key) {
        Some(v) => v.trim().to_owned(),
        None => obj.get(json_key).and_then(Value::as_str).unwrap_or_default().trim().to_owned(),
    }
}

fn duration_ms_or(obj: &serde_json::Map<String, Value>, key: &str, default: Duration) -> Duration {
    obj.get(key).and_then(Value::as_u64).map(Duration::from_millis).unwrap_or(default)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TelegramEntry {
    pub enabled: bool,
    pub config: TelegramConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlackEntry {
    pub enabled: bool,
    pub config: SlackConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordEntry {
    pub enabled: bool,
    pub config: DiscordConfig,
}

/// Resolved config for opt-in outbound IM channels (`channels.outbound`). Disabled by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutboundChannelsConfig {
    pub enabled: bool,
    pub target_session_id: Option<String>,
    pub telegram: Option<TelegramEntry>,
    pub slack: Option<SlackEntry>,
    pub discord: Option<DiscordEntry>,
}

/// Fast check returning whether outbound channels are switched on without exposing secrets.
pub fn outbound_channels_enabled(channels_section: Option<&Value>, env: &dyn Fn(&str) -> Option<String>) -> bool {
    if let Some(raw) = env("EASYHUB_OUTBOUND_CHANNELS_ENABLED") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return parse_bool_flag(trimmed).unwrap_or(false);
        }
    }
    channels_section.and_then(|v| v.get("outbound")).and_then(Value::as_object).and_then(|o| o.get("enabled")).and_then(Value::as_bool).unwrap_or(false)
}

impl OutboundChannelsConfig {
    /// Resolves outbound IM config from the private `channels` section plus env token overrides.
    pub fn from_channels_section(channels_section: Option<&Value>, env: &dyn Fn(&str) -> Option<String>) -> Self {
        if !outbound_channels_enabled(channels_section, env) {
            return Self::default();
        }
        let Some(outbound) = channels_section.and_then(|v| v.get("outbound")).and_then(Value::as_object) else {
            return Self::default();
        };
        let target_session_id = outbound.get("targetSessionId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let default_loopback = outbound.get("allowInsecureLoopback").and_then(Value::as_bool).unwrap_or(false);

        let telegram = outbound.get("telegram").and_then(Value::as_object).and_then(|obj| {
            let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            if !enabled {
                return None;
            }
            let mut config = TelegramConfig::new(resolve_secret(obj, "botToken", "EASYHUB_TELEGRAM_BOT_TOKEN", env));
            if let Some(base) = obj.get("apiBaseUrl").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                config.api_base_url = base.to_owned();
            }
            config.allowed_chat_ids = string_list(obj, "allowedChatIds");
            config.http_timeout = duration_ms_or(obj, "httpTimeoutMs", config.http_timeout);
            config.poll_interval = duration_ms_or(obj, "pollIntervalMs", config.poll_interval);
            if let Some(secs) = obj.get("pollTimeoutSecs").and_then(Value::as_u64) {
                config.poll_timeout_secs = secs;
            }
            config.allow_insecure_loopback = obj.get("allowInsecureLoopback").and_then(Value::as_bool).unwrap_or(default_loopback);
            Some(TelegramEntry { enabled: true, config })
        });

        let slack = outbound.get("slack").and_then(Value::as_object).and_then(|obj| {
            let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            if !enabled {
                return None;
            }
            let mut config = SlackConfig::new(
                resolve_secret(obj, "botToken", "EASYHUB_SLACK_BOT_TOKEN", env),
                resolve_secret(obj, "appToken", "EASYHUB_SLACK_APP_TOKEN", env),
            );
            if let Some(base) = obj.get("apiBaseUrl").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                config.api_base_url = base.to_owned();
            }
            config.allowed_channel_ids = string_list(obj, "allowedChannelIds");
            config.http_timeout = duration_ms_or(obj, "httpTimeoutMs", config.http_timeout);
            config.heartbeat_interval = duration_ms_or(obj, "heartbeatIntervalMs", config.heartbeat_interval);
            config.allow_insecure_loopback = obj.get("allowInsecureLoopback").and_then(Value::as_bool).unwrap_or(default_loopback);
            Some(SlackEntry { enabled: true, config })
        });

        let discord = outbound.get("discord").and_then(Value::as_object).and_then(|obj| {
            let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            if !enabled {
                return None;
            }
            let mut config = DiscordConfig::new(resolve_secret(obj, "botToken", "EASYHUB_DISCORD_BOT_TOKEN", env));
            if let Some(base) = obj.get("apiBaseUrl").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                config.api_base_url = base.to_owned();
            }
            config.allowed_channel_ids = string_list(obj, "allowedChannelIds");
            config.intents = obj.get("intents").and_then(Value::as_u64).unwrap_or(DISCORD_DEFAULT_INTENTS);
            config.http_timeout = duration_ms_or(obj, "httpTimeoutMs", config.http_timeout);
            config.heartbeat_interval = duration_ms_or(obj, "heartbeatIntervalMs", config.heartbeat_interval);
            config.allow_insecure_loopback = obj.get("allowInsecureLoopback").and_then(Value::as_bool).unwrap_or(default_loopback);
            Some(DiscordEntry { enabled: true, config })
        });

        Self { enabled: true, target_session_id, telegram, slack, discord }
    }
}

#[derive(Default)]
struct ActiveChannels {
    telegram: Option<(TelegramConfig, Arc<TelegramOutboundChannel>)>,
    slack: Option<(SlackConfig, Arc<SlackOutboundChannel>)>,
    discord: Option<(DiscordConfig, Arc<DiscordOutboundChannel>)>,
}

struct StoppedChannelStub(&'static str);

#[async_trait]
impl OutboundChannel for StoppedChannelStub {
    fn name(&self) -> &'static str {
        self.0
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
        Err(ChannelError::Unavailable(ChannelUnavailable::new(self.0, "outbound channel is disabled or stopped")))
    }
}

/// Manages lifecycle, hot-reload diffs, and outbox delivery for Telegram/Slack/Discord channels.
#[derive(Default)]
pub struct OutboundChannelManager {
    gate: easyhub_rt::Gate,
    epoch: Mutex<CancellationToken>,
    active: Mutex<ActiveChannels>,
}

async fn start_channel_bounded<C: OutboundChannel + 'static>(
    chan: &Arc<C>,
    caller_epoch: &CancellationToken,
    mgr_epoch: &CancellationToken,
) -> Result<bool, ChannelError> {
    if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
        return Ok(false);
    }
    let res = tokio::select! {
        biased;
        () = caller_epoch.cancelled() => None,
        () = mgr_epoch.cancelled() => None,
        res = chan.start() => Some(res),
    };
    match res {
        None => {
            let _ = chan.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await;
            Ok(false)
        }
        Some(Ok(())) => {
            if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
                let _ = chan.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await;
                return Ok(false);
            }
            Ok(true)
        }
        Some(Err(err)) => Err(err),
    }
}

impl OutboundChannelManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn supersede(&self) -> CancellationToken {
        let mut guard = self.epoch.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cancel();
        *guard = CancellationToken::new();
        guard.clone()
    }

    pub fn running_channels(&self) -> Vec<&'static str> {
        let guard = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut names = Vec::new();
        if guard.telegram.as_ref().is_some_and(|(_, ch)| ch.is_running()) {
            names.push("telegram");
        }
        if guard.slack.as_ref().is_some_and(|(_, ch)| ch.is_running()) {
            names.push("slack");
        }
        if guard.discord.as_ref().is_some_and(|(_, ch)| ch.is_running()) {
            names.push("discord");
        }
        names
    }

    /// Synchronizes active channel workers to `config`, cleanly stopping disabled or replaced
    /// channels and starting newly enabled ones.
    pub async fn sync(&self, config: &OutboundChannelsConfig, sink: Option<Arc<dyn InboundEventSink>>) -> Result<(), String> {
        self.sync_with_epoch(&CancellationToken::new(), config, sink).await
    }

    pub async fn sync_with_epoch(
        &self,
        caller_epoch: &CancellationToken,
        config: &OutboundChannelsConfig,
        sink: Option<Arc<dyn InboundEventSink>>,
    ) -> Result<(), String> {
        let mgr_epoch = self.epoch.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
            return Ok(());
        }
        let res = tokio::select! {
            biased;
            () = caller_epoch.cancelled() => return Ok(()),
            () = mgr_epoch.cancelled() => return Ok(()),
            res = self.gate.run(caller_epoch, self.sync_locked(caller_epoch, &mgr_epoch, config, sink)) => res,
        };
        match res {
            Ok(Ok(())) | Err(_) => Ok(()),
            Ok(Err(err)) => Err(err),
        }
    }

    async fn sync_locked(
        &self,
        caller_epoch: &CancellationToken,
        mgr_epoch: &CancellationToken,
        config: &OutboundChannelsConfig,
        sink: Option<Arc<dyn InboundEventSink>>,
    ) -> Result<(), String> {
        if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
            return Ok(());
        }
        if !config.enabled {
            self.stop_locked().await;
            return Ok(());
        }

        let mut errors = Vec::new();
        let epochs = (caller_epoch, mgr_epoch);

        // Telegram sync
        let desired_tg = config.telegram.as_ref().filter(|e| e.enabled).map(|e| &e.config);
        self.sync_telegram(desired_tg, sink.clone(), epochs, &mut errors).await;

        // Slack sync
        let desired_sl = config.slack.as_ref().filter(|e| e.enabled).map(|e| &e.config);
        self.sync_slack(desired_sl, sink.clone(), epochs, &mut errors).await;

        // Discord sync
        let desired_dc = config.discord.as_ref().filter(|e| e.enabled).map(|e| &e.config);
        self.sync_discord(desired_dc, sink, epochs, &mut errors).await;

        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    async fn sync_telegram(
        &self,
        desired: Option<&TelegramConfig>,
        sink: Option<Arc<dyn InboundEventSink>>,
        (caller_epoch, mgr_epoch): (&CancellationToken, &CancellationToken),
        errors: &mut Vec<String>,
    ) {
        if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
            return;
        }
        let existing = {
            let mut guard = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cfg) = desired
                && guard.telegram.as_ref().is_some_and(|(cur, ch)| cur == cfg && ch.is_running())
            {
                return;
            }
            guard.telegram.take()
        };
        if let Some((_, prev)) = existing
            && let Err(err) = prev.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await
        {
            errors.push(format!("telegram stop failed: {err}"));
        }
        if let Some(cfg) = desired {
            match TelegramOutboundChannel::new_with_sink(cfg.clone(), sink) {
                Ok(chan) => {
                    let chan = Arc::new(chan);
                    match start_channel_bounded(&chan, caller_epoch, mgr_epoch).await {
                        Ok(true) => {
                            self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner).telegram = Some((cfg.clone(), chan));
                        }
                        Ok(false) => {}
                        Err(err) => errors.push(format!("telegram start failed: {err}")),
                    }
                }
                Err(err) => errors.push(format!("telegram config invalid: {err}")),
            }
        }
    }

    async fn sync_slack(
        &self,
        desired: Option<&SlackConfig>,
        sink: Option<Arc<dyn InboundEventSink>>,
        (caller_epoch, mgr_epoch): (&CancellationToken, &CancellationToken),
        errors: &mut Vec<String>,
    ) {
        if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
            return;
        }
        let existing = {
            let mut guard = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cfg) = desired
                && guard.slack.as_ref().is_some_and(|(cur, ch)| cur == cfg && ch.is_running())
            {
                return;
            }
            guard.slack.take()
        };
        if let Some((_, prev)) = existing
            && let Err(err) = prev.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await
        {
            errors.push(format!("slack stop failed: {err}"));
        }
        if let Some(cfg) = desired {
            match SlackOutboundChannel::new_with_sink(cfg.clone(), sink) {
                Ok(chan) => {
                    let chan = Arc::new(chan);
                    match start_channel_bounded(&chan, caller_epoch, mgr_epoch).await {
                        Ok(true) => {
                            self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner).slack = Some((cfg.clone(), chan));
                        }
                        Ok(false) => {}
                        Err(err) => errors.push(format!("slack start failed: {err}")),
                    }
                }
                Err(err) => errors.push(format!("slack config invalid: {err}")),
            }
        }
    }

    async fn sync_discord(
        &self,
        desired: Option<&DiscordConfig>,
        sink: Option<Arc<dyn InboundEventSink>>,
        (caller_epoch, mgr_epoch): (&CancellationToken, &CancellationToken),
        errors: &mut Vec<String>,
    ) {
        if caller_epoch.is_cancelled() || mgr_epoch.is_cancelled() {
            return;
        }
        let existing = {
            let mut guard = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cfg) = desired
                && guard.discord.as_ref().is_some_and(|(cur, ch)| cur == cfg && ch.is_running())
            {
                return;
            }
            guard.discord.take()
        };
        if let Some((_, prev)) = existing
            && let Err(err) = prev.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await
        {
            errors.push(format!("discord stop failed: {err}"));
        }
        if let Some(cfg) = desired {
            match DiscordOutboundChannel::new_with_sink(cfg.clone(), sink) {
                Ok(chan) => {
                    let chan = Arc::new(chan);
                    match start_channel_bounded(&chan, caller_epoch, mgr_epoch).await {
                        Ok(true) => {
                            self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner).discord = Some((cfg.clone(), chan));
                        }
                        Ok(false) => {}
                        Err(err) => errors.push(format!("discord start failed: {err}")),
                    }
                }
                Err(err) => errors.push(format!("discord config invalid: {err}")),
            }
        }
    }

    async fn stop_locked(&self) {
        let (tg, sl, dc) = {
            let mut guard = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            (guard.telegram.take(), guard.slack.take(), guard.discord.take())
        };
        if let Some((_, ch)) = tg
            && let Err(err) = ch.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await
        {
            tracing::warn!(channel = "telegram", error = %err, "outbound channel stop failed");
        }
        if let Some((_, ch)) = sl
            && let Err(err) = ch.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await
        {
            tracing::warn!(channel = "slack", error = %err, "outbound channel stop failed");
        }
        if let Some((_, ch)) = dc
            && let Err(err) = ch.stop(DEFAULT_CHANNEL_STOP_TIMEOUT).await
        {
            tracing::warn!(channel = "discord", error = %err, "outbound channel stop failed");
        }
    }

    pub async fn stop(&self) {
        let epoch = self.supersede();
        let _ = self.gate.run(&epoch, self.stop_locked()).await;
    }

    /// Dispatches one outbox row through the active channel for `channel_name`, parking with
    /// `count_attempt = false` (`OutboxDisposition::ParkedWithoutAttempt`) when disabled/stopped.
    pub async fn deliver_outbox(&self, channel_name: &str, row: &mut OutboxRow, max_attempts: u32) -> OutboxDisposition {
        let channel: Arc<dyn OutboundChannel> = {
            let guard = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match channel_name {
                "telegram" => {
                    guard.telegram.as_ref().map(|(_, c)| Arc::clone(c) as Arc<dyn OutboundChannel>).unwrap_or_else(|| Arc::new(StoppedChannelStub("telegram")))
                }
                "slack" => {
                    guard.slack.as_ref().map(|(_, c)| Arc::clone(c) as Arc<dyn OutboundChannel>).unwrap_or_else(|| Arc::new(StoppedChannelStub("slack")))
                }
                "discord" => {
                    guard.discord.as_ref().map(|(_, c)| Arc::clone(c) as Arc<dyn OutboundChannel>).unwrap_or_else(|| Arc::new(StoppedChannelStub("discord")))
                }
                _ => Arc::new(StoppedChannelStub("unknown")),
            }
        };
        deliver_outbox_row(channel.as_ref(), row, max_attempts).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::channels::OutboundServices;
    use crate::channels::ports::{AgentRuntime, AutomationServices};
    use crate::channels::runtime::ChannelRuntime;
    use crate::channels::tools::ChannelLifecycle;
    use crate::scheduler::{MemoryScheduleStore, RunOutcome, Schedule, ScheduleRunner, Scheduler, SystemClock};
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Request, Response, StatusCode};
    use hyper_util::rt::TokioIo;
    use serde_json::json;
    use tokio::net::TcpListener;

    #[test]
    fn config_defaults_disabled_parses_env_overrides_and_masks_tokens_in_debug() {
        let empty = OutboundChannelsConfig::from_channels_section(None, &|_| None);
        assert!(!empty.enabled);
        assert!(empty.telegram.is_none());

        let section = json!({
            "outbound": {
                "enabled": true,
                "targetSessionId": "sess_im",
                "telegram": { "enabled": true, "botToken": "stored-tg", "allowedChatIds": ["1001"] },
                "slack": { "enabled": true, "botToken": "xoxb-stored", "appToken": "xapp-stored", "allowedChannelIds": ["C1"] },
                "discord": { "enabled": true, "botToken": "stored-dc", "allowedChannelIds": ["777"] }
            }
        });
        let cfg = OutboundChannelsConfig::from_channels_section(Some(&section), &|k| match k {
            "EASYHUB_TELEGRAM_BOT_TOKEN" => Some("123:ENV_TG_SECRET".to_owned()),
            "EASYHUB_SLACK_APP_TOKEN" => Some("xapp-env-secret".to_owned()),
            _ => None,
        });
        assert!(cfg.enabled);
        assert_eq!(cfg.target_session_id.as_deref(), Some("sess_im"));
        let tg = cfg.telegram.as_ref().unwrap();
        assert_eq!(tg.config.bot_token, "123:ENV_TG_SECRET");
        let sl = cfg.slack.as_ref().unwrap();
        assert_eq!(sl.config.app_token, "xapp-env-secret");
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("ENV_TG_SECRET"));
        assert!(!dbg.contains("xoxb-stored"));
        assert!(!dbg.contains("xapp-env-secret"));
        assert!(!dbg.contains("stored-dc"));
        assert!(dbg.contains("[REDACTED]"));

        // Env flag false disables entire outbound section even when config says true.
        let disabled_env =
            OutboundChannelsConfig::from_channels_section(Some(&section), &|k| (k == "EASYHUB_OUTBOUND_CHANNELS_ENABLED").then(|| "false".to_owned()));
        assert!(!disabled_env.enabled);
    }

    #[tokio::test]
    async fn manager_and_channel_runtime_hot_reload_outbound_channels_and_park_outbox_when_disabled() {
        struct CollectingSink(Mutex<Vec<crate::channels::outbound::InboundChannelEvent>>);
        #[async_trait]
        impl InboundEventSink for CollectingSink {
            async fn dispatch(&self, event: crate::channels::outbound::InboundChannelEvent) -> Result<(), String> {
                self.0.lock().unwrap().push(event);
                Ok(())
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let mock_http = tokio::spawn(async move {
            for _ in 0..16 {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let io = TokioIo::new(stream);
                tokio::spawn(async move {
                    let svc = service_fn(|req: Request<hyper::body::Incoming>| async move {
                        let path = req.uri().path().to_owned();
                        let body = if path.ends_with("/getUpdates") {
                            r#"{"ok":true,"result":[]}"#
                        } else if path.ends_with("/sendMessage") {
                            r#"{"ok":true,"result":{"message_id":42}}"#
                        } else {
                            "{}"
                        };
                        Ok::<_, hyper::Error>(
                            Response::builder().status(StatusCode::OK).header("content-type", "application/json").body(Full::new(Bytes::from(body))).unwrap(),
                        )
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });

        let manager = Arc::new(OutboundChannelManager::new());
        let sink = Arc::new(CollectingSink(Mutex::default()));

        // Disabled manager parks outbox rows without consuming retry budget.
        let mut row = OutboxRow { id: "o-1".into(), target: "1001".into(), text_markdown: "hi".into(), attempts_used: 0 };
        let disp = manager.deliver_outbox("telegram", &mut row, 3).await;
        assert!(matches!(disp, OutboxDisposition::ParkedWithoutAttempt { attempts_used: 0, .. }));
        assert_eq!(row.attempts_used, 0);

        struct NoWebhookServices;
        #[async_trait]
        impl AutomationServices for NoWebhookServices {
            async fn sync(&self, _: bool) -> Result<(), String> {
                Ok(())
            }
            async fn stop(&self) {}
        }
        struct NoAgent;
        #[async_trait]
        impl AgentRuntime for NoAgent {
            async fn init_providers(&self) -> Result<(), String> {
                Ok(())
            }
        }
        struct NoRunner;
        #[async_trait]
        impl ScheduleRunner for NoRunner {
            async fn run(&self, _: &Schedule, _: &str) -> Result<RunOutcome, String> {
                Ok(RunOutcome::Done)
            }
        }

        let desired_config: Arc<Mutex<OutboundChannelsConfig>> = Arc::new(Mutex::new(OutboundChannelsConfig::default()));
        struct DynamicOutbound {
            cfg: Arc<Mutex<OutboundChannelsConfig>>,
            mgr: Arc<OutboundChannelManager>,
            sink: Arc<dyn InboundEventSink>,
        }
        #[async_trait]
        impl OutboundServices for DynamicOutbound {
            async fn sync(&self, _: bool, epoch: &CancellationToken) -> Result<(), String> {
                let snapshot = self.cfg.lock().unwrap().clone();
                self.mgr.sync_with_epoch(epoch, &snapshot, Some(Arc::clone(&self.sink))).await
            }
            async fn stop(&self) {
                self.mgr.stop().await;
            }
        }

        let schedules = Arc::new(MemoryScheduleStore::default());
        let clock = Arc::new(SystemClock);
        let work = crate::channels::running::RunningWork::new();
        let scheduler = Scheduler::new(schedules.clone(), Arc::new(NoRunner), clock, work, chrono_tz::UTC, Vec::new());
        let runtime = ChannelRuntime::new(scheduler, schedules, Arc::new(NoWebhookServices), Arc::new(NoAgent));
        runtime.bind_outbound(Arc::new(DynamicOutbound {
            cfg: Arc::clone(&desired_config),
            mgr: Arc::clone(&manager),
            sink: Arc::clone(&sink) as Arc<dyn InboundEventSink>,
        }));

        // Regression: reload_config while runtime is stopped (!live) MUST NOT revive outbound workers.
        let mut tg_cfg = TelegramConfig::new("123456:LIVE_SWITCH_TOKEN");
        tg_cfg.api_base_url = format!("http://{addr}");
        tg_cfg.allow_insecure_loopback = true;
        tg_cfg.poll_interval = Duration::from_millis(20);
        tg_cfg.poll_timeout_secs = 0;
        *desired_config.lock().unwrap() = OutboundChannelsConfig {
            enabled: true,
            target_session_id: Some("sess_1".into()),
            telegram: Some(TelegramEntry { enabled: true, config: tg_cfg }),
            slack: None,
            discord: None,
        };
        runtime.reload_config().await.expect("reload while stopped");
        assert!(!runtime.status().running);
        assert!(manager.running_channels().is_empty(), "sync_after_reload(false) must NOT start outbound workers");

        // Starting automation makes runtime live and starts configured outbound workers.
        runtime.start_automation().await.expect("start automation");
        assert!(runtime.status().running);
        assert_eq!(manager.running_channels(), vec!["telegram"]);

        // Outbox delivery succeeds while active!
        let delivered = manager.deliver_outbox("telegram", &mut row, 3).await;
        assert!(matches!(delivered, OutboxDisposition::Delivered(r) if r.platform_message_ids == vec!["42"]));

        // Disabling outbound section in config while live stops Telegram cleanly on reload_config!
        desired_config.lock().unwrap().enabled = false;
        runtime.reload_config().await.expect("hot reload disables telegram");
        assert!(manager.running_channels().is_empty());

        // Re-enabling while live restarts Telegram cleanly!
        desired_config.lock().unwrap().enabled = true;
        runtime.reload_config().await.expect("hot reload re-enables telegram");
        assert_eq!(manager.running_channels(), vec!["telegram"]);

        // Disable via stop_owned_runtime cleanly tears down active worker and parks outbox again!
        runtime.stop_owned_runtime("test-shutdown").await.expect("stop");
        assert!(!runtime.status().running);
        assert!(manager.running_channels().is_empty());
        let parked = manager.deliver_outbox("telegram", &mut row, 3).await;
        assert!(matches!(parked, OutboxDisposition::ParkedWithoutAttempt { attempts_used: 0, .. }));

        // Subsequent reload after stop_owned_runtime still sees !live and keeps outbound stopped!
        runtime.reload_config().await.expect("reload after stop stays stopped");
        assert!(manager.running_channels().is_empty());
        mock_http.abort();
    }

    #[tokio::test]
    async fn manager_rejects_insecure_api_base_url_and_stop_owned_runtime_cancels_inflight_reload_races() {
        use crate::scheduler::{ScheduleError, ScheduleRecords, ScheduleStore};
        use tokio::sync::{Notify, oneshot};

        struct DummySink;
        #[async_trait]
        impl InboundEventSink for DummySink {
            async fn dispatch(&self, _: crate::channels::outbound::InboundChannelEvent) -> Result<(), String> {
                Ok(())
            }
        }

        // 1. Insecure http apiBaseUrl must fail closed without allowInsecureLoopback and NEVER allow remote http.
        let mgr = OutboundChannelManager::new();
        let loopback_no_opt_in = OutboundChannelsConfig::from_channels_section(
            Some(&json!({
                "outbound": {
                    "enabled": true,
                    "telegram": { "enabled": true, "botToken": "123:TOK", "apiBaseUrl": "http://127.0.0.1:9999" }
                }
            })),
            &|_| None,
        );
        let err_loop = mgr.sync(&loopback_no_opt_in, None).await.expect_err("loopback http without opt-in must fail closed");
        assert!(err_loop.contains("config invalid"), "{err_loop}");
        assert!(mgr.running_channels().is_empty());

        let remote_with_opt_in = OutboundChannelsConfig::from_channels_section(
            Some(&json!({
                "outbound": {
                    "enabled": true,
                    "allowInsecureLoopback": true,
                    "slack": { "enabled": true, "botToken": "xoxb-1", "appToken": "xapp-1", "apiBaseUrl": "http://api.example.com" }
                }
            })),
            &|_| None,
        );
        let err_remote = mgr.sync(&remote_with_opt_in, None).await.expect_err("non-loopback http must fail closed even with allowInsecureLoopback");
        assert!(err_remote.contains("config invalid"), "{err_remote}");
        assert!(mgr.running_channels().is_empty());

        // 2. Race A: stop_owned_runtime when !active while reload_runtime is suspended in armed_schedules()
        // MUST cancel st.epoch so reload_runtime never proceeds into sync_after_reload.
        struct BlockingSchedules {
            entered: Arc<Notify>,
            release: Mutex<Option<oneshot::Receiver<()>>>,
        }
        #[async_trait]
        impl ScheduleStore for BlockingSchedules {
            async fn get(&self, _: &str) -> Result<Option<Schedule>, ScheduleError> {
                Ok(None)
            }
            async fn list(&self) -> Result<Vec<Schedule>, ScheduleError> {
                self.entered.notify_waiters();
                let rx = self.release.lock().unwrap().take();
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                Ok(Vec::new())
            }
            async fn mark_fired(&self, _: &str, _: chrono::DateTime<chrono::Utc>) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn set_next_fire(&self, _: &str, _: Option<chrono::DateTime<chrono::Utc>>) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn advance_cursor(&self, _: &str, _: chrono::DateTime<chrono::Utc>, _: Option<chrono::DateTime<chrono::Utc>>) -> Result<bool, ScheduleError> {
                Ok(false)
            }
            async fn claim_run(
                &self,
                _: &str,
                _: chrono::DateTime<chrono::Utc>,
                _: chrono::DateTime<chrono::Utc>,
                _: Option<chrono::DateTime<chrono::Utc>>,
            ) -> Result<bool, ScheduleError> {
                Ok(false)
            }
            async fn mark_success(&self, _: &str, _: chrono::DateTime<chrono::Utc>) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn mark_failure(&self, _: &str, _: chrono::DateTime<chrono::Utc>) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn mark_skipped(&self, _: &str, _: chrono::DateTime<chrono::Utc>) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn mark_done(&self, _: &str) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn set_deferred(&self, _: &str, _: Option<chrono::DateTime<chrono::Utc>>) -> Result<(), ScheduleError> {
                Ok(())
            }
            async fn set_skipped_until(&self, _: &str, _: Option<chrono::DateTime<chrono::Utc>>) -> Result<(), ScheduleError> {
                Ok(())
            }
        }
        #[async_trait]
        impl ScheduleRecords for BlockingSchedules {
            async fn upsert(&self, s: &Schedule) -> Result<Schedule, ScheduleError> {
                Ok(s.clone())
            }
            async fn rename(&self, _: &str, s: &Schedule, _: bool) -> Result<Option<Schedule>, ScheduleError> {
                Ok(Some(s.clone()))
            }
            async fn delete(&self, _: &str) -> Result<bool, ScheduleError> {
                Ok(false)
            }
            async fn set_enabled(&self, _: &str, _: bool) -> Result<Option<Schedule>, ScheduleError> {
                Ok(None)
            }
            async fn record_delivery(&self, _: &str, _: &str, _: Option<Value>) -> Result<(), ScheduleError> {
                Ok(())
            }
        }
        struct RecordingOutbound(Mutex<Vec<bool>>);
        #[async_trait]
        impl OutboundServices for RecordingOutbound {
            async fn sync(&self, _: bool, epoch: &CancellationToken) -> Result<(), String> {
                assert!(!epoch.is_cancelled(), "cancelled reload epoch must never enter outbound sync");
                self.0.lock().unwrap().push(true);
                Ok(())
            }
            async fn stop(&self) {
                self.0.lock().unwrap().push(false);
            }
        }
        struct NoWebhooks;
        #[async_trait]
        impl AutomationServices for NoWebhooks {
            async fn sync(&self, _: bool) -> Result<(), String> {
                Ok(())
            }
            async fn stop(&self) {}
        }
        struct NoAgent;
        #[async_trait]
        impl AgentRuntime for NoAgent {
            async fn init_providers(&self) -> Result<(), String> {
                Ok(())
            }
        }
        struct NoRunner;
        #[async_trait]
        impl ScheduleRunner for NoRunner {
            async fn run(&self, _: &Schedule, _: &str) -> Result<RunOutcome, String> {
                Ok(RunOutcome::Done)
            }
        }

        let entered = Arc::new(Notify::new());
        let (release_tx, release_rx) = oneshot::channel();
        let blocking_schedules = Arc::new(BlockingSchedules { entered: Arc::clone(&entered), release: Mutex::new(Some(release_rx)) });
        let scheduler_a = Scheduler::new(
            blocking_schedules.clone(),
            Arc::new(NoRunner),
            Arc::new(SystemClock),
            crate::channels::running::RunningWork::new(),
            chrono_tz::UTC,
            Vec::new(),
        );
        let rt_a = ChannelRuntime::new(scheduler_a, blocking_schedules, Arc::new(NoWebhooks), Arc::new(NoAgent));
        let rec_outbound = Arc::new(RecordingOutbound(Mutex::default()));
        rt_a.bind_outbound(rec_outbound.clone());

        let rt_reload = Arc::clone(&rt_a);
        let reload_task = tokio::spawn(async move { rt_reload.reload_config().await });
        entered.notified().await;
        // Runtime is !active right now, yet stop_owned_runtime MUST cancel st.epoch before returning!
        rt_a.stop_owned_runtime("stop-idle-reload").await.expect("stop while !active");
        let _ = release_tx.send(());
        reload_task.await.expect("join").expect("cancelled reload settles Ok");
        assert!(!rec_outbound.0.lock().unwrap().contains(&true), "cancelled reload must NEVER invoke outbound sync");

        // 3. Race B: stop_owned_runtime while reload holds OutboundChannelManager.gate on a slow HTTP start
        // cancels immediately without waiting for the 10s HTTP timeout!
        let slow_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let slow_addr = slow_listener.local_addr().expect("addr");
        let (http_hit_tx, http_hit_rx) = oneshot::channel::<()>();
        let (http_release_tx, http_release_rx) = oneshot::channel::<()>();
        let slow_http = tokio::spawn(async move {
            if let Ok((stream, _)) = slow_listener.accept().await {
                let io = TokioIo::new(stream);
                let hit = Mutex::new(Some(http_hit_tx));
                let rel = Mutex::new(Some(http_release_rx));
                let svc = service_fn(move |_req: Request<hyper::body::Incoming>| {
                    let hit = hit.lock().unwrap().take();
                    let rel = rel.lock().unwrap().take();
                    async move {
                        if let Some(tx) = hit {
                            let _ = tx.send(());
                        }
                        if let Some(rx) = rel {
                            let _ = easyhub_rt::time::timeout(Duration::from_secs(10), rx).await;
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

        let mgr_b = Arc::new(OutboundChannelManager::new());
        let cfg_b: Arc<Mutex<OutboundChannelsConfig>> = Arc::new(Mutex::new(OutboundChannelsConfig::default()));
        struct SlowOutbound {
            cfg: Arc<Mutex<OutboundChannelsConfig>>,
            mgr: Arc<OutboundChannelManager>,
            sink: Arc<dyn InboundEventSink>,
        }
        #[async_trait]
        impl OutboundServices for SlowOutbound {
            async fn sync(&self, _: bool, epoch: &CancellationToken) -> Result<(), String> {
                let snapshot = self.cfg.lock().unwrap().clone();
                self.mgr.sync_with_epoch(epoch, &snapshot, Some(Arc::clone(&self.sink))).await
            }
            async fn stop(&self) {
                self.mgr.stop().await;
            }
        }
        let schedules_b = Arc::new(MemoryScheduleStore::default());
        let scheduler_b = Scheduler::new(
            schedules_b.clone(),
            Arc::new(NoRunner),
            Arc::new(SystemClock),
            crate::channels::running::RunningWork::new(),
            chrono_tz::UTC,
            Vec::new(),
        );
        let rt_b = ChannelRuntime::new(scheduler_b, schedules_b, Arc::new(NoWebhooks), Arc::new(NoAgent));
        rt_b.bind_outbound(Arc::new(SlowOutbound { cfg: Arc::clone(&cfg_b), mgr: Arc::clone(&mgr_b), sink: Arc::new(DummySink) }));
        rt_b.start_automation().await.expect("start automation");

        let mut sl_cfg = SlackConfig::new("xoxb-slow", "xapp-slow");
        sl_cfg.api_base_url = format!("http://{slow_addr}");
        sl_cfg.allow_insecure_loopback = true;
        sl_cfg.http_timeout = Duration::from_secs(10);
        *cfg_b.lock().unwrap() = OutboundChannelsConfig {
            enabled: true,
            target_session_id: None,
            telegram: None,
            slack: Some(SlackEntry { enabled: true, config: sl_cfg }),
            discord: None,
        };

        let rt_b_reload = Arc::clone(&rt_b);
        let slow_reload_task = tokio::spawn(async move { rt_b_reload.reload_config().await });
        http_hit_rx.await.expect("slow apps.connections.open hit");

        easyhub_rt::time::timeout(Duration::from_secs(2), rt_b.stop_owned_runtime("stop-slow-reload"))
            .await
            .expect("stop_owned_runtime MUST NOT block behind slow outbound sync")
            .expect("stop ok");
        let _ = http_release_tx.send(());
        slow_reload_task.await.expect("join").expect("cancelled reload returns Ok");
        assert!(mgr_b.running_channels().is_empty(), "slow outbound sync must NOT start workers after stop");
        slow_http.abort();
    }
}

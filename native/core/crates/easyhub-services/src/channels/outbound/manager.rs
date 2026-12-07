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
    active: Mutex<ActiveChannels>,
}

impl OutboundChannelManager {
    pub fn new() -> Self {
        Self::default()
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
        epoch: &CancellationToken,
        config: &OutboundChannelsConfig,
        sink: Option<Arc<dyn InboundEventSink>>,
    ) -> Result<(), String> {
        let Ok(_guard) = self.gate.enter(epoch).await else {
            return Ok(());
        };
        if !config.enabled {
            self.stop_locked().await;
            return Ok(());
        }

        let mut errors = Vec::new();

        // Telegram sync
        let desired_tg = config.telegram.as_ref().filter(|e| e.enabled).map(|e| &e.config);
        self.sync_telegram(desired_tg, sink.clone(), &mut errors).await;

        // Slack sync
        let desired_sl = config.slack.as_ref().filter(|e| e.enabled).map(|e| &e.config);
        self.sync_slack(desired_sl, sink.clone(), &mut errors).await;

        // Discord sync
        let desired_dc = config.discord.as_ref().filter(|e| e.enabled).map(|e| &e.config);
        self.sync_discord(desired_dc, sink, &mut errors).await;

        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    async fn sync_telegram(&self, desired: Option<&TelegramConfig>, sink: Option<Arc<dyn InboundEventSink>>, errors: &mut Vec<String>) {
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
                    match chan.start().await {
                        Ok(()) => {
                            self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner).telegram = Some((cfg.clone(), chan));
                        }
                        Err(err) => errors.push(format!("telegram start failed: {err}")),
                    }
                }
                Err(err) => errors.push(format!("telegram config invalid: {err}")),
            }
        }
    }

    async fn sync_slack(&self, desired: Option<&SlackConfig>, sink: Option<Arc<dyn InboundEventSink>>, errors: &mut Vec<String>) {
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
                    match chan.start().await {
                        Ok(()) => {
                            self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner).slack = Some((cfg.clone(), chan));
                        }
                        Err(err) => errors.push(format!("slack start failed: {err}")),
                    }
                }
                Err(err) => errors.push(format!("slack config invalid: {err}")),
            }
        }
    }

    async fn sync_discord(&self, desired: Option<&DiscordConfig>, sink: Option<Arc<dyn InboundEventSink>>, errors: &mut Vec<String>) {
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
                    match chan.start().await {
                        Ok(()) => {
                            self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner).discord = Some((cfg.clone(), chan));
                        }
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
        if let Ok(_guard) = self.gate.enter(&CancellationToken::new()).await {
            self.stop_locked().await;
        }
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
            async fn sync(&self, _: bool) -> Result<(), String> {
                let snapshot = self.cfg.lock().unwrap().clone();
                self.mgr.sync(&snapshot, Some(Arc::clone(&self.sink))).await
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

        // Enable Telegram dynamically via ChannelRuntime reload_config!
        let mut tg_cfg = TelegramConfig::new("123456:LIVE_SWITCH_TOKEN");
        tg_cfg.api_base_url = format!("http://{addr}");
        tg_cfg.poll_interval = Duration::from_millis(20);
        tg_cfg.poll_timeout_secs = 0;
        *desired_config.lock().unwrap() = OutboundChannelsConfig {
            enabled: true,
            target_session_id: Some("sess_1".into()),
            telegram: Some(TelegramEntry { enabled: true, config: tg_cfg }),
            slack: None,
            discord: None,
        };
        runtime.reload_config().await.expect("hot reload enables telegram");
        assert_eq!(manager.running_channels(), vec!["telegram"]);

        // Outbox delivery succeeds while active!
        let delivered = manager.deliver_outbox("telegram", &mut row, 3).await;
        assert!(matches!(delivered, OutboxDisposition::Delivered(r) if r.platform_message_ids == vec!["42"]));

        // Disable via stop_owned_runtime cleanly tears down active worker and parks outbox again!
        runtime.stop_owned_runtime("test-shutdown").await.expect("stop");
        assert!(manager.running_channels().is_empty());
        let parked = manager.deliver_outbox("telegram", &mut row, 3).await;
        assert!(matches!(parked, OutboxDisposition::ParkedWithoutAttempt { attempts_used: 0, .. }));
        mock_http.abort();
    }
}

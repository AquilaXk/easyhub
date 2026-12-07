//! The production `EventSink`: a webhook event is delivered as Node's daemon delivers it.
//!
//! Node: `injectAndRecord` (`channels/lib/worker-main.mjs:153-175`, the event queue's inject handler
//! `:198-201`) strips soft-warn markers from the content and sends the channel notification
//! `{ content, meta }`; in the daemon `createChannelSessionRouter`
//! (`session-runtime/services/channel-session-router.mjs:10-34`) turns it into
//! `submitSession({ sessionId: getSessionId(), prompt: channelNotificationModelContent(params),
//! options: { source: 'channel', mode: 'task-notification', origin: 'channel' } })`. Here the submit is the
//! session directory's one task-notification queue path (`queue_channel_notification`).
//!
//! Like Node's fire-and-forget handler the sink never fails the pipeline: a delivery that cannot happen is
//! logged (`channel-session-router.mjs:18,31`) and the event counts as injected.

use std::sync::Arc;
use std::sync::LazyLock;

use async_trait::async_trait;
use easyhub_core::run_host::compose_parts::LateDirectory;
use easyhub_core_config::config::Config;
use easyhub_js::JsRegex;
use easyhub_protocol::ThreadId;
use easyhub_services::channels::outbound::{InboundChannelEvent, InboundEventSink};

use crate::event_pipeline::EventSink;

/// `SOFT_WARN_RE` (`runtime/agent/orchestrator/tool-loop-guard.mjs:14-15`), evaluated as the same ES pattern.
static SOFT_WARN: LazyLock<JsRegex> = LazyLock::new(|| {
    JsRegex::new_static(
        r"⚠\s+(?:Tool-loop|Repeated-tool|Repeated-input|Tool-budget|Same-file\s+multi-chunk|Same-file\s+reads|Same-slice\s+reads|Edit-miss|Mixed-tool|Bash\s+file-lookup|Iteration|0-match)\([^\n]*\n?|⚠\s+(?:(?:Tool-loop|Repeated-tool|Repeated-input|Tool-budget|Same-file\s+multi-chunk|Same-file\s+reads|Same-slice\s+reads|Edit-miss|Mixed-tool|Bash\s+file-lookup|Iteration)\s+soft-warn|0-match\s+(?:family-switch\s+advisory|ESCALATED))[\s\S]*?(?:\n\s*\n|$)",
        "g",
    )
});

/// `stripSoftWarns` (`tool-loop-guard.mjs:17-20`).
pub fn strip_soft_warns(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    SOFT_WARN.replace_all_with(text, |_| String::new())
}

/// The options of `injectAndRecord(content, options)` that reach the model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InjectOptions {
    pub instruction: Option<String>,
    /// `options.silent_to_agent === true` (`worker-main.mjs:172-174`): dropped, never sent.
    pub silent_to_agent: bool,
}

/// The `params` of `notifications/claude/channel` as far as the model sees them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelNotification {
    pub content: String,
    pub instruction: Option<String>,
}

/// `injectAndRecord` (`worker-main.mjs:153-175`); `None` when the ping is silent.
pub fn inject_and_record(content: &str, options: &InjectOptions) -> Option<ChannelNotification> {
    let content = strip_soft_warns(content);
    if options.silent_to_agent {
        return None;
    }
    Some(ChannelNotification { content, instruction: options.instruction.clone().filter(|i| !i.is_empty()) })
}

/// `channelNotificationModelContent` (`runtime/shared/channel-notification-routing.mjs:1-7`); the
/// `silent_to_agent` meta is already consumed by [`inject_and_record`].
pub fn model_content(notification: &ChannelNotification) -> String {
    let instruction = notification.instruction.as_deref().map_or("", easyhub_js::js_trim);
    if instruction.is_empty() { easyhub_js::js_trim(&notification.content).to_owned() } else { instruction.to_owned() }
}

/// `getSessionId` of the router (`channel-session-router.mjs:10`).
pub type SessionIdFn = Arc<dyn Fn() -> Option<ThreadId> + Send + Sync>;

/// The daemon's `getSessionId: () => null` (`standalone/daemon.mjs:924-929`, "channel-remote session
/// pinning is retired"): no session, so every notification is logged unavailable and dropped.
pub fn daemon_session_id() -> Option<ThreadId> {
    None
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SubmitError {
    /// `typeof service?.submitSession !== 'function'`.
    #[error("no session service")]
    NoService,
    #[error("{0}")]
    Refused(String),
}

/// `getSessionService().submitSession` for a channel notification.
#[async_trait]
pub trait ChannelSessions: Send + Sync {
    async fn submit(&self, thread: &ThreadId, prompt: &str) -> Result<(), SubmitError>;
}

/// The session directory, once the composition has bound it.
pub struct DirectorySessions(pub Arc<LateDirectory>);

#[async_trait]
impl ChannelSessions for DirectorySessions {
    async fn submit(&self, thread: &ThreadId, prompt: &str) -> Result<(), SubmitError> {
        let directory = self.0.directory().ok_or(SubmitError::NoService)?;
        if directory.queue_channel_notification(thread, prompt.to_owned()).await {
            Ok(())
        } else {
            Err(SubmitError::Refused("the thread did not accept the notification".into()))
        }
    }
}

/// Why a notification was not delivered; the `Display` is Node's log line.
#[derive(Debug, PartialEq, Eq)]
pub enum RouteError {
    Unavailable { session: Option<ThreadId> },
    Failed { session: ThreadId, source: SubmitError },
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable { session } => {
                write!(f, "channel session delivery unavailable session={}", session.as_ref().map_or("none", ThreadId::as_str))
            }
            Self::Failed { session, source } => write!(f, "channel session delivery failed session={}: {source}", session.as_str()),
        }
    }
}

/// What a routed notification came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    /// No model content: consumed, nothing submitted.
    Empty,
    Submitted(ThreadId),
}

/// `createChannelSessionRouter` for the channel method.
pub struct ChannelSessionRouter {
    session_id: SessionIdFn,
    sessions: Arc<dyn ChannelSessions>,
}

impl ChannelSessionRouter {
    pub fn new(session_id: SessionIdFn, sessions: Arc<dyn ChannelSessions>) -> Self {
        Self { session_id, sessions }
    }

    pub async fn route(&self, notification: &ChannelNotification) -> Result<Delivery, RouteError> {
        let prompt = model_content(notification);
        if prompt.is_empty() {
            return Ok(Delivery::Empty);
        }
        let session = (self.session_id)().filter(|id| !easyhub_js::js_trim(id.as_str()).is_empty());
        let Some(session) = session else { return Err(RouteError::Unavailable { session: None }) };
        let session = ThreadId::from(easyhub_js::js_trim(session.as_str()));
        match self.sessions.submit(&session, &prompt).await {
            Ok(()) => Ok(Delivery::Submitted(session)),
            Err(SubmitError::NoService) => Err(RouteError::Unavailable { session: Some(session) }),
            Err(source) => Err(RouteError::Failed { session, source }),
        }
    }
}

/// `EventSink` over the router: `injectAndRecord(' ', { type: 'webhook', instruction: prompt })`
/// (`channels/lib/event-queue.mjs:229-244`).
pub struct ChannelEventSink {
    router: ChannelSessionRouter,
}

impl ChannelEventSink {
    pub fn new(router: ChannelSessionRouter) -> Arc<Self> {
        Arc::new(Self { router })
    }

    /// The production wiring: Node daemon's session function, the submit into the (late-bound) session directory.
    pub fn over_directory(directory: Arc<LateDirectory>) -> Arc<Self> {
        Self::new(ChannelSessionRouter::new(Arc::new(daemon_session_id), Arc::new(DirectorySessions(directory))))
    }
}

#[async_trait]
impl EventSink for ChannelEventSink {
    async fn inject(&self, _event: &str, prompt: &str) -> Result<(), String> {
        let options = InjectOptions { instruction: Some(prompt.to_owned()), silent_to_agent: false };
        if let Some(notification) = inject_and_record(" ", &options)
            && let Err(error) = self.router.route(&notification).await
        {
            tracing::warn!("{error}");
        }
        Ok(())
    }
}

impl std::error::Error for RouteError {}

/// Dispatches verified outbound-channel inbound events into a configured `ThreadId` via
/// [`ChannelSessionRouter`] / `DirectorySessions`. Drops unconfigured targets cleanly without
/// crashing the inbound channel worker.
pub struct InboundChannelRouterSink {
    config: Config,
    sessions: Arc<dyn ChannelSessions>,
}

impl InboundChannelRouterSink {
    pub fn new(config: Config, sessions: Arc<dyn ChannelSessions>) -> Self {
        Self { config, sessions }
    }

    pub fn over_directory(config: Config, directory: Arc<LateDirectory>) -> Arc<Self> {
        Arc::new(Self::new(config, Arc::new(DirectorySessions(directory))))
    }

    fn target_session_id(&self, channel: &str) -> Option<ThreadId> {
        let channels = self.config.get("channels")?;
        let outbound = channels.get("outbound")?.as_object()?;
        let per_channel =
            outbound.get(channel).and_then(|c| c.get("targetSessionId")).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let top_level = outbound.get("targetSessionId").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        per_channel.or(top_level).map(ThreadId::from)
    }
}

#[async_trait]
impl InboundEventSink for InboundChannelRouterSink {
    async fn dispatch(&self, event: InboundChannelEvent) -> Result<(), String> {
        let Some(target) = self.target_session_id(&event.channel) else {
            tracing::debug!(channel = %event.channel, chat_id = %event.chat_id, "inbound channel message dropped: no targetSessionId configured");
            return Ok(());
        };
        let body = format!("[channel:{} chat:{} sender:{}]\n{}", event.channel, event.chat_id, event.sender_id, event.text);
        let options = InjectOptions { instruction: Some(body), silent_to_agent: false };
        let Some(notification) = inject_and_record(" ", &options) else {
            return Ok(());
        };
        let router = ChannelSessionRouter::new(Arc::new(move || Some(target.clone())), self.sessions.clone());
        match router.route(&notification).await {
            Ok(_) => Ok(()),
            Err(RouteError::Unavailable { .. }) => {
                tracing::warn!(channel = %event.channel, "inbound channel target session unavailable");
                Ok(())
            }
            Err(RouteError::Failed { source, .. }) => Err(source.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn lead(id: Option<&str>) -> SessionIdFn {
        let id = id.map(str::to_owned);
        Arc::new(move || id.clone().map(ThreadId::from))
    }

    struct Sessions {
        kind: String,
        submits: Mutex<Vec<(String, String)>>,
    }

    #[async_trait]
    impl ChannelSessions for Sessions {
        async fn submit(&self, thread: &ThreadId, prompt: &str) -> Result<(), SubmitError> {
            if self.kind == "none" {
                return Err(SubmitError::NoService);
            }
            self.submits.lock().unwrap().push((thread.as_str().to_owned(), prompt.to_owned()));
            if self.kind == "throws" { Err(SubmitError::Refused("boom".into())) } else { Ok(()) }
        }
    }

    #[tokio::test]
    async fn the_sink_never_fails_the_pipeline() {
        let sessions = Arc::new(Sessions { kind: "throws".into(), submits: Mutex::default() });
        let sink = ChannelEventSink::new(ChannelSessionRouter::new(lead(Some("sess_lead")), sessions.clone()));
        assert_eq!(sink.inject("event:ci", "red").await, Ok(()));
        assert_eq!(*sessions.submits.lock().unwrap(), vec![("sess_lead".to_owned(), "red".to_owned())]);
        let unpinned = ChannelEventSink::new(ChannelSessionRouter::new(Arc::new(daemon_session_id), sessions.clone()));
        assert_eq!(unpinned.inject("event:ci", "red").await, Ok(()));
        assert_eq!(sessions.submits.lock().unwrap().len(), 1, "Node daemon parity: no session, dropped");
    }

    #[tokio::test]
    async fn inbound_channel_router_sink_routes_configured_target_and_drops_unconfigured() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("easyhub-config.json");
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            &file,
            serde_json::to_vec(&serde_json::json!({
                "channels": {
                    "outbound": {
                        "enabled": true,
                        "targetSessionId": "sess_default",
                        "telegram": { "enabled": true, "targetSessionId": "sess_tg" }
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let tokens = easyhub_rt::testing::tokens();
        let lanes = easyhub_core_config::config::ConfigLanes { read: tokens.interactive_io, write: tokens.durability_io };
        let (cfg, _) = Config::open(&file, Arc::new(easyhub_core_api::mock::MockStatePublisher::default()), lanes).await.unwrap();

        let sessions = Arc::new(Sessions { kind: "ok".into(), submits: Mutex::default() });
        let sink = InboundChannelRouterSink::new(cfg, sessions.clone());

        sink.dispatch(InboundChannelEvent {
            channel: "telegram".into(),
            chat_id: "1001".into(),
            thread_ts: None,
            sender_id: "user1".into(),
            message_id: "1".into(),
            text: "Deploy now".into(),
        })
        .await
        .unwrap();
        sink.dispatch(InboundChannelEvent {
            channel: "slack".into(),
            chat_id: "C1".into(),
            thread_ts: None,
            sender_id: "U1".into(),
            message_id: "2".into(),
            text: "Fallback session".into(),
        })
        .await
        .unwrap();

        let submits = sessions.submits.lock().unwrap().clone();
        assert_eq!(submits.len(), 2);
        assert_eq!(submits[0].0, "sess_tg");
        assert!(submits[0].1.contains("[channel:telegram chat:1001 sender:user1]"));
        assert!(submits[0].1.contains("Deploy now"));
        assert_eq!(submits[1].0, "sess_default");
        assert!(submits[1].1.contains("Fallback session"));
    }
}

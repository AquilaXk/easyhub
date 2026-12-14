//! Frame encoding, scoped-feed publisher, and process-exit payload helpers.

use std::sync::Arc;
use std::sync::Mutex;

use bytes::Bytes;
use easyhub_app_protocol::rpc::FeedStamp;
use easyhub_app_protocol::rpc::JsonRpcNotification;
use easyhub_app_protocol::v2::feed::FeedSnapshotParams;
use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::ProcessExit;
use easyhub_core_api::feed::FeedFrame;
use easyhub_core_api::feed::FeedPosition;
use easyhub_core_api::feed::FeedSource;
use easyhub_core_api::feed::FeedView;
use easyhub_core_api::feed::ScopedFeed;
use easyhub_core_api::feed::ScopedFeeds;
use easyhub_core_api::feed::Window;
use easyhub_protocol::FeedId;
use easyhub_protocol::ProcessHandle;
use easyhub_rt::CpuInteractive;
use easyhub_rt::InLane;
use serde_json::Value;
use serde_json::json;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub(crate) fn encode(method: &str, params: Value, stamp: FeedStamp) -> Bytes {
    let note =
        JsonRpcNotification { method: method.to_owned(), params: Some(params), emitted_at_ms: Some(now_ms()), feed: Some(stamp), lone_surrogates: Vec::new() };
    Bytes::from(serde_json::to_vec(&note).expect("a notification serializes"))
}

/// The read model of a feed; its snapshot is the `feed/snapshot` of that state.
struct StateView {
    id: FeedId,
    state: Value,
}

impl FeedView for StateView {
    fn encode_snapshot(&self, _lane: &InLane<CpuInteractive>, at: FeedPosition, _window: &Window) -> Bytes {
        let params = FeedSnapshotParams { feed_id: self.id.clone(), state: self.state.clone() };
        encode(
            "feed/snapshot",
            serde_json::to_value(params).expect("snapshot params serialize"),
            FeedStamp { id: self.id.clone(), epoch: at.epoch, seq: at.seq, from: None },
        )
    }
}

/// The single producer of one scoped feed.
pub(crate) struct FramePublisher {
    pub(super) feed: Arc<dyn ScopedFeed>,
    id: FeedId,
    producer: Mutex<()>,
}

impl FramePublisher {
    pub(crate) fn create(feeds: &dyn ScopedFeeds, id: FeedId, state: Value) -> Self {
        let view = Arc::new(StateView { id: id.clone(), state });
        Self { feed: feeds.create(id.clone(), view), id, producer: Mutex::new(()) }
    }

    pub(crate) fn source(&self) -> Arc<dyn FeedSource> {
        let feed: Arc<dyn ScopedFeed> = self.feed.clone();
        feed
    }

    pub(crate) fn id(&self) -> &FeedId {
        &self.id
    }

    /// Appends one notification and moves the read model to `state`.
    pub(crate) fn publish(&self, method: &str, params: Value, state: Value) {
        let _one_producer = self.producer.lock().unwrap_or_else(|e| e.into_inner());
        let position = self.feed.position();
        let seq = position.seq + 1;
        let frame = FeedFrame::new(seq, encode(method, params, FeedStamp { id: self.id.clone(), epoch: position.epoch, seq, from: None }));
        let view = Arc::new(StateView { id: self.id.clone(), state });
        // The only failure is a seq gap, impossible under the producer lock.
        let _ = self.feed.publish(&[frame], Some(view));
    }

    pub(crate) fn close(&self) {
        self.feed.close();
    }
}

fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".to_owned(),
        2 => "SIGINT".to_owned(),
        3 => "SIGQUIT".to_owned(),
        6 => "SIGABRT".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        13 => "SIGPIPE".to_owned(),
        14 => "SIGALRM".to_owned(),
        15 => "SIGTERM".to_owned(),
        other => format!("SIG{other}"),
    }
}

/// `process/exited` params: `{processHandle, code}` or `{processHandle, signal}`.
pub(super) fn exited_params(handle: &ProcessHandle, exit: &ProcessExit) -> Value {
    match exit.status {
        ExitStatus::Code(code) => json!({ "processHandle": handle, "code": code }),
        ExitStatus::Signal(signal) => json!({ "processHandle": handle, "signal": signal_name(signal) }),
    }
}

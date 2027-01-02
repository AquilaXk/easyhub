//! Batched media turn wake-up tracker surviving daemon restarts and supporting external agents.
//!
//! Pictures and videos started by an agent within one turn wake that agent ONCE when the LAST
//! item in the turn's batch finishes—never once per item, and never double-waking across restarts.

use std::collections::BTreeMap;
use std::path::Path;

use easyhub_fsio::{ReadProof, WriteProof};
use serde::{Deserialize, Serialize};

/// Media item kind tracked inside a turn batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaBatchKind {
    Image,
    Video,
}

/// Terminal or in-flight status of one item inside a media turn batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaItemStatus {
    Running,
    Completed { asset_id: Option<String> },
    Failed { error: String },
    Cancelled,
}

impl MediaItemStatus {
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// One media job entry belonging to a turn batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaBatchItem {
    pub job_id: String,
    pub kind: MediaBatchKind,
    pub status: MediaItemStatus,
}

/// Persisted batch of media jobs started in a single agent turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaTurnBatch {
    pub batch_key: String,
    pub session_id: String,
    pub turn_id: String,
    pub external_agent: bool,
    pub items: BTreeMap<String, MediaBatchItem>,
    pub woken: bool,
}

/// Wake-up event emitted EXACTLY ONCE when the final item of a batch reaches a terminal state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaBatchWakeEvent {
    pub session_id: String,
    pub turn_id: String,
    pub external_agent: bool,
    pub items: Vec<MediaBatchItem>,
}

/// Durable coordinator for batched media turn wake-ups across daemon restarts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaTurnBatchTracker {
    batches: BTreeMap<String, MediaTurnBatch>,
    job_to_batch: BTreeMap<String, String>,
}

impl MediaTurnBatchTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn batch_key(session_id: &str, turn_id: &str) -> String {
        format!("{session_id}::{turn_id}")
    }

    /// Loads persisted batches across daemon restart.
    pub fn load<P: ReadProof>(lane: &P, path: &Path) -> Self {
        easyhub_fsio::read(lane, path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    /// Persists current batches atomically via `WriteProof`.
    pub fn save<P: WriteProof>(&self, lane: &P, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        easyhub_fsio::write(lane, path, &bytes)
    }

    /// Registers a picture or video job started by an internal or external agent in `(session_id, turn_id)`.
    pub fn register_job(&mut self, session_id: &str, turn_id: &str, job_id: &str, kind: MediaBatchKind, external_agent: bool) {
        let key = Self::batch_key(session_id, turn_id);
        let batch = self.batches.entry(key.clone()).or_insert_with(|| MediaTurnBatch {
            batch_key: key.clone(),
            session_id: session_id.to_owned(),
            turn_id: turn_id.to_owned(),
            external_agent,
            items: BTreeMap::new(),
            woken: false,
        });
        batch.external_agent |= external_agent;
        batch.items.entry(job_id.to_owned()).or_insert_with(|| MediaBatchItem { job_id: job_id.to_owned(), kind, status: MediaItemStatus::Running });
        self.job_to_batch.insert(job_id.to_owned(), key);
    }

    /// Marks `job_id` as terminal. Returns `Some(MediaBatchWakeEvent)` ONCE when—and only when—
    /// every item in the batch is terminal and the batch has not already woken the agent.
    pub fn finish_job(&mut self, job_id: &str, status: MediaItemStatus) -> Option<MediaBatchWakeEvent> {
        if !status.is_terminal() {
            return None;
        }
        let key = self.job_to_batch.get(job_id)?.clone();
        let batch = self.batches.get_mut(&key)?;
        if let Some(item) = batch.items.get_mut(job_id) {
            item.status = status;
        }
        if batch.woken || batch.items.is_empty() || !batch.items.values().all(|item| item.status.is_terminal()) {
            return None;
        }
        batch.woken = true;
        Some(MediaBatchWakeEvent {
            session_id: batch.session_id.clone(),
            turn_id: batch.turn_id.clone(),
            external_agent: batch.external_agent,
            items: batch.items.values().cloned().collect(),
        })
    }

    /// Returns count of unfinished batches currently awaiting media completion.
    pub fn pending_batches(&self) -> usize {
        self.batches.values().filter(|batch| !batch.woken).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_and_videos_in_one_turn_wake_once_on_last_item_across_restart_and_external_agents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("media_turn_batches.json");

        let mut tracker = MediaTurnBatchTracker::new();
        tracker.register_job("sess_ext", "turn_9", "img_1", MediaBatchKind::Image, true);
        tracker.register_job("sess_ext", "turn_9", "vid_1", MediaBatchKind::Video, true);

        // First item finishes -> no wake yet.
        assert!(tracker.finish_job("img_1", MediaItemStatus::Completed { asset_id: Some("asset_img_1".into()) }).is_none());
        assert_eq!(tracker.pending_batches(), 1);

        // Persist across daemon restart.
        tracker.save(&easyhub_fsio::Unlaned, &path).unwrap();
        let mut restarted = MediaTurnBatchTracker::load(&easyhub_fsio::Unlaned, &path);

        // Duplicate delivery of first item after restart -> still no wake.
        assert!(restarted.finish_job("img_1", MediaItemStatus::Completed { asset_id: Some("asset_img_1".into()) }).is_none());

        // Last item finishes -> wakes ONCE with external_agent = true and both items.
        let wake = restarted.finish_job("vid_1", MediaItemStatus::Completed { asset_id: Some("asset_vid_1".into()) }).expect("last item wakes agent once");
        assert_eq!(wake.session_id, "sess_ext");
        assert_eq!(wake.turn_id, "turn_9");
        assert!(wake.external_agent);
        assert_eq!(wake.items.len(), 2);
        assert_eq!(restarted.pending_batches(), 0);

        // Replaying completion after wake or across another restart never double-wakes.
        restarted.save(&easyhub_fsio::Unlaned, &path).unwrap();
        let mut restarted_again = MediaTurnBatchTracker::load(&easyhub_fsio::Unlaned, &path);
        assert!(restarted_again.finish_job("vid_1", MediaItemStatus::Completed { asset_id: Some("asset_vid_1".into()) }).is_none());
    }
}

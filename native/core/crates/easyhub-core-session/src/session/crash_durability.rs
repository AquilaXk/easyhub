//! Crash/update durability journal, read-file memory deduplication, 30-minute idle state eviction,
//! live-turn memory intake, stored-history search, and prompt-generation notice deduplication.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use easyhub_fsio::{ReadProof, WriteProof};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Default idle state eviction window: 30 minutes (1,800,000 ms).
pub const DEFAULT_IDLE_EVICTION_MS: u64 = 30 * 60_000;

/// Crash-durable in-flight turn snapshot persisted across kill/update.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashTurnSnapshot {
    pub thread_id: String,
    pub turn_id: String,
    /// Partial/half-written assistant answer text captured before kill/update.
    pub partial_answer: String,
    /// Subagent reports received during the turn.
    pub agent_reports: Vec<String>,
    /// Adopted compaction identifiers applied during the turn.
    pub adopted_compactions: Vec<String>,
    /// Background command completions observed during the turn.
    pub bg_command_completions: Vec<String>,
    /// User messages typed/steered into the running turn so they reach live memory and storage.
    pub live_turn_messages: Vec<String>,
    /// Whether this row still needs resumable tracking after settle.
    pub resumable: bool,
}

impl CrashTurnSnapshot {
    pub fn new(thread_id: impl Into<String>, turn_id: impl Into<String>) -> Self {
        Self { thread_id: thread_id.into(), turn_id: turn_id.into(), resumable: true, ..Self::default() }
    }

    pub fn append_partial_answer(&mut self, delta: &str) {
        self.partial_answer.push_str(delta);
    }

    pub fn record_agent_report(&mut self, report: impl Into<String>) {
        let report = report.into();
        if !report.is_empty() && !self.agent_reports.contains(&report) {
            self.agent_reports.push(report);
        }
    }

    pub fn record_compaction(&mut self, compaction_id: impl Into<String>) {
        let id = compaction_id.into();
        if !id.is_empty() && !self.adopted_compactions.contains(&id) {
            self.adopted_compactions.push(id);
        }
    }

    pub fn record_bg_command_completion(&mut self, completion: impl Into<String>) {
        let completion = completion.into();
        if !completion.is_empty() && !self.bg_command_completions.contains(&completion) {
            self.bg_command_completions.push(completion);
        }
    }

    /// Captures a message typed while a turn is running so it reaches memory immediately.
    pub fn record_live_turn_message(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !text.trim().is_empty() {
            self.live_turn_messages.push(text);
        }
    }

    /// Persists the snapshot durably to `path` via `WriteProof`.
    pub fn persist<P: WriteProof>(&self, lane: &P, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        easyhub_fsio::write(lane, path, &bytes)
    }

    /// Loads a persisted snapshot across kill/update via `ReadProof`.
    pub fn load<P: ReadProof>(lane: &P, path: &Path) -> std::io::Result<Self> {
        let bytes = easyhub_fsio::read(lane, path)?;
        serde_json::from_slice(&bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

/// Drops unneeded resumable rows once a turn has settled cleanly or has no pending work left.
pub fn prune_unneeded_resumable_rows(rows: &mut Vec<CrashTurnSnapshot>) -> usize {
    let before = rows.len();
    rows.retain(|row| {
        row.resumable
            && (!row.partial_answer.is_empty()
                || !row.agent_reports.is_empty()
                || !row.adopted_compactions.is_empty()
                || !row.bg_command_completions.is_empty()
                || !row.live_turn_messages.is_empty())
    });
    before - rows.len()
}

/// Searches stored history items (as well as any live-turn memory messages) case-insensitively.
pub fn search_stored_history<'a>(stored_history: &'a [String], query: &str) -> Vec<(usize, &'a str)> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    stored_history.iter().enumerate().filter_map(|(idx, entry)| entry.to_ascii_lowercase().contains(&needle).then_some((idx, entry.as_str()))).collect()
}

/// Holds read file contents once in memory keyed by `(canonical_path, sha256_hex)` so repeated
/// reads share one `Arc<str>` allocation instead of duplicating file payloads.
#[derive(Clone, Debug, Default)]
pub struct SessionReadFilePool {
    by_key: HashMap<(String, String), Arc<str>>,
}

impl SessionReadFilePool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns `content` for `canonical_path`, returning the shared `Arc<str>` handle.
    pub fn intern(&mut self, canonical_path: &str, content: &str) -> Arc<str> {
        let digest = format!("{:x}", Sha256::digest(content.as_bytes()));
        let key = (canonical_path.to_owned(), digest);
        if let Some(existing) = self.by_key.get(&key) {
            return Arc::clone(existing);
        }
        let shared: Arc<str> = Arc::from(content);
        self.by_key.insert(key, Arc::clone(&shared));
        shared
    }

    pub fn unique_entries(&self) -> usize {
        self.by_key.len()
    }
}

/// Entry tracked for 30-minute idle eviction of unused session runtime state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleSessionEntry {
    pub thread_id: String,
    pub last_active_ms: u64,
    pub running: bool,
    pub pinned: bool,
}

/// Computes which unused idle sessions should be evicted at `now_ms` using `eviction_window_ms`
/// (defaults to [`DEFAULT_IDLE_EVICTION_MS`] = 30m). Active running or pinned sessions are spared.
pub fn select_idle_evictions(entries: &[IdleSessionEntry], now_ms: u64, eviction_window_ms: u64) -> Vec<String> {
    let window = if eviction_window_ms == 0 { DEFAULT_IDLE_EVICTION_MS } else { eviction_window_ms };
    entries
        .iter()
        .filter(|entry| !entry.running && !entry.pinned && now_ms.saturating_sub(entry.last_active_ms) >= window)
        .map(|entry| entry.thread_id.clone())
        .collect()
}

/// Ensures notices emit ONCE until a rebuilt prompt reflects them.
#[derive(Clone, Debug, Default)]
pub struct PromptNoticeGate {
    prompt_generation: u64,
    emitted_in_generation: HashSet<String>,
}

impl PromptNoticeGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` the first time `notice_key` is seen in the current prompt generation;
    /// returns `false` on duplicates until [`Self::on_prompt_rebuilt`] advances the generation.
    pub fn should_emit(&mut self, notice_key: &str) -> bool {
        let key = notice_key.trim();
        if key.is_empty() {
            return false;
        }
        self.emitted_in_generation.insert(key.to_owned())
    }

    /// Advances prompt generation when the system prompt is rebuilt and reflects prior notices,
    /// clearing emitted keys for notices that are now baked into the rebuilt prompt.
    pub fn on_prompt_rebuilt(&mut self) {
        self.prompt_generation = self.prompt_generation.saturating_add(1);
        self.emitted_in_generation.clear();
    }

    pub fn generation(&self) -> u64 {
        self.prompt_generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_snapshot_survives_kill_update_and_prunes_unneeded_resumable_rows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("turn_crash.json");

        let mut snap = CrashTurnSnapshot::new("sess_1", "turn_1");
        snap.append_partial_answer("Half written ");
        snap.append_partial_answer("answer");
        snap.record_agent_report("worker-1 finished lint");
        snap.record_compaction("cmp-9");
        snap.record_bg_command_completion("cmd-7 exited 0");
        snap.record_live_turn_message("Also check edge cases");
        snap.persist(&easyhub_fsio::Unlaned, &file).unwrap();

        let restored = CrashTurnSnapshot::load(&easyhub_fsio::Unlaned, &file).unwrap();
        assert_eq!(restored, snap);

        let mut empty_settled = CrashTurnSnapshot::new("sess_2", "turn_2");
        empty_settled.resumable = false;
        let empty_resumable = CrashTurnSnapshot::new("sess_3", "turn_3");
        let mut rows = vec![restored, empty_settled, empty_resumable];
        let dropped = prune_unneeded_resumable_rows(&mut rows);
        assert_eq!(dropped, 2);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].thread_id, "sess_1");
    }

    #[test]
    fn read_file_pool_deduplicates_identical_file_reads_and_evicts_after_30m() {
        let mut pool = SessionReadFilePool::new();
        let a = pool.intern("/repo/src/lib.rs", "fn main() {}\n");
        let b = pool.intern("/repo/src/lib.rs", "fn main() {}\n");
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(pool.unique_entries(), 1);

        let now = 2_000_000;
        let entries = vec![
            IdleSessionEntry { thread_id: "idle-old".into(), last_active_ms: now - DEFAULT_IDLE_EVICTION_MS, running: false, pinned: false },
            IdleSessionEntry { thread_id: "idle-recent".into(), last_active_ms: now - 10_000, running: false, pinned: false },
            IdleSessionEntry { thread_id: "running-old".into(), last_active_ms: 0, running: true, pinned: false },
            IdleSessionEntry { thread_id: "pinned-old".into(), last_active_ms: 0, running: false, pinned: true },
        ];
        assert_eq!(select_idle_evictions(&entries, now, DEFAULT_IDLE_EVICTION_MS), vec!["idle-old"]);
    }

    #[test]
    fn notice_gate_emits_once_until_prompt_rebuilt_and_search_reads_stored_history() {
        let mut gate = PromptNoticeGate::new();
        assert!(gate.should_emit("instructions:updated"));
        assert!(!gate.should_emit("instructions:updated"));
        gate.on_prompt_rebuilt();
        assert_eq!(gate.generation(), 1);
        assert!(gate.should_emit("instructions:updated"));

        let stored = vec!["Configured OAuth flow".to_owned(), "Fixed SQLite journal".to_owned()];
        let hits = search_stored_history(&stored, "sqlite");
        assert_eq!(hits, vec![(1, "Fixed SQLite journal")]);
    }
}

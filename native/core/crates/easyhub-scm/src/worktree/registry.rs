//! The durable registry of managed worktrees: `<dataDir>/worktrees-v1/registry.json`, one record
//! per worktree keyed by its slug. Writes are atomic (temp file, then rename) and keep the
//! replaced version as `registry.json.bak`. A damaged registry never blocks worktree work: its
//! bytes are kept aside as `registry.json.corrupt-<ts>`, the last good copy is restored when
//! there is one, and otherwise the registry starts empty (worktree folders on disk are never
//! touched by that). One process owns the data dir, so the file needs no cross-process lock.
//!
//! Everything here is blocking file I/O: call it on the maintenance lane.

use std::path::Path;
use std::path::PathBuf;

use easyhub_fsio::WriteProof;
use indexmap::IndexMap;

use serde::Deserialize;
use serde::Serialize;
use serde_json::Map;
use serde_json::Value;

use crate::error::ScmFailure;

pub const STORE_DIR: &str = "worktrees-v1";
const VERSION: u64 = 1;

/// One registry entry. Fields the engine does not interpret are kept and written back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRecord {
    pub id: String,
    pub repo_common_dir: String,
    pub project_path: String,
    pub path: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_commit: Option<String>,
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: Option<i64>,
    #[serde(default)]
    pub owner_session_id: Option<String>,
    /// `creating`, `ready`, `deleting` or `recovery`.
    pub state: String,
    #[serde(default)]
    pub merge_target: Option<String>,
    #[serde(default)]
    pub shared_session_ids: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl WorktreeRecord {
    /// Timestamp used to determine idleness: `last_used_at` when recorded, else `created_at`.
    pub fn effective_last_used_at(&self) -> i64 {
        self.last_used_at.unwrap_or(self.created_at)
    }
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u64,
    entries: IndexMap<String, WorktreeRecord>,
}

pub struct Registry {
    path: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str) -> WorktreeRecord {
        WorktreeRecord {
            id: id.into(),
            repo_common_dir: "/r/.git".into(),
            project_path: "/r".into(),
            path: format!("/w/{id}"),
            branch: Some(id.into()),
            base_commit: None,
            created_at: 1,
            last_used_at: None,
            owner_session_id: None,
            state: "ready".into(),
            merge_target: None,
            shared_session_ids: Vec::new(),
            extra: Map::new(),
        }
    }

    #[test]
    fn records_round_trip_with_unknown_fields_and_survive_damage() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::new(dir.path());
        let mut first = record("one");
        first.extra.insert("projectSubdir".into(), Value::String("pkg".into()));
        registry.put(&easyhub_fsio::Unlaned, first.clone()).unwrap();
        registry.put(&easyhub_fsio::Unlaned, record("abc")).unwrap();
        assert_eq!(registry.get(&easyhub_fsio::Unlaned, "one").unwrap(), Some(first));
        assert_eq!(registry.read(&easyhub_fsio::Unlaned).unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["one", "abc"]);
        assert!(!registry.insert(&easyhub_fsio::Unlaned, record("abc")).unwrap());
        // A truncated file is set aside and the last good copy restored.
        easyhub_testkit::write(dir.path().join(STORE_DIR).join("registry.json"), b"{\"version\":1,\"entr");
        let restored = registry.read(&easyhub_fsio::Unlaned).unwrap();
        assert_eq!(restored.len(), 1, "the backup holds the state before the last write");
        registry.delete(&easyhub_fsio::Unlaned, "one").unwrap();
        assert!(registry.get(&easyhub_fsio::Unlaned, "one").unwrap().is_none());
    }

    /// A branch a phone sent cut inside an emoji is stored as a lone surrogate escape: the registry reads it as U+FFFD, reads every
    /// other record whole, and the next write keeps both.
    #[test]
    fn a_registry_holding_half_an_emoji_is_read_whole_and_kept_by_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        easyhub_testkit::create_dir_all(dir.path().join(STORE_DIR));
        let file = dir.path().join(STORE_DIR).join("registry.json");
        let text = r#"{"version":1,"entries":{"cut":{"id":"cut","repoCommonDir":"/r/.git","projectPath":"/r","path":"/w/cut","branch":"fix-\ud83d","createdAt":1,"state":"ready"}}}"#;
        easyhub_testkit::write(&file, text);
        let registry = Registry::new(dir.path());
        let read = registry.read(&easyhub_fsio::Unlaned).unwrap();
        assert_eq!(read["cut"].branch.as_deref(), Some("fix-\u{fffd}"));
        assert!(registry.insert(&easyhub_fsio::Unlaned, record("second")).unwrap());
        let written = Registry::parse(&easyhub_testkit::read(&file)).unwrap();
        assert_eq!(written.entries.keys().collect::<Vec<_>>(), ["cut", "second"]);
        assert_eq!(written.entries["cut"].branch.as_deref(), Some("fix-\u{fffd}"));
    }
}

impl Registry {
    pub fn new(data_dir: &Path) -> Self {
        Self { path: data_dir.join(STORE_DIR).join("registry.json") }
    }

    fn parse(bytes: &[u8]) -> Option<Document> {
        // A branch a phone sent cut inside an emoji is stored by Node with half of it: U+FFFD here.
        serde_json::from_slice::<Document>(&easyhub_js::json_well_formed(bytes)).ok()
    }

    fn backup(&self) -> PathBuf {
        self.path.with_extension("json.bak")
    }

    /// Every record in the order they were added, as Node's object keeps them (the lists show
    /// that order); a damaged registry is set aside and the last good copy restored.
    pub fn read<P: WriteProof>(&self, proof: &P) -> Result<IndexMap<String, WorktreeRecord>, ScmFailure> {
        let bytes = match easyhub_fsio::read(proof, &self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(IndexMap::new()),
            Err(error) => return Err(error.into()),
        };
        if let Some(doc) = Self::parse(&bytes) {
            return Ok(doc.entries);
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let aside = self.path.with_extension(format!("json.corrupt-{stamp}"));
        easyhub_fsio::rename(proof, &self.path, aside)?;
        match easyhub_fsio::read(proof, self.backup()).ok().and_then(|bytes| Self::parse(&bytes)) {
            Some(doc) => {
                self.write(proof, &doc.entries)?;
                Ok(doc.entries)
            }
            None => Ok(IndexMap::new()),
        }
    }

    fn write<P: WriteProof>(&self, proof: &P, entries: &IndexMap<String, WorktreeRecord>) -> Result<(), ScmFailure> {
        let dir = self.path.parent().ok_or_else(|| ScmFailure::invalid("dataDir", "a directory"))?;
        easyhub_fsio::create_dir_all(proof, dir)?;
        let doc = Document { version: VERSION, entries: entries.clone() };
        let bytes = serde_json::to_vec_pretty(&doc).map_err(|error| ScmFailure::git(error.to_string()))?;
        let temp = self.path.with_extension(format!("json.tmp-{}", std::process::id()));
        {
            use std::io::Write;
            let mut file = easyhub_fsio::File::create(proof, &temp)?;
            file.write_all(&bytes)?;
            file.sync_all(proof)?;
        }
        if easyhub_fsio::exists(proof, &self.path).unwrap_or(false) {
            let _ = easyhub_fsio::copy(proof, &self.path, self.backup());
        }
        easyhub_fsio::rename(proof, &temp, &self.path)?;
        Ok(())
    }

    pub fn get<P: WriteProof>(&self, proof: &P, id: &str) -> Result<Option<WorktreeRecord>, ScmFailure> {
        Ok(self.read(proof)?.shift_remove(id))
    }

    pub fn put<P: WriteProof>(&self, proof: &P, record: WorktreeRecord) -> Result<(), ScmFailure> {
        let mut entries = self.read(proof)?;
        entries.insert(record.id.clone(), record);
        self.write(proof, &entries)
    }

    /// Inserts a new record; `false` when the id is already taken.
    pub fn insert<P: WriteProof>(&self, proof: &P, record: WorktreeRecord) -> Result<bool, ScmFailure> {
        let mut entries = self.read(proof)?;
        if entries.contains_key(&record.id) {
            return Ok(false);
        }
        entries.insert(record.id.clone(), record);
        self.write(proof, &entries)?;
        Ok(true)
    }

    pub fn delete<P: WriteProof>(&self, proof: &P, id: &str) -> Result<(), ScmFailure> {
        let mut entries = self.read(proof)?;
        if entries.shift_remove(id).is_some() {
            self.write(proof, &entries)?;
        }
        Ok(())
    }
}

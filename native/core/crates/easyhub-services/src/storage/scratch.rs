//! Managed scratch directory for throwaway command outputs with strict ownership,
//! symlink-refusal, content-fingerprint verification, and idle/size cap cleanup.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use easyhub_fsio::{ReadProof, WriteProof};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// WHY: evicts idle throwaway command scratch folders after 24 hours without access.
pub const SCRATCH_IDLE_TTL_MS: i64 = 24 * 60 * 60 * 1000;
// WHY: soft cap above which unreferenced scratch entries are pruned oldest-first.
pub const SCRATCH_SOFT_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
// WHY: hard cap for managed scratch directory size across all entries.
pub const SCRATCH_HARD_CAP_BYTES: u64 = 10 * 1024 * 1024 * 1024;
// WHY: bounds recursive directory traversal depth when fingerprinting or deleting scratch entries.
const MAX_TRAVERSAL_DEPTH: usize = 32;
// WHY: bounds total files visited in one scratch entry fingerprint to prevent hostile tree floods.
const MAX_TRAVERSAL_ENTRIES: usize = 16_384;
// WHY: bounds bytes hashed per individual file during content fingerprinting.
const MAX_HASH_BYTES_PER_FILE: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScratchError {
    SymlinkRefused(String),
    PathEscapesRoot(String),
    StillReferenced(String),
    FingerprintMismatch { id: String, expected: String, actual: String },
    TraversalLimitExceeded(String),
    Io(String),
}

impl ScratchError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SymlinkRefused(_) => "STORAGE_SYMLINK_REFUSED",
            Self::PathEscapesRoot(_) => "STORAGE_PATH_OUTSIDE_ROOT",
            Self::StillReferenced(_) => "STORAGE_ENTRY_IN_USE",
            Self::FingerprintMismatch { .. } => "STORAGE_FINGERPRINT_MISMATCH",
            Self::TraversalLimitExceeded(_) => "ARCHIVE_LIMIT_EXCEEDED",
            Self::Io(_) => "STORAGE_IO_ERROR",
        }
    }
}

impl std::fmt::Display for ScratchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SymlinkRefused(p) => write!(f, "refusing symlink path in managed scratch: {p}"),
            Self::PathEscapesRoot(p) => write!(f, "scratch path escapes managed root: {p}"),
            Self::StillReferenced(id) => write!(f, "scratch entry {id} is still referenced by an active agent or core"),
            Self::FingerprintMismatch { id, expected, actual } => {
                write!(f, "scratch entry {id} fingerprint changed before delete (expected {expected}, got {actual})")
            }
            Self::TraversalLimitExceeded(p) => write!(f, "scratch traversal limit exceeded at {p}"),
            Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ScratchError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScratchPolicy {
    pub idle_ttl_ms: i64,
    pub soft_cap_bytes: u64,
    pub hard_cap_bytes: u64,
}

impl Default for ScratchPolicy {
    fn default() -> Self {
        Self { idle_ttl_ms: SCRATCH_IDLE_TTL_MS, soft_cap_bytes: SCRATCH_SOFT_CAP_BYTES, hard_cap_bytes: SCRATCH_HARD_CAP_BYTES }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScratchRef {
    pub owner_agent_id: String,
    pub parent_agent_id: Option<String>,
    pub core_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScratchEntry {
    pub id: String,
    pub path: PathBuf,
    pub reference: ScratchRef,
    pub created_at_ms: i64,
    pub last_touched_ms: i64,
    pub bytes: u64,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScratchCleanupReport {
    pub deleted_ids: Vec<String>,
    pub reclaimed_bytes: u64,
    pub skipped_referenced: Vec<String>,
    pub skipped_symlinks: Vec<String>,
    pub skipped_fingerprint_mismatch: Vec<String>,
}

/// Manages throwaway command scratch directories under `<dataDir>/scratch`.
pub struct ScratchManager {
    root: PathBuf,
    local_core_id: String,
    policy: ScratchPolicy,
    entries: Mutex<HashMap<String, ScratchEntry>>,
    running_agents: Mutex<HashSet<String>>,
    live_cores: Mutex<HashSet<String>>,
}

impl ScratchManager {
    pub fn new(data_dir: &Path, local_core_id: impl Into<String>, policy: ScratchPolicy) -> Self {
        let local_core_id = local_core_id.into();
        let mut live_cores = HashSet::new();
        live_cores.insert(local_core_id.clone());
        Self {
            root: data_dir.join("scratch"),
            local_core_id,
            policy,
            entries: Mutex::new(HashMap::new()),
            running_agents: Mutex::new(HashSet::new()),
            live_cores: Mutex::new(live_cores),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn mark_agent_running(&self, agent_id: &str) {
        self.running_agents.lock().unwrap().insert(agent_id.to_owned());
    }

    pub fn mark_agent_stopped(&self, agent_id: &str) {
        self.running_agents.lock().unwrap().remove(agent_id);
    }

    pub fn register_live_core(&self, core_id: &str) {
        self.live_cores.lock().unwrap().insert(core_id.to_owned());
    }

    pub fn unregister_live_core(&self, core_id: &str) {
        if core_id != self.local_core_id {
            self.live_cores.lock().unwrap().remove(core_id);
        }
    }

    /// Allocates a managed scratch folder for `reference` and returns its path and metadata.
    pub fn allocate<P: WriteProof>(&self, proof: &P, id: &str, reference: ScratchRef, now_ms: i64) -> Result<ScratchEntry, ScratchError> {
        let safe_id = sanitize_segment(id)?;
        let dir = self.root.join(&safe_id);
        assert_no_symlink_in_chain(proof, &self.root, &dir)?;
        easyhub_fsio::create_dir_all(proof, &dir).map_err(|e| ScratchError::Io(e.to_string()))?;
        let (bytes, fingerprint) = measure_and_fingerprint(proof, &dir)?;
        let entry = ScratchEntry { id: safe_id.clone(), path: dir, reference, created_at_ms: now_ms, last_touched_ms: now_ms, bytes, fingerprint };
        self.entries.lock().unwrap().insert(safe_id, entry.clone());
        Ok(entry)
    }

    /// Recomputes size and content fingerprint for an existing scratch entry after writes.
    pub fn refresh<P: ReadProof>(&self, proof: &P, id: &str, now_ms: i64) -> Result<Option<ScratchEntry>, ScratchError> {
        let path = {
            let entries = self.entries.lock().unwrap();
            let Some(entry) = entries.get(id) else { return Ok(None) };
            entry.path.clone()
        };
        assert_no_symlink_in_chain(proof, &self.root, &path)?;
        let (bytes, fingerprint) = measure_and_fingerprint(proof, &path)?;
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.get_mut(id) else { return Ok(None) };
        entry.bytes = bytes;
        entry.fingerprint = fingerprint;
        entry.last_touched_ms = now_ms;
        Ok(Some(entry.clone()))
    }

    pub fn list(&self) -> Vec<ScratchEntry> {
        let mut rows: Vec<ScratchEntry> = self.entries.lock().unwrap().values().cloned().collect();
        rows.sort_by_key(|e| (e.last_touched_ms, e.id.clone()));
        rows
    }

    pub fn is_referenced(&self, entry: &ScratchEntry) -> bool {
        let running = self.running_agents.lock().unwrap();
        if running.contains(&entry.reference.owner_agent_id) {
            return true;
        }
        if let Some(parent) = &entry.reference.parent_agent_id
            && running.contains(parent)
        {
            return true;
        }
        let cores = self.live_cores.lock().unwrap();
        if entry.reference.core_id != self.local_core_id && cores.contains(&entry.reference.core_id) {
            return true;
        }
        false
    }

    /// Deletes one scratch entry after verifying non-reference, non-symlink, containment,
    /// and exact content fingerprint match.
    pub fn delete_verified<P: WriteProof>(&self, proof: &P, id: &str, expected_fingerprint: &str) -> Result<u64, ScratchError> {
        let entry = self.entries.lock().unwrap().get(id).cloned().ok_or_else(|| ScratchError::Io(format!("scratch entry {id} not found")))?;
        if self.is_referenced(&entry) {
            return Err(ScratchError::StillReferenced(entry.id));
        }
        assert_no_symlink_in_chain(proof, &self.root, &entry.path)?;
        let (actual_bytes, actual_fp) = measure_and_fingerprint(proof, &entry.path)?;
        if actual_fp != expected_fingerprint {
            return Err(ScratchError::FingerprintMismatch { id: entry.id, expected: expected_fingerprint.to_owned(), actual: actual_fp });
        }
        remove_tree_no_symlinks(proof, &entry.path, 0)?;
        self.entries.lock().unwrap().remove(id);
        Ok(actual_bytes)
    }

    /// Auto-cleans scratch entries owned by `agent_id` once it exits, skipping any folder still
    /// referenced by a live parent agent or another live core.
    pub fn cleanup_on_agent_exit<P: WriteProof>(&self, proof: &P, agent_id: &str) -> ScratchCleanupReport {
        self.mark_agent_stopped(agent_id);
        let candidates: Vec<ScratchEntry> = self.list().into_iter().filter(|e| e.reference.owner_agent_id == agent_id).collect();
        self.prune_candidates(proof, candidates)
    }

    /// Auto-cleans unreferenced entries that have been idle longer than `policy.idle_ttl_ms`,
    /// then enforces the 2 GB soft cap and 10 GB hard cap oldest-first.
    pub fn cleanup_idle_and_caps<P: WriteProof>(&self, proof: &P, now_ms: i64) -> ScratchCleanupReport {
        let all = self.list();
        let idle_candidates: Vec<ScratchEntry> = all.iter().filter(|e| now_ms.saturating_sub(e.last_touched_ms) >= self.policy.idle_ttl_ms).cloned().collect();
        let mut report = self.prune_candidates(proof, idle_candidates);

        let remaining = self.list();
        let mut total_bytes: u64 = remaining.iter().map(|e| e.bytes).sum();
        let cap_trigger = self.policy.soft_cap_bytes.min(self.policy.hard_cap_bytes);
        if total_bytes <= cap_trigger {
            return report;
        }
        let target_cap = cap_trigger;

        let mut cap_candidates = Vec::new();
        for entry in remaining {
            if total_bytes <= target_cap {
                break;
            }
            if !self.is_referenced(&entry) {
                total_bytes = total_bytes.saturating_sub(entry.bytes);
                cap_candidates.push(entry);
            } else {
                report.skipped_referenced.push(entry.id);
            }
        }
        let cap_report = self.prune_candidates(proof, cap_candidates);
        report.deleted_ids.extend(cap_report.deleted_ids);
        report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(cap_report.reclaimed_bytes);
        report.skipped_referenced.extend(cap_report.skipped_referenced);
        report.skipped_symlinks.extend(cap_report.skipped_symlinks);
        report.skipped_fingerprint_mismatch.extend(cap_report.skipped_fingerprint_mismatch);
        report
    }

    fn prune_candidates<P: WriteProof>(&self, proof: &P, candidates: Vec<ScratchEntry>) -> ScratchCleanupReport {
        let mut report = ScratchCleanupReport::default();
        for entry in candidates {
            match self.delete_verified(proof, &entry.id, &entry.fingerprint) {
                Ok(reclaimed) => {
                    report.deleted_ids.push(entry.id);
                    report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(reclaimed);
                }
                Err(ScratchError::StillReferenced(id)) => report.skipped_referenced.push(id),
                Err(ScratchError::SymlinkRefused(_)) => report.skipped_symlinks.push(entry.id),
                Err(ScratchError::FingerprintMismatch { id, .. }) => report.skipped_fingerprint_mismatch.push(id),
                Err(_) => {}
            }
        }
        report
    }
}

fn sanitize_segment(id: &str) -> Result<String, ScratchError> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(ScratchError::PathEscapesRoot(id.to_owned()));
    }
    Ok(trimmed.to_owned())
}

/// Verifies `target` stays lexically inside `root` and no path component from `root` to `target`
/// is a symbolic link.
pub fn assert_no_symlink_in_chain<P: ReadProof>(proof: &P, root: &Path, target: &Path) -> Result<(), ScratchError> {
    let rel = target.strip_prefix(root).map_err(|_| ScratchError::PathEscapesRoot(target.display().to_string()))?;
    for comp in rel.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(ScratchError::PathEscapesRoot(target.display().to_string()));
        }
    }
    if let Ok(meta) = easyhub_fsio::symlink_metadata(proof, root)
        && meta.file_type().is_symlink()
    {
        return Err(ScratchError::SymlinkRefused(root.display().to_string()));
    }
    let mut cursor = root.to_path_buf();
    for comp in rel.components() {
        cursor.push(comp);
        match easyhub_fsio::symlink_metadata(proof, &cursor) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(ScratchError::SymlinkRefused(cursor.display().to_string()));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => return Err(ScratchError::Io(err.to_string())),
        }
    }
    Ok(())
}

/// Measures byte size and computes a deterministic SHA-256 content fingerprint of a file or directory
/// without following any symbolic links.
pub fn measure_and_fingerprint<P: ReadProof>(proof: &P, root: &Path) -> Result<(u64, String), ScratchError> {
    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;
    let mut visited = 0usize;
    walk_fingerprint(proof, root, root, 0, &mut visited, &mut total_bytes, &mut hasher)?;
    let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((total_bytes, digest))
}

fn walk_fingerprint<P: ReadProof>(
    proof: &P,
    base: &Path,
    path: &Path,
    depth: usize,
    visited: &mut usize,
    total_bytes: &mut u64,
    hasher: &mut Sha256,
) -> Result<(), ScratchError> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Err(ScratchError::TraversalLimitExceeded(path.display().to_string()));
    }
    *visited += 1;
    if *visited > MAX_TRAVERSAL_ENTRIES {
        return Err(ScratchError::TraversalLimitExceeded(path.display().to_string()));
    }
    let meta = easyhub_fsio::symlink_metadata(proof, path).map_err(|e| ScratchError::Io(e.to_string()))?;
    if meta.file_type().is_symlink() {
        return Err(ScratchError::SymlinkRefused(path.display().to_string()));
    }
    let rel = path.strip_prefix(base).unwrap_or(path).to_string_lossy();
    hasher.update(rel.as_bytes());
    hasher.update(b"\0");
    if meta.is_file() {
        let len = meta.len();
        *total_bytes = total_bytes.saturating_add(len);
        hasher.update(b"F");
        hasher.update(len.to_le_bytes());
        let mut file = easyhub_fsio::File::open(proof, path).map_err(|e| ScratchError::Io(e.to_string()))?;
        let mut remaining = len.min(MAX_HASH_BYTES_PER_FILE) as usize;
        let mut buf = [0u8; 8192];
        while remaining > 0 {
            let want = remaining.min(buf.len());
            let read = file.read(&mut buf[..want]).map_err(|e| ScratchError::Io(e.to_string()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            remaining -= read;
        }
        return Ok(());
    }
    if meta.is_dir() {
        hasher.update(b"D");
        let mut children: Vec<PathBuf> =
            easyhub_fsio::read_dir(proof, path).map_err(|e| ScratchError::Io(e.to_string()))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        for child in children {
            walk_fingerprint(proof, base, &child, depth + 1, visited, total_bytes, hasher)?;
        }
    }
    Ok(())
}

/// Removes a file or directory tree without ever following symlinks.
pub fn remove_tree_no_symlinks<P: WriteProof>(proof: &P, path: &Path, depth: usize) -> Result<(), ScratchError> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Err(ScratchError::TraversalLimitExceeded(path.display().to_string()));
    }
    let meta = match easyhub_fsio::symlink_metadata(proof, path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(ScratchError::Io(err.to_string())),
    };
    if meta.file_type().is_symlink() {
        return Err(ScratchError::SymlinkRefused(path.display().to_string()));
    }
    if meta.is_file() {
        easyhub_fsio::remove_file(proof, path).map_err(|e| ScratchError::Io(e.to_string()))?;
        return Ok(());
    }
    if meta.is_dir() {
        let entries: Vec<PathBuf> =
            easyhub_fsio::read_dir(proof, path).map_err(|e| ScratchError::Io(e.to_string()))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        for child in entries {
            remove_tree_no_symlinks(proof, &child, depth + 1)?;
        }
        easyhub_fsio::remove_dir(proof, path).map_err(|e| ScratchError::Io(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_parent_agent_running_agent_and_other_core_references() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let mgr = ScratchManager::new(dir.path(), "core-local", ScratchPolicy::default());
        mgr.mark_agent_running("parent-1");
        mgr.mark_agent_running("child-1");
        mgr.register_live_core("core-remote");

        let e_parent = mgr
            .allocate(
                proof,
                "e-parent",
                ScratchRef { owner_agent_id: "child-1".into(), parent_agent_id: Some("parent-1".into()), core_id: "core-local".into() },
                1_000,
            )
            .unwrap();
        let e_remote = mgr
            .allocate(proof, "e-remote", ScratchRef { owner_agent_id: "child-1".into(), parent_agent_id: None, core_id: "core-remote".into() }, 1_000)
            .unwrap();
        let e_free =
            mgr.allocate(proof, "e-free", ScratchRef { owner_agent_id: "child-1".into(), parent_agent_id: None, core_id: "core-local".into() }, 1_000).unwrap();

        // When child-1 exits, e-free is deleted, while e-parent (parent still running) and e-remote (other core live) are protected.
        let report = mgr.cleanup_on_agent_exit(proof, "child-1");
        assert_eq!(report.deleted_ids, vec!["e-free"]);
        assert!(report.skipped_referenced.contains(&"e-parent".to_owned()));
        assert!(report.skipped_referenced.contains(&"e-remote".to_owned()));
        assert!(easyhub_fsio::exists(proof, &e_parent.path).unwrap());
        assert!(easyhub_fsio::exists(proof, &e_remote.path).unwrap());
        assert!(!easyhub_fsio::exists(proof, &e_free.path).unwrap());
    }

    #[test]
    fn refuses_delete_when_fingerprint_changes_and_enforces_idle_and_size_caps() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let policy = ScratchPolicy { idle_ttl_ms: 1_000, soft_cap_bytes: 100, hard_cap_bytes: 200 };
        let mgr = ScratchManager::new(dir.path(), "core-1", policy);

        let e1 = mgr.allocate(proof, "e1", ScratchRef { owner_agent_id: "a1".into(), parent_agent_id: None, core_id: "core-1".into() }, 100).unwrap();
        easyhub_fsio::write(proof, e1.path.join("out.txt"), vec![b'x'; 80]).unwrap();
        // Deleting with stale fingerprint must fail closed.
        let err = mgr.delete_verified(proof, "e1", &e1.fingerprint).unwrap_err();
        assert_eq!(err.code(), "STORAGE_FINGERPRINT_MISMATCH");

        let e1 = mgr.refresh(proof, "e1", 100).unwrap().unwrap();
        let e2 = mgr.allocate(proof, "e2", ScratchRef { owner_agent_id: "a2".into(), parent_agent_id: None, core_id: "core-1".into() }, 900).unwrap();
        easyhub_fsio::write(proof, e2.path.join("out.txt"), vec![b'y'; 80]).unwrap();
        let _e2 = mgr.refresh(proof, "e2", 900).unwrap().unwrap();

        // Total is 160 > soft cap 100; oldest entry e1 is pruned while newer e2 stays within soft cap.
        let report = mgr.cleanup_idle_and_caps(proof, 950);
        assert_eq!(report.deleted_ids, vec![e1.id]);
        assert_eq!(report.reclaimed_bytes, 80);
        assert_eq!(mgr.list().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_inside_managed_scratch() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("keep.txt");
        let proof = &easyhub_fsio::Unlaned;
        easyhub_fsio::write(proof, &secret, b"precious").unwrap();

        let mgr = ScratchManager::new(dir.path(), "core-1", ScratchPolicy::default());
        let entry = mgr.allocate(proof, "sym-case", ScratchRef { owner_agent_id: "a1".into(), parent_agent_id: None, core_id: "core-1".into() }, 100).unwrap();
        easyhub_fsio::symlink_file(proof, &secret, entry.path.join("link.txt")).unwrap();

        let err = mgr.delete_verified(proof, "sym-case", &entry.fingerprint).unwrap_err();
        assert_eq!(err.code(), "STORAGE_SYMLINK_REFUSED");
        assert!(easyhub_fsio::exists(proof, &secret).unwrap());
    }
}

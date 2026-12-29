//! Volume free-space monitoring, low-disk gating for downloads and Studio media
//! generation, and a small reclaimable reserve file so cleanup can still succeed
//! when a disk fills up.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use easyhub_fsio::{ReadProof, WriteProof};
use serde::{Deserialize, Serialize};

use crate::local_provider::catalog::available_bytes;

// WHY: pauses new downloads and Studio media generation before the managed volume runs out of space.
pub const DEFAULT_MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024;
// WHY: keeps a small reclaimable reserve file that can be released to give cleanup operations headroom on a full disk.
pub const DEFAULT_RESERVE_BYTES: u64 = 64 * 1024 * 1024;
// WHY: bounds single-write chunks when allocating the reclaimable reserve file to avoid large heap spikes.
const RESERVE_CHUNK_BYTES: usize = 64 * 1024;
// WHY: fixed relative location under the managed data directory for the reclaimable reserve file.
pub const RESERVE_RELATIVE_PATH: &str = "storage/reclaimable-reserve.bin";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskStatus {
    pub available_bytes: Option<u64>,
    pub threshold_bytes: u64,
    pub reserve_bytes: u64,
    pub paused: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum DiskSpaceDecision {
    Allow { available_bytes: Option<u64>, threshold_bytes: u64 },
    Pause { available_bytes: u64, threshold_bytes: u64, required_bytes: u64, reason: String },
}

impl DiskSpaceDecision {
    pub fn is_paused(&self) -> bool {
        matches!(self, Self::Pause { .. })
    }
}

/// Guards downloads and Studio media generation against filling the managed data volume.
#[derive(Debug)]
pub struct DiskGuard {
    data_dir: PathBuf,
    min_free_bytes: u64,
    reserve_bytes: u64,
    override_free_bytes: Option<AtomicU64>,
}

impl DiskGuard {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir, min_free_bytes: DEFAULT_MIN_FREE_BYTES, reserve_bytes: DEFAULT_RESERVE_BYTES, override_free_bytes: None }
    }

    pub fn with_thresholds(data_dir: PathBuf, min_free_bytes: u64, reserve_bytes: u64) -> Self {
        Self { data_dir, min_free_bytes, reserve_bytes, override_free_bytes: None }
    }

    pub fn with_simulated_free_bytes(data_dir: PathBuf, min_free_bytes: u64, reserve_bytes: u64, free_bytes: u64) -> Self {
        Self { data_dir, min_free_bytes, reserve_bytes, override_free_bytes: Some(AtomicU64::new(free_bytes)) }
    }

    pub fn set_simulated_free_bytes(&self, free_bytes: u64) {
        if let Some(cell) = &self.override_free_bytes {
            cell.store(free_bytes, Ordering::SeqCst);
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn min_free_bytes(&self) -> u64 {
        self.min_free_bytes
    }

    pub fn reserve_bytes(&self) -> u64 {
        self.reserve_bytes
    }

    pub fn available_bytes<P: ReadProof>(&self, proof: &P) -> Option<u64> {
        if let Some(cell) = &self.override_free_bytes {
            return Some(cell.load(Ordering::SeqCst));
        }
        available_bytes(proof, &self.data_dir).and_then(|v| u64::try_from(v).ok())
    }

    pub fn check_space<P: ReadProof>(&self, proof: &P, required_bytes: u64) -> DiskSpaceDecision {
        let Some(available) = self.available_bytes(proof) else {
            return DiskSpaceDecision::Allow { available_bytes: None, threshold_bytes: self.min_free_bytes };
        };
        let needed = self.min_free_bytes.saturating_add(required_bytes);
        if available < needed {
            DiskSpaceDecision::Pause {
                available_bytes: available,
                threshold_bytes: self.min_free_bytes,
                required_bytes,
                reason: format!(
                    "Low disk space on managed storage volume: {available} bytes free, need at least {needed} bytes (threshold {} + required {required_bytes}).",
                    self.min_free_bytes
                ),
            }
        } else {
            DiskSpaceDecision::Allow { available_bytes: Some(available), threshold_bytes: self.min_free_bytes }
        }
    }

    pub fn status<P: ReadProof>(&self, proof: &P) -> DiskStatus {
        let available = self.available_bytes(proof);
        let reserve = reserve_size(proof, &self.data_dir);
        match self.check_space(proof, 0) {
            DiskSpaceDecision::Allow { .. } => {
                DiskStatus { available_bytes: available, threshold_bytes: self.min_free_bytes, reserve_bytes: reserve, paused: false, reason: None }
            }
            DiskSpaceDecision::Pause { reason, .. } => {
                DiskStatus { available_bytes: available, threshold_bytes: self.min_free_bytes, reserve_bytes: reserve, paused: true, reason: Some(reason) }
            }
        }
    }
}

pub fn reserve_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RESERVE_RELATIVE_PATH)
}

pub fn reserve_size<P: ReadProof>(proof: &P, data_dir: &Path) -> u64 {
    let path = reserve_path(data_dir);
    match easyhub_fsio::symlink_metadata(proof, &path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => meta.len(),
        _ => 0,
    }
}

/// Ensures the bounded reclaimable reserve file exists when the volume has headroom above
/// `min_free_bytes + reserve_bytes`. Refuses symlinks at the reserve path.
pub fn ensure_reserve<P: WriteProof>(proof: &P, data_dir: &Path, reserve_bytes: u64, min_free_bytes: u64) -> std::io::Result<u64> {
    let path = reserve_path(data_dir);
    if let Ok(meta) = easyhub_fsio::symlink_metadata(proof, &path) {
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "refusing symlink at reserve file path"));
        }
        if meta.is_file() && meta.len() == reserve_bytes {
            return Ok(reserve_bytes);
        }
    }
    let current = reserve_size(proof, data_dir);
    let additional = reserve_bytes.saturating_sub(current);
    if let Some(free) = available_bytes(proof, data_dir).and_then(|v| u64::try_from(v).ok())
        && free < min_free_bytes.saturating_add(additional)
    {
        return Ok(current);
    }
    if let Some(parent) = path.parent() {
        easyhub_fsio::create_dir_all(proof, parent)?;
    }
    let tmp = path.with_extension(format!("bin.tmp-{}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = easyhub_fsio::File::create(proof, &tmp)?;
        let chunk = vec![0u8; RESERVE_CHUNK_BYTES];
        let mut remaining = reserve_bytes;
        while remaining > 0 {
            let take = (remaining as usize).min(chunk.len());
            file.write_all(&chunk[..take])?;
            remaining -= take as u64;
        }
        file.sync_all(proof)
    })();
    if let Err(err) = write_res {
        let _ = easyhub_fsio::remove_file(proof, &tmp);
        return Err(err);
    }
    easyhub_fsio::rename(proof, &tmp, &path)?;
    Ok(reserve_bytes)
}

/// Releases the reclaimable reserve file so emergency cleanup operations have free blocks on a full disk.
pub fn release_reserve<P: WriteProof>(proof: &P, data_dir: &Path) -> std::io::Result<u64> {
    let path = reserve_path(data_dir);
    let meta = match easyhub_fsio::symlink_metadata(proof, &path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "refusing symlink at reserve file path"));
    }
    let freed = meta.len();
    easyhub_fsio::remove_file(proof, &path)?;
    Ok(freed)
}

/// Restores the reclaimable reserve file once disk headroom has recovered.
pub fn restore_reserve<P: WriteProof>(proof: &P, data_dir: &Path, reserve_bytes: u64, min_free_bytes: u64) -> std::io::Result<u64> {
    ensure_reserve(proof, data_dir, reserve_bytes, min_free_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_guard_pauses_below_threshold_and_allows_above() {
        let dir = tempfile::tempdir().unwrap();
        let guard = DiskGuard::with_simulated_free_bytes(dir.path().to_path_buf(), 1_000, 128, 999);
        assert!(guard.check_space(&easyhub_fsio::Unlaned, 0).is_paused());
        assert!(guard.status(&easyhub_fsio::Unlaned).paused);

        guard.set_simulated_free_bytes(1_500);
        assert!(!guard.check_space(&easyhub_fsio::Unlaned, 400).is_paused());
        assert!(guard.check_space(&easyhub_fsio::Unlaned, 600).is_paused());
    }

    #[test]
    fn reserve_allocates_releases_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let created = ensure_reserve(proof, dir.path(), 16 * 1024, 0).unwrap();
        assert_eq!(created, 16 * 1024);
        assert_eq!(reserve_size(proof, dir.path()), 16 * 1024);

        let freed = release_reserve(proof, dir.path()).unwrap();
        assert_eq!(freed, 16 * 1024);
        assert_eq!(reserve_size(proof, dir.path()), 0);

        let restored = restore_reserve(proof, dir.path(), 16 * 1024, 0).unwrap();
        assert_eq!(restored, 16 * 1024);
    }
}

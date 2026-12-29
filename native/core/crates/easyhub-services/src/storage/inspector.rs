//! Storage inspector, deletion preview (flagging irreversible items), single-item and
//! clean-up-all deletions, and JSON-RPC handlers.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use easyhub_fsio::{ReadProof, WriteProof};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::disk::{DiskGuard, DiskStatus, release_reserve};
use super::scratch::{ScratchError, assert_no_symlink_in_chain, measure_and_fingerprint, remove_tree_no_symlinks};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageCategory {
    Scratch,
    LocalModels,
    MediaStudio,
    Worktrees,
    VoiceCache,
    LogsAndTemp,
    Reserve,
}

impl StorageCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scratch => "scratch",
            Self::LocalModels => "localModels",
            Self::MediaStudio => "mediaStudio",
            Self::Worktrees => "worktrees",
            Self::VoiceCache => "voiceCache",
            Self::LogsAndTemp => "logsAndTemp",
            Self::Reserve => "reserve",
        }
    }

    pub fn is_irreversible(self) -> bool {
        matches!(self, Self::MediaStudio | Self::Worktrees)
    }

    fn relative_dir(self) -> &'static str {
        match self {
            Self::Scratch => "scratch",
            Self::LocalModels => "local-provider/models",
            Self::MediaStudio => "media/assets",
            Self::Worktrees => "worktrees-v1",
            Self::VoiceCache => "voice",
            Self::LogsAndTemp => "logs",
            Self::Reserve => "storage",
        }
    }

    const ALL: [Self; 7] = [Self::Scratch, Self::LocalModels, Self::MediaStudio, Self::Worktrees, Self::VoiceCache, Self::LogsAndTemp, Self::Reserve];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageItem {
    pub id: String,
    pub category: StorageCategory,
    pub label: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub reclaimable: bool,
    pub irreversible: bool,
    pub in_use: bool,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCategorySummary {
    pub category: StorageCategory,
    pub bytes: u64,
    pub item_count: usize,
    pub reclaimable_bytes: u64,
    pub irreversible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageBreakdown {
    pub total_bytes: u64,
    pub reclaimable_bytes: u64,
    pub disk: DiskStatus,
    pub categories: Vec<StorageCategorySummary>,
    pub items: Vec<StorageItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePreviewEntry {
    pub id: String,
    pub category: StorageCategory,
    pub label: String,
    pub bytes: u64,
    pub irreversible: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePreview {
    pub entries: Vec<DeletePreviewEntry>,
    pub total_reclaim_bytes: u64,
    pub irreversible_count: usize,
    pub skipped_in_use: Vec<String>,
    pub missing_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteItemResult {
    pub deleted_ids: Vec<String>,
    pub reclaimed_bytes: u64,
    pub skipped_in_use: Vec<String>,
    pub skipped_irreversible: Vec<String>,
    pub skipped_symlinks: Vec<String>,
    pub released_reserve_bytes: u64,
}

/// Inspects managed storage categories, previews deletions, and performs safe single-item or bulk cleanup.
pub struct StorageInspector {
    guard: DiskGuard,
    in_use_paths: HashSet<PathBuf>,
}

impl StorageInspector {
    pub fn new(guard: DiskGuard) -> Self {
        Self { guard, in_use_paths: HashSet::new() }
    }

    pub fn with_in_use_paths(guard: DiskGuard, in_use_paths: HashSet<PathBuf>) -> Self {
        Self { guard, in_use_paths }
    }

    pub fn inspect<P: ReadProof>(&self, proof: &P) -> Result<StorageBreakdown, ScratchError> {
        let data_dir = self.guard.data_dir();
        let mut items = Vec::new();
        let mut by_category: HashMap<StorageCategory, (u64, usize, u64)> = HashMap::new();

        for category in StorageCategory::ALL {
            let root = data_dir.join(category.relative_dir());
            if !easyhub_fsio::exists(proof, &root).unwrap_or(false) {
                continue;
            }
            if assert_no_symlink_in_chain(proof, data_dir, &root).is_err() {
                continue;
            }
            let Ok(dir_entries) = easyhub_fsio::read_dir(proof, &root) else {
                continue;
            };
            let mut children: Vec<PathBuf> = dir_entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
            children.sort();
            for child in children {
                let Ok(meta) = easyhub_fsio::symlink_metadata(proof, &child) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                let Ok((bytes, fingerprint)) = measure_and_fingerprint(proof, &child) else {
                    continue;
                };
                let label = child.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let id = format!("{}:{}", category.as_str(), label);
                let in_use = self.in_use_paths.contains(&child);
                let irreversible = category.is_irreversible();
                let reclaimable = !in_use && !irreversible;
                let agg = by_category.entry(category).or_insert((0, 0, 0));
                agg.0 = agg.0.saturating_add(bytes);
                agg.1 += 1;
                if reclaimable {
                    agg.2 = agg.2.saturating_add(bytes);
                }
                items.push(StorageItem { id, category, label, path: child, bytes, reclaimable, irreversible, in_use, fingerprint });
            }
        }

        let categories: Vec<StorageCategorySummary> = StorageCategory::ALL
            .iter()
            .map(|&category| {
                let (bytes, item_count, reclaimable_bytes) = by_category.get(&category).copied().unwrap_or((0, 0, 0));
                StorageCategorySummary { category, bytes, item_count, reclaimable_bytes, irreversible: category.is_irreversible() }
            })
            .collect();
        let total_bytes = categories.iter().map(|c| c.bytes).sum();
        let reclaimable_bytes = categories.iter().map(|c| c.reclaimable_bytes).sum();
        Ok(StorageBreakdown { total_bytes, reclaimable_bytes, disk: self.guard.status(proof), categories, items })
    }

    pub fn preview_delete<P: ReadProof>(&self, proof: &P, item_ids: &[String]) -> Result<DeletePreview, ScratchError> {
        let breakdown = self.inspect(proof)?;
        let by_id: HashMap<&str, &StorageItem> = breakdown.items.iter().map(|item| (item.id.as_str(), item)).collect();
        let mut entries = Vec::new();
        let mut skipped_in_use = Vec::new();
        let mut missing_ids = Vec::new();
        let mut total_reclaim_bytes = 0u64;
        let mut irreversible_count = 0usize;

        for id in item_ids {
            let Some(item) = by_id.get(id.as_str()) else {
                missing_ids.push(id.clone());
                continue;
            };
            if item.in_use {
                skipped_in_use.push(id.clone());
                continue;
            }
            let warning =
                item.irreversible.then(|| format!("Irreversible deletion: {} ({}) cannot be re-downloaded automatically.", item.label, item.category.as_str()));
            if item.irreversible {
                irreversible_count += 1;
            }
            total_reclaim_bytes = total_reclaim_bytes.saturating_add(item.bytes);
            entries.push(DeletePreviewEntry {
                id: item.id.clone(),
                category: item.category,
                label: item.label.clone(),
                bytes: item.bytes,
                irreversible: item.irreversible,
                warning,
            });
        }
        Ok(DeletePreview { entries, total_reclaim_bytes, irreversible_count, skipped_in_use, missing_ids })
    }

    pub fn delete_item<P: WriteProof>(
        &self,
        proof: &P,
        item_id: &str,
        expected_fingerprint: Option<&str>,
        confirm_irreversible: bool,
    ) -> Result<DeleteItemResult, ScratchError> {
        let breakdown = self.inspect(proof)?;
        let item = breakdown.items.into_iter().find(|i| i.id == item_id).ok_or_else(|| ScratchError::Io(format!("storage item not found: {item_id}")))?;
        let mut result = DeleteItemResult {
            deleted_ids: Vec::new(),
            reclaimed_bytes: 0,
            skipped_in_use: Vec::new(),
            skipped_irreversible: Vec::new(),
            skipped_symlinks: Vec::new(),
            released_reserve_bytes: 0,
        };
        if item.in_use {
            result.skipped_in_use.push(item.id);
            return Ok(result);
        }
        if item.irreversible && !confirm_irreversible {
            result.skipped_irreversible.push(item.id);
            return Ok(result);
        }
        assert_no_symlink_in_chain(proof, self.guard.data_dir(), &item.path)?;
        let (actual_bytes, actual_fp) = measure_and_fingerprint(proof, &item.path)?;
        if let Some(expected) = expected_fingerprint
            && expected != actual_fp
        {
            return Err(ScratchError::FingerprintMismatch { id: item.id, expected: expected.to_owned(), actual: actual_fp });
        }
        if self.guard.check_space(proof, 0).is_paused() {
            result.released_reserve_bytes = release_reserve(proof, self.guard.data_dir()).unwrap_or(0);
        }
        remove_tree_no_symlinks(proof, &item.path, 0)?;
        result.deleted_ids.push(item.id);
        result.reclaimed_bytes = actual_bytes;
        Ok(result)
    }

    pub fn cleanup_all<P: WriteProof>(&self, proof: &P, include_irreversible: bool) -> Result<DeleteItemResult, ScratchError> {
        let breakdown = self.inspect(proof)?;
        let mut result = DeleteItemResult {
            deleted_ids: Vec::new(),
            reclaimed_bytes: 0,
            skipped_in_use: Vec::new(),
            skipped_irreversible: Vec::new(),
            skipped_symlinks: Vec::new(),
            released_reserve_bytes: 0,
        };
        if self.guard.check_space(proof, 0).is_paused() {
            result.released_reserve_bytes = release_reserve(proof, self.guard.data_dir()).unwrap_or(0);
        }
        for item in breakdown.items {
            if item.category == StorageCategory::Reserve {
                continue;
            }
            if item.in_use {
                result.skipped_in_use.push(item.id);
                continue;
            }
            if item.irreversible && !include_irreversible {
                result.skipped_irreversible.push(item.id);
                continue;
            }
            match assert_no_symlink_in_chain(proof, self.guard.data_dir(), &item.path).and_then(|()| measure_and_fingerprint(proof, &item.path)).and_then(
                |(bytes, fp)| {
                    if fp != item.fingerprint {
                        return Err(ScratchError::FingerprintMismatch { id: item.id.clone(), expected: item.fingerprint.clone(), actual: fp });
                    }
                    remove_tree_no_symlinks(proof, &item.path, 0)?;
                    Ok(bytes)
                },
            ) {
                Ok(reclaimed) => {
                    result.deleted_ids.push(item.id);
                    result.reclaimed_bytes = result.reclaimed_bytes.saturating_add(reclaimed);
                }
                Err(ScratchError::SymlinkRefused(_)) => result.skipped_symlinks.push(item.id),
                Err(_) => {}
            }
        }
        Ok(result)
    }
}

/// Dispatches JSON-RPC storage methods (`storage/inspect`, `storage/previewDelete`,
/// `storage/deleteItem`, `storage/cleanupAll`, `storage/diskStatus`).
pub fn handle_storage_rpc<P: WriteProof>(inspector: &StorageInspector, proof: &P, method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "storage/diskStatus" => serde_json::to_value(inspector.guard.status(proof)).map_err(|e| e.to_string()),
        "storage/inspect" => {
            let breakdown = inspector.inspect(proof).map_err(|e| e.to_string())?;
            serde_json::to_value(breakdown).map_err(|e| e.to_string())
        }
        "storage/previewDelete" => {
            let ids: Vec<String> = params
                .get("itemIds")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            let preview = inspector.preview_delete(proof, &ids).map_err(|e| e.to_string())?;
            serde_json::to_value(preview).map_err(|e| e.to_string())
        }
        "storage/deleteItem" => {
            let item_id = params.get("itemId").and_then(Value::as_str).ok_or_else(|| "itemId is required".to_owned())?;
            let fingerprint = params.get("fingerprint").and_then(Value::as_str);
            let confirm = params.get("confirmIrreversible").and_then(Value::as_bool).unwrap_or(false);
            let deleted = inspector.delete_item(proof, item_id, fingerprint, confirm).map_err(|e| e.to_string())?;
            serde_json::to_value(deleted).map_err(|e| e.to_string())
        }
        "storage/cleanupAll" => {
            let include_irreversible = params.get("includeIrreversible").and_then(Value::as_bool).unwrap_or(false);
            let cleaned = inspector.cleanup_all(proof, include_irreversible).map_err(|e| e.to_string())?;
            serde_json::to_value(cleaned).map_err(|e| e.to_string())
        }
        other => Err(json!({ "error": format!("unknown storage RPC method: {other}") }).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_previews_irreversible_flags_and_cleans_up_safely() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let scratch_dir = dir.path().join("scratch/job-1");
        let media_dir = dir.path().join("media/assets/pic-1");
        let in_use_dir = dir.path().join("scratch/job-live");
        easyhub_fsio::create_dir_all(proof, &scratch_dir).unwrap();
        easyhub_fsio::create_dir_all(proof, &media_dir).unwrap();
        easyhub_fsio::create_dir_all(proof, &in_use_dir).unwrap();
        easyhub_fsio::write(proof, scratch_dir.join("a.log"), vec![b'a'; 200]).unwrap();
        easyhub_fsio::write(proof, media_dir.join("img.png"), vec![b'p'; 500]).unwrap();
        easyhub_fsio::write(proof, in_use_dir.join("live.log"), vec![b'l'; 100]).unwrap();

        let mut in_use = HashSet::new();
        in_use.insert(in_use_dir.clone());
        let inspector = StorageInspector::with_in_use_paths(DiskGuard::new(dir.path().to_path_buf()), in_use);

        let breakdown = inspector.inspect(proof).unwrap();
        assert_eq!(breakdown.total_bytes, 800);
        assert_eq!(breakdown.reclaimable_bytes, 200);

        let preview = inspector.preview_delete(proof, &["scratch:job-1".into(), "mediaStudio:pic-1".into(), "scratch:job-live".into()]).unwrap();
        assert_eq!(preview.irreversible_count, 1);
        assert_eq!(preview.skipped_in_use, vec!["scratch:job-live"]);
        assert_eq!(preview.total_reclaim_bytes, 700);
        assert!(preview.entries.iter().any(|e| e.id == "mediaStudio:pic-1" && e.irreversible && e.warning.is_some()));

        // Clean-up-all without include_irreversible skips mediaStudio and in-use scratch.
        let cleaned = inspector.cleanup_all(proof, false).unwrap();
        assert_eq!(cleaned.deleted_ids, vec!["scratch:job-1"]);
        assert_eq!(cleaned.reclaimed_bytes, 200);
        assert!(cleaned.skipped_irreversible.contains(&"mediaStudio:pic-1".to_owned()));
        assert!(cleaned.skipped_in_use.contains(&"scratch:job-live".to_owned()));

        // RPC deleteItem refuses irreversible item without confirmation, then deletes when confirmed.
        let refused =
            handle_storage_rpc(&inspector, proof, "storage/deleteItem", &json!({ "itemId": "mediaStudio:pic-1", "confirmIrreversible": false })).unwrap();
        assert_eq!(refused["deletedIds"], json!([]));
        assert_eq!(refused["skippedIrreversible"], json!(["mediaStudio:pic-1"]));

        let confirmed =
            handle_storage_rpc(&inspector, proof, "storage/deleteItem", &json!({ "itemId": "mediaStudio:pic-1", "confirmIrreversible": true })).unwrap();
        assert_eq!(confirmed["deletedIds"], json!(["mediaStudio:pic-1"]));
        assert_eq!(confirmed["reclaimedBytes"], json!(500));
    }
}

//! Managed disk space monitoring, reclaimable reserve, scratch lifecycle cleanup,
//! symlink-safe attachment cleanup, and Storage inspector / RPC operations.

pub mod attachments;
pub mod disk;
pub mod inspector;
pub mod scratch;

pub use attachments::{
    ATTACHMENT_CLEANUP_BATCH_SIZE, AttachmentCleanupPlan, AttachmentCleanupReport, UncheckableAttachment, UncheckableSource,
    cleanup_old_attachments_nonblocking, plan_attachment_cleanup,
};
pub use disk::{
    DEFAULT_MIN_FREE_BYTES, DEFAULT_RESERVE_BYTES, DiskGuard, DiskSpaceDecision, DiskStatus, RESERVE_RELATIVE_PATH, ensure_reserve, release_reserve,
    restore_reserve,
};
pub use inspector::{
    DeleteItemResult, DeletePreview, DeletePreviewEntry, StorageBreakdown, StorageCategory, StorageCategorySummary, StorageInspector, StorageItem,
    handle_storage_rpc,
};
pub use scratch::{
    SCRATCH_HARD_CAP_BYTES, SCRATCH_IDLE_TTL_MS, SCRATCH_SOFT_CAP_BYTES, ScratchCleanupReport, ScratchEntry, ScratchError, ScratchManager, ScratchPolicy,
    ScratchRef,
};

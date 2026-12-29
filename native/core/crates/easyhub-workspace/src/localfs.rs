//! The real [`FileService`] (DS §4.2) for the agent tools and the tidy write host, over absolute
//! paths on the local disk.
//!
//! Writes are Node's `atomicWrite` (`atomic-write.mjs`): a `wx` temp file beside the target, fsync,
//! rename into place with the Windows retry ladder, directory fsync, write *through* a leaf symlink,
//! the target's mode kept. Batches are `apply_patch`'s rollback (`rollback-state.mjs`): a pre-image
//! of every path, an in-place restore on failure. Walks and text search are ripgrep's own
//! `ignore`/`grep` crates, which is what Node's resident search server runs, and as there they run
//! outside the core: [`LocalFileService`] hands them to its [`Searches`], the core's being the
//! search helper process (`easyhub-search-host`), which runs this module's engine ([`Served`]).
//! Their producers run on threads of their own rather than as lane jobs: a producer waits whenever
//! its consumer's queue is full, mid-file included, and may sit in an OS call nothing can interrupt,
//! neither of which a pooled lane job may do (its lease, its slot); see [`Streamed`].
//!
//! Project text saves (`projectFs/writeText`) are not this service: they keep the in-place rewrite
//! and recovery journal of [`crate::fsops`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::FileType;
use std::fs::Metadata;
use std::io;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::OnceLock;
use std::sync::PoisonError;
use std::time::Duration;

use crate::ident::StatVersion;
use crate::ident::names_equal;
use crate::ident::stat_version;
use crate::ident::stat_with_version;
use crate::ident::{handle_stat_with_version, regular_leaf, stat_leaf_with_version};
use crate::lanes::counted;
use crate::pathguard::canonical;
use crate::pathguard::lexical;
use async_trait::async_trait;
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::common::EventSource;
use easyhub_core_api::domain::fs::DirEntry;
use easyhub_core_api::domain::fs::EntryKind;
use easyhub_core_api::domain::fs::FileBytes;
use easyhub_core_api::domain::fs::FileService;
use easyhub_core_api::domain::fs::FileStat;
use easyhub_core_api::domain::fs::FsError;
use easyhub_core_api::domain::fs::FsErrorKind;
use easyhub_core_api::domain::fs::FsStep;
use easyhub_core_api::domain::fs::LocatorStat;
use easyhub_core_api::domain::fs::ReadRange;
use easyhub_core_api::domain::fs::SearchClass;
use easyhub_core_api::domain::fs::SearchMatch;
use easyhub_core_api::domain::fs::SearchRequest;
use easyhub_core_api::domain::fs::WalkRequest;
use easyhub_core_api::domain::fs::WritePrecondition;
use easyhub_core_api::domain::fs::WriteRequest;
use easyhub_fsio::File;
use easyhub_fsio::OpenOptions;
use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use easyhub_rt::DurabilityIo;
use easyhub_rt::InLane;
use easyhub_rt::InteractiveIo;
use easyhub_rt::LaneToken;
use easyhub_rt::MaintenanceIo;
use grep::matcher::Matcher;
use grep::printer::StandardBuilder;
use grep::searcher::BinaryDetection;
use grep::searcher::Searcher;
use grep::searcher::SearcherBuilder;
use grep::searcher::Sink;
use grep::searcher::SinkFinish;
use grep::searcher::SinkMatch;
use ignore::WalkBuilder;
use ignore::overrides::OverrideBuilder;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU8;
#[cfg(test)]
use std::sync::atomic::AtomicU64;
#[cfg(any(test, feature = "replay-controls"))]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

mod cancel_io;
mod common;
#[cfg(feature = "replay-controls")]
pub mod deadline_script;
mod engine;
mod matching;
mod parallel;
#[cfg(test)]
mod pause;
#[cfg(feature = "count-jobs")]
pub mod probe;
#[cfg(test)]
mod publish_barrier;
mod scheduler;
mod serve_io;
mod service;
mod stream;
#[cfg(test)]
mod tests;
mod tree;
#[cfg(unix)]
mod unix_io;
mod volume;
mod write;

#[allow(unused_imports)]
use self::common::{entry_kind, io_error, locked, plain};

#[allow(unused_imports)]
use self::write::{
    Expect, Held, LockKey, PathLocks, PreImage, RENAME_BACKOFFS_MS, Resolved, SHARING_VIOLATION, atomic_write, cancelled_write, canonical_lock_target,
    changed_edit, checked_handle, checked_name, cleanup_empty_placeholder, copy_tree, create_temp, crosses_devices, current_content, evaluate, evaluate_edit,
    exists, fsync_wanted, pre_image, precondition_failed, publish_temp, remove_any, resolve_write, restore_in_place, sync, sync_directory, sync_tolerated,
    temp_name, write_batch_resolved, write_resolved, write_temp,
};

#[cfg(target_os = "macos")]
pub use self::volume::mounted_volume_spaces;
#[cfg(windows)]
#[allow(unused_imports)]
use self::volume::own_root;
#[cfg(windows)]
#[allow(unused_imports)]
use self::volume::volume_id;
#[allow(unused_imports)]
use self::volume::{
    CONTENT, KNOWN, KNOWN_FRESH, KNOWN_ROOTS, Known, MountTable, SharedVolumes, Volumes, charged, fresh_volume, known_volume, mount_table, redirected_share,
    remember_volume, root_volume_id, share_key, telling, volume_of,
};
pub use self::volume::{VolumeSpace, apfs_container_device, deduplicate_apfs_volumes, total_available_space};

#[allow(unused_imports)]
use self::matching::{
    Collect, Compiled, MAX_COLUMNS, Printed, Queue, Summarize, Turn, compile, ignore_rules, include_matcher, invalid_pattern, match_count, overrides_for,
    printed_lines,
};

// stream
pub use self::stream::QUEUE;
pub use self::stream::QUEUE_BYTES;
pub use self::stream::Room;
pub use self::stream::Served;
pub use self::stream::served_search;
pub use self::stream::served_walk;
#[allow(unused_imports)]
use self::stream::{Control, Deadline, Out, Queued, Streamed, Waiting, Weigh, failed, one_item, streamed, timed_out};

// scheduler
pub use self::scheduler::MAX_LOCAL_PRODUCERS;
pub use self::scheduler::MAX_STUCK_PER_VOLUME;
pub use self::scheduler::MAX_STUCK_TOTAL;
pub use self::scheduler::ProducerCounts;
pub use self::scheduler::Producers;
pub use self::scheduler::SchedulerConfig;
pub use self::scheduler::producer_counts;
#[allow(unused_imports)]
use self::scheduler::{
    CLOSE_GRACE, ENDED, Hold, Origin, PRODUCERS, Produce, READ_CHUNK, RELEASED, RUNNING, ReaderThread, STALLED, Sched, Started, Stuck, Ticket, Volume, WAITING,
    admit, bounded_env, cancel_grace, class_index, env_usize, positive_env,
};

#[allow(unused_imports)]
use self::serve_io::{Answer, Ask, IoLink, IoState, Linked, Listing, Opener, open_to_search, serve};

#[allow(unused_imports)]
use self::engine::{
    FileSearch, Halt, How, Scan, Searching, Walked, Walking, halt_of, search_file, search_heap_bytes, search_over, search_stream, search_with,
    search_with_output, settle, text_listing, walk_stream, walking,
};

#[allow(unused_imports)]
use self::parallel::{
    Crew, Delivering, Direct, Entry, Found, Grant, Lane, PARALLEL_AFTER, Parallel, REGROW, ReadFiles, Reader, ReaderEnd, Readers, SharedOpener, Slot, WINDOW,
    Win, Window, Work, deliver, spawn_reader, walk_into, walk_one,
};

// service
#[cfg(any(test, feature = "test-support"))]
#[allow(unused_imports)]
use self::service::InProcess;
pub use self::service::LocalFileService;
pub use self::service::Searches;
#[allow(unused_imports)]
use self::service::{list_entries, on, on_read, open_read, order_entries, read_at, stat_from_version, stat_path};

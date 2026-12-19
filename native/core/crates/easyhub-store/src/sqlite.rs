//! `index/store.sqlite` (FORMAT.md §8.2) behind one `SqliteStore`: a single writer thread
//! doing bounded transactions (RL §8.2, SPEC R31) and a pool of read connections.
//!
//! The writer alternates strictly between one append transaction (≤ `APPEND_ROWS` rows
//! and ≤ `APPEND_BYTES` of input, catalog rows coalesced per session) and one
//! maintenance step (≤ `STEP_ROWS` rows). A projection larger than the bound, or a
//! rewind that supersedes many rows, is applied over several transactions; the
//! session's projection cursor commits with each part, so a crash resumes from it.
#![allow(clippy::disallowed_types, reason = "easyhub-store::sqlite is the sanctioned home of rusqlite")]

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Instant;

#[cfg(test)]
mod batch_tests;
mod catalog;
pub mod connection;
mod frames;
mod gate;
#[cfg(test)]
mod held_head_tests;
mod history;
pub mod lead;
pub mod listing;
#[cfg(test)]
mod model_tests;
mod open;
mod project;
#[cfg(test)]
mod purge_tests;
mod queries;
/// The seam of the boot reconcile between a session's projection and its row: a test arms it
/// for one data dir, and the next reconcile there ends (as a process ending at that point).
#[cfg(test)]
pub(crate) mod reconcile_seam;
#[cfg(test)]
mod released_tests;
/// A test's hold on the repair a start owes one session: this crate's tests, and those of a crate that composes over the
/// index and needs a start whose projection has not ended.
#[cfg(any(test, feature = "test-support"))]
pub mod repair_hold;
#[cfg(test)]
mod retire_tests;
pub mod rewind;
mod store;
mod withheld;
#[cfg(test)]
mod withheld_tests;
mod writer;

use gate::Need;
pub use gate::ProjectionError;
pub use gate::RepairReport;
#[cfg(test)]
pub(crate) use withheld::WITHHELD_DDL;

use easyhub_rt::CancellationToken;
use easyhub_rt::InLane;
use easyhub_rt::InteractiveIo;
use easyhub_rt::LaneToken;
use easyhub_rt::MaintenanceIo;
use easyhub_rt::SqliteWriterThread;
use easyhub_rt::ThreadToken;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Transaction;
use rusqlite::params;
use tokio::sync::oneshot;
#[cfg(test)]
use tokio::sync::watch;

use crate::archive_state::ArchiveSnapshot;
use crate::fold::LineageIndex;
use crate::fold::LookupError;
use crate::projection::FrameKind;
use crate::projection::ProjectedFrame;
use crate::projection::Projection;
use crate::schema::checkpoint::FramePos;
use crate::schema::record::ApprovalPhase;
use crate::schema::record::Form;
use crate::schema::record::ModelSwitchEntry;
use crate::schema::record::RunPhase;
use crate::schema::record::TurnEndForm;
use crate::schema::sql::INDEX_APPLICATION_ID;
use crate::schema::sql::INDEX_DDL;
use crate::schema::sql::INDEX_USER_VERSION;
use crate::schema::sql::session_id_key;
use crate::summary::CatalogHead;
use crate::title::PlaceholderLabels;
use crate::title::TitleKind;
use crate::title::session_display_title;
use crate::worker::TagSession;
use crate::worker::WorkerRow;
use crate::worker::WorkerScope;

pub use catalog::*;
pub(crate) use frames::*;
pub use history::*;
pub use open::*;
pub use project::*;
pub use queries::*;
pub use store::*;
pub use writer::*;

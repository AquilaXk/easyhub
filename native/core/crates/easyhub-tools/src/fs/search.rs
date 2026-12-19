//! `glob`, `find` and `grep` over the file service's walk and text-search
//! streams, which run on the maintenance lane (T §3.3).

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::fs::Descent;
use easyhub_core_api::domain::fs::DirEntry;
use easyhub_core_api::domain::fs::EntryKind;
use easyhub_core_api::domain::fs::FsError;
use easyhub_core_api::domain::fs::FsErrorKind;
use easyhub_core_api::domain::fs::SearchClass;
use easyhub_core_api::domain::fs::SearchMatch;
use easyhub_core_api::domain::fs::SearchRequest;
use easyhub_core_api::domain::fs::WalkRequest;
use easyhub_core_api::domain::tool::Tool;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolError;
use easyhub_core_api::domain::tool::ToolErrorCode;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolSpec;
use easyhub_protocol::JsonValue;
use globset::Glob;
use globset::GlobBuilder;
use globset::GlobMatcher;
use nucleo_matcher::Config as FuzzyConfig;
use nucleo_matcher::Matcher as FuzzyMatcher;
use nucleo_matcher::Utf32Str;
use nucleo_matcher::pattern::AtomKind;
use nucleo_matcher::pattern::CaseMatching;
use nucleo_matcher::pattern::Normalization;
use nucleo_matcher::pattern::Pattern;

use super::common::*;
use super::grep_context::SourceCache;

use super::read::ReadTool;
use crate::orch::util::spec_from_def;

mod common;
mod find;
mod gate;
mod glob;
mod glob_scope;
mod grep;
mod grep_format;
mod grep_scan;
mod paging;
#[cfg(test)]
#[allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "tests build real work trees and drive controlled walks")]
mod search_audit_tests;
mod walk;

pub use find::FindTool;
pub use glob::GlobTool;
pub use glob_scope::glob_result_roots;
pub use grep::{GrepTool, SearchTimer};

#[cfg(test)]
pub(super) use common::GLOB_ACCUM_CAP;
#[cfg(test)]
pub(super) use gate::broad_search_gate;
pub(super) use gate::{broad_tree, with_broad_times};
pub(crate) use glob::glob_files;
#[cfg(all(test, windows))]
pub(super) use glob_scope::parse_root_len;
#[cfg(test)]
pub(super) use glob_scope::{glob_patterns, glob_scope};
#[cfg(test)]
pub(super) use paging::oversize_notice;
#[cfg(test)]
pub(super) use walk::walk_entries_pruned;
pub(super) use walk::{broad_listing, root_scan_prunes, walk_inventory};

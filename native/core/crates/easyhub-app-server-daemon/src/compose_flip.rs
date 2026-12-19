//! The real core `compose()` builds in place of `MockCore` (the "flip").
//!
//! Order matters: the session directory is built last (`TurnPath::new`) but many earlier parts
//! need it, so they read it through [`LateDirectory`] and it is bound once at the end.

mod adapters;
mod bootstrap;
mod built;
mod helpers;
mod lifecycle;
mod notices;
mod real;
mod stop;

#[cfg(test)]
#[path = "compose_flip_tests.rs"]
mod tests;

pub use adapters::CatalogBuiltinSkills;
#[allow(unused_imports)]
pub(crate) use bootstrap::{config_file, retirement_paths};
pub use built::{Built, MarkRewritesRun, Real};
pub use real::real_core;
pub use stop::StopStep;
#[allow(unused_imports)]
pub(crate) use stop::workers_step;

#[cfg(test)]
use helpers::{pc_provider_switched_off, recorded_task_workspace};
#[cfg(test)]
use notices::MemoryStartNotices;
#[cfg(test)]
use std::sync::Arc;

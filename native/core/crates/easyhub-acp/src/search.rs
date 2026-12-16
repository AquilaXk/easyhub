//! Search-only ACP sessions implementing [`AcpSearchBackend`].
//!
//! Each search opens an ephemeral ACP session with no EasyHub tools handed over and every built-in
//! agent tool disabled except `search_web`, auto-approves only the agent's web search tool while
//! refusing all other permission requests, captures `SearchCall`s, citations, answer text and
//! usage, and maps `TurnEnd` cleanly into [`AcpSearchReply`] or [`AcpSearchError`].

mod extract;
mod outcome;
mod permission;
mod preset;
mod sandbox;
mod session;
#[cfg(test)]
mod tests;
mod turn;

pub(crate) use self::outcome::map_turn_outcome;
pub(crate) use self::permission::is_web_search_tool;
pub(crate) use self::preset::search_only_preset;
pub use self::session::AgentWebSearch;

use std::time::UNIX_EPOCH;

pub(super) fn now_ms() -> i64 {
    easyhub_rt::wall_clock!().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

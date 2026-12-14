//! Detached terminal worker backend: hosts an interactive PTY in a session/job-broken-away child
//! process (spawned via [`crate::detached::spawn_detached`]) so the PTY survives `easyhubd`
//! shutdowns and upgrades, buffers output in a bounded ring while no daemon is attached, and
//! accepts reconnections authenticated by a per-worker owner-only secret token.

mod client;
mod fs_security;
mod protocol;
mod server;
#[cfg(test)]
mod tests;

pub(crate) use self::client::DetachedPty;
pub(crate) use self::client::DetachedRoot;
pub(crate) use self::client::attach_detached;
pub(crate) use self::client::attach_detached_from;
pub use self::client::list_live_workers;
pub use self::client::query_foreground_pgid;
pub(crate) use self::client::spawn_or_attach_detached;
pub use self::fs_security::validate_tab_id;
pub use self::protocol::DEFAULT_WORKER_EXIT_RETENTION;
pub use self::protocol::DETACHED_TERMINAL_WORKER_ENV;
pub use self::protocol::DetachedWorkerConfig;
pub use self::protocol::DetachedWorkerInfo;
pub use self::protocol::MAX_WORKER_EXIT_RETENTION;
pub use self::protocol::MAX_WORKER_FRAME_BYTES;
pub use self::protocol::MAX_WORKER_RING_BYTES;
pub use self::protocol::MAX_WORKER_SPEC_BYTES;
pub use self::protocol::MAX_WORKER_TAB_ID_BYTES;
pub use self::protocol::ReplayCursor;
pub use self::protocol::WORKER_CONNECT_TIMEOUT;
pub use self::protocol::WORKER_STARTUP_TIMEOUT;
pub use self::server::serve_terminal_worker;

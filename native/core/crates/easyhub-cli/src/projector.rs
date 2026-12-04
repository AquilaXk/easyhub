//! The production `IndexProjector` of `easyhubd migrate`: the one the daemon's own startup migration runs
//! (`easyhub_app_server_daemon::boot`), the store's `project_index`.

pub use easyhub_app_server_daemon::boot::StoreProjector;

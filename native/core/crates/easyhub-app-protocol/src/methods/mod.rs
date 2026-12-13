//! The client request table (SPEC R19). Row order is the export order.

#[cfg(feature = "codegen")]
use easyhub_protocol::JsonValue;

use crate::v1;
use crate::v2;
use crate::v2::browser_engine::*;
use crate::v2::connections::*;
use crate::v2::desktop_residual::*;
use crate::v2::params::*;

mod account;
mod agent;
mod channels_media;
mod config;
mod desktop;
mod git;
mod remote;
mod thread;
mod workspace;

macro_rules! assemble_client_requests {
    (@acc { $($rows:tt)* } []) => {
        crate::client_request_definitions! { $($rows)* }
    };
    (@acc { $($rows:tt)* } [$first:ident $(, $rest:ident)*]) => {
        $first::rows! { assemble_client_requests!(@acc { $($rows)* } [$($rest),*]) }
    };
}

assemble_client_requests!(@acc {} [
    thread,
    agent,
    config,
    channels_media,
    account,
    workspace,
    git,
    remote,
    desktop
]);

#[cfg(feature = "codegen")]
macro_rules! define_row_count {
    (@acc { $( $(#[doc = $doc:literal])* $variant:ident => $wire:literal { $($body:tt)* } ),* $(,)? } [$name:ident]) => {
        const $name: usize = <[()]>::len(&[$( { let _ = stringify!($variant); } ),*]);
    };
    ($name:ident, $module:ident) => {
        $module::rows! { define_row_count!(@acc {} [$name]) }
    };
}

#[cfg(feature = "codegen")]
define_row_count!(THREAD_ROWS, thread);
#[cfg(feature = "codegen")]
define_row_count!(AGENT_ROWS, agent);
#[cfg(feature = "codegen")]
define_row_count!(CONFIG_ROWS, config);
#[cfg(feature = "codegen")]
define_row_count!(CHANNELS_MEDIA_ROWS, channels_media);
#[cfg(feature = "codegen")]
define_row_count!(ACCOUNT_ROWS, account);
#[cfg(feature = "codegen")]
define_row_count!(WORKSPACE_ROWS, workspace);
#[cfg(feature = "codegen")]
define_row_count!(GIT_ROWS, git);
#[cfg(feature = "codegen")]
define_row_count!(REMOTE_ROWS, remote);
#[cfg(feature = "codegen")]
define_row_count!(DESKTOP_ROWS, desktop);

/// Contiguous domain slices of `CLIENT_METHODS` for splitting generated TypeScript method tables
/// (`(file_name, export_ident, row_count)` in exact `CLIENT_METHODS` order).
#[cfg(feature = "codegen")]
pub const CLIENT_METHOD_DOMAINS: &[(&str, &str, usize)] = &[
    ("method-table/thread.ts", "threadClientMethods", THREAD_ROWS),
    ("method-table/agent.ts", "agentClientMethods", AGENT_ROWS),
    ("method-table/config.ts", "configClientMethods", CONFIG_ROWS),
    ("method-table/channels-media.ts", "channelsMediaClientMethods", CHANNELS_MEDIA_ROWS),
    ("method-table/account.ts", "accountClientMethods", ACCOUNT_ROWS),
    ("method-table/workspace.ts", "workspaceClientMethods", WORKSPACE_ROWS),
    ("method-table/git.ts", "gitClientMethods", GIT_ROWS),
    ("method-table/remote.ts", "remoteClientMethods", REMOTE_ROWS),
    ("method-table/desktop.ts", "desktopClientMethods", DESKTOP_ROWS),
];

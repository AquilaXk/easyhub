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

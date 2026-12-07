//! The `easyhubd` subcommands whose flow is a library of its own: the headless exec and the helper processes a core starts, both of
//! which the terminal program `easyhub` hands to the `easyhubd` beside it.

pub mod exec;
pub mod helpers;
pub mod session_ctl;

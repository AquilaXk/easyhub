//! Flat params of domain methods (one struct per method, named `<Method>Params`).
//! Fields keep today's argument names; open values are `JsonValue` where
//! today's contract carries an open record. `threadId` on carried-over session
//! actions is today's `sessionId` addressing (absent = the control session).
//!
//! The arguments of the source-control calls a paired phone makes (`git/*`, `github/*`) decode as any JSON value, a
//! missing one included (`Option<JsonValue>`): Node's host checked each one itself, in its call's order and with its own
//! text (an explicit `null` and a missing argument apart, a number taken through `Number(...)`), so a typed decode here
//! would refuse first, with other text. The owner (easyhub-scm `input.rs`) checks the raw request. The schema and the
//! generated TypeScript of each such field (`schemars(with)`, `ts(as)`) stay the valid shape a correct caller sends.

#![allow(clippy::derive_partial_eq_without_eq)]

pub mod account;
pub mod agent;
pub mod config;
pub mod extensions;
pub mod git;
pub mod media;
pub mod remote;
pub mod runtime;
pub mod thread;
pub mod workspace;

pub use account::*;
pub use agent::*;
pub use config::*;
pub use extensions::*;
pub use git::*;
pub use media::*;
pub use remote::*;
pub use runtime::*;
pub use thread::*;
pub use workspace::*;

//! The SQLite connection the store lends: the one type other crates name, so the workspace
//! lint (`clippy.toml` bans `rusqlite::Connection` outside this crate's sanctioned sqlite
//! module) never fires in a caller. Every method of `rusqlite::Connection` is reached through
//! `Deref`; the constructors and `close` are forwarded here because they cannot be.

use std::ops::Deref;
use std::ops::DerefMut;
use std::path::Path;

/// A SQLite connection opened through `easyhub-store::sqlite`.
pub struct Connection(rusqlite::Connection);

impl Connection {
    pub fn open<P: AsRef<Path>>(path: P) -> rusqlite::Result<Self> {
        rusqlite::Connection::open(path).map(Self)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        rusqlite::Connection::open_in_memory().map(Self)
    }

    pub fn open_with_flags<P: AsRef<Path>>(path: P, flags: rusqlite::OpenFlags) -> rusqlite::Result<Self> {
        rusqlite::Connection::open_with_flags(path, flags).map(Self)
    }

    pub fn close(self) -> rusqlite::Result<()> {
        self.0.close().map_err(|(_, error)| error)
    }
}

impl Deref for Connection {
    type Target = rusqlite::Connection;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Connection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// A connection a ledger helper can run on: one opened through [`Connection`], or the
/// transaction borrowed from it (`rusqlite::Transaction` derefs to the same connection).
pub trait ConnectionRef: Deref<Target = rusqlite::Connection> {}

impl<T: Deref<Target = rusqlite::Connection> + ?Sized> ConnectionRef for T {}

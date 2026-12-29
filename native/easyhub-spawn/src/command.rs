//! Synchronous helper processes.
//!
//! The process manager ([`crate::LocalProcessManager`]) owns every user-visible child through a lane token. The bounded
//! helpers outside that service — version probes, registry and process-table queries, `mklink`, the login shell, the
//! hand-off to `easyhubd` — start on the caller's own thread and wait for their child there. They name this wrapper so
//! the workspace clippy ban on `std::process::Command` has one sanctioned home; it mirrors the builder and wait calls
//! of std's command without moving any wait onto a runtime worker.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Child;
use std::process::ExitStatus;
use std::process::Output;
use std::process::Stdio;

/// A helper child started and waited on by the caller.
pub struct Command {
    inner: std::process::Command,
}

impl Command {
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self { inner: std::process::Command::new(program) }
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.inner.arg(arg);
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.inner.args(args);
        self
    }

    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.inner.env(key, value);
        self
    }

    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.inner.envs(vars);
        self
    }

    pub fn env_remove(&mut self, key: impl AsRef<OsStr>) -> &mut Self {
        self.inner.env_remove(key);
        self
    }

    pub fn env_clear(&mut self) -> &mut Self {
        self.inner.env_clear();
        self
    }

    pub fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.inner.current_dir(dir);
        self
    }

    pub fn stdin(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.inner.stdin(cfg);
        self
    }

    pub fn stdout(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.inner.stdout(cfg);
        self
    }

    pub fn stderr(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.inner.stderr(cfg);
        self
    }

    pub fn spawn(&mut self) -> std::io::Result<Child> {
        #[cfg(unix)]
        let _spawn_guard = crate::unix_fd::cloexec_guard();
        self.inner.spawn()
    }

    pub fn output(&mut self) -> std::io::Result<Output> {
        #[cfg(unix)]
        let _spawn_guard = crate::unix_fd::cloexec_guard();
        self.inner.output()
    }

    pub fn status(&mut self) -> std::io::Result<ExitStatus> {
        #[cfg(unix)]
        let _spawn_guard = crate::unix_fd::cloexec_guard();
        self.inner.status()
    }

    /// Replaces this process with the child on Unix; returns only when the start fails.
    #[cfg(unix)]
    pub fn exec(&mut self) -> std::io::Error {
        use std::os::unix::process::CommandExt;
        self.inner.exec()
    }

    /// Adds a hook run in the child after `fork` and before `exec`.
    ///
    /// # Safety
    ///
    /// The closure runs between `fork` and `exec` in the child: only async-signal-safe operations may be used.
    #[cfg(unix)]
    pub unsafe fn pre_exec<F>(&mut self, f: F) -> &mut Self
    where
        F: FnMut() -> std::io::Result<()> + Send + Sync + 'static,
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the caller upholds the same contract as `std::os::unix::process::CommandExt::pre_exec`.
        unsafe {
            self.inner.pre_exec(f);
        }
        self
    }

    /// Puts the child in its own process group on Unix.
    #[cfg(unix)]
    pub fn process_group(&mut self, pgroup: i32) -> &mut Self {
        use std::os::unix::process::CommandExt;
        self.inner.process_group(pgroup);
        self
    }

    /// Sets the Windows process creation flags.
    #[cfg(windows)]
    pub fn creation_flags(&mut self, flags: u32) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.inner.creation_flags(flags);
        self
    }
}

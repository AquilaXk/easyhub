//! Pseudo-terminals (ConPTY on Windows, `openpty` elsewhere) and the root-process handle both
//! spawn paths share.

use std::ffi::OsString;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
#[cfg(unix)]
use std::process::Child;

use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::PtySize;

use crate::contain::Containment;
use crate::contain::exit_status;
use crate::launch::Launch;

/// Whether a spawned PTY child is tied to the current process's warden/job or detached from it
/// (for use inside an independent detached terminal worker).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PtyOwnership {
    Tied,
    Detached,
}

/// The process a handle stands for: the root of its tree, or a remote detached terminal worker's PTY root.
pub(crate) enum Root {
    #[cfg(unix)]
    Child(Child),
    #[cfg(windows)]
    Win(std::sync::Arc<crate::winspawn::WinProcess>),
    Detached(crate::pty_worker::DetachedRoot),
}

impl Root {
    pub(crate) fn pid(&self) -> u32 {
        match self {
            #[cfg(unix)]
            Root::Child(child) => child.id(),
            #[cfg(windows)]
            Root::Win(process) => process.id(),
            Root::Detached(detached) => detached.pid(),
        }
    }

    #[cfg(unix)]
    pub(crate) fn is_detached(&self) -> bool {
        matches!(self, Root::Detached(_))
    }

    pub(crate) fn wait(&mut self) -> io::Result<ExitStatus> {
        match self {
            #[cfg(unix)]
            Root::Child(child) => child.wait().map(exit_status),
            #[cfg(windows)]
            Root::Win(process) => process.wait().map(exit_status),
            Root::Detached(detached) => detached.wait(),
        }
    }

    #[cfg(windows)]
    pub(crate) fn win_process(&self) -> Option<std::sync::Arc<crate::winspawn::WinProcess>> {
        match self {
            Root::Win(process) => Some(process.clone()),
            Root::Detached(_) => None,
        }
    }

    /// Caller holds the lifecycle lock and still owns the unreaped PID.
    #[cfg(unix)]
    pub(crate) fn is_running_unreaped(pid: u32) -> bool {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        // SAFETY: `siginfo_t` is a C POD struct valid when zeroed; `waitid(WEXITED | WNOHANG | WNOWAIT)` inspects the caller-owned unreaped `pid` without reaping it.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let queried = libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) == 0;
            #[cfg(target_os = "linux")]
            let observed = info.si_pid();
            #[cfg(target_os = "macos")]
            let observed = info.si_pid;
            queried && observed == 0
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = pid;
            false
        }
    }

    #[cfg(unix)]
    pub(crate) fn wait_without_reaping(&self) -> bool {
        if matches!(self, Root::Detached(_)) {
            return false;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        loop {
            // SAFETY: `siginfo_t` is a C POD struct where all-zero bits are valid.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: `self.pid()` is our unreaped child process and `&mut info` is a valid aligned `siginfo_t` out-pointer.
            if unsafe { libc::waitid(libc::P_PID, self.pid() as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) } == 0 {
                return true;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return false;
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        false
    }
}

pub(crate) enum Pty {
    #[cfg(windows)]
    Direct(windows::DirectPty),
    #[cfg(unix)]
    Direct(unix::DirectPty),
    Detached(crate::pty_worker::DetachedPty),
}

impl Pty {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        match self {
            Self::Direct(pty) => pty.resize(size),
            Self::Detached(detached) => detached.resize(size),
        }
    }

    pub(crate) fn close(&self) {
        match self {
            Self::Direct(pty) => pty.close(),
            Self::Detached(detached) => detached.detach(),
        }
    }

    pub(crate) fn kill_detached(&self) -> bool {
        match self {
            Self::Direct(_) => false,
            Self::Detached(detached) => {
                detached.kill();
                true
            }
        }
    }

    pub(crate) fn detach_detached(&self) -> bool {
        match self {
            Self::Direct(_) => false,
            Self::Detached(detached) => {
                detached.detach();
                true
            }
        }
    }

    pub(crate) fn foreground_pgid(&self) -> io::Result<Option<u32>> {
        match self {
            Self::Direct(pty) => pty.foreground_pgid(),
            Self::Detached(detached) => detached.foreground_pgid(),
        }
    }

    pub(crate) fn detached_cursor(&self) -> Option<(crate::pty_worker::ReplayCursor, u64)> {
        match self {
            Self::Direct(_) => None,
            Self::Detached(detached) => Some((detached.replay_cursor(), detached.received_offset())),
        }
    }
}

pub(crate) struct PtyParts {
    pub root: Root,
    pub pty: Pty,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
}

pub(crate) struct PtySpawn<'a> {
    pub launch: &'a Launch,
    pub cwd: &'a Path,
    pub env: &'a [(OsString, OsString)],
    pub size: PtySize,
    pub containment: &'a Containment,
    pub sandbox: &'a crate::sandbox::PreparedSandbox,
    pub abandoned: &'a (dyn Fn() -> bool + Sync),
    pub ownership: PtyOwnership,
}

pub(crate) fn spawn(
    launch: &Launch,
    cwd: &Path,
    env: &[(OsString, OsString)],
    size: PtySize,
    containment: &Containment,
    sandbox: &crate::sandbox::PreparedSandbox,
    abandoned: &(dyn Fn() -> bool + Sync),
) -> io::Result<PtyParts> {
    spawn_with_ownership(PtySpawn { launch, cwd, env, size, containment, sandbox, abandoned, ownership: PtyOwnership::Tied })
}

#[cfg(unix)]
pub(crate) use unix::spawn_with_ownership;
#[cfg(windows)]
pub(crate) use windows::spawn_with_ownership;

#[cfg(windows)]
mod windows {
    use std::fs::File;
    use std::os::windows::io::FromRawHandle;
    use std::os::windows::io::RawHandle;
    use std::sync::Mutex;
    use std::sync::MutexGuard;

    use super::*;
    use crate::winspawn;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::COORD;
    use windows_sys::Win32::System::Console::ClosePseudoConsole;
    use windows_sys::Win32::System::Console::CreatePseudoConsole;
    use windows_sys::Win32::System::Console::HPCON;
    use windows_sys::Win32::System::Console::ResizePseudoConsole;
    use windows_sys::Win32::System::Pipes::CreatePipe;

    /// The pseudo-console. Closing it ends the output stream once the host has flushed.
    pub(crate) struct DirectPty {
        console: Mutex<Option<HPCON>>,
    }

    // SAFETY: `HPCON` is an opaque Win32 pseudo-console handle guarded by `Mutex`.
    unsafe impl Send for DirectPty {}
    // SAFETY: Every operation on `HPCON` acquires `self.console` mutex.
    unsafe impl Sync for DirectPty {}

    impl DirectPty {
        fn console(&self) -> MutexGuard<'_, Option<HPCON>> {
            self.console.lock().unwrap_or_else(|e| e.into_inner())
        }

        pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
            match *self.console() {
                Some(console) => {
                    // SAFETY: `console` is a live `HPCON` protected by `self.console` mutex until `close()` takes it.
                    let hr = unsafe { ResizePseudoConsole(console, coord(size)) };
                    if hr < 0 {
                        return Err(io::Error::from_raw_os_error(hr & 0xffff));
                    }
                    Ok(())
                }
                None => Ok(()),
            }
        }

        /// Called once the root has exited.
        pub(crate) fn close(&self) {
            // The handle leaves the mutex before the close: `ClosePseudoConsole` can wait for its
            // output to be read, and a `resize` must not wait behind it.
            let console = self.console().take();
            if let Some(console) = console {
                // SAFETY: `console` was exclusively taken from `self.console` and is closed once here.
                unsafe { ClosePseudoConsole(console) };
            }
        }

        pub(crate) fn foreground_pgid(&self) -> io::Result<Option<u32>> {
            Ok(None)
        }
    }

    impl Drop for DirectPty {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn coord(size: PtySize) -> COORD {
        COORD { X: size.cols as i16, Y: size.rows as i16 }
    }

    fn pipe() -> io::Result<(HANDLE, HANDLE)> {
        let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // node-pty's pipes hold 128 KiB each way (`conpty.cc` `createDataServerPipe`); the default is one page.
        // SAFETY: `&mut read` and `&mut write` are valid aligned `HANDLE` out-pointers and null security attributes use defaults.
        if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 128 * 1024) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((read, write))
    }

    pub(crate) fn spawn_with_ownership(spec: super::PtySpawn<'_>) -> io::Result<PtyParts> {
        let super::PtySpawn { launch, cwd, env, size, containment, sandbox, abandoned, ownership } = spec;
        let _ = ownership;
        // SAFETY: Each Win32 pipe and ConPTY handle created here is either closed on error or transferred into an RAII owner (`DirectPty`, `File`).
        unsafe {
            let (in_read, in_write) = pipe()?;
            let (out_read, out_write) = match pipe() {
                Ok(pair) => pair,
                Err(error) => {
                    CloseHandle(in_read);
                    CloseHandle(in_write);
                    return Err(error);
                }
            };
            let mut console: HPCON = 0 as HPCON;
            let hr = CreatePseudoConsole(coord(size), in_read, out_write, 0, &mut console);
            // The console host holds its own duplicates of these two ends.
            CloseHandle(in_read);
            CloseHandle(out_write);
            if hr < 0 {
                CloseHandle(in_write);
                CloseHandle(out_read);
                return Err(io::Error::from_raw_os_error(hr & 0xffff));
            }
            let pty = Pty::Direct(DirectPty { console: Mutex::new(Some(console)) });
            let reader = File::from_raw_handle(out_read as RawHandle);
            let writer = File::from_raw_handle(in_write as RawHandle);

            #[cfg(feature = "core-test")]
            let observe = crate::testing::spawn_window;
            #[cfg(not(feature = "core-test"))]
            let observe = |_: winspawn::Stage| {};
            let process = winspawn::spawn_observed_until(
                containment.job(),
                winspawn::Join::BeforeRun,
                &winspawn::Spawn {
                    program: launch.program(),
                    args: launch.raw_tail.is_none().then_some(launch.args.as_slice()),
                    command_line: &launch.command_line(),
                    cwd: Some(cwd),
                    env: Some(env),
                    stdio: winspawn::Stdio::Console(console),
                    security_capabilities: sandbox.windows_security_capabilities(),
                },
                observe,
                abandoned,
            )?;
            Ok(PtyParts { root: Root::Win(std::sync::Arc::new(process)), pty, reader: Box::new(reader), writer: Box::new(writer) })
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::os::fd::FromRawFd;
    use std::os::fd::OwnedFd;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    use super::*;

    /// The master side of a pseudo-terminal.
    pub(crate) struct DirectPty {
        master: OwnedFd,
    }

    impl DirectPty {
        pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
            let ws = winsize(size);
            // SAFETY: `self.master` is a live PTY master FD and `&ws` points to an initialized `libc::winsize` for `TIOCSWINSZ`.
            if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// The kernel ends the stream when the session leader exits.
        pub(crate) fn close(&self) {}

        /// Queries the foreground process group ID attached to this PTY master (`tcgetpgrp`).
        pub(crate) fn foreground_pgid(&self) -> io::Result<Option<u32>> {
            // SAFETY: `self.master` is a live PTY master FD; `tcgetpgrp` takes no pointer arguments.
            let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
            if pgid < 0 {
                let err = io::Error::last_os_error();
                if matches!(err.raw_os_error(), Some(libc::ENOTTY | libc::EBADF | libc::EINVAL)) {
                    return Ok(None);
                }
                return Err(err);
            }
            Ok(u32::try_from(pgid).ok().filter(|&id| id > 0))
        }
    }

    fn winsize(size: PtySize) -> libc::winsize {
        libc::winsize { ws_row: size.rows, ws_col: size.cols, ws_xpixel: 0, ws_ypixel: 0 }
    }

    pub(crate) fn spawn_with_ownership(spec: super::PtySpawn<'_>) -> io::Result<PtyParts> {
        let super::PtySpawn { launch, cwd, env, size, containment, sandbox, abandoned, ownership } = spec;
        let _ = abandoned;
        #[cfg(target_os = "linux")]
        let linux_sandbox = sandbox.clone_linux_exec()?;
        #[cfg(not(target_os = "linux"))]
        sandbox.ensure_unconfined_on_non_linux()?;

        let (master, slave) = {
            let _fd_guard = crate::unix_fd::fd_create_guard();
            let (mut master, mut slave) = (-1, -1);
            // Apple's openpty takes `*mut` for termios and winsize, Linux's `*const`; `*mut` coerces to both.
            let mut ws = winsize(size);
            // SAFETY: `&mut master`, `&mut slave`, and `&mut ws` are valid aligned pointers; optional name and termios pointers are null.
            if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut ws) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `openpty` succeeded and returned newly opened master and slave FDs exclusively owned here.
            let master = unsafe { OwnedFd::from_raw_fd(master) };
            // SAFETY: `openpty` succeeded and returned a newly opened slave FD exclusively owned here.
            let slave = unsafe { OwnedFd::from_raw_fd(slave) };
            crate::unix_fd::set_cloexec(master.as_raw_fd())?;
            crate::unix_fd::set_cloexec(slave.as_raw_fd())?;
            (master, slave)
        };
        let mut cmd = launch.command(cwd, env);
        cmd.stdin(Stdio::from(slave.try_clone()?));
        cmd.stdout(Stdio::from(slave.try_clone()?));
        cmd.stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe calls between fork and exec (CLOEXEC hygiene, session setup, TIOCSCTTY, and Linux Landlock/seccomp syscalls).
        unsafe {
            cmd.pre_exec(move || {
                crate::unix_fd::mark_non_stdio_cloexec_in_child();
                match ownership {
                    PtyOwnership::Tied => {
                        // A session of its own, which the warden ends with the core.
                        crate::warden::enter_session()?;
                    }
                    PtyOwnership::Detached => {
                        // A standalone session outside the parent daemon's warden.
                        if libc::setsid() < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                if let Some(sb) = &linux_sandbox {
                    sb.apply_in_child()?;
                }
                Ok(())
            });
        }
        let child = {
            let _spawn_guard = crate::unix_fd::cloexec_guard();
            cmd.spawn()?
        };
        // The slave ends held by `cmd` close here, so the master sees the end of the session.
        drop(cmd);
        containment.adopt(child.id());
        let reader = File::from(master.try_clone()?);
        let writer = File::from(master.try_clone()?);
        Ok(PtyParts { root: Root::Child(child), pty: Pty::Direct(DirectPty { master }), reader: Box::new(reader), writer: Box::new(writer) })
    }
}

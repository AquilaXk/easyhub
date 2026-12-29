//! Close-on-exec file descriptor hygiene for Unix/macOS child process spawning.
//!
//! macOS lacks atomic `pipe2(O_CLOEXEC)` and `openpty(O_CLOEXEC)`, so a concurrent `spawn()` on
//! another thread can inherit a newly created pipe or PTY write-end before `fcntl(FD_CLOEXEC)`
//! runs. Holding `fd_create_guard()` (write lock) around FD creation + `set_cloexec` and
//! `cloexec_guard()` (read lock) around `Command::spawn` eliminates that race without serializing
//! concurrent spawns. In addition, `mark_non_stdio_cloexec_in_child` marks any stray non-stdio FD
//! (`>= 3`) as `FD_CLOEXEC` inside `pre_exec` (preserving Rust's internal exec-error pipe and the
//! warden pipe until `exec` succeeds).

use std::io;
use std::os::fd::RawFd;
use std::sync::RwLock;
use std::sync::RwLockReadGuard;
use std::sync::RwLockWriteGuard;

// WHY: bounds pre_exec FD scanning when macOS reports a huge/unlimited RLIMIT_NOFILE soft limit.
const MAX_SCAN_FD: libc::c_int = 8_192;

static SPAWN_FD_LOCK: RwLock<()> = RwLock::new(());

/// Read-lock held across `Command::spawn()` so concurrent spawns run in parallel while never
/// racing an in-progress non-atomic FD creation + `FD_CLOEXEC` sequence on another thread.
pub(crate) fn cloexec_guard() -> RwLockReadGuard<'static, ()> {
    SPAWN_FD_LOCK.read().unwrap_or_else(|e| e.into_inner())
}

/// Write-lock held across non-atomic FD creation (`pipe`, `openpty`) + [`set_cloexec`] so no
/// concurrent `spawn()` can fork while the new FD lacks `FD_CLOEXEC`.
pub(crate) fn fd_create_guard() -> RwLockWriteGuard<'static, ()> {
    SPAWN_FD_LOCK.write().unwrap_or_else(|e| e.into_inner())
}

/// Sets `FD_CLOEXEC` on `fd` while preserving any other descriptor flags.
pub(crate) fn set_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: `fd` is a valid open descriptor owned by the caller; `F_GETFD`/`F_SETFD` take scalar ints only.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if (flags & libc::FD_CLOEXEC) == 0 && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Marks every open non-stdio descriptor (`>= 3`, up to [`MAX_SCAN_FD`]) with `FD_CLOEXEC` in a
/// forked child before `exec`.
///
/// # Safety
/// Must only be called in a forked child right before `exec` (e.g. `CommandExt::pre_exec`). All
/// syscalls invoked (`getrlimit`, `fcntl`) are async-signal-safe per POSIX and allocate nothing.
/// Unlike `close()`, setting `FD_CLOEXEC` leaves Rust's internal exec-error pipe and the warden
/// tie pipe usable until `exec` replaces the image.
pub(crate) unsafe fn mark_non_stdio_cloexec_in_child() {
    let mut upper = MAX_SCAN_FD;
    let mut rl = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `&mut rl` is a valid writable `libc::rlimit` struct; `getrlimit` is async-signal-safe.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) } == 0 && rl.rlim_cur != libc::RLIM_INFINITY {
        let cur = rl.rlim_cur.min(MAX_SCAN_FD as libc::rlim_t) as libc::c_int;
        if cur > 3 {
            upper = cur;
        }
    }
    for fd in 3..upper {
        // SAFETY: `fcntl(F_GETFD)` / `fcntl(F_SETFD)` on an integer descriptor are async-signal-safe;
        // closed descriptors simply return `-1` with `EBADF` and are skipped.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 && (flags & libc::FD_CLOEXEC) == 0 {
                let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::fd::FromRawFd;
    use std::os::fd::OwnedFd;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A raw pipe created without `FD_CLOEXEC` (simulating a concurrent non-atomic pipe/library FD)
    /// must not be inherited by a detached child process: closing the parent's write-end must yield
    /// immediate EOF on the read-end while the child keeps running.
    #[test]
    fn detached_spawn_does_not_inherit_non_cloexec_pipe_write_end() {
        let mut raw = [0 as libc::c_int; 2];
        // SAFETY: `raw` has space for two descriptor ints written by `pipe`.
        assert_eq!(unsafe { libc::pipe(raw.as_mut_ptr()) }, 0);
        // SAFETY: `raw[0]` and `raw[1]` are freshly created descriptors owned exclusively here.
        let (read_fd, write_fd) = unsafe { (OwnedFd::from_raw_fd(raw[0]), OwnedFd::from_raw_fd(raw[1])) };
        // Confirm `write_fd` starts WITHOUT `FD_CLOEXEC`.
        // SAFETY: `write_fd` is open.
        let flags = unsafe { libc::fcntl(write_fd.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0 && (flags & libc::FD_CLOEXEC) == 0);

        let pid = crate::detached::spawn_detached("sh", &["-c".into(), "sleep 5".into()]).expect("spawn detached child");
        // Drop parent's write-end; if the child inherited it, reading blocks for 5s.
        drop(write_fd);

        let mut reader = std::fs::File::from(read_fd);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            let _ = tx.send(reader.read(&mut buf));
        });
        let read = rx.recv_timeout(Duration::from_secs(2));
        // Clean up the detached sleeper either way.
        // SAFETY: `pid` is the sleeper spawned above.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        assert_eq!(read.expect("read must reach EOF immediately without hanging on child FD leak").unwrap(), 0);
    }
}

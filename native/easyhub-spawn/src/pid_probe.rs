//! Zombie-safe, PID-reuse-safe process liveness and start-time probes.
//!
//! Checking whether a prior core or helper PID is still running via `kill(pid, 0)` alone has two
//! classic Unix bugs:
//! 1. An unreaped zombie (`Z`/`SZOMB`) still exists in the process table, so `kill(pid, 0)` returns
//!    `0` even though the process has already exited.
//! 2. After a process exits and is reaped, the OS can recycle its numeric PID for an unrelated new
//!    process. Comparing the process start-time prevents PID-reuse confusion.

use std::io;

/// Authoritative liveness result for a probed PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PidState {
    /// A live (non-zombie) process with a matching start-time (or any live process when no
    /// expected start-time was supplied).
    Running { start_time: u64 },
    /// Absent, unreaped zombie/dead, or PID was recycled by a process with a different start-time.
    NotRunning,
    /// The OS refused inspection (e.g. `PermissionDenied` under restricted `/proc`); callers must
    /// not misclassify this as absent.
    Unknown,
}

/// Parses Linux `/proc/<pid>/stat` bytes into `Some(start_time_ticks)` for a live (non-zombie,
/// non-dead) process, or `Ok(None)` for a zombie/dead process (`Z`, `X`, `x`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_linux_proc_stat(stat: &[u8]) -> io::Result<Option<u64>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid /proc/<pid>/stat record");
    // The comm field in parentheses may contain spaces, parentheses, or non-UTF-8 bytes.
    // All subsequent fields begin after the final ')'.
    let close = stat.iter().rposition(|&b| b == b')').ok_or_else(invalid)?;
    let rest = stat.get(close + 2..).and_then(|slice| std::str::from_utf8(slice).ok()).ok_or_else(invalid)?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next().ok_or_else(invalid)?;
    if matches!(state, "Z" | "X" | "x") {
        return Ok(None);
    }
    // Field 3 is `state` (already consumed); field 22 (`starttime`) is 19 items later (nth(18)).
    let start_ticks = fields.nth(18).ok_or_else(invalid)?.parse::<u64>().map_err(|_| invalid())?;
    Ok(Some(start_ticks))
}

/// Returns the platform start-time token of `pid` if it is a live, non-zombie process.
///
/// - Linux: `/proc/<pid>/stat` field 22 (`starttime` in clock ticks since boot), ignoring `Z`/`X`/`x`.
/// - macOS: `sysctl(CTL_KERN, KERN_PROC, KERN_PROC_PID, pid)` start time in microseconds since epoch,
///   ignoring `SZOMB` (`p_stat == 5`).
/// - Windows: `GetProcessTimes` creation `FILETIME` (100ns ticks since 1601 UTC), ignoring signaled
///   exited process handles.
pub fn process_start_time(pid: u32) -> io::Result<Option<u64>> {
    if pid == 0 {
        return Ok(None);
    }
    sys::process_start_time(pid)
}

/// Probes `pid` with optional `expected_start_time` verification.
///
/// Unreaped zombies and processes whose start-time differs from `expected_start_time` report
/// [`PidState::NotRunning`].
pub fn probe_pid(pid: u32, expected_start_time: Option<u64>) -> PidState {
    if pid == 0 {
        return PidState::NotRunning;
    }
    match sys::process_start_time(pid) {
        Ok(Some(actual)) => match expected_start_time {
            Some(expected) if expected != actual => PidState::NotRunning,
            _ => PidState::Running { start_time: actual },
        },
        Ok(None) => PidState::NotRunning,
        Err(_) => PidState::Unknown,
    }
}

/// Returns `true` only when `pid` is live (not an unreaped zombie) and, if `expected_start_time`
/// is supplied, matches that start-time.
pub fn is_pid_running(pid: u32, expected_start_time: Option<u64>) -> bool {
    matches!(probe_pid(pid, expected_start_time), PidState::Running { .. })
}

#[cfg(target_os = "linux")]
mod sys {
    use std::io;

    pub(super) fn process_start_time(pid: u32) -> io::Result<Option<u64>> {
        let path = format!("/proc/{pid}/stat");
        let stat = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH) => return Ok(None),
            Err(err) => return Err(err),
        };
        super::parse_linux_proc_stat(&stat)
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use std::io;

    // WHY: XNU `sys/proc.h` defines `SZOMB = 5` for unreaped zombie processes.
    const SZOMB: u32 = 5;

    pub(super) fn process_start_time(pid: u32) -> io::Result<Option<u64>> {
        let Ok(raw_pid) = libc::c_int::try_from(pid) else {
            return Ok(None);
        };
        // SAFETY: `libc::proc_bsdinfo` is a plain C POD struct valid when zero-initialized.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `&mut info` has `size` writable bytes matching `PROC_PIDTBSDINFO`.
        let got = unsafe { libc::proc_pidinfo(raw_pid, libc::PROC_PIDTBSDINFO, 0, std::ptr::from_mut(&mut info).cast(), size) };
        if got <= 0 {
            let err = io::Error::last_os_error();
            return match err.raw_os_error() {
                Some(libc::ESRCH) => Ok(None),
                Some(libc::EPERM) => check_short_zombie(raw_pid, err),
                _ => Err(err),
            };
        }
        if got != size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "short proc_bsdinfo"));
        }
        if info.pbi_status == SZOMB {
            return Ok(None);
        }
        let start_us = info.pbi_start_tvsec.saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec);
        if start_us == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "zero process start time"));
        }
        Ok(Some(start_us))
    }

    fn check_short_zombie(raw_pid: libc::c_int, orig_err: io::Error) -> io::Result<Option<u64>> {
        // SAFETY: `libc::proc_bsdshortinfo` is a plain C POD struct valid when zero-initialized.
        let mut short: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
        // SAFETY: `&mut short` has `size` writable bytes matching `PROC_PIDT_SHORTBSDINFO`.
        let got = unsafe { libc::proc_pidinfo(raw_pid, libc::PROC_PIDT_SHORTBSDINFO, 0, std::ptr::from_mut(&mut short).cast(), size) };
        if got == size && short.pbsi_status == SZOMB {
            return Ok(None);
        }
        Err(orig_err)
    }
}

#[cfg(windows)]
mod sys {
    use std::io;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::GetProcessTimes;
    use windows_sys::Win32::System::Threading::OpenProcess;
    use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
    use windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    pub(super) fn process_start_time(pid: u32) -> io::Result<Option<u64>> {
        // SAFETY: `OpenProcess` takes scalar flags and PID and returns null on failure.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            let err = io::Error::last_os_error();
            return if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) { Ok(None) } else { Err(err) };
        }
        // SAFETY: `handle` is open with `PROCESS_SYNCHRONIZE`; zero timeout polls exit state without blocking.
        let wait = unsafe { WaitForSingleObject(handle, 0) };
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: `handle` is open with `PROCESS_QUERY_LIMITED_INFORMATION` and all four out-pointers are valid.
        let got_times = unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
        // SAFETY: `handle` was opened above and is closed once here.
        unsafe { CloseHandle(handle) };
        if wait == WAIT_OBJECT_0 {
            return Ok(None);
        }
        if wait != WAIT_TIMEOUT || got_times == 0 {
            return Err(io::Error::last_os_error());
        }
        let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        if ticks == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "zero creation time"));
        }
        Ok(Some(ticks))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod sys {
    use std::io;

    pub(super) fn process_start_time(_pid: u32) -> io::Result<Option<u64>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "process start-time query unsupported on this platform"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_proc_stat_parser_ignores_zombies_and_extracts_start_time() {
        let running = b"1234 (easyhub (core) d) S 1 1234 1234 0 -1 4194304 10 0 0 0 5 2 0 0 20 0 4 0 987654321 1000 50";
        assert_eq!(parse_linux_proc_stat(running).unwrap(), Some(987_654_321));

        let zombie = b"1234 (easyhubd) Z 1 1234 1234 0 -1 4194304 10 0 0 0 5 2 0 0 20 0 1 0 987654321 0 0";
        assert_eq!(parse_linux_proc_stat(zombie).unwrap(), None);

        let dead = b"1234 (easyhubd) X 1 1234 1234 0 -1 4194304 10 0 0 0 5 2 0 0 20 0 1 0 987654321 0 0";
        assert_eq!(parse_linux_proc_stat(dead).unwrap(), None);

        assert!(parse_linux_proc_stat(b"1234 truncated").is_err());
    }

    #[test]
    fn self_pid_matches_own_start_time_and_rejects_mismatched_start_time() {
        let pid = std::process::id();
        let start = process_start_time(pid).unwrap().expect("current process has a start time");
        assert!(start > 0);
        assert_eq!(probe_pid(pid, None), PidState::Running { start_time: start });
        assert_eq!(probe_pid(pid, Some(start)), PidState::Running { start_time: start });
        assert!(is_pid_running(pid, Some(start)));

        // Different start-time indicates PID reuse by a newer process.
        assert_eq!(probe_pid(pid, Some(start.wrapping_add(1))), PidState::NotRunning);
        assert!(!is_pid_running(pid, Some(start.wrapping_add(1))));
        assert_eq!(probe_pid(0, None), PidState::NotRunning);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unreaped_zombie_child_is_reported_not_running() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn short-lived child");
        let pid = child.id();

        // Wait without reaping until the child exits and sits as an unreaped zombie.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if !is_pid_running(pid, None) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Prove the zombie still exists in the kernel table (`kill(pid, 0) == 0`), yet `pid_probe`
        // ignores it and reports `NotRunning`.
        // SAFETY: `libc::kill(pid, 0)` probes process table entry existence with scalar arguments only.
        let raw_kill_sees_zombie = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
        let state = probe_pid(pid, None);
        let start = process_start_time(pid).unwrap();
        let _ = child.wait();

        assert!(raw_kill_sees_zombie, "child must still be unreaped in the process table while verifying zombie handling");
        assert_eq!(state, PidState::NotRunning, "unreaped zombie must not be treated as a running process");
        assert_eq!(start, None);
    }
}

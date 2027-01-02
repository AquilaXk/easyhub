//! Zombie-safe, PID-reuse-safe process inspection on Unix (Linux and macOS).
//!
//! `libc::kill(pid, 0)` returns 0 for unreaped zombies and cannot distinguish a recycled PID from
//! the original process. Reading `/proc/<pid>/stat` on Linux and `sysctl(KERN_PROC_PID)` on macOS
//! ignores zombies (`Z`/`X`/`SZOMB`) and extracts a monotonic process start-time token.

use serde_json::{Value, json};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unknown,
    Running,
    Ended,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Unknown => "unknown",
            State::Running => "running",
            State::Ended => "ended",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Absent,
    Unreadable,
    Running { start_ticks: i64 },
}

/// Parses Linux `/proc/<pid>/stat`, ignoring zombies (`Z`, `X`, `x`) and returning field 22
/// (`starttime` in clock ticks since boot).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_linux_stat_start_ticks(stat: &[u8]) -> io::Result<Option<i64>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid /proc/<pid>/stat");
    let close = stat.iter().rposition(|&b| b == b')').ok_or_else(invalid)?;
    let rest = stat.get(close + 2..).and_then(|slice| std::str::from_utf8(slice).ok()).ok_or_else(invalid)?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next().ok_or_else(invalid)?;
    if matches!(state, "Z" | "X" | "x") {
        return Ok(None);
    }
    let start_ticks = fields.nth(18).ok_or_else(invalid)?.parse::<i64>().map_err(|_| invalid())?;
    Ok((start_ticks > 0).then_some(start_ticks))
}

#[cfg(target_os = "linux")]
fn probe(pid: u32) -> Probe {
    let path = format!("/proc/{pid}/stat");
    let stat = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH) => return Probe::Absent,
        Err(_) => return Probe::Unreadable,
    };
    match parse_linux_stat_start_ticks(&stat) {
        Ok(Some(start_ticks)) => Probe::Running { start_ticks },
        Ok(None) => Probe::Absent,
        Err(_) => Probe::Unreadable,
    }
}

#[cfg(target_os = "macos")]
fn probe(pid: u32) -> Probe {
    // WHY: XNU `sys/proc.h` defines `SZOMB = 5` for unreaped zombie processes.
    const SZOMB: u32 = 5;
    let Ok(raw_pid) = libc::c_int::try_from(pid) else {
        return Probe::Absent;
    };
    // SAFETY: `libc::proc_bsdinfo` is a plain C POD struct valid when zero-initialized.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `&mut info` has `size` writable bytes matching `PROC_PIDTBSDINFO`.
    let got = unsafe { libc::proc_pidinfo(raw_pid, libc::PROC_PIDTBSDINFO, 0, std::ptr::from_mut(&mut info).cast(), size) };
    if got <= 0 {
        return match io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => Probe::Absent,
            Some(libc::EPERM) => check_short_zombie(raw_pid),
            _ => Probe::Unreadable,
        };
    }
    if got != size {
        return Probe::Unreadable;
    }
    if info.pbi_status == SZOMB {
        return Probe::Absent;
    }
    let start_ticks = (info.pbi_start_tvsec as i64).saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec as i64);
    if start_ticks <= 0 { Probe::Unreadable } else { Probe::Running { start_ticks } }
}

#[cfg(target_os = "macos")]
fn check_short_zombie(raw_pid: libc::c_int) -> Probe {
    const SZOMB: u32 = 5;
    // SAFETY: `libc::proc_bsdshortinfo` is a plain C POD struct valid when zero-initialized.
    let mut short: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
    // SAFETY: `&mut short` has `size` writable bytes matching `PROC_PIDT_SHORTBSDINFO`.
    let got = unsafe { libc::proc_pidinfo(raw_pid, libc::PROC_PIDT_SHORTBSDINFO, 0, std::ptr::from_mut(&mut short).cast(), size) };
    if got == size && short.pbsi_status == SZOMB {
        return Probe::Absent;
    }
    Probe::Unreadable
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe(_pid: u32) -> Probe {
    Probe::Unreadable
}

/// Returns the start-time ticks of live (non-zombie) process `pid`, `Ok(None)` when absent or
/// zombie, or `Err` when the platform cannot inspect it.
pub(crate) fn process_start_ticks(pid: u32) -> Result<Option<i64>, String> {
    if pid == 0 {
        return Ok(None);
    }
    match probe(pid) {
        Probe::Running { start_ticks } => Ok(Some(start_ticks)),
        Probe::Absent => Ok(None),
        Probe::Unreadable => Err(format!("could not query process identity for pid {pid}")),
    }
}

/// Returns `true` only when `pid` is a live (non-zombie) process and, if `expected_start_ticks` is
/// supplied, its start-time matches.
pub(crate) fn is_pid_running(pid: u32, expected_start_ticks: Option<i64>) -> bool {
    if pid == 0 {
        return false;
    }
    match probe(pid) {
        Probe::Running { start_ticks } => expected_start_ticks.is_none_or(|expected| expected == start_ticks),
        Probe::Absent => false,
        // Under restricted `/proc` (`hidepid`), `kill(pid, 0)` returning `EPERM` means an existing
        // process belonging to another user; only treat as running when no start-time was required.
        Probe::Unreadable => expected_start_ticks.is_none(),
    }
}

fn parse(pid: &str, created: &str) -> Option<(u32, i64)> {
    let pid = pid.trim().parse::<u32>().ok()?;
    let expected = if created.is_empty() { 0 } else { created.trim().parse::<i64>().ok()? };
    Some((pid, expected))
}

fn decide(probed: Probe, expected: i64) -> (State, i64) {
    match probed {
        Probe::Absent => (State::Ended, 0),
        Probe::Unreadable => (State::Unknown, 0),
        Probe::Running { start_ticks } if expected != 0 && start_ticks != expected => (State::Ended, start_ticks),
        Probe::Running { start_ticks } => (State::Running, start_ticks),
    }
}

/// Unix implementation of `Desktop::process_fate`: `{state: unknown | running | ended, created}`.
/// Ignores unreaped zombies and detects PID reuse via `created` start-time verification.
pub(crate) fn fate(pid: &str, created: &str) -> Value {
    let Some((pid, expected)) = parse(pid, created) else {
        return super::unknown_process_fate();
    };
    let (state, actual) = if pid == 0 { (State::Unknown, 0) } else { decide(probe(pid), expected) };
    let created = if actual == 0 { String::new() } else { actual.to_string() };
    json!({ "state": state.name(), "created": created })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_stat_parser_ignores_zombies_and_reads_start_ticks() {
        let live = b"4242 (easyhub (helper)) S 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 2 0 12345678 0 0";
        assert_eq!(parse_linux_stat_start_ticks(live).unwrap(), Some(12_345_678));

        let zombie = b"4242 (easyhub) Z 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 12345678 0 0";
        assert_eq!(parse_linux_stat_start_ticks(zombie).unwrap(), None);

        let dead = b"4242 (easyhub) X 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 12345678 0 0";
        assert_eq!(parse_linux_stat_start_ticks(dead).unwrap(), None);
    }

    #[test]
    fn decide_detects_pid_reuse_and_missing_processes() {
        assert_eq!(decide(Probe::Running { start_ticks: 500 }, 0), (State::Running, 500));
        assert_eq!(decide(Probe::Running { start_ticks: 500 }, 500), (State::Running, 500));
        assert_eq!(decide(Probe::Running { start_ticks: 501 }, 500), (State::Ended, 501));
        assert_eq!(decide(Probe::Absent, 500), (State::Ended, 0));
        assert_eq!(decide(Probe::Unreadable, 500), (State::Unknown, 0));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn self_process_fate_verifies_start_time_and_detects_reuse() {
        let pid = std::process::id();
        let ticks = process_start_ticks(pid).unwrap().expect("live process has start ticks");
        assert!(ticks > 0);
        let pid_str = pid.to_string();
        let ticks_str = ticks.to_string();
        assert_eq!(fate(&pid_str, ""), json!({ "state": "running", "created": ticks_str }));
        assert_eq!(fate(&pid_str, &ticks_str), json!({ "state": "running", "created": ticks_str }));
        assert_eq!(fate(&pid_str, "1"), json!({ "state": "ended", "created": ticks_str }));
        assert!(is_pid_running(pid, Some(ticks)));
        assert!(!is_pid_running(pid, Some(1)));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unreaped_zombie_is_treated_as_ended() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn child");
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline && is_pid_running(pid, None) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: `libc::kill(pid, 0)` probes process table entry existence with scalar arguments only.
        let kill_zero_sees_zombie = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
        let probed_fate = fate(&pid.to_string(), "");
        let ticks = process_start_ticks(pid).unwrap();
        let _ = child.wait();

        assert!(kill_zero_sees_zombie, "child must still be unreaped while checking zombie handling");
        assert_eq!(probed_fate, json!({ "state": "ended", "created": "" }));
        assert_eq!(ticks, None);
    }
}

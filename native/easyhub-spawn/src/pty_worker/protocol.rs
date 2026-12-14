//! Wire framing, DTOs, constants, and cross-platform IPC stream helpers for detached terminal workers.

use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use easyhub_core_api::domain::process::ExitStatus;
use serde::Deserialize;
use serde::Serialize;

// WHY: bounds every IPC frame payload to prevent a corrupted or hostile local peer from exhausting memory.
pub const MAX_WORKER_FRAME_BYTES: usize = 256 * 1024;
// WHY: bounds worker launch spec and metadata files read from disk (fail-closed against malformed/oversize files).
pub const MAX_WORKER_SPEC_BYTES: usize = 256 * 1024;
// WHY: caps the worker-side output replay ring buffered while easyhubd is disconnected or upgrading.
pub const MAX_WORKER_RING_BYTES: usize = 4 * 1024 * 1024;
// WHY: matches terminal tab id bounds and prevents oversized or traversal-like identifiers.
pub const MAX_WORKER_TAB_ID_BYTES: usize = 160;
// WHY: finite upper bound waiting for a freshly spawned detached worker to publish its metadata and listener.
pub const WORKER_STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
// WHY: finite upper bound on IPC connect and authentication handshake so a wedged peer never hangs the daemon.
pub const WORKER_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
// WHY: retains an exited worker's buffered output and exit status briefly when no daemon is attached,
// allowing a restarting or upgrading daemon to recover final output before cleanup.
pub const DEFAULT_WORKER_EXIT_RETENTION: Duration = Duration::from_secs(60);
// WHY: hard upper bound on post-exit worker retention so orphaned workers never linger indefinitely.
pub const MAX_WORKER_EXIT_RETENTION: Duration = Duration::from_secs(300);
// WHY: opt-in environment switch enabling detached terminal workers for non-sandboxed interactive
// tabs in `easyhubd` without altering default direct-PTY behavior or sandbox refusal contracts.
pub const DETACHED_TERMINAL_WORKER_ENV: &str = "EASYHUB_DETACHED_TERMINAL_WORKER";
// WHY: optional retention override (milliseconds, clamped to MAX_WORKER_EXIT_RETENTION) for tests and tuning.
pub(super) const WORKER_EXIT_RETENTION_ENV: &str = "EASYHUB_DETACHED_WORKER_RETENTION_MS";

// WHY: caps launch argument and environment counts read from a worker spec file.
pub(super) const MAX_SPEC_ARGS: usize = 256;
pub(super) const MAX_SPEC_ENV: usize = 512;
// WHY: 32 random bytes hex-encoded to 64 ASCII characters for per-worker IPC authentication.
pub(super) const AUTH_TOKEN_HEX_LEN: usize = 64;
// WHY: caps the local reader channel between IPC demux thread and LocalProcessManager reader thread,
// sized above MAX_WORKER_RING_BYTES so a full 4 MiB attach replay is not truncated before draining.
pub(super) const CLIENT_READ_QUEUE_MAX_BYTES: usize = MAX_WORKER_RING_BYTES + 1024 * 1024;

// Wire frame opcodes (client -> worker: 0x01..0x08, worker -> client: 0x81..0x85).
pub(super) const FRAME_AUTH: u8 = 0x01;
pub(super) const FRAME_INPUT: u8 = 0x02;
pub(super) const FRAME_RESIZE: u8 = 0x03;
pub(super) const FRAME_KILL: u8 = 0x04;
pub(super) const FRAME_DETACH: u8 = 0x05;
pub(super) const FRAME_PING: u8 = 0x06;
pub(super) const FRAME_PROBE: u8 = 0x07;
pub(super) const FRAME_QUERY_FG_PGID: u8 = 0x08;

// WHY: caps simultaneous unauthenticated/probing client threads on one worker listener.
pub(super) const MAX_CONCURRENT_IPC_HANDLERS: usize = 8;
// WHY: periodic Unix socket inode health check interval to self-heal if /tmp cleaners unlink the socket.
#[cfg(unix)]
pub(super) const SOCKET_HEALTH_CHECK_INTERVAL: Duration = Duration::from_secs(5);

pub(super) const FRAME_WELCOME: u8 = 0x81;
pub(super) const FRAME_OUTPUT: u8 = 0x82;
pub(super) const FRAME_EXITED: u8 = 0x83;
pub(super) const FRAME_PONG: u8 = 0x84;
pub(super) const FRAME_FG_PGID: u8 = 0x85;

// WHY: legacy WELCOME frame carries pid(4)+cols(2)+rows(2)+exit_tag(1)+code(4)+signal(4); extended adds from(8)+skipped(8)+end(8).
pub(super) const LEGACY_WELCOME_LEN: usize = 17;
pub(super) const EXTENDED_WELCOME_LEN: usize = LEGACY_WELCOME_LEN + 24;
pub(super) const EXTENDED_AUTH_LEN: usize = AUTH_TOKEN_HEX_LEN + 8;
pub(super) const FG_PGID_PAYLOAD_LEN: usize = 5;

/// Monotonic byte-offset cursor reported by a detached worker on attach/resume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayCursor {
    /// First absolute byte offset being replayed in this attach stream.
    pub from: u64,
    /// Number of bytes evicted from the ring between the client's requested offset and `from`.
    pub skipped: u64,
    /// Current absolute end offset of the worker's output stream at attach time.
    pub end: u64,
}

/// Configuration enabling detached terminal workers that survive daemon restart/upgrade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetachedWorkerConfig {
    /// Owner-only directory storing worker sockets and metadata files.
    pub dir: PathBuf,
    /// Worker binary to launch via [`crate::detached::spawn_detached`] (e.g. `easyhubd`).
    pub program: PathBuf,
    /// Prefix arguments passed before the spec file path (e.g. `["terminal-worker"]`).
    pub args: Vec<String>,
}

impl DetachedWorkerConfig {
    /// Builds an opt-in detached worker configuration when [`DETACHED_TERMINAL_WORKER_ENV`] is set
    /// to a truthy value (`1`, `true`, `yes`, `on`). Returns `None` by default so non-sandboxed
    /// interactive terminals opt in explicitly without altering sandbox refusal contracts.
    pub fn from_opt_in_env(user_data_dir: &Path, program: PathBuf) -> Option<Self> {
        let raw = std::env::var(DETACHED_TERMINAL_WORKER_ENV).ok();
        Self::from_opt_in_env_value(raw.as_deref(), user_data_dir, program)
    }

    pub(crate) fn from_opt_in_env_value(raw: Option<&str>, user_data_dir: &Path, program: PathBuf) -> Option<Self> {
        let enabled = raw.map(str::trim).is_some_and(|val| {
            val.eq_ignore_ascii_case("1") || val.eq_ignore_ascii_case("true") || val.eq_ignore_ascii_case("yes") || val.eq_ignore_ascii_case("on")
        });
        if !enabled {
            return None;
        }
        Some(Self { dir: user_data_dir.join("terminal-workers"), program, args: vec!["terminal-worker".to_owned()] })
    }
}

/// Summary of a surviving detached terminal worker discovered on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachedWorkerInfo {
    pub tab_id: String,
    pub pid: u32,
    pub worker_pid: u32,
    pub cwd: String,
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct WorkerSpec {
    pub(super) tab_id: String,
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: String,
    pub(super) shell_label: String,
    pub(super) env: Vec<(String, String)>,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) auth_token: String,
    pub(super) endpoint: String,
    pub(super) meta_path: String,
    #[serde(default)]
    pub(super) exit_retention_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct WorkerMeta {
    pub(super) tab_id: String,
    pub(super) pid: u32,
    pub(super) worker_pid: u32,
    pub(super) cwd: String,
    pub(super) shell: String,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) auth_token: String,
    pub(super) endpoint: String,
    pub(super) created_at_ms: u64,
}

impl WorkerMeta {
    pub(super) fn info(&self) -> DetachedWorkerInfo {
        DetachedWorkerInfo {
            tab_id: self.tab_id.clone(),
            pid: self.pid,
            worker_pid: self.worker_pid,
            cwd: self.cwd.clone(),
            shell: self.shell.clone(),
            cols: self.cols,
            rows: self.rows,
            created_at_ms: self.created_at_ms,
        }
    }
}

pub(super) fn write_frame(stream: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_WORKER_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "worker frame exceeds maximum size"));
    }
    let mut header = [0u8; 5];
    header[0] = kind;
    header[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    stream.write_all(&header)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()
}

pub(super) fn read_frame(stream: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header)?;
    read_frame_after_header(stream, header)
}

fn read_frame_after_header(stream: &mut impl Read, header: [u8; 5]) -> io::Result<(u8, Vec<u8>)> {
    let kind = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_WORKER_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "worker frame payload exceeds bound"));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((kind, payload))
}

/// Polls for the start of a frame using `poll_timeout`. Once the first byte of a frame arrives,
/// switches to `WORKER_CONNECT_TIMEOUT` to read the remainder fail-closed so a timeout can never
/// occur mid-frame and desynchronize the stream.
pub(super) fn read_frame_poll(stream: &mut IpcStream, poll_timeout: Duration) -> io::Result<Option<(u8, Vec<u8>)>> {
    let _ = stream.set_read_timeout(Some(poll_timeout));
    let mut first = [0u8; 1];
    loop {
        match stream.read(&mut first) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "worker ipc client closed")),
            Ok(_) => break,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
            Err(err) => return Err(err),
        }
    }
    let _ = stream.set_read_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let mut header = [0u8; 5];
    header[0] = first[0];
    stream.read_exact(&mut header[1..])?;
    read_frame_after_header(stream, header).map(Some)
}

pub(super) fn encode_auth(token: &str, from_offset: u64) -> [u8; EXTENDED_AUTH_LEN] {
    let mut buf = [0u8; EXTENDED_AUTH_LEN];
    let token_bytes = token.as_bytes();
    let copy_len = token_bytes.len().min(AUTH_TOKEN_HEX_LEN);
    buf[..copy_len].copy_from_slice(&token_bytes[..copy_len]);
    buf[AUTH_TOKEN_HEX_LEN..EXTENDED_AUTH_LEN].copy_from_slice(&from_offset.to_be_bytes());
    buf
}

pub(super) fn decode_auth(payload: &[u8]) -> Option<(&[u8], u64)> {
    match payload.len() {
        AUTH_TOKEN_HEX_LEN => Some((payload, 0)),
        EXTENDED_AUTH_LEN => {
            let offset = u64::from_be_bytes(payload[AUTH_TOKEN_HEX_LEN..EXTENDED_AUTH_LEN].try_into().ok()?);
            Some((&payload[..AUTH_TOKEN_HEX_LEN], offset))
        }
        _ => None,
    }
}

pub(super) fn encode_welcome(pid: u32, cols: u16, rows: u16, exited: Option<(i32, i32)>, cursor: ReplayCursor) -> [u8; EXTENDED_WELCOME_LEN] {
    let mut buf = [0u8; EXTENDED_WELCOME_LEN];
    buf[0..4].copy_from_slice(&pid.to_be_bytes());
    buf[4..6].copy_from_slice(&cols.to_be_bytes());
    buf[6..8].copy_from_slice(&rows.to_be_bytes());
    if let Some((code, signal)) = exited {
        buf[8] = 1;
        buf[9..13].copy_from_slice(&code.to_be_bytes());
        buf[13..17].copy_from_slice(&signal.to_be_bytes());
    }
    buf[17..25].copy_from_slice(&cursor.from.to_be_bytes());
    buf[25..33].copy_from_slice(&cursor.skipped.to_be_bytes());
    buf[33..41].copy_from_slice(&cursor.end.to_be_bytes());
    buf
}

pub(super) fn decode_welcome(payload: &[u8]) -> io::Result<(u32, u16, u16, Option<ExitStatus>, ReplayCursor)> {
    if payload.len() != LEGACY_WELCOME_LEN && payload.len() != EXTENDED_WELCOME_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid welcome frame"));
    }
    let pid = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let cols = u16::from_be_bytes([payload[4], payload[5]]);
    let rows = u16::from_be_bytes([payload[6], payload[7]]);
    let exited = match payload[8] {
        0 => None,
        1 => {
            let code = i32::from_be_bytes([payload[9], payload[10], payload[11], payload[12]]);
            let signal = i32::from_be_bytes([payload[13], payload[14], payload[15], payload[16]]);
            Some(if signal > 0 { ExitStatus::Signal(signal) } else { ExitStatus::Code(code) })
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid welcome exit tag")),
    };
    let cursor = if payload.len() == EXTENDED_WELCOME_LEN {
        let from = u64::from_be_bytes([payload[17], payload[18], payload[19], payload[20], payload[21], payload[22], payload[23], payload[24]]);
        let skipped = u64::from_be_bytes([payload[25], payload[26], payload[27], payload[28], payload[29], payload[30], payload[31], payload[32]]);
        let end = u64::from_be_bytes([payload[33], payload[34], payload[35], payload[36], payload[37], payload[38], payload[39], payload[40]]);
        ReplayCursor { from, skipped, end }
    } else {
        ReplayCursor::default()
    };
    Ok((pid, cols, rows, exited, cursor))
}

pub(super) fn encode_fg_pgid(pgid: Option<u32>) -> [u8; FG_PGID_PAYLOAD_LEN] {
    let mut buf = [0u8; FG_PGID_PAYLOAD_LEN];
    if let Some(id) = pgid {
        buf[0] = 1;
        buf[1..5].copy_from_slice(&id.to_be_bytes());
    }
    buf
}

pub(super) fn decode_fg_pgid(payload: &[u8]) -> io::Result<Option<u32>> {
    if payload.len() != FG_PGID_PAYLOAD_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid fg pgid frame"));
    }
    match payload[0] {
        0 => Ok(None),
        1 => {
            let pgid = u32::from_be_bytes([payload[1], payload[2], payload[3], payload[4]]);
            Ok((pgid > 0).then_some(pgid))
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "invalid fg pgid presence tag")),
    }
}

pub(super) fn effective_exit_retention(spec_ms: Option<u64>, env_override: Option<&str>) -> Duration {
    let raw_ms = spec_ms.or_else(|| env_override.and_then(|s| s.trim().parse::<u64>().ok()));
    match raw_ms {
        Some(ms) => Duration::from_millis(ms).min(MAX_WORKER_EXIT_RETENTION),
        None => DEFAULT_WORKER_EXIT_RETENTION,
    }
}

pub(super) fn encode_exit(status: ExitStatus) -> [u8; 8] {
    let (code, signal) = match status {
        ExitStatus::Code(code) => (code, 0),
        ExitStatus::Signal(signal) => (0, signal),
    };
    let mut buf = [0u8; 8];
    buf[0..4].copy_from_slice(&code.to_be_bytes());
    buf[4..8].copy_from_slice(&signal.to_be_bytes());
    buf
}

pub(super) fn decode_exit(payload: &[u8]) -> io::Result<ExitStatus> {
    if payload.len() != 8 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid exited frame"));
    }
    let code = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let signal = i32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    Ok(if signal > 0 { ExitStatus::Signal(signal) } else { ExitStatus::Code(code) })
}

// ---------------------------------------------------------------------------
// Cross-platform IPC stream abstraction (Unix Domain Socket on Unix, loopback TCP on Windows)
// ---------------------------------------------------------------------------

#[cfg(unix)]
pub(super) type IpcStream = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
pub(super) type IpcStream = std::net::TcpStream;

#[cfg(unix)]
pub(super) fn connect_ipc(endpoint: &str) -> io::Result<IpcStream> {
    let stream = std::os::unix::net::UnixStream::connect(endpoint)?;
    let _ = stream.set_read_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WORKER_CONNECT_TIMEOUT));
    Ok(stream)
}

#[cfg(not(unix))]
pub(super) fn connect_ipc(endpoint: &str) -> io::Result<IpcStream> {
    let addr: std::net::SocketAddr = endpoint.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid worker tcp endpoint"))?;
    let stream = std::net::TcpStream::connect_timeout(&addr, WORKER_CONNECT_TIMEOUT)?;
    let _ = stream.set_read_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WORKER_CONNECT_TIMEOUT));
    Ok(stream)
}

pub(super) fn shutdown_ipc(stream: &IpcStream) {
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

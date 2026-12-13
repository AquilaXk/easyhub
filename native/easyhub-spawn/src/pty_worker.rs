//! Detached terminal worker backend: hosts an interactive PTY in a session/job-broken-away child
//! process (spawned via [`crate::detached::spawn_detached`]) so the PTY survives `easyhubd`
//! shutdowns and upgrades, buffers output in a bounded ring while no daemon is attached, and
//! accepts reconnections authenticated by a per-worker owner-only secret token.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::PtySize;
use serde::Deserialize;
use serde::Serialize;

use crate::contain::Containment;
use crate::detached::spawn_detached;
use crate::launch::Launch;
use crate::pty;
use crate::pty::PtyOwnership;
use crate::pty::PtyParts;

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
const WORKER_EXIT_RETENTION_ENV: &str = "EASYHUB_DETACHED_WORKER_RETENTION_MS";

// WHY: caps launch argument and environment counts read from a worker spec file.
const MAX_SPEC_ARGS: usize = 256;
const MAX_SPEC_ENV: usize = 512;
// WHY: 32 random bytes hex-encoded to 64 ASCII characters for per-worker IPC authentication.
const AUTH_TOKEN_HEX_LEN: usize = 64;
// WHY: caps the local reader channel between IPC demux thread and LocalProcessManager reader thread,
// sized above MAX_WORKER_RING_BYTES so a full 4 MiB attach replay is not truncated before draining.
const CLIENT_READ_QUEUE_MAX_BYTES: usize = MAX_WORKER_RING_BYTES + 1024 * 1024;

// Wire frame opcodes (client -> worker: 0x01..0x08, worker -> client: 0x81..0x85).
const FRAME_AUTH: u8 = 0x01;
const FRAME_INPUT: u8 = 0x02;
const FRAME_RESIZE: u8 = 0x03;
const FRAME_KILL: u8 = 0x04;
const FRAME_DETACH: u8 = 0x05;
const FRAME_PING: u8 = 0x06;
const FRAME_PROBE: u8 = 0x07;
const FRAME_QUERY_FG_PGID: u8 = 0x08;

// WHY: caps simultaneous unauthenticated/probing client threads on one worker listener.
const MAX_CONCURRENT_IPC_HANDLERS: usize = 8;
// WHY: periodic Unix socket inode health check interval to self-heal if /tmp cleaners unlink the socket.
#[cfg(unix)]
const SOCKET_HEALTH_CHECK_INTERVAL: Duration = Duration::from_secs(5);

const FRAME_WELCOME: u8 = 0x81;
const FRAME_OUTPUT: u8 = 0x82;
const FRAME_EXITED: u8 = 0x83;
const FRAME_PONG: u8 = 0x84;
const FRAME_FG_PGID: u8 = 0x85;

// WHY: legacy WELCOME frame carries pid(4)+cols(2)+rows(2)+exit_tag(1)+code(4)+signal(4); extended adds from(8)+skipped(8)+end(8).
const LEGACY_WELCOME_LEN: usize = 17;
const EXTENDED_WELCOME_LEN: usize = LEGACY_WELCOME_LEN + 24;
const EXTENDED_AUTH_LEN: usize = AUTH_TOKEN_HEX_LEN + 8;
const FG_PGID_PAYLOAD_LEN: usize = 5;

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
struct WorkerSpec {
    tab_id: String,
    program: String,
    args: Vec<String>,
    cwd: String,
    shell_label: String,
    env: Vec<(String, String)>,
    cols: u16,
    rows: u16,
    auth_token: String,
    endpoint: String,
    meta_path: String,
    #[serde(default)]
    exit_retention_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WorkerMeta {
    tab_id: String,
    pid: u32,
    worker_pid: u32,
    cwd: String,
    shell: String,
    cols: u16,
    rows: u16,
    auth_token: String,
    endpoint: String,
    created_at_ms: u64,
}

impl WorkerMeta {
    fn info(&self) -> DetachedWorkerInfo {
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

/// Validates a terminal tab identifier before deriving worker paths (ASCII `[A-Za-z0-9_:-]`, no traversal).
pub fn validate_tab_id(tab_id: &str) -> io::Result<()> {
    if tab_id.is_empty() || tab_id.len() > MAX_WORKER_TAB_ID_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid terminal worker tab id length"));
    }
    if !tab_id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':')) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid terminal worker tab id characters"));
    }
    Ok(())
}

/// Stable 64-bit FNV-1a digest keeping Unix domain socket filenames short (macOS `sun_path` is 104 bytes).
fn tab_file_stem(tab_id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in tab_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("t-{hash:016x}")
}

fn spec_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.spec.json", tab_file_stem(tab_id)))
}

fn meta_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.meta.json", tab_file_stem(tab_id)))
}

fn ensure_lock_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.ensure.lock", tab_file_stem(tab_id)))
}

/// Acquires an exclusive advisory file lock per `(dir, tab_id)` so concurrent `Ensure` calls
/// serialize post-exit reclaim, spec publication, and startup-attach without racing on files.
fn acquire_ensure_lock(dir: &Path, tab_id: &str) -> io::Result<fs::File> {
    let lock_path = ensure_lock_path_for(dir, tab_id);
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(&lock_path)?;
    let deadline = Instant::now() + WORKER_STARTUP_TIMEOUT + WORKER_CONNECT_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out waiting for detached terminal worker ensure lock"));
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(fs::TryLockError::Error(err)) => return Err(err),
        }
    }
}

#[cfg(unix)]
fn socket_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.sock", tab_file_stem(tab_id)))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

fn generate_auth_token() -> io::Result<String> {
    use rand::TryRngCore;
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.try_fill_bytes(&mut raw).map_err(|err| io::Error::other(format!("failed to generate terminal worker auth token: {err}")))?;
    let mut hex = String::with_capacity(AUTH_TOKEN_HEX_LEN);
    for b in raw {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(unix)]
fn current_euid() -> libc::uid_t {
    // SAFETY: `geteuid` has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn verify_owner_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;

    let my_uid = current_euid();
    let meta = fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal worker directory must not be a symlink"));
    }
    if !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "terminal worker path is not a directory"));
    }
    if meta.uid() != my_uid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal worker directory is not owned by current user"));
    }
    if meta.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let rechecked = fs::symlink_metadata(dir)?;
        if rechecked.file_type().is_symlink() || !rechecked.is_dir() || rechecked.uid() != my_uid || (rechecked.mode() & 0o077) != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal worker directory permissions could not be restricted to 0700"));
        }
    }
    Ok(())
}

fn ensure_owner_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;

        match fs::symlink_metadata(dir) {
            Ok(_) => verify_owner_dir(dir),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
                verify_owner_dir(dir)
            }
            Err(err) => Err(err),
        }
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)?;
        Ok(())
    }
}

#[cfg(unix)]
fn verify_peer_uid(stream: &std::os::unix::net::UnixStream) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let fd = stream.as_raw_fd();
    let my_uid = current_euid();
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    let peer_uid = {
        let mut euid: libc::uid_t = 0;
        let mut egid: libc::gid_t = 0;
        // SAFETY: `fd` is a live UnixStream descriptor and `euid`/`egid` are valid writable stack pointers.
        let rc = unsafe { libc::getpeereid(fd, &mut euid, &mut egid) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        euid
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let peer_uid = {
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `fd` is a live UnixStream descriptor and `cred`/`len` match `SO_PEERCRED` expectations.
        let rc = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast::<libc::c_void>(), &raw mut len) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        if (len as usize) < std::mem::size_of::<libc::ucred>() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "short SO_PEERCRED response"));
        }
        cred.uid
    };
    if peer_uid != my_uid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal worker peer uid mismatch"));
    }
    Ok(())
}

/// Atomically publishes a Unix domain listener socket at `sock_path` with `0600` permissions
/// (bind temp `.bind` -> chmod `0600` -> rename) and returns its `(dev, ino)` for health checks.
#[cfg(unix)]
fn bind_socket_atomic(sock_path: &Path) -> io::Result<(std::os::unix::net::UnixListener, (u64, u64))> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = sock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        verify_owner_dir(parent)?;
    }
    let bind_path = sock_path.with_extension("bind");
    let _ = fs::remove_file(&bind_path);
    let listener = std::os::unix::net::UnixListener::bind(&bind_path)?;
    if let Err(err) = fs::set_permissions(&bind_path, fs::Permissions::from_mode(0o600)) {
        let _ = fs::remove_file(&bind_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&bind_path, sock_path) {
        let _ = fs::remove_file(&bind_path);
        return Err(err);
    }
    listener.set_nonblocking(true)?;
    let meta = fs::symlink_metadata(sock_path)?;
    Ok((listener, (meta.dev(), meta.ino())))
}

fn validate_auth_token(token: &str) -> io::Result<()> {
    if token.len() != AUTH_TOKEN_HEX_LEN || !token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid terminal worker auth token"));
    }
    Ok(())
}

fn validate_endpoint(dir: &Path, tab_id: &str, endpoint: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        let expected = socket_path_for(dir, tab_id);
        if Path::new(endpoint) != expected {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "worker endpoint escapes configured socket path"));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, tab_id);
        let addr: std::net::SocketAddr = endpoint.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid worker tcp endpoint"))?;
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "worker tcp endpoint must be a non-zero loopback address"));
        }
        Ok(())
    }
}

fn validate_meta(dir: &Path, meta: &WorkerMeta) -> io::Result<()> {
    validate_tab_id(&meta.tab_id)?;
    validate_auth_token(&meta.auth_token)?;
    validate_endpoint(dir, &meta.tab_id, &meta.endpoint)?;
    Ok(())
}

fn write_owner_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

fn read_bounded_file(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut out = Vec::new();
    let mut limited = file.take((max_bytes + 1) as u64);
    limited.read_to_end(&mut out)?;
    if out.len() > max_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "worker metadata exceeds maximum byte bound"));
    }
    Ok(out)
}

fn write_frame(stream: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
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

fn read_frame(stream: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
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
fn read_frame_poll(stream: &mut IpcStream, poll_timeout: Duration) -> io::Result<Option<(u8, Vec<u8>)>> {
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

fn encode_auth(token: &str, from_offset: u64) -> [u8; EXTENDED_AUTH_LEN] {
    let mut buf = [0u8; EXTENDED_AUTH_LEN];
    let token_bytes = token.as_bytes();
    let copy_len = token_bytes.len().min(AUTH_TOKEN_HEX_LEN);
    buf[..copy_len].copy_from_slice(&token_bytes[..copy_len]);
    buf[AUTH_TOKEN_HEX_LEN..EXTENDED_AUTH_LEN].copy_from_slice(&from_offset.to_be_bytes());
    buf
}

fn decode_auth(payload: &[u8]) -> Option<(&[u8], u64)> {
    match payload.len() {
        AUTH_TOKEN_HEX_LEN => Some((payload, 0)),
        EXTENDED_AUTH_LEN => {
            let offset = u64::from_be_bytes(payload[AUTH_TOKEN_HEX_LEN..EXTENDED_AUTH_LEN].try_into().ok()?);
            Some((&payload[..AUTH_TOKEN_HEX_LEN], offset))
        }
        _ => None,
    }
}

fn encode_welcome(pid: u32, cols: u16, rows: u16, exited: Option<(i32, i32)>, cursor: ReplayCursor) -> [u8; EXTENDED_WELCOME_LEN] {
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

fn decode_welcome(payload: &[u8]) -> io::Result<(u32, u16, u16, Option<ExitStatus>, ReplayCursor)> {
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

fn encode_fg_pgid(pgid: Option<u32>) -> [u8; FG_PGID_PAYLOAD_LEN] {
    let mut buf = [0u8; FG_PGID_PAYLOAD_LEN];
    if let Some(id) = pgid {
        buf[0] = 1;
        buf[1..5].copy_from_slice(&id.to_be_bytes());
    }
    buf
}

fn decode_fg_pgid(payload: &[u8]) -> io::Result<Option<u32>> {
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

fn effective_exit_retention(spec_ms: Option<u64>, env_override: Option<&str>) -> Duration {
    let raw_ms = spec_ms.or_else(|| env_override.and_then(|s| s.trim().parse::<u64>().ok()));
    match raw_ms {
        Some(ms) => Duration::from_millis(ms).min(MAX_WORKER_EXIT_RETENTION),
        None => DEFAULT_WORKER_EXIT_RETENTION,
    }
}

fn encode_exit(status: ExitStatus) -> [u8; 8] {
    let (code, signal) = match status {
        ExitStatus::Code(code) => (code, 0),
        ExitStatus::Signal(signal) => (0, signal),
    };
    let mut buf = [0u8; 8];
    buf[0..4].copy_from_slice(&code.to_be_bytes());
    buf[4..8].copy_from_slice(&signal.to_be_bytes());
    buf
}

fn decode_exit(payload: &[u8]) -> io::Result<ExitStatus> {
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
type IpcStream = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type IpcStream = std::net::TcpStream;

#[cfg(unix)]
fn connect_ipc(endpoint: &str) -> io::Result<IpcStream> {
    let stream = std::os::unix::net::UnixStream::connect(endpoint)?;
    let _ = stream.set_read_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WORKER_CONNECT_TIMEOUT));
    Ok(stream)
}

#[cfg(not(unix))]
fn connect_ipc(endpoint: &str) -> io::Result<IpcStream> {
    let addr: std::net::SocketAddr = endpoint.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid worker tcp endpoint"))?;
    let stream = std::net::TcpStream::connect_timeout(&addr, WORKER_CONNECT_TIMEOUT)?;
    let _ = stream.set_read_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WORKER_CONNECT_TIMEOUT));
    Ok(stream)
}

fn shutdown_ipc(stream: &IpcStream) {
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

// ---------------------------------------------------------------------------
// Daemon-side handles integrated into `pty::Root` and `pty::Pty`
// ---------------------------------------------------------------------------

struct ClientReadQueue {
    buf: VecDeque<u8>,
    closed: bool,
}

struct ClientReadPipe {
    state: Mutex<ClientReadQueue>,
    ready: Condvar,
}

impl ClientReadPipe {
    fn new() -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(ClientReadQueue { buf: VecDeque::new(), closed: false }), ready: Condvar::new() })
    }

    fn push(&self, bytes: &[u8]) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return;
        }
        if state.buf.len() + bytes.len() > CLIENT_READ_QUEUE_MAX_BYTES {
            let overflow = (state.buf.len() + bytes.len()).saturating_sub(CLIENT_READ_QUEUE_MAX_BYTES);
            let drop_count = overflow.min(state.buf.len());
            state.buf.drain(..drop_count);
        }
        state.buf.extend(bytes);
        self.ready.notify_all();
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        self.ready.notify_all();
    }
}

struct DetachedReader {
    pipe: Arc<ClientReadPipe>,
}

impl Read for DetachedReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut state = self.pipe.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !state.buf.is_empty() {
                let n = out.len().min(state.buf.len());
                for slot in &mut out[..n] {
                    *slot = state.buf.pop_front().expect("checked non-empty");
                }
                return Ok(n);
            }
            if state.closed {
                return Ok(0);
            }
            state = self.pipe.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct DetachedWriter {
    tx: Arc<Mutex<IpcStream>>,
}

impl Write for DetachedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut stream = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        for chunk in buf.chunks(MAX_WORKER_FRAME_BYTES) {
            write_frame(&mut *stream, FRAME_INPUT, chunk)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut stream = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        stream.flush()
    }
}

enum DetachedWaitState {
    Running,
    Exited(ExitStatus),
    Detached,
}

struct DetachedLifecycle {
    state: Mutex<DetachedWaitState>,
    changed: Condvar,
}

impl DetachedLifecycle {
    fn new(initial: Option<ExitStatus>) -> Arc<Self> {
        let state = match initial {
            Some(status) => DetachedWaitState::Exited(status),
            None => DetachedWaitState::Running,
        };
        Arc::new(Self { state: Mutex::new(state), changed: Condvar::new() })
    }

    fn finish(&self, next: DetachedWaitState) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, DetachedWaitState::Running) {
            *state = next;
            self.changed.notify_all();
        }
    }

    fn wait(&self) -> ExitStatus {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match *state {
                DetachedWaitState::Running => {
                    state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                DetachedWaitState::Exited(status) => return status,
                DetachedWaitState::Detached => return ExitStatus::Code(0),
            }
        }
    }
}

/// Root handle for a PTY hosted inside an external detached terminal worker process.
pub(crate) struct DetachedRoot {
    pid: u32,
    lifecycle: Arc<DetachedLifecycle>,
}

impl DetachedRoot {
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(self.lifecycle.wait())
    }
}

/// Control handle for a PTY hosted inside an external detached terminal worker process.
pub(crate) struct DetachedPty {
    tx: Arc<Mutex<IpcStream>>,
    lifecycle: Arc<DetachedLifecycle>,
    read_pipe: Arc<ClientReadPipe>,
    closed: AtomicBool,
    endpoint: String,
    auth_token: String,
    replay_cursor: ReplayCursor,
    received_offset: Arc<AtomicU64>,
}

impl DetachedPty {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut payload = [0u8; 4];
        payload[0..2].copy_from_slice(&size.cols.to_be_bytes());
        payload[2..4].copy_from_slice(&size.rows.to_be_bytes());
        let mut stream = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        write_frame(&mut *stream, FRAME_RESIZE, &payload)
    }

    pub(crate) fn replay_cursor(&self) -> ReplayCursor {
        self.replay_cursor
    }

    pub(crate) fn received_offset(&self) -> u64 {
        self.received_offset.load(Ordering::Acquire)
    }

    /// Queries the worker's PTY foreground process group ID via an isolated one-shot IPC frame
    /// so it never races with the live output demux stream.
    pub(crate) fn foreground_pgid(&self) -> io::Result<Option<u32>> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(None);
        }
        query_foreground_pgid_endpoint(&self.endpoint, &self.auth_token)
    }

    /// Explicitly kills the detached worker and its PTY shell (called on `terminal/dispose` and `TerminalFolderRelease`).
    pub(crate) fn kill(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut stream = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        let _ = write_frame(&mut *stream, FRAME_KILL, &[]);
        shutdown_ipc(&stream);
        self.read_pipe.close();
        self.lifecycle.finish(DetachedWaitState::Exited(ExitStatus::Signal(9)));
    }

    /// Cleanly disconnects the daemon from the worker without terminating the worker or its PTY shell
    /// (called when `easyhubd` shuts down or upgrades).
    pub(crate) fn detach(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut stream = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        let _ = write_frame(&mut *stream, FRAME_DETACH, &[]);
        shutdown_ipc(&stream);
        self.read_pipe.close();
        self.lifecycle.finish(DetachedWaitState::Detached);
    }
}

impl Drop for DetachedPty {
    fn drop(&mut self) {
        self.detach();
    }
}

fn load_meta(dir: &Path, tab_id: &str) -> io::Result<WorkerMeta> {
    validate_tab_id(tab_id)?;
    let path = meta_path_for(dir, tab_id);
    let bytes = read_bounded_file(&path, MAX_WORKER_SPEC_BYTES)?;
    let meta: WorkerMeta = serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if meta.tab_id != tab_id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "worker metadata tab_id mismatch"));
    }
    validate_meta(dir, &meta)?;
    Ok(meta)
}

/// Attempts to connect to an already-running detached worker for `tab_id`, resuming output from
/// absolute byte offset `from_offset`, and returns its live metadata, replay cursor, and PTY parts.
pub(crate) fn attach_detached_from(config: &DetachedWorkerConfig, tab_id: &str, from_offset: u64) -> io::Result<(DetachedWorkerInfo, ReplayCursor, PtyParts)> {
    attach_detached_inner(config, tab_id, from_offset, false, None)
}

fn attach_detached_inner(
    config: &DetachedWorkerConfig,
    tab_id: &str,
    from_offset: u64,
    reject_exited: bool,
    expected_token: Option<&str>,
) -> io::Result<(DetachedWorkerInfo, ReplayCursor, PtyParts)> {
    let meta = load_meta(&config.dir, tab_id)?;
    if let Some(expected) = expected_token
        && !ct_eq(meta.auth_token.as_bytes(), expected.as_bytes())
    {
        return Err(io::Error::new(io::ErrorKind::NotFound, "detached worker metadata belongs to a previous instance"));
    }
    let mut stream = connect_ipc(&meta.endpoint)?;
    let auth_payload = encode_auth(&meta.auth_token, from_offset);
    write_frame(&mut stream, FRAME_AUTH, &auth_payload)?;
    let (kind, payload) = read_frame(&mut stream)?;
    if kind != FRAME_WELCOME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected welcome frame from detached worker"));
    }
    let (pid, cols, rows, initial_exit, replay_cursor) = decode_welcome(&payload)?;
    if reject_exited && initial_exit.is_some() {
        // Reclaim a post-exit retained worker by draining its terminal exit delivery (which
        // transitions the worker to stopping) and waiting briefly for it to release its endpoint.
        let max_drain_frames = (MAX_WORKER_RING_BYTES / MAX_WORKER_FRAME_BYTES) + 4;
        for _ in 0..max_drain_frames {
            match read_frame(&mut stream) {
                Ok((FRAME_EXITED, _)) | Err(_) => break,
                Ok(_) => {}
            }
        }
        shutdown_ipc(&stream);
        drop(stream);
        let retire_deadline = Instant::now() + WORKER_CONNECT_TIMEOUT;
        while Instant::now() < retire_deadline && probe_worker(&meta) {
            thread::sleep(Duration::from_millis(15));
        }
        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "detached worker already exited"));
    }
    // Switch to blocking reads once the handshake completes.
    let _ = stream.set_read_timeout(None);
    let mut rx_stream = stream.try_clone()?;
    let tx = Arc::new(Mutex::new(stream));
    let read_pipe = ClientReadPipe::new();
    let received_offset = Arc::new(AtomicU64::new(replay_cursor.from));
    // Keep lifecycle running until the demux thread finishes draining any buffered snapshot frames.
    let lifecycle = DetachedLifecycle::new(None);
    {
        let pipe = Arc::clone(&read_pipe);
        let life = Arc::clone(&lifecycle);
        let offset = Arc::clone(&received_offset);
        thread::Builder::new().name("detached-pty-demux".to_owned()).spawn(move || {
            loop {
                match read_frame(&mut rx_stream) {
                    Ok((FRAME_OUTPUT, bytes)) => {
                        offset.fetch_add(bytes.len() as u64, Ordering::AcqRel);
                        pipe.push(&bytes);
                    }
                    Ok((FRAME_EXITED, bytes)) => {
                        let status = decode_exit(&bytes).or(initial_exit.ok_or(())).unwrap_or(ExitStatus::Code(1));
                        pipe.close();
                        life.finish(DetachedWaitState::Exited(status));
                        break;
                    }
                    Ok((FRAME_PONG | FRAME_FG_PGID, _)) => {}
                    Ok(_) | Err(_) => {
                        pipe.close();
                        let next = match initial_exit {
                            Some(status) => DetachedWaitState::Exited(status),
                            None => DetachedWaitState::Detached,
                        };
                        life.finish(next);
                        break;
                    }
                }
            }
        })?;
    }
    let mut info = meta.info();
    info.pid = pid;
    info.cols = cols;
    info.rows = rows;
    let parts = PtyParts {
        root: pty::Root::Detached(DetachedRoot { pid, lifecycle: Arc::clone(&lifecycle) }),
        pty: pty::Pty::Detached(DetachedPty {
            tx: Arc::clone(&tx),
            lifecycle,
            read_pipe: Arc::clone(&read_pipe),
            closed: AtomicBool::new(false),
            endpoint: meta.endpoint,
            auth_token: meta.auth_token,
            replay_cursor,
            received_offset,
        }),
        reader: Box::new(DetachedReader { pipe: read_pipe }),
        writer: Box::new(DetachedWriter { tx }),
    };
    Ok((info, replay_cursor, parts))
}

/// Attempts to connect to an already-running detached worker for `tab_id` from offset 0 and returns its live metadata and PTY parts.
pub(crate) fn attach_detached(config: &DetachedWorkerConfig, tab_id: &str) -> io::Result<(DetachedWorkerInfo, PtyParts)> {
    let (info, _, parts) = attach_detached_from(config, tab_id, 0)?;
    Ok((info, parts))
}

/// Queries the foreground process group ID (`tcgetpgrp` on Unix; `None` on Windows) of a running
/// detached worker without disturbing any currently attached daemon connection.
pub fn query_foreground_pgid(config: &DetachedWorkerConfig, tab_id: &str) -> io::Result<Option<u32>> {
    let meta = load_meta(&config.dir, tab_id)?;
    query_foreground_pgid_endpoint(&meta.endpoint, &meta.auth_token)
}

fn query_foreground_pgid_endpoint(endpoint: &str, auth_token: &str) -> io::Result<Option<u32>> {
    let mut stream = connect_ipc(endpoint)?;
    write_frame(&mut stream, FRAME_QUERY_FG_PGID, auth_token.as_bytes())?;
    let (kind, payload) = read_frame(&mut stream)?;
    if kind != FRAME_FG_PGID {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected fg pgid frame from detached worker"));
    }
    decode_fg_pgid(&payload)
}

/// Ensures a detached worker is running for `tab_id`: reattaches if a live worker already exists,
/// reclaims any post-exit retained worker, otherwise spawns a new detached worker via
/// [`crate::detached::spawn_detached`] and attaches to it.
pub(crate) fn spawn_or_attach_detached(
    config: &DetachedWorkerConfig,
    tab_id: &str,
    launch: &Launch,
    cwd: &Path,
    env: &[(OsString, OsString)],
    size: PtySize,
) -> io::Result<PtyParts> {
    validate_tab_id(tab_id)?;
    ensure_owner_dir(&config.dir)?;
    let _ensure_lock = acquire_ensure_lock(&config.dir, tab_id)?;
    if let Ok((_, _, parts)) = attach_detached_inner(config, tab_id, 0, true, None) {
        return Ok(parts);
    }
    // Remove any stale files from a dead worker before launching a new one.
    cleanup_stale_files(&config.dir, tab_id);

    let auth_token = generate_auth_token()?;
    let spec_path = spec_path_for(&config.dir, tab_id);
    let meta_path = meta_path_for(&config.dir, tab_id);
    #[cfg(unix)]
    let endpoint = socket_path_for(&config.dir, tab_id).to_string_lossy().into_owned();
    #[cfg(not(unix))]
    let endpoint = "127.0.0.1:0".to_owned();

    let (program, args) = launch.program_and_args();
    let shell_label = Path::new(&program).file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or(&program).to_owned();
    let env_pairs: Vec<(String, String)> =
        env.iter().take(MAX_SPEC_ENV).map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
    let spec = WorkerSpec {
        tab_id: tab_id.to_owned(),
        program,
        args: args.into_iter().take(MAX_SPEC_ARGS).collect(),
        cwd: cwd.to_string_lossy().into_owned(),
        shell_label,
        env: env_pairs,
        cols: size.cols.clamp(2, 500),
        rows: size.rows.clamp(2, 200),
        auth_token: auth_token.clone(),
        endpoint,
        meta_path: meta_path.to_string_lossy().into_owned(),
        exit_retention_ms: None,
    };
    let spec_bytes = serde_json::to_vec(&spec).map_err(io::Error::other)?;
    if spec_bytes.len() > MAX_WORKER_SPEC_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "terminal worker spec exceeds maximum size"));
    }
    write_owner_file_atomic(&spec_path, &spec_bytes)?;

    let mut worker_args = config.args.clone();
    worker_args.push(spec_path.to_string_lossy().into_owned());
    let worker_program = config.program.to_string_lossy();
    if let Err(err) = spawn_detached(&worker_program, &worker_args) {
        let _ = fs::remove_file(&spec_path);
        return Err(err);
    }

    let deadline = Instant::now() + WORKER_STARTUP_TIMEOUT;
    let mut last_err: Option<io::Error> = None;
    while Instant::now() < deadline {
        match attach_detached_inner(config, tab_id, 0, false, Some(&auth_token)) {
            Ok((_, _, parts)) => return Ok(parts),
            Err(err) => {
                last_err = Some(err);
                thread::sleep(Duration::from_millis(15));
            }
        }
    }
    let _ = fs::remove_file(&spec_path);
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "detached terminal worker did not start in time")))
}

/// Probes and lists all live detached workers found in `config.dir`; prunes dead metadata/socket files.
pub fn list_live_workers(config: &DetachedWorkerConfig) -> Vec<DetachedWorkerInfo> {
    let Ok(entries) = fs::read_dir(&config.dir) else {
        return Vec::new();
    };
    let mut live = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".meta.json") {
            continue;
        }
        let Ok(bytes) = read_bounded_file(&path, MAX_WORKER_SPEC_BYTES) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<WorkerMeta>(&bytes) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if validate_meta(&config.dir, &meta).is_err() {
            let _ = fs::remove_file(&path);
            continue;
        }
        if probe_worker(&meta) {
            live.push(meta.info());
        } else {
            cleanup_stale_files(&config.dir, &meta.tab_id);
        }
    }
    live.sort_by(|a, b| a.tab_id.cmp(&b.tab_id));
    live
}

fn probe_worker(meta: &WorkerMeta) -> bool {
    let Ok(mut stream) = connect_ipc(&meta.endpoint) else {
        return false;
    };
    if write_frame(&mut stream, FRAME_PROBE, meta.auth_token.as_bytes()).is_err() {
        return false;
    }
    matches!(read_frame(&mut stream), Ok((FRAME_PONG, _)))
}

fn cleanup_stale_files(dir: &Path, tab_id: &str) {
    if validate_tab_id(tab_id).is_err() {
        return;
    }
    let _ = fs::remove_file(meta_path_for(dir, tab_id));
    let _ = fs::remove_file(spec_path_for(dir, tab_id));
    #[cfg(unix)]
    let _ = fs::remove_file(socket_path_for(dir, tab_id));
}

// ---------------------------------------------------------------------------
// Detached worker process server loop
// ---------------------------------------------------------------------------

struct WorkerShared {
    ring: VecDeque<u8>,
    /// Monotonic total output bytes written by the PTY since worker start.
    total_bytes: u64,
    client: Option<Arc<Mutex<IpcStream>>>,
    cols: u16,
    rows: u16,
    exited: Option<ExitStatus>,
    exited_at: Option<Instant>,
    /// Number of IPC client handlers currently streaming a retained post-exit replay + `FRAME_EXITED`.
    delivering_exit: usize,
    stopping: bool,
}

impl WorkerShared {
    fn new(cols: u16, rows: u16) -> Self {
        Self { ring: VecDeque::new(), total_bytes: 0, client: None, cols, rows, exited: None, exited_at: None, delivering_exit: 0, stopping: false }
    }

    fn push_output(&mut self, bytes: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(bytes.len() as u64);
        if bytes.len() >= MAX_WORKER_RING_BYTES {
            self.ring.clear();
            self.ring.extend(&bytes[bytes.len() - MAX_WORKER_RING_BYTES..]);
        } else {
            let total = self.ring.len() + bytes.len();
            if total > MAX_WORKER_RING_BYTES {
                self.ring.drain(..total - MAX_WORKER_RING_BYTES);
            }
            self.ring.extend(bytes);
        }
    }

    fn ring_start(&self) -> u64 {
        self.total_bytes.saturating_sub(self.ring.len() as u64)
    }

    /// Returns a monotonic byte-offset replay cursor (`from`/`skipped`/`end`) and the exact
    /// buffered delta bytes needed to catch a client up from `requested_from`.
    fn snapshot_from(&self, requested_from: u64) -> (ReplayCursor, Vec<u8>) {
        let end = self.total_bytes;
        let ring_start = self.ring_start();
        if requested_from >= end {
            return (ReplayCursor { from: end, skipped: 0, end }, Vec::new());
        }
        let (from, skipped, skip_in_ring) = if requested_from < ring_start {
            (ring_start, ring_start - requested_from, 0usize)
        } else {
            (requested_from, 0, (requested_from - ring_start) as usize)
        };
        let available = self.ring.len().saturating_sub(skip_in_ring);
        let mut out = Vec::with_capacity(available);
        let (a, b) = self.ring.as_slices();
        if skip_in_ring < a.len() {
            out.extend_from_slice(&a[skip_in_ring..]);
            out.extend_from_slice(b);
        } else {
            let b_skip = skip_in_ring - a.len();
            if b_skip < b.len() {
                out.extend_from_slice(&b[b_skip..]);
            }
        }
        (ReplayCursor { from, skipped, end }, out)
    }

    #[cfg(test)]
    fn snapshot_ring(&self) -> Vec<u8> {
        self.snapshot_from(0).1
    }
}

fn lock_shared(shared: &Mutex<WorkerShared>) -> MutexGuard<'_, WorkerShared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// Entrypoint for the detached terminal worker subprocess (`easyhubd terminal-worker <spec-path>`).
pub fn serve_terminal_worker(spec_path: &Path) -> std::process::ExitCode {
    match run_terminal_worker(spec_path) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(io::stderr(), "[easyhub-spawn] detached terminal worker failed: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run_terminal_worker(spec_path: &Path) -> io::Result<()> {
    let spec_bytes = read_bounded_file(spec_path, MAX_WORKER_SPEC_BYTES)?;
    let _ = fs::remove_file(spec_path);
    let spec: WorkerSpec = serde_json::from_slice(&spec_bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    validate_tab_id(&spec.tab_id)?;
    validate_auth_token(&spec.auth_token)?;
    if spec.args.len() > MAX_SPEC_ARGS || spec.env.len() > MAX_SPEC_ENV {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid worker spec bounds"));
    }
    if let Some(spec_dir) = spec_path.parent() {
        ensure_owner_dir(spec_dir)?;
        if Path::new(&spec.meta_path) != meta_path_for(spec_dir, &spec.tab_id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "worker spec meta_path escapes worker dir"));
        }
        #[cfg(unix)]
        validate_endpoint(spec_dir, &spec.tab_id, &spec.endpoint)?;
    }

    let cols = spec.cols.clamp(2, 500);
    let rows = spec.rows.clamp(2, 200);
    let size = PtySize { cols, rows };
    let cwd = PathBuf::from(&spec.cwd);
    let env: Vec<(OsString, OsString)> = spec.env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect();
    let launch = Launch::from_argv(spec.program.clone(), spec.args.clone());
    let containment = Arc::new(Containment::create(false, false)?);
    let unconfined = crate::sandbox::PreparedSandbox::None;
    let abandoned = || false;
    let parts = pty::spawn_with_ownership(pty::PtySpawn {
        launch: &launch,
        cwd: &cwd,
        env: &env,
        size,
        containment: &containment,
        sandbox: &unconfined,
        abandoned: &abandoned,
        ownership: PtyOwnership::Detached,
    })?;
    let PtyParts { mut root, pty, mut reader, writer } = parts;
    let pty = Arc::new(pty);
    let writer = Arc::new(Mutex::new(writer));
    let child_pid = root.pid();

    #[cfg(unix)]
    let (mut listener, bound_endpoint, mut socket_dev_ino) = {
        let sock_path = PathBuf::from(&spec.endpoint);
        let (listener, dev_ino) = bind_socket_atomic(&sock_path)?;
        (listener, spec.endpoint.clone(), dev_ino)
    };
    #[cfg(not(unix))]
    let (listener, bound_endpoint) = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?.to_string();
        listener.set_nonblocking(true)?;
        (listener, addr)
    };

    let meta_path = PathBuf::from(&spec.meta_path);
    let meta = WorkerMeta {
        tab_id: spec.tab_id.clone(),
        pid: child_pid,
        worker_pid: std::process::id(),
        cwd: spec.cwd.clone(),
        shell: spec.shell_label.clone(),
        cols,
        rows,
        auth_token: spec.auth_token.clone(),
        endpoint: bound_endpoint.clone(),
        created_at_ms: now_ms(),
    };
    let meta_bytes = serde_json::to_vec(&meta).map_err(io::Error::other)?;
    write_owner_file_atomic(&meta_path, &meta_bytes)?;

    let env_retention = std::env::var(WORKER_EXIT_RETENTION_ENV).ok();
    let exit_retention = effective_exit_retention(spec.exit_retention_ms, env_retention.as_deref());
    let shared = Arc::new(Mutex::new(WorkerShared::new(cols, rows)));
    let reader_done = Arc::new((Mutex::new(false), Condvar::new()));

    // PTY output reader thread: always drains PTY into bounded ring and forwards to active client.
    let reader_shared = Arc::clone(&shared);
    let reader_signal = Arc::clone(&reader_done);
    let reader_thread = thread::Builder::new().name("worker-pty-read".to_owned()).spawn(move || {
        struct SignalOnDrop(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for SignalOnDrop {
            fn drop(&mut self) {
                let mut done = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
                *done = true;
                self.0.1.notify_all();
            }
        }
        let _done_guard = SignalOnDrop(reader_signal);
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = &buf[..n];
                    let active_client = {
                        let mut state = lock_shared(&reader_shared);
                        state.push_output(chunk);
                        state.client.clone()
                    };
                    if let Some(client) = active_client {
                        let mut stream = client.lock().unwrap_or_else(|e| e.into_inner());
                        if write_frame(&mut *stream, FRAME_OUTPUT, chunk).is_err() {
                            shutdown_ipc(&stream);
                        }
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    })?;

    // PTY child waiter thread: waits for final PTY output drain, notifies active client, triggers worker shutdown.
    let waiter_shared = Arc::clone(&shared);
    let waiter_pty = Arc::clone(&pty);
    let waiter_containment = Arc::clone(&containment);
    let waiter_reader_done = Arc::clone(&reader_done);
    let waiter_thread = thread::Builder::new().name("worker-pty-wait".to_owned()).spawn(move || {
        let status = root.wait().unwrap_or(ExitStatus::Code(1));
        waiter_containment.root_reaped();
        waiter_pty.close();
        // Give `reader_thread` a short bounded window to drain the shell's final output before `FRAME_EXITED`.
        let drain_deadline = Instant::now() + Duration::from_millis(250);
        let mut done = waiter_reader_done.0.lock().unwrap_or_else(|e| e.into_inner());
        while !*done {
            let Some(remaining) = drain_deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, timed_out) = waiter_reader_done.1.wait_timeout(done, remaining).unwrap_or_else(|e| e.into_inner());
            done = guard;
            if timed_out.timed_out() {
                break;
            }
        }
        drop(done);
        let client = {
            let mut state = lock_shared(&waiter_shared);
            state.exited = Some(status);
            state.exited_at = Some(Instant::now());
            let client = state.client.take();
            if client.is_some() || exit_retention.is_zero() {
                state.stopping = true;
            }
            client
        };
        if let Some(client) = client {
            let payload = encode_exit(status);
            let mut stream = client.lock().unwrap_or_else(|e| e.into_inner());
            let _ = write_frame(&mut *stream, FRAME_EXITED, &payload);
            shutdown_ipc(&stream);
        }
    })?;

    // Accept loop for daemon connections (reattaches across easyhubd restarts/upgrades).
    let active_handlers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let expected_token: Arc<str> = Arc::from(spec.auth_token.as_str());
    #[cfg(unix)]
    let mut last_socket_check = Instant::now();
    loop {
        {
            let mut state = lock_shared(&shared);
            if !state.stopping
                && state.delivering_exit == 0
                && let Some(exited_at) = state.exited_at
                && exited_at.elapsed() >= exit_retention
            {
                state.stopping = true;
            }
            if state.stopping {
                break;
            }
        }
        #[cfg(unix)]
        if last_socket_check.elapsed() >= SOCKET_HEALTH_CHECK_INTERVAL {
            use std::os::unix::fs::MetadataExt;
            last_socket_check = Instant::now();
            let owns_meta = fs::read(&meta_path).ok().as_deref() == Some(meta_bytes.as_slice());
            if owns_meta {
                let sock_path = Path::new(&bound_endpoint);
                let intact = fs::symlink_metadata(sock_path).is_ok_and(|meta| (meta.dev(), meta.ino()) == socket_dev_ino);
                if !intact {
                    let parent_ok = sock_path.parent().filter(|p| !p.as_os_str().is_empty()).is_none_or(|parent| ensure_owner_dir(parent).is_ok());
                    if parent_ok && let Ok((rebound, dev_ino)) = bind_socket_atomic(sock_path) {
                        listener = rebound;
                        socket_dev_ino = dev_ino;
                    }
                }
            }
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let current = active_handlers.load(Ordering::Acquire);
                if current >= MAX_CONCURRENT_IPC_HANDLERS {
                    shutdown_ipc(&stream);
                    continue;
                }
                let _ = stream.set_nonblocking(false);
                active_handlers.fetch_add(1, Ordering::AcqRel);
                let token = Arc::clone(&expected_token);
                let shared_c = Arc::clone(&shared);
                let pty_c = Arc::clone(&pty);
                let writer_c = Arc::clone(&writer);
                let containment_c = Arc::clone(&containment);
                let counter = Arc::clone(&active_handlers);
                if thread::Builder::new()
                    .name("worker-ipc-client".to_owned())
                    .spawn(move || {
                        handle_worker_client(stream, &token, child_pid, &shared_c, &pty_c, &writer_c, &containment_c);
                        counter.fetch_sub(1, Ordering::AcqRel);
                    })
                    .is_err()
                {
                    active_handlers.fetch_sub(1, Ordering::AcqRel);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    // Close the listening socket immediately before thread joins so probes on both Unix and
    // Windows TCP observe shutdown right away instead of queuing in the kernel backlog.
    drop(listener);
    if fs::read(&meta_path).ok().as_deref() == Some(meta_bytes.as_slice()) {
        let _ = fs::remove_file(&meta_path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fs::symlink_metadata(&bound_endpoint).is_ok_and(|meta| (meta.dev(), meta.ino()) == socket_dev_ino) {
            let _ = fs::remove_file(&bound_endpoint);
        }
    }
    let _ = waiter_thread.join();
    let _ = reader_thread.join();
    // Wait briefly for any in-flight IPC handler (e.g. post-exit ring + `FRAME_EXITED` delivery)
    // to finish flushing before the worker process exits.
    let handler_deadline = Instant::now() + WORKER_CONNECT_TIMEOUT;
    while active_handlers.load(Ordering::Acquire) > 0 && Instant::now() < handler_deadline {
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn handle_worker_client(
    mut stream: IpcStream,
    expected_token: &str,
    child_pid: u32,
    shared: &Arc<Mutex<WorkerShared>>,
    pty: &Arc<pty::Pty>,
    writer: &Arc<Mutex<Box<dyn Write + Send>>>,
    containment: &Arc<Containment>,
) {
    #[cfg(unix)]
    if verify_peer_uid(&stream).is_err() {
        shutdown_ipc(&stream);
        return;
    }
    let _ = stream.set_read_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WORKER_CONNECT_TIMEOUT));
    let Ok((first_kind, auth_payload)) = read_frame(&mut stream) else {
        shutdown_ipc(&stream);
        return;
    };
    let requested_from = match first_kind {
        FRAME_PROBE | FRAME_QUERY_FG_PGID => {
            if !ct_eq(&auth_payload, expected_token.as_bytes()) {
                shutdown_ipc(&stream);
                return;
            }
            0
        }
        FRAME_AUTH => {
            let Some((token_bytes, from_offset)) = decode_auth(&auth_payload) else {
                shutdown_ipc(&stream);
                return;
            };
            if !ct_eq(token_bytes, expected_token.as_bytes()) {
                shutdown_ipc(&stream);
                return;
            }
            from_offset
        }
        _ => {
            shutdown_ipc(&stream);
            return;
        }
    };
    if first_kind == FRAME_PROBE {
        let _ = write_frame(&mut stream, FRAME_PONG, &[]);
        shutdown_ipc(&stream);
        return;
    }
    if first_kind == FRAME_QUERY_FG_PGID {
        let pgid = if lock_shared(shared).exited.is_some() { None } else { pty.foreground_pgid().ok().flatten() };
        let payload = encode_fg_pgid(pgid);
        let _ = write_frame(&mut stream, FRAME_FG_PGID, &payload);
        shutdown_ipc(&stream);
        return;
    }
    let Ok(tx_stream) = stream.try_clone() else {
        shutdown_ipc(&stream);
        return;
    };
    let client_tx = Arc::new(Mutex::new(tx_stream));

    struct ExitDeliveryGuard<'a> {
        shared: &'a Mutex<WorkerShared>,
        active: bool,
    }
    impl Drop for ExitDeliveryGuard<'_> {
        fn drop(&mut self) {
            if self.active {
                let mut state = lock_shared(self.shared);
                state.delivering_exit = state.delivering_exit.saturating_sub(1);
            }
        }
    }

    // Lock `client_tx` BEFORE publishing it into `shared.client` so `reader_thread` / `waiter_thread`
    // can never race `FRAME_OUTPUT` or `FRAME_EXITED` ahead of `FRAME_WELCOME` + ring snapshot.
    let mut exit_guard = ExitDeliveryGuard { shared, active: false };
    let initial_exited = {
        let mut tx = client_tx.lock().unwrap_or_else(|e| e.into_inner());
        let (welcome_payload, snapshot, exited, previous) = {
            let mut state = lock_shared(shared);
            let exited = state.exited;
            let exited_wire = exited.map(|status| match status {
                ExitStatus::Code(c) => (c, 0),
                ExitStatus::Signal(s) => (0, s),
            });
            let (cursor, ring) = state.snapshot_from(requested_from);
            let welcome = encode_welcome(child_pid, state.cols, state.rows, exited_wire, cursor);
            let previous = if exited.is_some() {
                state.delivering_exit += 1;
                exit_guard.active = true;
                None
            } else {
                state.client.replace(Arc::clone(&client_tx))
            };
            (welcome, ring, exited, previous)
        };
        if let Some(previous) = previous {
            let prev = previous.lock().unwrap_or_else(|e| e.into_inner());
            shutdown_ipc(&prev);
        }
        if write_frame(&mut *tx, FRAME_WELCOME, &welcome_payload).is_err() {
            shutdown_ipc(&tx);
            drop(tx);
            clear_client_if_same(shared, &client_tx);
            return;
        }
        for chunk in snapshot.chunks(MAX_WORKER_FRAME_BYTES) {
            if write_frame(&mut *tx, FRAME_OUTPUT, chunk).is_err() {
                shutdown_ipc(&tx);
                drop(tx);
                clear_client_if_same(shared, &client_tx);
                return;
            }
        }
        if let Some(status) = exited {
            let payload = encode_exit(status);
            let delivered = write_frame(&mut *tx, FRAME_EXITED, &payload).is_ok();
            if delivered {
                lock_shared(shared).stopping = true;
            }
            shutdown_ipc(&tx);
        }
        exited
    };
    drop(exit_guard);
    if initial_exited.is_some() {
        shutdown_ipc(&stream);
        return;
    }

    loop {
        if lock_shared(shared).stopping {
            break;
        }
        match read_frame_poll(&mut stream, Duration::from_millis(200)) {
            Ok(None) => continue,
            Ok(Some((FRAME_INPUT, bytes))) => {
                let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
                let _ = w.write_all(&bytes).and_then(|()| w.flush());
            }
            Ok(Some((FRAME_RESIZE, bytes))) if bytes.len() == 4 => {
                let cols = u16::from_be_bytes([bytes[0], bytes[1]]).clamp(2, 500);
                let rows = u16::from_be_bytes([bytes[2], bytes[3]]).clamp(2, 200);
                let _ = pty.resize(PtySize { cols, rows });
                let mut state = lock_shared(shared);
                state.cols = cols;
                state.rows = rows;
            }
            Ok(Some((FRAME_PING, _))) => {
                let mut tx = client_tx.lock().unwrap_or_else(|e| e.into_inner());
                if write_frame(&mut *tx, FRAME_PONG, &[]).is_err() {
                    break;
                }
            }
            Ok(Some((FRAME_QUERY_FG_PGID, _))) => {
                let pgid = if lock_shared(shared).exited.is_some() { None } else { pty.foreground_pgid().ok().flatten() };
                let payload = encode_fg_pgid(pgid);
                let mut tx = client_tx.lock().unwrap_or_else(|e| e.into_inner());
                if write_frame(&mut *tx, FRAME_FG_PGID, &payload).is_err() {
                    break;
                }
            }
            Ok(Some((FRAME_DETACH, _))) => break,
            Ok(Some((FRAME_KILL, _))) => {
                lock_shared(shared).stopping = true;
                containment.kill();
                pty.close();
                break;
            }
            Ok(Some(_)) | Err(_) => break,
        }
    }

    clear_client_if_same(shared, &client_tx);
    shutdown_ipc(&stream);
}

fn clear_client_if_same(shared: &Mutex<WorkerShared>, target: &Arc<Mutex<IpcStream>>) {
    let mut state = lock_shared(shared);
    if state.client.as_ref().is_some_and(|current| Arc::ptr_eq(current, target)) {
        state.client = None;
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn tab_id_validation_rejects_traversal_and_oversize() {
        assert!(validate_tab_id("term_123_1").is_ok());
        assert!(validate_tab_id("session-terminal:abc_123:2").is_ok());
        assert!(validate_tab_id("").is_err());
        assert!(validate_tab_id("../escape").is_err());
        assert!(validate_tab_id("term/slash").is_err());
        assert!(validate_tab_id("term\\back").is_err());
        assert!(validate_tab_id(&"a".repeat(MAX_WORKER_TAB_ID_BYTES + 1)).is_err());
    }

    #[test]
    fn frame_codec_rejects_oversize_frames_fail_closed() {
        let mut bad_header = [0u8; 5];
        bad_header[0] = FRAME_OUTPUT;
        bad_header[1..5].copy_from_slice(&((MAX_WORKER_FRAME_BYTES as u32) + 1).to_be_bytes());
        let mut cursor = io::Cursor::new(bad_header);
        let err = read_frame(&mut cursor).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn ring_buffer_bounds_output_to_max_worker_ring_bytes() {
        assert_eq!(MAX_WORKER_RING_BYTES, 4 * 1024 * 1024);
        let mut shared = WorkerShared::new(80, 24);
        let first = vec![b'A'; MAX_WORKER_RING_BYTES];
        let second = vec![b'B'; 128];
        shared.push_output(&first);
        shared.push_output(&second);
        let snap = shared.snapshot_ring();
        assert_eq!(snap.len(), MAX_WORKER_RING_BYTES);
        assert!(snap.ends_with(&second));
        assert_eq!(snap[0], b'A');
    }

    #[test]
    fn ring_buffer_tracks_monotonic_offsets_and_skipped_bytes() {
        let mut shared = WorkerShared::new(80, 24);
        // Empty ring returns zeroed cursor.
        let (empty_cursor, empty_data) = shared.snapshot_from(0);
        assert_eq!(empty_cursor, ReplayCursor { from: 0, skipped: 0, end: 0 });
        assert!(empty_data.is_empty());

        // Write 100 bytes; delta from 40 skips 0 and returns bytes 40..100.
        shared.push_output(&(0u8..100).collect::<Vec<_>>());
        let (delta_cursor, delta_data) = shared.snapshot_from(40);
        assert_eq!(delta_cursor, ReplayCursor { from: 40, skipped: 0, end: 100 });
        assert_eq!(delta_data, (40u8..100).collect::<Vec<_>>());

        // Offset at or beyond end returns empty delta at end.
        let (caught_up, caught_data) = shared.snapshot_from(100);
        assert_eq!(caught_up, ReplayCursor { from: 100, skipped: 0, end: 100 });
        assert!(caught_data.is_empty());
        let (beyond, beyond_data) = shared.snapshot_from(999);
        assert_eq!(beyond, ReplayCursor { from: 100, skipped: 0, end: 100 });
        assert!(beyond_data.is_empty());

        // Evict 256 bytes past the 4 MiB ring to test skipped calculation and wrapped VecDeque slices.
        let fill = vec![b'X'; MAX_WORKER_RING_BYTES];
        let tail = vec![b'Y'; 156];
        shared.push_output(&fill);
        shared.push_output(&tail);
        let expected_end = (100 + MAX_WORKER_RING_BYTES + 156) as u64;
        let expected_ring_start = expected_end - MAX_WORKER_RING_BYTES as u64;
        assert_eq!(expected_ring_start, 256);

        let (evicted_cursor, evicted_data) = shared.snapshot_from(50);
        assert_eq!(evicted_cursor, ReplayCursor { from: 256, skipped: 206, end: expected_end });
        assert_eq!(evicted_data.len(), MAX_WORKER_RING_BYTES);
        assert!(evicted_data.ends_with(&tail));

        let (tail_cursor, tail_data) = shared.snapshot_from(expected_end - 156);
        assert_eq!(tail_cursor, ReplayCursor { from: expected_end - 156, skipped: 0, end: expected_end });
        assert_eq!(tail_data, tail);
    }

    #[test]
    fn auth_welcome_and_fg_pgid_codecs_preserve_legacy_and_fail_closed() {
        let token = "a".repeat(AUTH_TOKEN_HEX_LEN);
        // Legacy 64-byte AUTH decodes with from=0.
        let (dec_tok, dec_off) = decode_auth(token.as_bytes()).unwrap();
        assert_eq!(dec_tok, token.as_bytes());
        assert_eq!(dec_off, 0);
        // Extended 72-byte AUTH round-trips monotonic offset.
        let encoded_auth = encode_auth(&token, 0x0102_0304_0506_0708);
        let (dec_tok, dec_off) = decode_auth(&encoded_auth).unwrap();
        assert_eq!(dec_tok, token.as_bytes());
        assert_eq!(dec_off, 0x0102_0304_0506_0708);
        // Malformed lengths fail closed.
        assert!(decode_auth(&[0u8; 63]).is_none());
        assert!(decode_auth(&[0u8; 71]).is_none());

        // Extended 41-byte WELCOME round-trips ReplayCursor.
        let cursor = ReplayCursor { from: 1024, skipped: 128, end: 4096 };
        let encoded_welcome = encode_welcome(4321, 120, 40, Some((7, 0)), cursor);
        let (pid, cols, rows, exited, dec_cursor) = decode_welcome(&encoded_welcome).unwrap();
        assert_eq!((pid, cols, rows, exited, dec_cursor), (4321, 120, 40, Some(ExitStatus::Code(7)), cursor));
        // Legacy 17-byte WELCOME still decodes with zeroed ReplayCursor.
        let (pid, cols, rows, exited, dec_cursor) = decode_welcome(&encoded_welcome[..LEGACY_WELCOME_LEN]).unwrap();
        assert_eq!((pid, cols, rows, exited, dec_cursor), (4321, 120, 40, Some(ExitStatus::Code(7)), ReplayCursor::default()));
        // Invalid welcome length fails closed.
        assert!(decode_welcome(&encoded_welcome[..16]).is_err());

        // FG PGID codec round-trips None/Some and rejects invalid tags/lengths.
        assert_eq!(decode_fg_pgid(&encode_fg_pgid(None)).unwrap(), None);
        assert_eq!(decode_fg_pgid(&encode_fg_pgid(Some(98765))).unwrap(), Some(98765));
        assert!(decode_fg_pgid(&[2, 0, 0, 0, 1]).is_err());
        assert!(decode_fg_pgid(&[1, 0, 0]).is_err());
    }

    #[test]
    fn opt_in_env_and_exit_retention_respect_bounds() {
        let dir = Path::new("/tmp/eh-data");
        let exe = PathBuf::from("/usr/local/bin/easyhubd");
        assert!(DetachedWorkerConfig::from_opt_in_env_value(None, dir, exe.clone()).is_none());
        assert!(DetachedWorkerConfig::from_opt_in_env_value(Some("0"), dir, exe.clone()).is_none());
        assert!(DetachedWorkerConfig::from_opt_in_env_value(Some("false"), dir, exe.clone()).is_none());
        let cfg = DetachedWorkerConfig::from_opt_in_env_value(Some(" true "), dir, exe.clone()).unwrap();
        assert_eq!(cfg.dir, dir.join("terminal-workers"));
        assert_eq!(cfg.program, exe);
        assert_eq!(cfg.args, vec!["terminal-worker".to_owned()]);

        assert_eq!(effective_exit_retention(None, None), DEFAULT_WORKER_EXIT_RETENTION);
        assert_eq!(effective_exit_retention(Some(250), None), Duration::from_millis(250));
        assert_eq!(effective_exit_retention(None, Some("500")), Duration::from_millis(500));
        assert_eq!(effective_exit_retention(Some(999_999_999), None), MAX_WORKER_EXIT_RETENTION);
    }

    #[test]
    fn constant_time_token_comparison_matches_exact_bytes_only() {
        assert!(ct_eq(b"abcdef", b"abcdef"));
        assert!(!ct_eq(b"abcdef", b"abcdeg"));
        assert!(!ct_eq(b"abcdef", b"abcde"));
    }

    #[test]
    fn load_meta_and_list_live_workers_reject_escaped_endpoint_bad_token_and_oversize_files() {
        let dir = std::env::temp_dir().join(format!("eh-pw-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tab_id = "term_meta_check";
        let valid_token = "a".repeat(AUTH_TOKEN_HEX_LEN);

        // Escaped endpoint fails closed.
        let escaped = WorkerMeta {
            tab_id: tab_id.to_owned(),
            pid: 1,
            worker_pid: 2,
            cwd: "/tmp".to_owned(),
            shell: "sh".to_owned(),
            cols: 80,
            rows: 24,
            auth_token: valid_token.clone(),
            endpoint: "/tmp/evil.sock".to_owned(),
            created_at_ms: 1,
        };
        assert!(validate_meta(&dir, &escaped).is_err());
        fs::write(meta_path_for(&dir, tab_id), serde_json::to_vec(&escaped).unwrap()).unwrap();
        assert!(load_meta(&dir, tab_id).is_err());

        // Non-hex / short auth token fails closed.
        let bad_token = WorkerMeta {
            auth_token: "Z".repeat(AUTH_TOKEN_HEX_LEN),
            #[cfg(unix)]
            endpoint: socket_path_for(&dir, tab_id).to_string_lossy().into_owned(),
            #[cfg(not(unix))]
            endpoint: "127.0.0.1:4242".to_owned(),
            ..escaped.clone()
        };
        assert!(validate_meta(&dir, &bad_token).is_err());

        // Oversize meta file fails closed in load_meta and list_live_workers.
        fs::write(meta_path_for(&dir, tab_id), vec![b' '; MAX_WORKER_SPEC_BYTES + 16]).unwrap();
        assert!(load_meta(&dir, tab_id).is_err());
        let cfg = DetachedWorkerConfig { dir: dir.clone(), program: PathBuf::from("/bin/sh"), args: Vec::new() };
        assert!(list_live_workers(&cfg).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_auth_token_returns_distinct_valid_hex_tokens() {
        let a = generate_auth_token().unwrap();
        let b = generate_auth_token().unwrap();
        validate_auth_token(&a).unwrap();
        validate_auth_token(&b).unwrap();
        assert_ne!(a, b);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_owner_dir_rejects_symlinks_and_restricts_mode_to_0700() {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("eh-pw-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let target = base.join("real");
        fs::create_dir_all(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        ensure_owner_dir(&target).unwrap();
        let mode = fs::symlink_metadata(&target).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);

        let link = base.join("symlink-dir");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = ensure_owner_dir(&link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn bind_socket_atomic_publishes_0600_socket_and_peer_uid_matches_self() {
        use std::os::unix::fs::MetadataExt;

        let dir = std::env::temp_dir().join(format!("eh-pw-sock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        ensure_owner_dir(&dir).unwrap();
        let sock_path = socket_path_for(&dir, "term_atomic_test");

        let (listener, dev_ino) = bind_socket_atomic(&sock_path).unwrap();
        let meta = fs::symlink_metadata(&sock_path).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!((meta.dev(), meta.ino()), dev_ino);
        assert!(!sock_path.with_extension("bind").exists());

        let client = std::os::unix::net::UnixStream::connect(&sock_path).unwrap();
        listener.set_nonblocking(false).unwrap();
        let (server_stream, _) = listener.accept().unwrap();
        verify_peer_uid(&server_stream).unwrap();
        drop(client);
        drop(server_stream);
        drop(listener);

        let symlink_parent = dir.join("link-parent");
        std::os::unix::fs::symlink(&dir, &symlink_parent).unwrap();
        let err = bind_socket_atomic(&socket_path_for(&symlink_parent, "term_symlink_reject")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        let _ = fs::remove_dir_all(&dir);
    }
}

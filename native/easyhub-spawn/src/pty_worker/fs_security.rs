//! Filesystem security, owner-only atomic I/O, token validation, and Unix peer-UID checks for detached terminal workers.

use std::fs;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use super::protocol::AUTH_TOKEN_HEX_LEN;
use super::protocol::MAX_WORKER_SPEC_BYTES;
use super::protocol::MAX_WORKER_TAB_ID_BYTES;
use super::protocol::WORKER_CONNECT_TIMEOUT;
use super::protocol::WORKER_STARTUP_TIMEOUT;
use super::protocol::WorkerMeta;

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

pub(super) fn spec_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.spec.json", tab_file_stem(tab_id)))
}

pub(super) fn meta_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.meta.json", tab_file_stem(tab_id)))
}

fn ensure_lock_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.ensure.lock", tab_file_stem(tab_id)))
}

/// Acquires an exclusive advisory file lock per `(dir, tab_id)` so concurrent `Ensure` calls
/// serialize post-exit reclaim, spec publication, and startup-attach without racing on files.
pub(super) fn acquire_ensure_lock(dir: &Path, tab_id: &str) -> io::Result<fs::File> {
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
pub(super) fn socket_path_for(dir: &Path, tab_id: &str) -> PathBuf {
    dir.join(format!("{}.sock", tab_file_stem(tab_id)))
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

pub(super) fn generate_auth_token() -> io::Result<String> {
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

pub(super) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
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

pub(super) fn ensure_owner_dir(dir: &Path) -> io::Result<()> {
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
pub(super) fn verify_peer_uid(stream: &std::os::unix::net::UnixStream) -> io::Result<()> {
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
pub(super) fn bind_socket_atomic(sock_path: &Path) -> io::Result<(std::os::unix::net::UnixListener, (u64, u64))> {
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

pub(super) fn validate_auth_token(token: &str) -> io::Result<()> {
    if token.len() != AUTH_TOKEN_HEX_LEN || !token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid terminal worker auth token"));
    }
    Ok(())
}

pub(super) fn validate_endpoint(dir: &Path, tab_id: &str, endpoint: &str) -> io::Result<()> {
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

pub(super) fn validate_meta(dir: &Path, meta: &WorkerMeta) -> io::Result<()> {
    validate_tab_id(&meta.tab_id)?;
    validate_auth_token(&meta.auth_token)?;
    validate_endpoint(dir, &meta.tab_id, &meta.endpoint)?;
    Ok(())
}

pub(super) fn write_owner_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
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

pub(super) fn read_bounded_file(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut out = Vec::new();
    let mut limited = file.take((max_bytes + 1) as u64);
    limited.read_to_end(&mut out)?;
    if out.len() > max_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "worker metadata exceeds maximum byte bound"));
    }
    Ok(out)
}

pub(super) fn load_meta(dir: &Path, tab_id: &str) -> io::Result<WorkerMeta> {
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

pub(super) fn cleanup_stale_files(dir: &Path, tab_id: &str) {
    if validate_tab_id(tab_id).is_err() {
        return;
    }
    let _ = fs::remove_file(meta_path_for(dir, tab_id));
    let _ = fs::remove_file(spec_path_for(dir, tab_id));
    #[cfg(unix)]
    let _ = fs::remove_file(socket_path_for(dir, tab_id));
}

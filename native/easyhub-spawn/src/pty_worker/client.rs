//! Daemon-side handles (`DetachedRoot`, `DetachedPty`), worker attach/spawn, and discovery.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::PtySize;

use super::fs_security::acquire_ensure_lock;
use super::fs_security::cleanup_stale_files;
use super::fs_security::ct_eq;
use super::fs_security::ensure_owner_dir;
use super::fs_security::generate_auth_token;
use super::fs_security::load_meta;
use super::fs_security::meta_path_for;
use super::fs_security::read_bounded_file;
#[cfg(unix)]
use super::fs_security::socket_path_for;
use super::fs_security::spec_path_for;
use super::fs_security::validate_meta;
use super::fs_security::validate_tab_id;
use super::fs_security::write_owner_file_atomic;
use super::protocol::CLIENT_READ_QUEUE_MAX_BYTES;
use super::protocol::DetachedWorkerConfig;
use super::protocol::DetachedWorkerInfo;
use super::protocol::FRAME_AUTH;
use super::protocol::FRAME_DETACH;
use super::protocol::FRAME_EXITED;
use super::protocol::FRAME_FG_PGID;
use super::protocol::FRAME_INPUT;
use super::protocol::FRAME_KILL;
use super::protocol::FRAME_OUTPUT;
use super::protocol::FRAME_PONG;
use super::protocol::FRAME_PROBE;
use super::protocol::FRAME_QUERY_FG_PGID;
use super::protocol::FRAME_RESIZE;
use super::protocol::FRAME_WELCOME;
use super::protocol::IpcStream;
use super::protocol::MAX_SPEC_ARGS;
use super::protocol::MAX_SPEC_ENV;
use super::protocol::MAX_WORKER_FRAME_BYTES;
use super::protocol::MAX_WORKER_RING_BYTES;
use super::protocol::MAX_WORKER_SPEC_BYTES;
use super::protocol::ReplayCursor;
use super::protocol::WORKER_CONNECT_TIMEOUT;
use super::protocol::WORKER_STARTUP_TIMEOUT;
use super::protocol::WorkerMeta;
use super::protocol::WorkerSpec;
use super::protocol::connect_ipc;
use super::protocol::decode_exit;
use super::protocol::decode_fg_pgid;
use super::protocol::decode_welcome;
use super::protocol::encode_auth;
use super::protocol::read_frame;
use super::protocol::shutdown_ipc;
use super::protocol::write_frame;
use crate::detached::spawn_detached;
use crate::launch::Launch;
use crate::pty;
use crate::pty::PtyParts;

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

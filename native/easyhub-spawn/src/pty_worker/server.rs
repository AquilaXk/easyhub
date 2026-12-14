//! Detached terminal worker subprocess server loop and ring buffer.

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
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::PtySize;

#[cfg(unix)]
use super::fs_security::bind_socket_atomic;
use super::fs_security::ct_eq;
use super::fs_security::ensure_owner_dir;
use super::fs_security::meta_path_for;
use super::fs_security::now_ms;
use super::fs_security::read_bounded_file;
use super::fs_security::validate_auth_token;
#[cfg(unix)]
use super::fs_security::validate_endpoint;
use super::fs_security::validate_tab_id;
#[cfg(unix)]
use super::fs_security::verify_peer_uid;
use super::fs_security::write_owner_file_atomic;
use super::protocol::FRAME_AUTH;
use super::protocol::FRAME_DETACH;
use super::protocol::FRAME_EXITED;
use super::protocol::FRAME_FG_PGID;
use super::protocol::FRAME_INPUT;
use super::protocol::FRAME_KILL;
use super::protocol::FRAME_OUTPUT;
use super::protocol::FRAME_PING;
use super::protocol::FRAME_PONG;
use super::protocol::FRAME_PROBE;
use super::protocol::FRAME_QUERY_FG_PGID;
use super::protocol::FRAME_RESIZE;
use super::protocol::FRAME_WELCOME;
use super::protocol::IpcStream;
use super::protocol::MAX_CONCURRENT_IPC_HANDLERS;
use super::protocol::MAX_SPEC_ARGS;
use super::protocol::MAX_SPEC_ENV;
use super::protocol::MAX_WORKER_FRAME_BYTES;
use super::protocol::MAX_WORKER_RING_BYTES;
use super::protocol::MAX_WORKER_SPEC_BYTES;
use super::protocol::ReplayCursor;
#[cfg(unix)]
use super::protocol::SOCKET_HEALTH_CHECK_INTERVAL;
use super::protocol::WORKER_CONNECT_TIMEOUT;
use super::protocol::WORKER_EXIT_RETENTION_ENV;
use super::protocol::WorkerMeta;
use super::protocol::WorkerSpec;
use super::protocol::decode_auth;
use super::protocol::effective_exit_retention;
use super::protocol::encode_exit;
use super::protocol::encode_fg_pgid;
use super::protocol::encode_welcome;
use super::protocol::read_frame;
use super::protocol::read_frame_poll;
use super::protocol::shutdown_ipc;
use super::protocol::write_frame;
use crate::contain::Containment;
use crate::launch::Launch;
use crate::pty;
use crate::pty::PtyOwnership;
use crate::pty::PtyParts;

pub(super) struct WorkerShared {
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
    pub(super) fn new(cols: u16, rows: u16) -> Self {
        Self { ring: VecDeque::new(), total_bytes: 0, client: None, cols, rows, exited: None, exited_at: None, delivering_exit: 0, stopping: false }
    }

    pub(super) fn push_output(&mut self, bytes: &[u8]) {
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
    pub(super) fn snapshot_from(&self, requested_from: u64) -> (ReplayCursor, Vec<u8>) {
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
    pub(super) fn snapshot_ring(&self) -> Vec<u8> {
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

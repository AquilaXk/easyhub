//! Bounded per-process stdin input queue and UTF-8-boundary chunking.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;

use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::ProcessQueue;

/// `bytes` in pieces of at most `cap` bytes, each ending at a UTF-8 character boundary (a piece is cut inside a character only when
/// the character alone is longer than `cap`).
pub(super) fn pieces(bytes: &[u8], cap: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while rest.len() > cap {
        let mut end = cap;
        while end > 0 && (rest[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        if end == 0 {
            end = cap;
        }
        let (piece, tail) = rest.split_at(end);
        out.push(piece);
        rest = tail;
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Input accepted from callers and written to the process by its writer thread.
pub(super) struct InputQueue {
    state: Mutex<InputState>,
    ready: Condvar,
    /// Raised whenever queued bytes leave the queue (written, or dropped at shutdown), for
    /// callers waiting for room.
    pub(super) room: tokio::sync::Notify,
    pub(super) cap: usize,
    /// Held by a write for all of its pieces (see `write_input_wait`); fair, so waiting writers go in arrival order.
    pub(super) writer: Arc<tokio::sync::Mutex<()>>,
    /// Raised when the writer thread has written a chunk to the process, or stopped writing, for
    /// [`super::LocalProcessManager::write_input_whole`].
    written: tokio::sync::Notify,
}

pub(super) struct InputState {
    chunks: VecDeque<Vec<u8>>,
    pub(super) bytes: usize,
    pub(super) closing: bool,
    pub(super) dead: bool,
    /// No more writes are taken (a disposed terminal); the input stays open.
    pub(super) refused: bool,
    /// Bytes ever queued, and ever written to the process: a write is in the process's input once
    /// `written` reaches the `queued` it left.
    pub(super) queued: u64,
    written: u64,
    /// The writer thread's write failed (its OS error code, when it had one): nothing more is written.
    pub(super) failed: Option<Option<i32>>,
}

impl InputQueue {
    pub(super) fn new(cap: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(InputState {
                chunks: VecDeque::new(),
                bytes: 0,
                closing: false,
                dead: false,
                refused: false,
                queued: 0,
                written: 0,
                failed: None,
            }),
            ready: Condvar::new(),
            room: tokio::sync::Notify::new(),
            cap,
            writer: Arc::new(tokio::sync::Mutex::new(())),
            written: tokio::sync::Notify::new(),
        })
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, InputState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn push(&self, bytes: Vec<u8>) -> Result<(), ProcessError> {
        let mut state = self.lock();
        if state.closing || state.dead || state.refused || state.failed.is_some() {
            return Err(ProcessError::StdinClosed);
        }
        if state.bytes + bytes.len() > self.cap {
            return Err(ProcessError::Overloaded { queue: ProcessQueue::Input });
        }
        state.bytes += bytes.len();
        state.queued += bytes.len() as u64;
        state.chunks.push_back(bytes);
        drop(state);
        self.ready.notify_one();
        Ok(())
    }

    pub(super) fn close(&self) -> Result<(), ProcessError> {
        let mut state = self.lock();
        if state.closing || state.dead {
            return Err(ProcessError::StdinClosed);
        }
        state.closing = true;
        drop(state);
        self.ready.notify_one();
        // A write waiting for room ends with `StdinClosed` instead of holding the write side.
        self.room.notify_waiters();
        Ok(())
    }

    /// Refuses every later write, and ends a write waiting for room, without closing the process's input: what is queued is still written.
    pub(super) fn refuse(&self) {
        self.lock().refused = true;
        self.room.notify_waiters();
    }

    /// The process is gone: nothing more is written.
    pub(super) fn shutdown(&self) {
        let mut state = self.lock();
        state.dead = true;
        state.chunks.clear();
        state.bytes = 0;
        drop(state);
        self.ready.notify_one();
        self.room.notify_waiters();
        self.written.notify_waiters();
    }

    /// Resolves once every byte queued up to `mark` is written to the process; fails when the writer stopped before that
    /// (its write failed, or the process is gone).
    pub(super) async fn written_to(&self, mark: u64) -> Result<(), ProcessError> {
        loop {
            let mut written = std::pin::pin!(self.written.notified());
            // Registered before the state is read, so a write finished in between is not missed.
            written.as_mut().enable();
            {
                let state = self.lock();
                if state.written >= mark {
                    return Ok(());
                }
                if let Some(os_code) = state.failed {
                    return Err(ProcessError::Io { os_code });
                }
                if state.dead {
                    return Err(ProcessError::StdinClosed);
                }
            }
            written.await;
        }
    }

    pub(super) fn run(&self, mut sink: Box<dyn Write + Send>, end_tree: Option<Box<dyn FnOnce() + Send>>) {
        loop {
            let chunk = {
                let mut state = self.lock();
                loop {
                    if state.dead {
                        return;
                    }
                    if let Some(chunk) = state.chunks.pop_front() {
                        state.bytes -= chunk.len();
                        self.room.notify_waiters();
                        break chunk;
                    }
                    if state.closing {
                        return;
                    }
                    state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            };
            if let Err(error) = sink.write_all(&chunk).and_then(|()| sink.flush()) {
                // A broken pipe means the process let go of its input: nothing it could read is cut short, so letting go
                // here does not end it, and it exits as it means to.
                let end_tree = end_tree.filter(|_| error.kind() != std::io::ErrorKind::BrokenPipe);
                let Some(end_tree) = end_tree else {
                    self.lock().failed = Some(error.raw_os_error());
                    self.shutdown();
                    return;
                };
                {
                    let mut state = self.lock();
                    state.failed = Some(error.raw_os_error());
                    state.chunks.clear();
                    state.bytes = 0;
                }
                self.room.notify_waiters();
                self.written.notify_waiters();
                end_tree();
                // The process's exit shuts the queue (`dead`); the input stays open until then.
                let mut state = self.lock();
                while !state.dead {
                    state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                drop(state);
                drop(sink);
                return;
            }
            self.lock().written += chunk.len() as u64;
            self.written.notify_waiters();
        }
    }
}

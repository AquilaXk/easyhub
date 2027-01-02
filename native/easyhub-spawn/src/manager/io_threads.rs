//! Per-process reader, writer, output-drain, and exit-publishing threads.

use std::io::Read;
use std::io::Write;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::Weak;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use easyhub_core_api::domain::process::KillReason;
use easyhub_core_api::domain::process::OutputStream;
use easyhub_core_api::domain::process::ProcessExit;

use super::ExitHook;
#[cfg(feature = "core-test")]
use super::ExitWait;
use super::Inner;
use super::NODE_PTY_EOF;
use super::NODE_PTY_FLUSH;
use super::NodePtyExit;
use super::OutputFilter;
use super::input::InputQueue;
use super::proc::Proc;
use crate::feed::Feed;
use crate::pty::Root;

/// The output pipes that have not reached their end yet, and the signal for the last one.
pub(super) struct Drain {
    open: Mutex<usize>,
    done: Condvar,
    /// The same signal for an async wait.
    ended: tokio::sync::Notify,
}

impl Drain {
    pub(super) fn new(pipes: usize) -> Arc<Self> {
        Arc::new(Self { open: Mutex::new(pipes), done: Condvar::new(), ended: tokio::sync::Notify::new() })
    }

    fn finished(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        *open -= 1;
        if *open == 0 {
            self.done.notify_all();
            self.ended.notify_waiters();
        }
    }

    fn is_done(&self) -> bool {
        *self.open.lock().unwrap_or_else(|e| e.into_inner()) == 0
    }

    fn wait(&self, limit: Duration, parked: impl Fn() -> Duration) {
        let parked_before = parked();
        let started = Instant::now();
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        while *open > 0 {
            let waited = started.elapsed().saturating_sub(parked().saturating_sub(parked_before));
            let left = limit.saturating_sub(waited);
            if left.is_zero() {
                return;
            }
            open = self.done.wait_timeout(open, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// Counts a reader out of its [`Drain`] when its thread ends, however it ends.
pub(super) struct Reading(pub(super) Arc<Drain>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.finished();
    }
}

/// The most one read of a process's output takes: what one unfiltered push into its feed holds.
pub const OUTPUT_READ_BYTES: usize = 64 * 1024;

pub(super) fn read_loop(
    mut reader: Box<dyn Read + Send>,
    stream: OutputStream,
    feed: Weak<Feed>,
    mut filter: Option<Box<dyn OutputFilter>>,
    _reading: Reading,
) {
    let mut buffer = vec![0u8; OUTPUT_READ_BYTES];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => deliver_output(&feed, stream, &buffer[..n], &mut filter),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            // A closed pseudo-terminal reports an error where a pipe reports the end.
            Err(_) => break,
        }
    }
    if let (Some(feed), Some(filter)) = (feed.upgrade(), filter.as_mut()) {
        let bytes = filter.finish();
        feed.admit(stream, &bytes, || filter.admitted());
    }
}

fn deliver_output(feed: &Weak<Feed>, stream: OutputStream, bytes: &[u8], filter: &mut Option<Box<dyn OutputFilter>>) {
    let Some(feed) = feed.upgrade() else { return };
    if let Some(filter) = filter.as_mut() {
        let bytes = filter.filter(bytes);
        feed.admit(stream, &bytes, || filter.admitted());
    } else {
        feed.push_output(stream, bytes);
    }
}

/// [`read_loop`] for the framed scripted shell: one whole frame per output, of any length (a real PTY's output never comes here). A
/// broken frame is the stand-in's error, written to stderr; the output ends there.
#[cfg(feature = "scripted-shell")]
fn frame_loop(mut frames: crate::scripted::Frames, stream: OutputStream, feed: Weak<Feed>, mut filter: Option<Box<dyn OutputFilter>>, _reading: Reading) {
    loop {
        match frames.next_frame() {
            Ok(Some(frame)) => deliver_output(&feed, stream, &frame, &mut filter),
            Ok(None) => break,
            Err(error) => {
                eprintln!("easyhub scripted shell: {error}");
                break;
            }
        }
    }
    if let (Some(feed), Some(filter)) = (feed.upgrade(), filter.as_mut()) {
        let bytes = filter.finish();
        feed.admit(stream, &bytes, || filter.admitted());
    }
}

/// Waits for the root, then for the output to end (for at most [`super::ProcessConfig::output_drain`]; a [`NodePtyExit`] process: until
/// node-pty would have raised its exit), and publishes the exit as the last event.
pub(super) fn wait_and_finish(
    inner: Arc<Inner>,
    proc: Arc<Proc>,
    root: Root,
    drain: Arc<Drain>,
    on_exit: Option<ExitHook>,
    node_pty_exit: Option<NodePtyExit>,
) {
    let status = proc.wait_root(root);
    let reaped = status.is_ok();
    proc.feed.release_reader();
    end_output(&inner, &proc, &drain, node_pty_exit);
    publish_exit(&inner, &proc, status, reaped, on_exit);
}

fn end_output(inner: &Inner, proc: &Arc<Proc>, drain: &Drain, node_pty_exit: Option<NodePtyExit>) {
    let close = |proc: &Arc<Proc>| {
        let closing = Arc::clone(proc);
        let _ = thread::Builder::new().name("pty-close".to_owned()).spawn(move || {
            if let Some(pty) = &closing.pty {
                pty.close();
            }
        });
    };
    match node_pty_exit.filter(|_| cfg!(windows) && proc.pty.is_some()) {
        Some(rule) => {
            rule.runtime.block_on(node_pty_end(proc, drain));
            close(proc);
        }
        None => {
            if proc.pty.is_some() {
                close(proc);
            }
            drain.wait(inner.config.output_drain, || proc.feed.parked_time());
        }
    }
    if let Some(input) = &proc.input {
        input.shutdown();
    }
    if proc.pty.is_none() {
        proc.containment.settle_exit();
    }
}

fn publish_exit(
    inner: &Inner,
    proc: &Arc<Proc>,
    status: std::io::Result<easyhub_core_api::domain::process::ExitStatus>,
    reaped: bool,
    on_exit: Option<ExitHook>,
) {
    let status = status.unwrap_or(easyhub_core_api::domain::process::ExitStatus::Code(-1));
    let killed = {
        let mut life = proc.life();
        life.finalized = true;
        life.killed
    };
    #[cfg(feature = "core-test")]
    crate::testing::exit_window();
    let exit = ProcessExit { status, killed };
    if let Some(hook) = on_exit {
        // An event of its own, made under the feed's lock: what the hook orders after the output before the exit (a tab's end) and
        // before its line keeps that place for the feed's consumer.
        proc.feed.push_last_output(OutputStream::Pty, || hook(&exit));
    }
    proc.exit_order.store(inner.exit_counter.fetch_add(1, Ordering::AcqRel), Ordering::Release);
    let _ = proc.exit.set(exit);
    // The slot is free before the exit is announced, so a caller that saw the exit can spawn.
    inner.live.fetch_sub(1, Ordering::AcqRel);
    // The record is kept for replay and `list`, its emptied job is not (Node keeps nothing of a child after its exit).
    if !proc.containment.release_if_empty()
        && reaped
        && killed.is_none()
        && matches!(status, easyhub_core_api::domain::process::ExitStatus::Code(_))
        && proc.preserves_finished_survivors()
    {
        proc.containment.preserve_on_natural_exit();
    }
    proc.feed.push_exit(exit);
    inner.finished(proc, reaped);
}

/// Waits, from the root's end, until node-pty would have raised the terminal's exit (see [`NodePtyExit`]): [`NODE_PTY_FLUSH`] without
/// output, [`NODE_PTY_EOF`] after the output's end, or (once hung up) [`NODE_PTY_FLUSH`] after the hang-up, whichever comes first.
/// Each wait is counted, as [`Drain::wait`] counts the drain, without the time readers waited at the gate for the subscriber that
/// holds them: a holder that takes its output late is not quiet output, and still gets all of it before the exit.
async fn node_pty_end(proc: &Proc, drain: &Drain) {
    let hung_up = *proc.hung_up.lock().unwrap_or_else(|e| e.into_inner());
    // An anchor of a wait: when it began, and the readers' parked time then (sampled first, as `Drain::wait` samples it).
    let anchor = || {
        let parked = proc.feed.parked_time();
        (tokio::time::Instant::now(), parked)
    };
    let hung_up = hung_up.map(|at| (at, proc.feed.parked_time()));
    let mut quiet_from = anchor();
    let mut seen = proc.feed.pushed();
    let mut ended: Option<(tokio::time::Instant, Duration)> = None;
    loop {
        let pushed = proc.feed.changed().notified();
        let finished = drain.ended.notified();
        let mut pushed = std::pin::pin!(pushed);
        let mut finished = std::pin::pin!(finished);
        pushed.as_mut().enable();
        finished.as_mut().enable();
        let now = proc.feed.pushed();
        if now != seen {
            seen = now;
            quiet_from = anchor();
        }
        if ended.is_none() && drain.is_done() {
            ended = Some(anchor());
        }
        #[cfg(feature = "core-test")]
        proc.exit_wait.send_replace(ExitWait { waiting: true, quiet_from: seen, output_ended: ended.is_some() });
        let parked_now = proc.feed.parked_time();
        let due_of = |(at, parked_then): (tokio::time::Instant, Duration), wait: Duration| at + wait + parked_now.saturating_sub(parked_then);
        let due = [Some(due_of(quiet_from, NODE_PTY_FLUSH)), ended.map(|at| due_of(at, NODE_PTY_EOF)), hung_up.map(|at| due_of(at, NODE_PTY_FLUSH))]
            .into_iter()
            .flatten()
            .min()
            .expect("the quiet wait is always due");
        if tokio::time::Instant::now() >= due {
            return;
        }
        tokio::select! {
            () = tokio::time::sleep_until(due) => {}
            () = pushed => {}
            () = finished => {}
        }
    }
}

pub(super) fn start_readers(
    feed: &Arc<Feed>,
    readers: Vec<(OutputStream, Box<dyn Read + Send>)>,
    mut filter: Option<Box<dyn OutputFilter>>,
    drain: &Arc<Drain>,
    #[cfg(feature = "scripted-shell")] scripted: bool,
) -> std::io::Result<()> {
    for (stream, reader) in readers {
        let feed = Arc::downgrade(feed);
        let filter = filter.take();
        let reading = Reading(Arc::clone(drain));
        thread::Builder::new().name("io-pty-read".to_owned()).spawn(move || {
            #[cfg(feature = "scripted-shell")]
            if scripted {
                return frame_loop(crate::scripted::Frames::new(reader), stream, feed, filter, reading);
            }
            read_loop(reader, stream, feed, filter, reading)
        })?;
    }
    Ok(())
}

pub(super) fn start_writer(proc: &Arc<Proc>, input: Arc<InputQueue>, writer: Box<dyn Write + Send>) -> std::io::Result<()> {
    let end_tree: Option<Box<dyn FnOnce() + Send>> = proc.pty.is_none().then(|| {
        let proc = Arc::downgrade(proc);
        Box::new(move || {
            if let Some(proc) = proc.upgrade() {
                let _ = proc.kill_automatically(KillReason::Requested);
            }
        }) as Box<dyn FnOnce() + Send>
    });
    thread::Builder::new().name("io-pty-write".to_owned()).spawn(move || input.run(writer, end_tree)).map(drop)
}

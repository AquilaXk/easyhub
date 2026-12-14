//! Configuration, options, output filter, and Windows exit-timing types for [`super::LocalProcessManager`].

use std::time::Duration;

use easyhub_core_api::domain::process::ProcessExit;

/// `limits.maxProcesses`, the replay ring and the other bounds of one manager.
#[derive(Clone, Debug)]
pub struct ProcessConfig {
    /// Live processes the manager admits (`0` = uncapped; concurrency is bounded by shell admission).
    pub max_processes: u32,
    /// Replay ring of a process feed, and the most a subscriber may trail its reader.
    pub ring_bytes: usize,
    /// Exited processes kept for replay and `list`.
    pub retained_exits: usize,
    /// Input accepted but not yet written to a process.
    pub input_queue_bytes: usize,
    /// The shell a `CommandSpec::Shell` without a shell name runs under.
    pub default_shell: String,
    /// How long the exit waits for the output pipes after the root has ended. A descendant that
    /// inherited a pipe can hold it open long after the root is gone; once this has passed the
    /// exit is published with the output that arrived, and later output is dropped. Time a reader
    /// waits for the subscriber that holds it (its output is that subscriber's) is not counted.
    pub output_drain: Duration,
}

impl Default for ProcessConfig {
    fn default() -> Self {
        Self {
            max_processes: 0,
            ring_bytes: 4 * 1024 * 1024,
            retained_exits: 256,
            input_queue_bytes: 1024 * 1024,
            output_drain: Duration::from_millis(2_000),
            default_shell: if cfg!(windows) { "powershell.exe".to_owned() } else { "/bin/sh".to_owned() },
        }
    }
}

/// Rewrites a PTY's output on its reader thread before it reaches the feed (the terminal tab
/// layer strips shell-integration markers and decodes text here).
pub trait OutputFilter: Send {
    fn filter(&mut self, bytes: &[u8]) -> Vec<u8>;
    /// Output still held back when the stream ends.
    fn finish(&mut self) -> Vec<u8>;
    /// The chunk the last `filter` or `finish` returned is entering the feed (its flow gate let it in): called under the feed's lock,
    /// never for a chunk the feed drops. True when something now waits for the pump to take exactly this chunk (a terminal tab's
    /// activity change): the feed keeps the chunk an event of its own (see [`crate::feed::Feed::admit`]).
    fn admitted(&mut self) -> bool {
        false
    }
}

/// Runs on the process's waiter thread once the root has ended and its output pipes are finished
/// or [`ProcessConfig::output_drain`] has passed (a [`NodePtyExit`] process: when node-pty raised its exit), before the exit event is
/// published. The bytes it returns are the feed's last output (the terminal
/// tab's "[process exited …]" line).
pub type ExitHook = Box<dyn FnOnce(&ProcessExit) -> Vec<u8> + Send>;

/// How a PTY process connects to an external detached terminal worker (`crate::pty_worker`).
#[derive(Clone, Debug)]
pub enum DetachedWorkerMode {
    /// Reattach to an existing live worker for this handle, or spawn a new detached worker.
    Ensure(crate::pty_worker::DetachedWorkerConfig),
    /// Reattach only to an already-running detached worker (fails if not running).
    AttachOnly(crate::pty_worker::DetachedWorkerConfig),
    /// Reattach only to an already-running detached worker, resuming output from absolute byte offset `from_offset`.
    AttachFrom { config: crate::pty_worker::DetachedWorkerConfig, from_offset: u64 },
}

/// What a spawn needs beyond the domain request.
#[derive(Default)]
pub struct SpawnOptions {
    /// Replaces [`ProcessConfig::ring_bytes`] for this process.
    pub ring_bytes: Option<usize>,
    /// The output stays in the ring after the process has ended and its readers have left: a terminal tab's, which a client
    /// attaching later replays. Any other process's output is its reader's once the reader took it to the exit.
    pub replays_after_exit: bool,
    pub filter: Option<Box<dyn OutputFilter>>,
    pub on_exit: Option<ExitHook>,
    /// A terminal tab's exit, raised when node-pty raised it (see [`NodePtyExit`]) instead of after [`ProcessConfig::output_drain`].
    /// Only a Windows pseudo-console process uses it.
    pub node_pty_exit: Option<NodePtyExit>,
    /// When set on a PTY spawn, routes the PTY through an external detached worker that survives daemon shutdown/upgrade.
    pub detached_worker: Option<DetachedWorkerMode>,
    /// The process is the framed scripted shell (`crate::scripted::in_place_of`): its output reaches the feed one whole scripted frame per output (`frame_loop`).
    #[cfg(feature = "scripted-shell")]
    pub scripted_frames: bool,
}

/// When node-pty (the copy Node's desktop loaded) raised a Windows terminal's `exit`, which Node's terminal manager answered with the
/// held text, `activity.exit()` and the exit line (terminal-manager.ts:378-384). node-pty raises `exit` only when its output socket
/// closes (windowsTerminal.js `_socket.on('close')`), and that socket closes:
/// - [`NODE_PTY_FLUSH`] after the shell's own end, the wait starting again with each chunk that arrives after the end
///   (windowsPtyAgent.js `_$onProcessExit`, `_flushDataAndCleanUp`, `FLUSH_DATA_INTERVAL`), with no upper bound; the pseudo console
///   stays open meanwhile (node-pty closes it only in `kill`, conpty.cc `PtyKill`), so a process the shell left behind can still write;
/// - [`NODE_PTY_EOF`] after the console's output ends, which on a kill (`ClosePseudoConsole`) comes once its last client has gone: the
///   output's end reaches node-pty through its conout worker's pipe, which libuv shuts down after its 50 ms end-of-file wait
///   (`eof_timeout`, src/win/pipe.c);
/// - after a kill, [`NODE_PTY_FLUSH`] after the kill at most (windowsConoutConnection.js `dispose`, `_drainDataAndClose`).
///
/// Node's measured times: 1001-1008 ms after the shell's end with output 0, 999
/// and 1000 ms before it; 999.7-1001 ms after the last output that came after the end; 48.9-50.6 ms after a killed shell's end. The
/// wait runs on `runtime`'s clock (a test's paused clock moves only when the test advances it).
pub struct NodePtyExit {
    pub runtime: tokio::runtime::Handle,
}

/// node-pty's `FLUSH_DATA_INTERVAL` (windowsPtyAgent.js, windowsConoutConnection.js).
pub const NODE_PTY_FLUSH: Duration = Duration::from_millis(1000);
/// libuv's `eof_timeout` on a Windows pipe (src/win/pipe.c), between the console's output end and node-pty's socket end.
pub const NODE_PTY_EOF: Duration = Duration::from_millis(50);

/// What a [`NodePtyExit`] wait has seen. Tests only.
#[cfg(feature = "core-test")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExitWait {
    /// The wait has begun (the root has ended).
    pub waiting: bool,
    /// Output bytes in the feed when the quiet wait last started again.
    pub quiet_from: u64,
    /// The output has ended.
    pub output_ended: bool,
}

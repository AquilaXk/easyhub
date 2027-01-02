use std::io::Write;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use easyhub_core_api::domain::process::OutputStream;
use easyhub_core_api::domain::process::ProcessError;

use super::input::InputQueue;
use super::input::pieces;
use super::io_threads::Drain;
use super::io_threads::Reading;
use super::io_threads::read_loop;
use super::launch::denied_spawn_delay;
use crate::feed::Feed;

#[test]
fn a_blocked_pipe_reader_does_not_pin_evicted_replay_bytes() {
    struct Pipe(bool, mpsc::Sender<()>, mpsc::Receiver<()>);
    impl std::io::Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if !self.0 {
                self.0 = true;
                buf[..4].copy_from_slice(b"data");
                return Ok(4);
            }
            self.1.send(()).unwrap();
            self.2.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(0)
        }
    }
    let feed = Feed::new(4096);
    let probe = Arc::downgrade(&feed);
    let reader_feed = Arc::downgrade(&feed);
    let (entered, waiting) = mpsc::channel();
    let (release, hold) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        read_loop(Box::new(Pipe(false, entered, hold)), OutputStream::Stdout, reader_feed, None, Reading(Drain::new(1)));
    });
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(feed.pushed(), 4);
    drop(feed);
    let freed_while_pipe_open = probe.upgrade().is_none();
    release.send(()).unwrap();
    thread.join().unwrap();
    assert!(freed_while_pipe_open, "a parked pipe reader must not own replay");
}

/// `spawnShellWithRetry`: a refused PowerShell start waits 100, 300 and 700 ms and is then reported; nothing else is retried.
#[test]
fn a_refused_powershell_start_is_retried_three_times_on_windows_only() {
    let denied = ProcessError::PermissionDenied { program: "pwsh.exe".to_owned(), os_code: Some(5) };
    let missing = ProcessError::ProgramNotFound { program: "pwsh.exe".to_owned() };
    let delays: Vec<_> = (0..4).map(|n| denied_spawn_delay("pwsh.exe", &denied, n).map(|d| d.as_millis())).collect();
    if cfg!(windows) {
        assert_eq!(delays, [Some(100), Some(300), Some(700), None]);
        assert!(denied_spawn_delay(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", &denied, 0).is_some());
    } else {
        assert_eq!(delays, [None, None, None, None]);
    }
    assert_eq!(denied_spawn_delay("pwsh.exe", &missing, 0), None);
    assert_eq!(denied_spawn_delay("bash.exe", &denied, 0), None);
}

/// A write to a piped input that fails part way ends the process's tree before the input is let go, and the input is let
/// go only once the process is gone: the reader never sees an end of input after a part of what was written.
#[test]
fn a_write_that_fails_part_way_ends_the_tree_before_the_input_is_let_go() {
    let log = write_failing_with(std::io::ErrorKind::Other);
    assert_eq!(log, ["tree ended", "input let go"]);
}

/// A broken pipe is the process letting go of its input: the input is let go and the tree is not ended.
#[test]
fn a_broken_pipe_lets_go_of_the_input_without_ending_the_tree() {
    let log = write_failing_with(std::io::ErrorKind::BrokenPipe);
    assert_eq!(log, ["input let go"]);
}

/// What happens when a piped input's write fails with `kind` after 4 bytes: the tree ended, the input let go, in order.
fn write_failing_with(kind: std::io::ErrorKind) -> Vec<&'static str> {
    /// Takes the first 4 bytes, then fails with its kind; records when it is dropped (the input closed).
    struct Breaks(Arc<Mutex<Vec<&'static str>>>, usize, std::io::ErrorKind);
    impl Write for Breaks {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.1 >= 4 {
                return Err(std::io::Error::from(self.2));
            }
            let n = buf.len().min(4 - self.1);
            self.1 += n;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Drop for Breaks {
        fn drop(&mut self) {
            self.0.lock().unwrap().push("input let go");
        }
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let input = InputQueue::new(1 << 20);
    input.push(b"0123456789".to_vec()).unwrap();
    input.close().unwrap();
    let (ended_tx, ended) = mpsc::channel();
    let end_log = Arc::clone(&log);
    let writer = {
        let input = Arc::clone(&input);
        let sink = Box::new(Breaks(Arc::clone(&log), 0, kind));
        std::thread::spawn(move || {
            input.run(
                sink,
                Some(Box::new(move || {
                    end_log.lock().unwrap().push("tree ended");
                    let _ = ended_tx.send(());
                })),
            );
        })
    };
    if kind != std::io::ErrorKind::BrokenPipe {
        ended.recv_timeout(std::time::Duration::from_secs(60)).expect("the failed write ended the tree");
        // The process's exit, after which the input is let go.
        input.shutdown();
    }
    writer.join().unwrap();
    // The writer thread is gone, and with it the sink and the end-of-tree callback that shared the log.
    Arc::try_unwrap(log).expect("the log has no other owner").into_inner().unwrap()
}

/// Pieces end between characters: a two-byte and a four-byte character on a piece's edge go whole into the next piece; a character
/// longer than the cap alone is the only cut inside one.
#[test]
fn input_pieces_end_between_characters() {
    let text = "aé😀b".as_bytes();
    assert_eq!(pieces(text, 2), vec![&b"a"[..], "é".as_bytes(), &[0xF0, 0x9F], &[0x98, 0x80], b"b"]);
    assert_eq!(pieces(text, 4), vec!["aé".as_bytes(), "😀".as_bytes(), b"b"]);
    assert_eq!(pieces(text, 8), vec![text]);
}

/// A terminal tab's exit raised when node-pty raised it (`NodePtyExit`), on a paused clock only the tests move.
#[cfg(all(feature = "core-test", windows))]
mod node_pty_exit {
    use std::sync::mpsc;
    use std::time::Duration;

    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::OutputStream;
    use easyhub_core_api::domain::process::ProcessEvent;
    use easyhub_core_api::domain::process::ProcessManager;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::PtySize;
    use easyhub_core_api::domain::process::SpawnRequest;
    use easyhub_protocol::ProcessHandle;

    use super::super::LocalProcessManager;
    use super::super::NODE_PTY_EOF;
    use super::super::NODE_PTY_FLUSH;
    use super::super::NodePtyExit;
    use super::super::ProcessConfig;
    use super::super::SpawnOptions;

    const DEADLINE: Duration = Duration::from_secs(60);

    /// `fut`'s value, or a failure naming `what` once [`DEADLINE`] has passed on the wall clock. The deadline waits on the blocking
    /// pool, which also keeps the paused clock from moving by itself meanwhile: only the test's `advance` moves it.
    async fn within<T>(what: &str, fut: impl std::future::Future<Output = T>) -> T {
        let (_alive, timer) = mpsc::channel::<()>();
        let deadline = tokio::task::spawn_blocking(move || {
            let _ = timer.recv_timeout(DEADLINE);
        });
        tokio::select! {
            value = fut => value,
            _ = deadline => panic!("never happened within {DEADLINE:?}: {what}"),
        }
    }

    /// A Windows PowerShell on a pseudo console running `script`, its exit hook telling `ended` when it runs.
    async fn shell(name: &str, script: &str) -> (LocalProcessManager, ProcessHandle, mpsc::Receiver<()>) {
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        let handle = ProcessHandle::from(format!("node-pty-exit-{name}-{}", std::process::id()));
        let (ended, end) = mpsc::channel();
        let mut args = vec!["-NoProfile".to_owned()];
        if !script.is_empty() {
            args.extend(["-Command".to_owned(), script.to_owned()]);
        }
        manager
            .spawn_with(
                SpawnRequest {
                    handle: handle.clone(),
                    command: CommandSpec::Argv { program: "powershell.exe".to_owned(), args },
                    cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                    env: EnvSpec { inherit: true, ..EnvSpec::default() },
                    pty: Some(PtySize { cols: 80, rows: 24 }),
                    stdin_piped: true,
                    output: OutputMode::Merged,
                    owner: ProcessOwner::Internal,
                    time_limit: None,
                    no_child_processes: false,
                    sandbox: None,
                },
                SpawnOptions {
                    on_exit: Some(Box::new(move |_| {
                        let _ = ended.send(());
                        Vec::new()
                    })),
                    node_pty_exit: Some(NodePtyExit { runtime: tokio::runtime::Handle::current() }),
                    ..SpawnOptions::default()
                },
            )
            .await
            .unwrap();
        (manager, handle, end)
    }

    async fn output_until(manager: &LocalProcessManager, handle: &ProcessHandle, text: &str) {
        let mut events = manager.subscribe(handle, Some(0)).unwrap();
        let mut seen = String::new();
        within(&format!("the shell wrote {text:?}"), async {
            while !seen.contains(text) {
                match events.next().await {
                    Some(ProcessEvent::Output { bytes, .. }) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                    other => panic!("output, not {other:?}"),
                }
            }
        })
        .await;
    }

    /// The exit hook has not run (`false`) or runs within the deadline (`true`).
    fn ended(end: &mpsc::Receiver<()>, expected: bool) {
        if expected {
            end.recv_timeout(DEADLINE).expect("the exit was raised");
        } else {
            assert_eq!(end.try_recv(), Err(mpsc::TryRecvError::Empty), "the exit was raised early");
        }
    }

    /// The shell writes, then ends `before` after that: its exit is raised [`NODE_PTY_FLUSH`] after its end, not counted from its
    /// output (Node: 1001-1008 ms after the end with output 0, 999 and 1000 ms before it, exit-timing.json).
    async fn a_natural_exit_comes_a_flush_after_the_end(before: Duration) {
        // A key read without echo: the console draws nothing more.
        let (manager, handle, end) = shell("natural", "[Console]::Out.Write('x'); $null = [Console]::ReadKey($true); exit 3").await;
        output_until(&manager, &handle, "x").await;
        tokio::time::advance(before).await;
        let mut wait = manager.exit_wait(&handle).unwrap();
        manager.write_input(&handle, b"k".to_vec()).unwrap();
        within("the shell ended", wait.wait_for(|wait| wait.waiting)).await.unwrap();
        tokio::time::advance(NODE_PTY_FLUSH - Duration::from_millis(1)).await;
        ended(&end, false);
        tokio::time::advance(Duration::from_millis(1)).await;
        ended(&end, true);
    }

    #[tokio::test(start_paused = true)]
    async fn a_natural_exit_with_output_right_before_it_comes_a_flush_after_the_end() {
        a_natural_exit_comes_a_flush_after_the_end(Duration::ZERO).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_natural_exit_with_output_999_ms_before_it_comes_a_flush_after_the_end() {
        a_natural_exit_comes_a_flush_after_the_end(Duration::from_millis(999)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_natural_exit_with_output_1000_ms_before_it_comes_a_flush_after_the_end() {
        a_natural_exit_comes_a_flush_after_the_end(Duration::from_millis(1000)).await;
    }

    /// Output after the shell's end (a process it left behind still writing) starts the wait again, each chunk: the exit is raised
    /// [`NODE_PTY_FLUSH`] after the last (Node: 999.7-1001 ms after the last output that came after the end, exit-timing.json).
    #[tokio::test(start_paused = true)]
    async fn output_after_the_end_starts_the_wait_again() {
        let (manager, handle, end) = shell("during", "[Console]::Out.Write('x'); $null = [Console]::ReadKey($true); exit 3").await;
        output_until(&manager, &handle, "x").await;
        let mut wait = manager.exit_wait(&handle).unwrap();
        manager.write_input(&handle, b"k".to_vec()).unwrap();
        within("the shell ended", wait.wait_for(|wait| wait.waiting)).await.unwrap();
        let feed = manager.feed_of(&handle).unwrap();
        for _ in 0..2 {
            tokio::time::advance(Duration::from_millis(500)).await;
            feed.push_output(OutputStream::Pty, b"y");
            let pushed = feed.pushed();
            within("the wait saw the chunk", wait.wait_for(|wait| wait.quiet_from == pushed)).await.unwrap();
        }
        tokio::time::advance(NODE_PTY_FLUSH - Duration::from_millis(1)).await;
        ended(&end, false);
        tokio::time::advance(Duration::from_millis(1)).await;
        ended(&end, true);
    }

    /// A killed shell (the terminal closed, as node-pty's `kill`): the exit is raised [`NODE_PTY_EOF`] after the console's output ends
    /// (Node: 48.9-50.6 ms after the killed shell's end).
    #[tokio::test(start_paused = true)]
    async fn a_killed_shells_exit_comes_an_eof_wait_after_its_output_ends() {
        let (manager, handle, end) = shell("kill", "").await;
        output_until(&manager, &handle, "PS ").await;
        let mut wait = manager.exit_wait(&handle).unwrap();
        let _hung = manager.hang_up(&handle).unwrap();
        within("the console's output ended", wait.wait_for(|wait| wait.output_ended)).await.unwrap();
        tokio::time::advance(NODE_PTY_EOF - Duration::from_millis(1)).await;
        ended(&end, false);
        tokio::time::advance(Duration::from_millis(1)).await;
        ended(&end, true);
    }
}

/// What a finished command left running ends with the manager's shutdown, as a Windows job's members do.
#[cfg(all(feature = "core-test", any(target_os = "linux", target_os = "macos")))]
mod leftovers {
    use std::io::Read;
    use std::os::unix::ffi::OsStrExt;
    use std::time::Duration;

    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessEvent;
    use easyhub_core_api::domain::process::ProcessManager;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    use easyhub_protocol::ProcessHandle;

    use super::super::LocalProcessManager;
    use super::super::ProcessConfig;

    const WAIT: Duration = Duration::from_secs(60);

    /// `sh -c "server &"`: the shell ends at once, its exit is published, and the server it started stays in its group. The
    /// server holds a FIFO open, so a read of it ends exactly when the server does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_shutdown_ends_what_a_finished_command_left_in_its_group() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("easyhub-spawn-leftover-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let fifo = dir.join("held");
        let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        let handle = ProcessHandle::from(format!("leftover-{}", std::process::id()));
        let script = format!("sleep 90 >/dev/null 2>&1 3>'{}' & echo CHILD=$!", fifo.display());
        manager
            .spawn(SpawnRequest {
                handle: handle.clone(),
                command: CommandSpec::Shell { script, shell: None },
                cwd: AbsPath::new(dir.clone()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: ProcessOwner::Internal,
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            })
            .await
            .unwrap();
        let mut events = manager.subscribe(&handle, Some(0)).unwrap();
        let mut out = Vec::new();
        while let ProcessEvent::Output { bytes, .. } =
            tokio::time::timeout(WAIT, events.next()).await.expect("the shell's exit is published").expect("the feed is open")
        {
            out.extend(bytes);
        }
        let printed = String::from_utf8_lossy(&out).into_owned();
        let server: libc::pid_t = printed.split("CHILD=").nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|pid| pid.parse().ok()).unwrap();
        // Returns once the server has opened the FIFO for writing.
        let opened = tokio::task::spawn_blocking({
            let fifo = fifo.clone();
            move || std::fs::File::open(fifo)
        });
        let mut held = tokio::time::timeout(WAIT, opened).await.unwrap().unwrap().unwrap();
        manager.shutdown().await;
        let read = tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || held.read(&mut [0u8; 1]))).await;
        let ended = matches!(read, Ok(Ok(Ok(0))));
        if !ended {
            unsafe { libc::kill(server, libc::SIGKILL) };
        }
        std::fs::remove_file(&fifo).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        assert!(ended, "the server outlived the shutdown: {read:?}");
    }

    /// A finished user-requested tool command's background server survives `LocalProcessManager::shutdown()`,
    /// while an unfinished tool command still terminates cleanly on shutdown.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn finished_tool_background_server_survives_shutdown_while_unfinished_tool_terminates() {
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        let finished_handle = ProcessHandle::from(format!("tool-finished-{}", std::process::id()));
        let unfinished_handle = ProcessHandle::from(format!("tool-unfinished-{}", std::process::id()));
        let tool_owner = || ProcessOwner::Tool {
            thread_id: easyhub_protocol::ThreadId::from("thr-detach"),
            tool_call_id: easyhub_protocol::ToolCallId::from("call-detach"),
        };

        // 1. Finished tool command that launches a background server and exits cleanly.
        manager
            .spawn(SpawnRequest {
                handle: finished_handle.clone(),
                command: CommandSpec::Shell { script: "sleep 60 >/dev/null 2>&1 & echo CHILD=$!".to_owned(), shell: None },
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: tool_owner(),
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            })
            .await
            .unwrap();
        let mut events = manager.subscribe(&finished_handle, Some(0)).unwrap();
        let mut out = Vec::new();
        while let ProcessEvent::Output { bytes, .. } = tokio::time::timeout(WAIT, events.next()).await.expect("finished tool exits").expect("feed open") {
            out.extend(bytes);
        }
        let printed = String::from_utf8_lossy(&out);
        let server_pid: u32 =
            printed.split("CHILD=").nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|pid| pid.parse().ok()).expect("background server pid");

        // 2. Unfinished tool command still running when shutdown occurs.
        let unfinished = manager
            .spawn(SpawnRequest {
                handle: unfinished_handle.clone(),
                command: CommandSpec::Shell { script: "exec sleep 60".to_owned(), shell: None },
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: tool_owner(),
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            })
            .await
            .unwrap();

        manager.shutdown().await;

        let server_alive = crate::pid_probe::is_pid_running(server_pid, None);
        let unfinished_alive = crate::pid_probe::is_pid_running(unfinished.pid, None);
        // Clean up the surviving background server we spawned for this test.
        // SAFETY: cleanup signal to the test background server spawned above.
        unsafe { libc::kill(server_pid as libc::pid_t, libc::SIGKILL) };

        assert!(server_alive, "background server from finished tool command must survive shutdown");
        assert!(!unfinished_alive, "unfinished tool command must terminate cleanly on shutdown");
    }
}

#[cfg(feature = "core-test")]
mod spawn_cancellable_tests {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessError;
    use easyhub_core_api::domain::process::ProcessManager;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    use easyhub_protocol::ProcessHandle;
    use easyhub_rt::Backend;
    use easyhub_rt::LaneToken;
    use tokio_util::sync::CancellationToken;

    use super::super::LocalProcessManager;
    use super::super::ProcessConfig;

    fn long_sleep_command() -> CommandSpec {
        #[cfg(windows)]
        {
            CommandSpec::Shell { script: "ping -n 40 127.0.0.1 >nul".to_owned(), shell: None }
        }
        #[cfg(not(windows))]
        {
            CommandSpec::Shell { script: "sleep 40".to_owned(), shell: None }
        }
    }

    fn spawn_request_with_command(handle: &ProcessHandle, command: CommandSpec) -> SpawnRequest {
        SpawnRequest {
            handle: handle.clone(),
            command,
            cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
            env: EnvSpec { inherit: true, ..EnvSpec::default() },
            pty: None,
            stdin_piped: true,
            output: OutputMode::Separate,
            owner: ProcessOwner::Internal,
            time_limit: None,
            no_child_processes: false,
            sandbox: None,
        }
    }

    fn spawn_request(handle: &ProcessHandle) -> SpawnRequest {
        spawn_request_with_command(handle, long_sleep_command())
    }

    #[test]
    fn spawn_subscribed_cancellable_cancels_queued_spawn_promptly() {
        let mut cfg = easyhub_rt::exec::RtConfig::for_cores(1);
        cfg.spawn_io.threads = 1;
        cfg.spawn_io.max_threads = 1;
        let (executors, tokens) = easyhub_rt::exec::boot(cfg).expect("boot");
        let rt = executors.handle(easyhub_rt::TaskClass::Work);
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let blocker_token = CancellationToken::new();
        let blocker = tokens
            .spawn_io
            .submit(&blocker_token, move |_lane| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
            })
            .expect("submit blocker");
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("spawn_io worker entered");

        rt.block_on(async {
            let manager = LocalProcessManager::new(tokens.spawn_io, ProcessConfig::default());
            let handle = ProcessHandle::from(format!("queued-cancel-{}", std::process::id()));
            let cancel = CancellationToken::new();
            let spawn_cancel = cancel.clone();
            let mut task = tokio::spawn({
                let manager = manager.clone();
                let req = spawn_request(&handle);
                async move { manager.spawn_subscribed_cancellable(req, spawn_cancel).await }
            });

            // Give the task a moment to enqueue behind the blocked worker.
            easyhub_rt::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();

            let result = tokio::time::timeout(Duration::from_secs(2), &mut task)
                .await
                .expect("queued spawn_subscribed_cancellable must cancel promptly")
                .expect("spawn task joined");
            assert_eq!(result.err(), Some(ProcessError::Revoked));
            assert_eq!(manager.live(), 0);
            assert!(manager.list().is_empty());
        });

        let _ = release_tx.send(());
        rt.block_on(async {
            let _ = blocker.await;
        });
        drop(executors);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn spawn_subscribed_cancellable_waits_for_running_launch_kill_and_exit() {
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        let handle = ProcessHandle::from(format!("inflight-cancel-{}", std::process::id()));
        let cancel = CancellationToken::new();

        crate::testing::arm_launch_window();
        let spawn_task = tokio::spawn({
            let manager = manager.clone();
            let req = spawn_request(&handle);
            let cancel = cancel.clone();
            async move { manager.spawn_subscribed_cancellable(req, cancel).await }
        });

        tokio::task::spawn_blocking(crate::testing::wait_launch_window_entered).await.unwrap();
        cancel.cancel();

        // While launch_process is still running on the worker thread, spawn_subscribed_cancellable must NOT return early.
        easyhub_rt::time::sleep(Duration::from_millis(60)).await;
        assert!(!spawn_task.is_finished(), "in-flight launch must finish, kill, and wait for exit before returning");

        crate::testing::release_launch_window();

        let result = tokio::time::timeout(Duration::from_secs(10), spawn_task)
            .await
            .expect("cancelled running launch must complete after kill and exit")
            .expect("spawn task joined");
        assert_eq!(result.err(), Some(ProcessError::Revoked));

        let info = manager.info(&handle).expect("committed child record exists");
        assert!(info.exit.is_some(), "child must have already exited before spawn_subscribed_cancellable returned");
        assert_eq!(manager.live(), 0, "no live child may remain after cancelled spawn returns");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn spawn_subscribed_cancellable_cancel_does_not_kill_reused_handle() {
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        let handle = ProcessHandle::from(format!("reuse-cancel-{}", std::process::id()));
        let cancel_a = CancellationToken::new();

        let quick_exit = spawn_request_with_command(&handle, CommandSpec::Shell { script: "exit 0".to_owned(), shell: None });

        crate::testing::arm_answer_window();
        let spawn_a = tokio::spawn({
            let manager = manager.clone();
            let cancel = cancel_a.clone();
            async move { manager.spawn_subscribed_cancellable(quick_exit, cancel).await }
        });

        tokio::task::spawn_blocking(crate::testing::wait_answer_window_entered).await.unwrap();

        // Wait until process A has exited while spawn_a is still parked before answering.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if manager.info(&handle).is_ok_and(|info| info.exit.is_some()) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "process A did not exit in time");
            easyhub_rt::time::sleep(Duration::from_millis(15)).await;
        }

        // Launch process B reusing the exact same handle while A's spawn caller is still pending.
        let spawned_b = manager.spawn(spawn_request(&handle)).await.expect("process B should reuse exited handle");
        assert!(manager.info(&handle).is_ok_and(|info| info.pid == spawned_b.pid && info.exit.is_none()));

        cancel_a.cancel();
        crate::testing::release_answer_window();

        let result_a = tokio::time::timeout(Duration::from_secs(10), spawn_a).await.expect("cancelled spawn A must finish").expect("spawn A task joined");
        assert_eq!(result_a.err(), Some(ProcessError::Revoked));

        let info_b = manager.info(&handle).expect("process B record must still exist");
        assert_eq!(info_b.pid, spawned_b.pid);
        assert!(info_b.exit.is_none(), "cancelling A must never kill unrelated process B reusing the same handle");
        assert_eq!(manager.live(), 1, "process B must remain live");

        let _ = manager.kill(&handle);
        manager.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn spawn_subscribed_cancellable_kills_descendant_after_root_already_exited() {
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        let handle = ProcessHandle::from(format!("descendant-cancel-{}", std::process::id()));
        let cancel = CancellationToken::new();

        let launcher = spawn_request_with_command(
            &handle,
            if cfg!(windows) {
                CommandSpec::Shell {
                    script: "$p = Start-Process ping -ArgumentList '-n','90','127.0.0.1' -PassThru -WindowStyle Hidden; \
                             Write-Output \"CHILD=$($p.Id)\""
                        .to_owned(),
                    shell: Some("powershell".to_owned()),
                }
            } else {
                CommandSpec::Shell { script: "sleep 90 >/dev/null 2>&1 & echo CHILD=$!".to_owned(), shell: None }
            },
        );

        crate::testing::arm_answer_window();
        let spawn_task = tokio::spawn({
            let manager = manager.clone();
            let cancel = cancel.clone();
            async move { manager.spawn_subscribed_cancellable(launcher, cancel).await }
        });

        tokio::task::spawn_blocking(crate::testing::wait_answer_window_entered).await.unwrap();

        // Wait until the launcher root has exited while leaving its background descendant alive.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if manager.info(&handle).is_ok_and(|info| info.exit.is_some()) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "launcher root did not exit in time");
            easyhub_rt::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!manager.inner.table().owned.is_empty(), "background descendant must still be tracked in containment before cancel");

        cancel.cancel();
        crate::testing::release_answer_window();

        let result = tokio::time::timeout(Duration::from_secs(15), spawn_task)
            .await
            .expect("cancelled launch with exited root must terminate descendants and return")
            .expect("spawn task joined");
        assert_eq!(result.err(), Some(ProcessError::Revoked));
        assert!(
            manager.inner.table().owned.is_empty(),
            "cancelled spawn must kill surviving descendants and wait for empty containment before returning Revoked"
        );
        assert_eq!(manager.live(), 0);

        manager.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn spawn_subscribed_cancellable_returns_cleanup_incomplete_when_descendant_survives() {
        let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, ProcessConfig::default());
        manager.inner.force_surviving_descendant.store(true, Ordering::Release);
        let handle = ProcessHandle::from(format!("surviving-descendant-cancel-{}", std::process::id()));
        let cancel = CancellationToken::new();

        crate::testing::arm_launch_window();
        let spawn_task = tokio::spawn({
            let manager = manager.clone();
            let req = spawn_request(&handle);
            let cancel = cancel.clone();
            async move { manager.spawn_subscribed_cancellable(req, cancel).await }
        });

        tokio::task::spawn_blocking(crate::testing::wait_launch_window_entered).await.unwrap();
        cancel.cancel();
        crate::testing::release_launch_window();

        let result = tokio::time::timeout(Duration::from_secs(10), spawn_task)
            .await
            .expect("cancelled launch must settle after forced-kill waits")
            .expect("spawn task joined");
        assert_eq!(
            result.err(),
            Some(ProcessError::CleanupIncomplete),
            "cancellation must not return Revoked when a surviving descendant still occupies containment"
        );
        assert!(!manager.inner.table().owned.is_empty(), "ownership record must remain retained while containment is not empty");

        // Verify !reaped also yields CleanupIncomplete and keeps ownership, whereas (true, true) prunes and returns Revoked.
        let proc = manager.inner.lookup(&handle).expect("committed proc record");
        assert_eq!(manager.finalize_cancelled_launch(&proc, false, true), ProcessError::CleanupIncomplete);
        assert!(!manager.inner.table().owned.is_empty());
        assert_eq!(manager.finalize_cancelled_launch(&proc, true, true), ProcessError::Revoked);
        assert!(manager.inner.table().owned.is_empty());

        manager.inner.force_surviving_descendant.store(false, Ordering::Release);
        manager.shutdown().await;
    }
}

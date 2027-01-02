//! Process startup on `io-spawn`, piped/PTY launch, cancellation guards, and Windows spawn retry.

use std::io::Read;
use std::io::Write;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use easyhub_core_api::domain::process::KillReason;
use easyhub_core_api::domain::process::LaunchAuthority;
use easyhub_core_api::domain::process::LaunchCommit;
use easyhub_core_api::domain::process::OutputMode;
use easyhub_core_api::domain::process::OutputStream;
use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_core_api::domain::process::SpawnedProcess;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::Admission;
use super::DetachedWorkerMode;
#[cfg(feature = "core-test")]
use super::ExitWait;
use super::Inner;
use super::OwnedProc;
use super::SpawnOptions;
use super::input::InputQueue;
use super::io_threads::Drain;
use super::io_threads::start_readers;
use super::io_threads::start_writer;
use super::io_threads::wait_and_finish;
use super::proc::Life;
use super::proc::Proc;
use crate::contain::Containment;
use crate::feed::Feed;
use crate::launch::Launch;
use crate::launch::environment;
use crate::pty;
use crate::pty::Pty;
use crate::pty::Root;

pub(super) enum LaunchTarget {
    Pending,
    Cancelled,
    Launched(Arc<Proc>),
}

pub(super) fn kill_proc_on_cancel(proc: &Proc) {
    match proc.kill_automatically(KillReason::Requested) {
        Ok(()) => {}
        Err(ProcessError::Revoked) => proc.request_shutdown(),
        Err(_) => {
            #[cfg(windows)]
            proc.containment.kill();
            proc.feed.release_reader();
        }
    }
}

pub(super) struct Abandon {
    pub(super) target: Arc<Mutex<LaunchTarget>>,
    pub(super) gone: CancellationToken,
    pub(super) answered: bool,
}

impl Drop for Abandon {
    fn drop(&mut self) {
        self.gone.cancel();
        if !self.answered {
            let prev = std::mem::replace(&mut *self.target.lock().unwrap_or_else(|e| e.into_inner()), LaunchTarget::Cancelled);
            if let LaunchTarget::Launched(proc) = prev {
                kill_proc_on_cancel(&proc);
            }
        }
    }
}

fn spawn_error(program: &str, error: &std::io::Error) -> ProcessError {
    #[cfg(windows)]
    if let Some(unended) = crate::winspawn::Unended::of(error) {
        return ProcessError::StartUnended {
            program: program.to_owned(),
            pid: unended.pid,
            error: unended.error.to_string(),
            ending: unended.ending.to_string(),
        };
    }
    match error.kind() {
        std::io::ErrorKind::NotFound => ProcessError::ProgramNotFound { program: program.to_owned() },
        std::io::ErrorKind::PermissionDenied => ProcessError::PermissionDenied { program: program.to_owned(), os_code: error.raw_os_error() },
        _ => ProcessError::Io { os_code: error.raw_os_error() },
    }
}

/// How long to wait before starting a Windows PowerShell again after the system refused it (`spawnShellWithRetry`,
/// `shell-spawn-retry.mjs`): a refused start (EPERM) is retried after 100, 300 and 700 ms, then reported. `None` for any other
/// program, platform or error, and once the three retries are spent.
pub(super) fn denied_spawn_delay(program: &str, error: &ProcessError, attempt: usize) -> Option<Duration> {
    const DELAYS_MS: [u64; 3] = [100, 300, 700];
    let name = program.to_ascii_lowercase();
    let powershell = name.contains("pwsh") || name.contains("powershell");
    let denied = matches!(error, ProcessError::PermissionDenied { .. });
    (cfg!(windows) && powershell && denied).then(|| DELAYS_MS.get(attempt).copied()).flatten().map(Duration::from_millis)
}

pub(super) fn io_error(error: &std::io::Error) -> ProcessError {
    ProcessError::Io { os_code: error.raw_os_error() }
}

struct Started {
    root: Root,
    pty: Option<Pty>,
    readers: Vec<(OutputStream, Box<dyn Read + Send>)>,
    writer: Option<Box<dyn Write + Send>>,
}

#[cfg(windows)]
fn start_piped(
    launch: &Launch,
    request: &SpawnRequest,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    containment: &Containment,
    sandbox: &crate::sandbox::PreparedSandbox,
    abandoned: &(dyn Fn() -> bool + Sync),
) -> std::io::Result<Started> {
    use std::os::windows::io::AsHandle;
    #[cfg(feature = "core-test")]
    if let Some(error) = crate::testing::start_failure(&request.handle) {
        return Err(error);
    }
    let stdin = if request.stdin_piped { Some(std::io::pipe()?) } else { None };
    let (out_read, out_write) = std::io::pipe()?;
    let mut readers: Vec<(OutputStream, Box<dyn Read + Send>)> = Vec::new();
    readers.push((OutputStream::Stdout, Box::new(out_read)));
    let err_write = match request.output {
        OutputMode::Merged => None,
        OutputMode::Separate => {
            let (err_read, err_write) = std::io::pipe()?;
            readers.push((OutputStream::Stderr, Box::new(err_read)));
            Some(err_write)
        }
    };
    #[cfg(feature = "core-test")]
    let observe = crate::testing::spawn_window;
    #[cfg(not(feature = "core-test"))]
    let observe = |_: crate::winspawn::Stage| {};
    let process = crate::winspawn::spawn_observed_until(
        containment.job(),
        crate::winspawn::Join::BeforeRun,
        &crate::winspawn::Spawn {
            program: launch.program(),
            args: launch.raw_tail.is_none().then_some(launch.args.as_slice()),
            command_line: &launch.command_line(),
            cwd: Some(request.cwd.as_path()),
            env: Some(env),
            stdio: crate::winspawn::Stdio::Handles {
                stdin: stdin.as_ref().map(|(read, _)| read.as_handle()),
                stdout: Some(out_write.as_handle()),
                stderr: Some(err_write.as_ref().unwrap_or(&out_write).as_handle()),
            },
            security_capabilities: sandbox.windows_security_capabilities(),
        },
        observe,
        abandoned,
    )?;
    // The ends the child owns close here; the readers see the end of the stream when the tree is
    // gone.
    drop(out_write);
    drop(err_write);
    let writer = stdin.map(|(_, write)| Box::new(write) as Box<dyn Write + Send>);
    Ok(Started { root: Root::Win(Arc::new(process)), pty: None, readers, writer })
}

#[cfg(unix)]
fn start_piped(
    launch: &Launch,
    request: &SpawnRequest,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    containment: &Containment,
    sandbox: &crate::sandbox::PreparedSandbox,
    // Unix `cmd.spawn()` cannot be abandoned mid-call; a child whose exec unblocks late runs
    // until the worker sees `LaunchTarget::Cancelled` in `launch_with_cancel` and kills it.
    _abandoned: &(dyn Fn() -> bool + Sync),
) -> std::io::Result<Started> {
    use std::os::fd::AsRawFd;
    use std::process::Stdio;
    #[cfg(target_os = "linux")]
    let linux_sandbox = sandbox.clone_linux_exec()?;
    #[cfg(not(target_os = "linux"))]
    sandbox.ensure_unconfined_on_non_linux()?;

    let mut cmd = launch.command(request.cwd.as_path(), env);
    cmd.stdin(if request.stdin_piped { Stdio::piped() } else { Stdio::null() });
    let mut readers: Vec<(OutputStream, Box<dyn Read + Send>)> = Vec::new();
    {
        let _fd_guard = crate::unix_fd::fd_create_guard();
        let (out_read, out_write) = std::io::pipe()?;
        crate::unix_fd::set_cloexec(out_read.as_raw_fd())?;
        crate::unix_fd::set_cloexec(out_write.as_raw_fd())?;
        match request.output {
            OutputMode::Merged => {
                let err_dup = out_write.try_clone()?;
                crate::unix_fd::set_cloexec(err_dup.as_raw_fd())?;
                cmd.stdout(err_dup);
                cmd.stderr(out_write);
                readers.push((OutputStream::Stdout, Box::new(out_read)));
            }
            OutputMode::Separate => {
                let (err_read, err_write) = std::io::pipe()?;
                crate::unix_fd::set_cloexec(err_read.as_raw_fd())?;
                crate::unix_fd::set_cloexec(err_write.as_raw_fd())?;
                cmd.stdout(out_write);
                cmd.stderr(err_write);
                readers.push((OutputStream::Stdout, Box::new(out_read)));
                readers.push((OutputStream::Stderr, Box::new(err_read)));
            }
        }
    }
    {
        use std::os::unix::process::CommandExt;
        // A fresh session prevents unrelated processes from joining before
        // shutdown, and the warden ends it with the core however the core ends.
        // SAFETY: `mark_non_stdio_cloexec_in_child`, `enter_session`, and Linux Landlock/seccomp syscalls are strictly async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                crate::unix_fd::mark_non_stdio_cloexec_in_child();
                crate::warden::enter_session()?;
                #[cfg(target_os = "linux")]
                if let Some(sb) = &linux_sandbox {
                    sb.apply_in_child()?;
                }
                Ok(())
            });
        }
    }
    let mut child = {
        let _spawn_guard = crate::unix_fd::cloexec_guard();
        cmd.spawn()?
    };
    // The pipe ends `cmd` holds close here; the readers see the end of the stream when the tree
    // is gone.
    drop(cmd);
    containment.adopt(child.id());
    let writer = child.stdin.take().map(|stdin| Box::new(stdin) as Box<dyn Write + Send>);
    Ok(Started { root: Root::Child(child), pty: None, readers, writer })
}

pub(super) type LaunchedProcess = (SpawnedProcess, Arc<Proc>, Arc<Feed>, Option<crate::feed::Subscription>);

pub(super) struct LaunchCancel<'a> {
    pub(super) gone: &'a CancellationToken,
    pub(super) abandoned: &'a (dyn Fn() -> bool + Sync),
}

struct ScopedLaunch<'a> {
    launch: &'a Launch,
    request: &'a SpawnRequest,
    env: &'a [(std::ffi::OsString, std::ffi::OsString)],
    containment: &'a Containment,
    sandbox: &'a crate::sandbox::PreparedSandbox,
}

/// Creates the process and its threads; runs on io-spawn.
pub(super) fn launch_process(
    inner: &Arc<Inner>,
    mut admission: Admission,
    request: SpawnRequest,
    options: SpawnOptions,
    subscribe: bool,
    cancel: LaunchCancel<'_>,
) -> Result<LaunchedProcess, ProcessError> {
    let launch = Launch::of(&request.command, &inner.config.default_shell);
    let env = environment(&request.env);
    if !request.cwd.as_path().is_dir() {
        return Err(ProcessError::Io { os_code: Some(if cfg!(windows) { 3 } else { 2 }) });
    }
    if options.detached_worker.is_some() && request.sandbox.is_some() {
        let err = std::io::Error::new(std::io::ErrorKind::Unsupported, "sandboxed execution is not supported with detached PTY workers");
        return Err(spawn_error(launch.program(), &err));
    }
    let prepared_sandbox =
        crate::sandbox::PreparedSandbox::prepare(request.sandbox.as_ref(), request.no_child_processes).map_err(|e| spawn_error(launch.program(), &e))?;
    #[cfg(windows)]
    let containment =
        Containment::create_with_limits(crate::contain::breakaway_ok(&request.owner), request.no_child_processes, prepared_sandbox.windows_job_limits())
            .map_err(|e| io_error(&e))?;
    #[cfg(unix)]
    let containment = Containment::create(crate::contain::breakaway_ok(&request.owner), request.no_child_processes).map_err(|e| io_error(&e))?;
    let scope = match &request.owner {
        ProcessOwner::ComputerHelper { scope: Some(scope) } => Some(Arc::clone(&scope.0)),
        _ => None,
    };
    let deadline = request.time_limit.map(|limit| Instant::now() + limit);
    let timed_or_abandoned = || (cancel.abandoned)() || deadline.is_some_and(|at| Instant::now() >= at);
    let launch_cancel = LaunchCancel { gone: cancel.gone, abandoned: &timed_or_abandoned };
    let (started, mut commit) = start_under_scope(
        inner,
        ScopedLaunch { launch: &launch, request: &request, env: &env, containment: &containment, sandbox: &prepared_sandbox },
        scope.as_deref(),
        options.detached_worker.as_ref(),
        launch_cancel,
    )?;

    let Started { root, pty, readers, writer } = started;
    let pid = root.pid();
    #[cfg(unix)]
    let detached_root = root.is_detached();
    let feed = Feed::new(options.ring_bytes.unwrap_or(inner.config.ring_bytes));
    if options.replays_after_exit {
        feed.replay_after_exit();
    } else if subscribe {
        feed.owned_by_its_reader();
    }
    // Before the reader threads start, so it holds the first byte (see `spawn_subscribed`).
    let first = subscribe.then(|| feed.subscribe_holder());
    let input = writer.is_some().then(|| InputQueue::new(inner.config.input_queue_bytes));
    let confined = request.sandbox.is_some() || request.no_child_processes;
    let proc = Arc::new(Proc {
        handle: request.handle.clone(),
        pid,
        owner: Mutex::new(request.owner.clone()),
        confined,
        pty_size: Mutex::new(request.pty),
        feed: Arc::clone(&feed),
        containment: Arc::new(containment),
        pty,
        input: input.clone(),
        life: Mutex::new(Life {
            running: true,
            killed: None,
            #[cfg(unix)]
            group_killed: false,
            #[cfg(unix)]
            group_pinned: !detached_root && cfg!(any(target_os = "linux", target_os = "macos")),
            #[cfg(windows)]
            win_root: root.win_process(),
            finalized: false,
        }),
        exit: OnceLock::new(),
        done: watch::Sender::new(None),
        automatic_stop: Arc::clone(&inner.automatic_stop),
        exit_order: AtomicU64::new(0),
        hung_up: Mutex::new(None),
        #[cfg(feature = "core-test")]
        exit_wait: tokio::sync::watch::Sender::new(ExitWait::default()),
    });
    // Register before the waiter can reap even a child that exited at startup.
    let stopping = {
        let mut table = inner.table();
        table.incomplete_coverage |= !proc.containment.covers_all_descendants();
        table.owned.push(OwnedProc { handle: None, proc: Arc::downgrade(&proc), containment: Arc::clone(&proc.containment), done: proc.done.subscribe() });
        table.stopping
    };
    if stopping {
        // This launch crossed the cutoff. Stop its group before installing
        // the waiter, which can immediately reap a short-lived leader.
        proc.request_shutdown();
    }
    let abort_start = |root| {
        let reaped = proc.abort_start(root);
        inner.finished(&proc, reaped);
    };

    let drain = Drain::new(readers.len());
    if let Err(error) = start_readers(
        &feed,
        readers,
        options.filter,
        &drain,
        #[cfg(feature = "scripted-shell")]
        options.scripted_frames,
    ) {
        abort_start(root);
        return Err(io_error(&error));
    }
    if let (Some(input), Some(writer)) = (input, writer)
        && let Err(error) = start_writer(&proc, input, writer)
    {
        abort_start(root);
        return Err(io_error(&error));
    }
    let root = Arc::new(Mutex::new(Some(root)));
    let waiter = {
        let (inner, proc, root) = (Arc::clone(inner), Arc::clone(&proc), Arc::clone(&root));
        move || {
            let root = root.lock().unwrap_or_else(|e| e.into_inner()).take().expect("waiter owns the root");
            wait_and_finish(inner, proc, root, drain, options.on_exit, options.node_pty_exit);
        }
    };
    #[cfg(feature = "core-test")]
    let admitted = crate::testing::waiter_admission(&request.handle, pid);
    #[cfg(not(feature = "core-test"))]
    let admitted: std::io::Result<()> = Ok(());
    if let Err(error) = admitted.and_then(|()| thread::Builder::new().name("process-wait".to_owned()).spawn(waiter).map(drop)) {
        let root = root.lock().unwrap_or_else(|e| e.into_inner()).take().expect("waiter did not start");
        abort_start(root);
        return Err(io_error(&error));
    }
    if let Some(at) = deadline {
        inner.deadlines().add(at, &proc);
    }
    let handle = request.handle;
    admission.commit(&proc);
    if let Some(commit) = commit.as_mut() {
        commit.launched(&handle);
    }
    drop(commit);
    Ok((SpawnedProcess { handle, pid }, proc, feed, first))
}

fn start_under_scope<'a>(
    inner: &Inner,
    spec: ScopedLaunch<'_>,
    scope: Option<&'a dyn LaunchAuthority>,
    detached_worker: Option<&DetachedWorkerMode>,
    cancel: LaunchCancel<'_>,
) -> Result<(Started, Option<Box<dyn LaunchCommit + 'a>>), ProcessError> {
    let ScopedLaunch { launch, request, env, containment, sandbox } = spec;
    let LaunchCancel { gone, abandoned } = cancel;
    let mut attempt = 0;
    loop {
        if abandoned() {
            return Err(ProcessError::Revoked);
        }
        let commit = match scope {
            Some(scope) => Some(scope.begin().ok_or(ProcessError::Revoked)?),
            None => None,
        };
        if inner.table().stopping || abandoned() {
            return Err(ProcessError::Revoked);
        }
        let result = match request.pty {
            Some(size) => {
                let parts = match detached_worker {
                    Some(_) if request.sandbox.is_some() => {
                        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "sandboxed execution is not supported with detached PTY workers"))
                    }
                    Some(DetachedWorkerMode::Ensure(config)) => {
                        crate::pty_worker::spawn_or_attach_detached(config, request.handle.as_str(), launch, request.cwd.as_path(), env, size)
                    }
                    Some(DetachedWorkerMode::AttachOnly(config)) => crate::pty_worker::attach_detached(config, request.handle.as_str()).map(|(_, parts)| parts),
                    Some(DetachedWorkerMode::AttachFrom { config, from_offset }) => {
                        crate::pty_worker::attach_detached_from(config, request.handle.as_str(), *from_offset).map(|(_, _, parts)| parts)
                    }
                    None => pty::spawn(launch, request.cwd.as_path(), env, size, containment, sandbox, abandoned),
                };
                parts.map(|parts| Started {
                    root: parts.root,
                    pty: Some(parts.pty),
                    readers: vec![(OutputStream::Pty, parts.reader)],
                    writer: Some(parts.writer),
                })
            }
            None => start_piped(launch, request, env, containment, sandbox, abandoned),
        };
        match result.map_err(|error| spawn_error(launch.program(), &error)) {
            Err(error) => {
                if abandoned() {
                    return Err(ProcessError::Revoked);
                }
                match denied_spawn_delay(launch.program(), &error, attempt) {
                    Some(delay) if !gone.is_cancelled() => {
                        drop(commit);
                        attempt += 1;
                        thread::sleep(delay);
                        if gone.is_cancelled() || abandoned() {
                            return Err(ProcessError::Revoked);
                        }
                    }
                    Some(_) => return Err(ProcessError::Revoked),
                    None => return Err(error),
                }
            }
            Ok(started) => return Ok((started, commit)),
        }
    }
}

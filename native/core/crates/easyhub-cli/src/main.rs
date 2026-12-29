//! `easyhubd serve | ctl | migrate | server-ensure` (SPEC §3.2). Argument parsing only; every
//! subcommand body lives in the daemon, migrate, client or spawn crate it names.

#[cfg(feature = "crash-gates")]
mod boot_fault;
mod log_filter;
mod projector;

#[cfg(all(feature = "alloc-profile", windows))]
mod alloc_profile;
#[cfg(all(feature = "alloc-profile", windows))]
#[global_allocator]
static ALLOCATOR: alloc_profile::ProfilingAllocator = alloc_profile::ProfilingAllocator;
// The ordinary build uses the system heap. mimalloc was tried (2026-11-17): with ~150 threads its per-thread segments held
// 650-790 MB private at idle where the system heap held 294 MB for the same core a minute after boot.

use easyhub_cli::exec;
use easyhub_cli::session_ctl;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use easyhub_exthost::ExtDocumentText;
use easyhub_exthost::ExtHostPool;
use easyhub_migrate::run::cli::MigrateArgs;
use easyhub_migrate::session::context_blobs::OfficeExtractor;
use easyhub_rt::Backend;
use easyhub_rt::CancellationToken;
use easyhub_rt::LaneToken;
use easyhub_rt::TaskClass;

use clap::ArgGroup;
use clap::Args;
use clap::Parser;
use clap::Subcommand;

#[derive(Parser)]
#[command(name = "easyhubd", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the core in this process.
    Serve {
        /// The desktop launcher supplies a private stdin/stdout pair.
        #[arg(long, hide = true)]
        desktop_confirmation_pipe: bool,
    },
    /// Manage the running core over its control listener.
    Ctl(CtlArgs),
    /// Convert a 1.4.5 data directory (one-shot).
    Migrate(MigrateCliArgs),
    /// Install-time entry run on an SSH server.
    ServerEnsure {
        /// The desktop's base64 JSON `RemoteProgramArgs`.
        argument: String,
    },
    /// Headless one-shot: ask once on a pristine root, print the answer.
    Exec(exec::ExecArgs),
    /// Control sessions/threads on the running core (`ls|start|send|wait|logs|stop`).
    #[command(visible_alias = "agent")]
    Thread(session_ctl::ThreadArgs),
    /// Query usage statistics, dashboard, or request logs from the running core.
    Usage(session_ctl::UsageArgs),
    /// The helper processes a core starts as this program (`easyhub_cli::helpers`).
    #[command(flatten)]
    Helper(easyhub_cli::helpers::Helper),
    /// The process that ends a core's children when the core ends (`easyhub_spawn::warden`); started by the core.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[command(hide = true)]
    Warden,
    /// Detached interactive terminal worker (`easyhub_spawn::pty_worker`); survives core restarts and upgrades.
    #[command(hide = true)]
    TerminalWorker {
        /// Path to the owner-only JSON launch spec written by the spawning daemon.
        spec: PathBuf,
    },
}

#[derive(Args)]
struct MigrateCliArgs {
    /// Default: `$EASYHUB_DATA_DIR`, else `<$EASYHUB_HOME or ~/.easyhub>/data`.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Default: `$EASYHUB_HOME`, else `~/.easyhub`.
    #[arg(long)]
    home: Option<PathBuf>,
    /// The desktop profile directory (the launcher's `--desktop-profile`).
    #[arg(long)]
    desktop_profile: Option<PathBuf>,
}

#[derive(Args)]
struct CtlArgs {
    /// Print the reply as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: CtlAction,
}

#[derive(Subcommand)]
enum CtlAction {
    Status,
    /// Hold new work for an update; `--off` releases the hold.
    Hold {
        #[arg(long)]
        off: bool,
    },
    Stop(StopArgs),
    CancelDrain {
        #[arg(long)]
        drain_id: String,
    },
    /// Decide an `undecidable` prior owner.
    Release {
        #[arg(long)]
        pid: u32,
        #[arg(long)]
        confirm_token: String,
    },
    /// Exit a stalled core.
    Terminate {
        #[arg(long)]
        confirm_token: String,
    },
    /// Return when the process with this identity exits (updater, fast deploy).
    WaitExit {
        #[arg(long)]
        pid: u32,
        /// The discovery `core.processStartTime`.
        #[arg(long)]
        start_time: u64,
    },
}

#[derive(Args)]
#[command(group(ArgGroup::new("mode").required(true).args(["when_idle", "abort", "force"])))]
struct StopArgs {
    #[arg(long)]
    when_idle: bool,
    #[arg(long)]
    abort: bool,
    /// Drain and abort the running work in one request, no token (the desktop's quit).
    #[arg(long)]
    force: bool,
    #[arg(long)]
    reason: String,
    #[arg(long)]
    confirm_token: Option<String>,
    /// The replacing build's id; with `--version`, required for `update`, `restart`, `fastDeploy` and `sshReplace`.
    #[arg(long, requires = "version")]
    revision: Option<String>,
    #[arg(long, requires = "revision")]
    version: Option<String>,
}

// WHY: prevents an infinite re-exec loop if MallocNanoZone=0 cannot take effect or exec fails.
const MALLOC_NANO_GUARD_ENV: &str = "EASYHUB_MALLOC_NANO_GUARD";
const MALLOC_NANO_ZONE_ENV: &str = "MallocNanoZone";

/// Decides whether `easyhubd` on macOS should re-exec itself once with `MallocNanoZone=0` to avoid
/// macOS 15 nano-zone allocator crashes under multi-threaded workloads.
fn should_reexec_without_nano_zone(malloc_nano_zone: Option<&std::ffi::OsStr>, guard: Option<&std::ffi::OsStr>) -> bool {
    if guard.is_some_and(|v| v == "1") {
        return false;
    }
    !malloc_nano_zone.is_some_and(|v| v == "0")
}

fn is_unset_or_posix_locale_env(value: Option<&std::ffi::OsStr>) -> bool {
    match value.and_then(|v| v.to_str()).map(str::trim) {
        None | Some("") | Some("C") | Some("POSIX") => true,
        Some(v) => v.starts_with("C.") || v.starts_with("POSIX."),
    }
}

/// Decides whether a macOS GUI/Dock launch lacks an explicit POSIX locale in its environment.
fn should_apply_macos_preferred_locale(lc_all: Option<&std::ffi::OsStr>, lc_messages: Option<&std::ffi::OsStr>, lang: Option<&std::ffi::OsStr>) -> bool {
    is_unset_or_posix_locale_env(lc_all) && is_unset_or_posix_locale_env(lc_messages) && is_unset_or_posix_locale_env(lang)
}

/// Converts a macOS `AppleLanguages` tag (e.g. `"ko-KR"`, `"zh-Hans-CN"`, `"ja"`) into a POSIX UTF-8 `LANG` value.
fn apple_language_to_posix_lang(tag: &str) -> Option<String> {
    let trimmed = tag.trim();
    if trimmed.is_empty() || matches!(trimmed, "C" | "POSIX") {
        return None;
    }
    let base = trimmed.split(['.', '@']).next().unwrap_or(trimmed).replace('-', "_");
    let parts: Vec<&str> = base.split('_').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || !parts.iter().all(|p| p.len() <= 16 && p.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return None;
    }
    Some(format!("{}.UTF-8", parts.join("_")))
}

#[cfg(target_os = "macos")]
fn read_macos_preferred_lang() -> Option<String> {
    use std::ffi::c_void;

    type CfArrayRef = *const c_void;
    type CfStringRef = *const c_void;
    type CfTypeRef = *const c_void;
    type CfIndex = isize;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> CfArrayRef;
        fn CFArrayGetCount(array: CfArrayRef) -> CfIndex;
        fn CFArrayGetValueAtIndex(array: CfArrayRef, index: CfIndex) -> CfTypeRef;
        fn CFStringGetCString(string: CfStringRef, buffer: *mut std::ffi::c_char, buffer_size: CfIndex, encoding: u32) -> u8;
        fn CFRelease(cf: CfTypeRef);
    }

    struct CfOwned(CfTypeRef);
    impl Drop for CfOwned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned CoreFoundation object returned by a `Copy` API, released once on drop.
                unsafe { CFRelease(self.0) };
            }
        }
    }

    // SAFETY: `CFLocaleCopyPreferredLanguages` takes no arguments and returns an owned CFArray (or null).
    let languages = CfOwned(unsafe { CFLocaleCopyPreferredLanguages() });
    if languages.0.is_null() {
        return None;
    }
    // SAFETY: `languages.0` is a live CFArray owned by `languages`.
    let count = unsafe { CFArrayGetCount(languages.0) };
    for index in 0..count.min(8) {
        // SAFETY: `0 <= index < count` within the live CFArray `languages.0`.
        let entry = unsafe { CFArrayGetValueAtIndex(languages.0, index) };
        if entry.is_null() {
            continue;
        }
        let mut buf = [0u8; 128];
        // SAFETY: `entry` is a CFString element of `languages.0` and `buf` holds 128 writable bytes.
        let ok = unsafe { CFStringGetCString(entry, buf.as_mut_ptr().cast(), buf.len() as CfIndex, K_CF_STRING_ENCODING_UTF8) };
        if ok != 0 {
            let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(raw) = std::str::from_utf8(&buf[..nul])
                && let Some(posix) = apple_language_to_posix_lang(raw)
            {
                return Some(posix);
            }
        }
    }
    None
}

/// Runs at the very start of `main()` on macOS before any background threads exist:
/// 1. Resolves macOS preferred language when launched from Dock/GUI with empty/unset `LC_ALL`/`LANG`.
/// 2. Re-execs once with `MallocNanoZone=0` (guarded by `EASYHUB_MALLOC_NANO_GUARD=1`) if unset or non-zero.
#[cfg(target_os = "macos")]
fn init_macos_process_guards() {
    let lc_all = std::env::var_os("LC_ALL");
    let lc_messages = std::env::var_os("LC_MESSAGES");
    let lang = std::env::var_os("LANG");
    let dock_lang =
        if should_apply_macos_preferred_locale(lc_all.as_deref(), lc_messages.as_deref(), lang.as_deref()) { read_macos_preferred_lang() } else { None };

    let nano_zone = std::env::var_os(MALLOC_NANO_ZONE_ENV);
    let guard = std::env::var_os(MALLOC_NANO_GUARD_ENV);
    if should_reexec_without_nano_zone(nano_zone.as_deref(), guard.as_deref())
        && let Ok(exe) = std::env::current_exe()
    {
        let mut cmd = easyhub_spawn::command::Command::new(exe);
        cmd.args(std::env::args_os().skip(1)).env(MALLOC_NANO_ZONE_ENV, "0").env(MALLOC_NANO_GUARD_ENV, "1");
        if let Some(ref resolved) = dock_lang {
            if lc_all.is_some() {
                cmd.env_remove("LC_ALL");
            }
            if lc_messages.is_some() {
                cmd.env_remove("LC_MESSAGES");
            }
            cmd.env("LANG", resolved);
        }
        // Only returns on failure; fall through cleanly rather than aborting startup.
        let _ = cmd.exec();
    }

    if let Some(resolved) = dock_lang {
        // SAFETY: invoked at process entry in `main()` before any background threads are spawned.
        unsafe {
            if lc_all.is_some() {
                std::env::remove_var("LC_ALL");
            }
            if lc_messages.is_some() {
                std::env::remove_var("LC_MESSAGES");
            }
            std::env::set_var("LANG", resolved);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn init_macos_process_guards() {}

fn main() -> ExitCode {
    init_macos_process_guards();
    easyhub_rt::abort_on_panic();
    let cli = Cli::parse();
    match cli.command {
        Command::Serve { desktop_confirmation_pipe } => {
            #[cfg(all(feature = "alloc-profile", windows))]
            alloc_profile::enable_from_env();
            if let Err(code) = tie_children() {
                return code;
            }
            serve(desktop_confirmation_pipe)
        }
        Command::Ctl(args) => ctl(args),
        Command::Migrate(args) => {
            let args = MigrateArgs { data_dir: args.data_dir, home: args.home, desktop_profile: args.desktop_profile };
            migrate(&args)
        }
        Command::ServerEnsure { argument } => {
            // Prints its own result lines; the status is 0 or 3.
            ExitCode::from(easyhub_app_server_daemon::server_ensure::main(&argument) as u8)
        }
        Command::Exec(args) => match tie_children() {
            Ok(()) => exec_command(args),
            Err(code) => code,
        },
        Command::Thread(args) => session_ctl::run_thread(args),
        Command::Usage(args) => session_ctl::run_usage(args),
        Command::Helper(helper) => easyhub_cli::helpers::run(helper),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Command::Warden => easyhub_spawn::warden::serve(),
        Command::TerminalWorker { spec } => easyhub_spawn::pty_worker::serve_terminal_worker(&spec),
    }
}

/// Linux and macOS: the warden that ends every child this core starts when the core ends, however it ends
/// (`easyhub_spawn::warden`). Windows has the children's kill-on-close jobs.
fn tie_children() -> Result<(), ExitCode> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::io::Write;
        let installed = std::env::current_exe().and_then(|program| easyhub_spawn::warden::install(&program, &["warden"]));
        if let Err(error) = installed {
            let _ = writeln!(std::io::stderr(), "easyhubd: the warden of this core's children did not start: {error}");
            return Err(ExitCode::FAILURE);
        }
    }
    Ok(())
}

/// Runs the migration on this thread, outside every async context: the runtime only carries the
/// extension host, whose office extractor signs a recovered turn's context as Node does, and the
/// migration drives it with the runtime's handle. The host stops when the migration returns.
fn migrate(args: &MigrateArgs) -> ExitCode {
    let roots = match easyhub_migrate::run::cli::roots(args) {
        Ok(roots) => roots,
        Err(status) => return ExitCode::from(status),
    };
    // The daemon's own guard of the data dir: no core serves it while this migrates.
    let ownership = match easyhub_app_server_daemon::ownership::acquire(&roots.data) {
        Ok(ownership) => Arc::new(ownership),
        Err(err) => {
            eprintln!("easyhubd migrate: {err}");
            return ExitCode::FAILURE;
        }
    };
    let (executors, tokens) = match easyhub_app_server_daemon::boot_executors() {
        Ok(booted) => booted,
        Err(err) => {
            eprintln!("easyhubd migrate: starting the executors: {err}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = executors.handle(TaskClass::Work);
    let cutover = runtime.block_on(async {
        let ownership = ownership.clone();
        tokens
            .durability_io
            .submit(&CancellationToken::new(), move |lane| easyhub_app_server_daemon::startup::require_migration_barrier(lane, ownership))
            .map_err(|error| error.to_string())?
            .await
            .map_err(|error| error.to_string())?
    });
    if let Err(error) = cutover {
        eprintln!("easyhubd migrate: {error}");
        return ExitCode::FAILURE;
    }
    let js = match easyhub_app_server_daemon::js_runtime::resolve_current() {
        Ok(js) => js,
        Err(err) => {
            eprintln!("easyhubd migrate: resolving the JS runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    let pool = {
        let _context = runtime.enter();
        ExtHostPool::new(easyhub_app_server_daemon::compose::ext_host_config(&js, &roots.data, &tokens))
    };
    let pool = match pool {
        Ok(pool) => Arc::new(pool),
        Err(err) => {
            eprintln!("easyhubd migrate: starting the extension host: {err}");
            return ExitCode::FAILURE;
        }
    };
    // Node's first read of a config that does not parse keeps it aside and restores the newest backup, as the daemon's boot does before its migration.
    if let Err(err) = easyhub_app_server_daemon::boot::recover_malformed_config(&roots.data, &tokens, &runtime) {
        eprintln!("easyhubd migrate: {err}");
        runtime.block_on(pool.close());
        return ExitCode::FAILURE;
    }
    let office = OfficeExtractor { docs: Arc::new(ExtDocumentText::new(pool.clone())), runtime: runtime.clone() };
    let status = easyhub_migrate::run::cli::main(roots, Arc::new(projector::StoreProjector), office);
    runtime.block_on(pool.close());
    ExitCode::from(status)
}

/// The usage on stdout: Node's `help` kind (`printHelp`, exit 0).
fn exec_help() -> ExitCode {
    use std::io::Write;
    let _ = std::io::stdout().lock().write_all(exec::HELP_TEXT.as_bytes());
    ExitCode::SUCCESS
}

/// Refuses what Node refuses before anything starts, then runs the exec on its own core (`runHeadlessExec`).
fn exec_command(args: exec::ExecArgs) -> ExitCode {
    let refusal = match args.into_invocation(std::env::var("EASYHUB_USAGE_LOG").ok()) {
        Ok(exec::Invocation::Help) => return exec_help(),
        Ok(exec::Invocation::React) => {
            eprint!("{}", exec::REACT_REMOVED);
            return ExitCode::FAILURE;
        }
        Ok(exec::Invocation::Run(options)) => return ExitCode::from(u8::try_from(exec::run_command(options)).unwrap_or(1)),
        Ok(exec::Invocation::Plain) => "--plain starts Node's readline REPL, which easyhubd exec does not have".to_owned(),
        Err(refusal) => refusal,
    };
    eprintln!("easyhub: {refusal}");
    ExitCode::FAILURE
}

fn ctl(args: CtlArgs) -> ExitCode {
    if let CtlAction::WaitExit { pid, start_time } = args.action {
        return match easyhub_app_server_daemon::control::wait_exit::wait_exit(pid, start_time) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("easyhubd: waiting for process {pid}: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("easyhubd: starting the async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(ctl_request(args.action)) {
        Ok(status) => {
            if args.json {
                println!("{}", serde_json::to_string(&status).expect("status serializes"));
            } else {
                println!(
                    "{} {} (instance {}, {} clients, {} running{}{})",
                    serde_json::to_value(status.state).expect("state serializes"),
                    status.version,
                    status.instance_id,
                    status.clients,
                    status.running.len(),
                    if status.hold { ", hold" } else { "" },
                    status.drain.as_ref().map_or(String::new(), |d| format!(", draining {}", d.drain_id)),
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            // A refusal carries its machine-readable code; scripts read it from stderr.
            eprintln!("{}", err.cli_line());
            ExitCode::FAILURE
        }
    }
}

async fn ctl_request(action: CtlAction) -> Result<easyhub_app_server_client::ctl::CoreStatus, easyhub_app_server_client::ctl::CtlError> {
    use easyhub_app_server_client::ctl::CtlClient;
    use easyhub_app_server_client::ctl::{StopMode, StopReason};

    // A process table that cannot answer proves nothing: the call goes to the listener.
    let client =
        CtlClient::local(|core| easyhub_app_server_daemon::discovery::names_running_core(core.pid, &core.core.process_start_time).unwrap_or(true)).await?;
    match action {
        CtlAction::Status => client.status().await,
        CtlAction::Hold { off } => client.hold(!off).await,
        CtlAction::Stop(stop) => {
            let mode = if stop.force {
                StopMode::Force
            } else if stop.abort {
                StopMode::AbortConfirmed
            } else {
                StopMode::WhenIdle
            };
            let reason = serde_json::from_value(serde_json::Value::String(stop.reason.clone())).map_err(|_| {
                easyhub_app_server_client::ctl::CtlError::BadReply(format!(
                    "unknown stop reason `{}` (update, quit, restart, fastDeploy, sshReplace, userStop)",
                    stop.reason
                ))
            })?;
            let replacing = matches!(reason, StopReason::Update | StopReason::Restart | StopReason::FastDeploy | StopReason::SshReplace);
            match (stop.revision.as_deref(), stop.version.as_deref()) {
                (Some(revision), Some(version)) => client.stop_replacing(mode, reason, stop.confirm_token.as_deref(), revision, version).await,
                _ if replacing => Err(easyhub_app_server_client::ctl::CtlError::BadReply(
                    "a replacement stop names the build that replaces this one: pass --revision and --version".into(),
                )),
                _ => client.stop(mode, reason, stop.confirm_token.as_deref()).await,
            }
        }
        CtlAction::CancelDrain { drain_id } => client.cancel_drain(&drain_id).await,
        CtlAction::Release { pid, confirm_token } => client.release(pid, &confirm_token).await,
        CtlAction::Terminate { confirm_token } => client.terminate(&confirm_token).await,
        CtlAction::WaitExit { .. } => unreachable!("handled without a control connection"),
    }
}

/// Task Manager groups its Processes rows by AppUserModelID, not by the parent/child chain: a core with no identity of
/// its own is listed beside the app that started it instead of inside it. The core claims the desktop app's id (the
/// `appId` of electron-builder.yml, which the app passes to `app.setAppUserModelId`), as the native helpers do
/// (`easyhub-spawn`, `easyhub-graph`). It changes the grouping in the taskbar and Task Manager only; a call that fails
/// leaves the core listed on its own.
#[cfg(windows)]
fn adopt_desktop_app_identity() {
    let app_id: Vec<u16> = "io.easyhub.desktop\0".encode_utf16().collect();
    // SAFETY: `app_id` is a NUL-terminated UTF-16 string that outlives the call; the call only records it for this process.
    #[allow(unsafe_code, reason = "one Win32 call that records this process's AppUserModelID")]
    let _ = unsafe { windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr()) };
}

#[cfg(not(windows))]
fn adopt_desktop_app_identity() {}

/// A core started as an ordinary child (the desktop app's start, `detached: false`) is given a hidden console of its
/// own, and that console's window belongs to the core. Task Manager lists a process that owns a top-level window on a
/// row of its own, so the core showed inside the app's group for a moment and then left it; the helpers that stay in
/// a group (no window of their own) do not. The core needs no console: its stderr is the capture file it was handed,
/// and until this start it ran detached, with none. A failing call leaves the console where it is.
#[cfg(windows)]
fn leave_console() {
    // SAFETY: detaches this process from its console; no handle or pointer is passed.
    #[allow(unsafe_code, reason = "one Win32 call that detaches this process from its console")]
    let _ = unsafe { windows_sys::Win32::System::Console::FreeConsole() };
}

#[cfg(not(windows))]
fn leave_console() {}

fn serve(desktop_confirmation_pipe: bool) -> ExitCode {
    adopt_desktop_app_identity();
    leave_console();
    {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let (levels, webrtc_stack) = log_filter::from_env();
        tracing_subscriber::registry()
            .with(levels)
            .with(webrtc_stack)
            .with(tracing_subscriber::fmt::layer().with_writer(easyhub_rt::node_log::nonfatal_stderr))
            .init();
    }
    #[cfg(feature = "crash-gates")]
    boot_fault::wait_for_launcher();
    // Node installs its recorder at module load: a start that fails on its way up (no JS runtime, no executors) is recorded too.
    easyhub_app_server_daemon::crash_record::install_for_process();
    let start = || -> Result<(), String> {
        #[cfg(feature = "crash-gates")]
        if let Some(ended) = boot_fault::run() {
            return ended;
        }
        easyhub_app_server_daemon::run(desktop_confirmation_pipe).map_err(|error| error.to_string())
    };
    ExitCode::from(easyhub_app_server_daemon::crash_record::serve_recorded(start) as u8)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn grammar_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn stop_force_is_a_mode_of_its_own() {
        assert!(Cli::try_parse_from(["easyhubd", "ctl", "stop", "--force", "--reason", "userStop"]).is_ok());
        assert!(Cli::try_parse_from(["easyhubd", "ctl", "stop", "--force", "--abort", "--reason", "userStop"]).is_err());
    }

    #[test]
    fn a_replacement_build_is_named_by_both_revision_and_version() {
        let stop = ["easyhubd", "ctl", "stop", "--when-idle", "--reason", "update"];
        assert!(Cli::try_parse_from(stop.into_iter().chain(["--revision", "abc", "--version", "1.5.1"])).is_ok());
        assert!(Cli::try_parse_from(stop.into_iter().chain(["--revision", "abc"])).is_err());
    }

    #[test]
    fn stop_needs_a_mode() {
        assert!(Cli::try_parse_from(["easyhubd", "ctl", "stop", "--reason", "quit"]).is_err());
        assert!(Cli::try_parse_from(["easyhubd", "ctl", "stop", "--when-idle", "--reason", "quit"]).is_ok());
        assert!(Cli::try_parse_from(["easyhubd", "ctl", "stop", "--when-idle", "--abort", "--reason", "quit"]).is_err());
    }

    #[test]
    fn resource_session_control_and_usage_subcommands_parse_alongside_legacy_commands() {
        for argv in [
            vec!["easyhubd", "serve"],
            vec!["easyhubd", "ctl", "status", "--json"],
            vec!["easyhubd", "thread", "ls", "--limit", "10", "--json"],
            vec!["easyhubd", "agent", "list", "--archived", "--cwd", "/tmp/ws"],
            vec!["easyhubd", "agent", "start", "--project", "/tmp/ws", "--provider", "openai", "--model", "gpt-5", "run", "tests"],
            vec!["easyhubd", "thread", "send", "t-1", "hello", "world", "--json"],
            vec!["easyhubd", "thread", "wait", "t-1", "--timeout-secs", "30", "--poll-ms", "200"],
            vec!["easyhubd", "agent", "logs", "t-1", "--limit", "25", "--include-turns"],
            vec!["easyhubd", "thread", "stop", "t-1", "--turn-id", "turn-1"],
            vec!["easyhubd", "usage", "--json"],
            vec!["easyhubd", "usage", "--dashboard", "--thread", "t-1"],
            vec!["easyhubd", "usage", "--requests"],
        ] {
            assert!(Cli::try_parse_from(&argv).is_ok(), "failed to parse {argv:?}");
        }
        assert!(Cli::try_parse_from(["easyhubd", "usage", "--dashboard", "--requests"]).is_err());
        assert!(Cli::try_parse_from(["easyhubd", "thread", "send", "t-1"]).is_err());
    }

    #[test]
    fn macos_nano_zone_guard_reexec_decision_prevents_loops() {
        use std::ffi::OsStr;

        // Unset or non-zero MallocNanoZone without sentinel -> re-exec once.
        assert!(should_reexec_without_nano_zone(None, None));
        assert!(should_reexec_without_nano_zone(Some(OsStr::new("1")), None));
        assert!(should_reexec_without_nano_zone(Some(OsStr::new("")), None));
        assert!(should_reexec_without_nano_zone(Some(OsStr::new("true")), Some(OsStr::new("0"))));

        // Already disabled -> no re-exec needed.
        assert!(!should_reexec_without_nano_zone(Some(OsStr::new("0")), None));
        assert!(!should_reexec_without_nano_zone(Some(OsStr::new("0")), Some(OsStr::new("1"))));

        // Sentinel set -> never loop infinitely even if MallocNanoZone is still unset or non-zero.
        assert!(!should_reexec_without_nano_zone(None, Some(OsStr::new("1"))));
        assert!(!should_reexec_without_nano_zone(Some(OsStr::new("1")), Some(OsStr::new("1"))));
    }

    #[test]
    fn macos_dock_locale_detection_and_conversion() {
        use std::ffi::OsStr;

        assert!(should_apply_macos_preferred_locale(None, None, None));
        assert!(should_apply_macos_preferred_locale(Some(OsStr::new("")), None, Some(OsStr::new(""))));
        assert!(should_apply_macos_preferred_locale(Some(OsStr::new("C")), Some(OsStr::new("POSIX")), None));
        assert!(!should_apply_macos_preferred_locale(None, None, Some(OsStr::new("en_US.UTF-8"))));
        assert!(!should_apply_macos_preferred_locale(Some(OsStr::new("ko_KR.UTF-8")), None, None));

        assert_eq!(apple_language_to_posix_lang("ko-KR"), Some("ko_KR.UTF-8".to_owned()));
        assert_eq!(apple_language_to_posix_lang("zh-Hans-CN"), Some("zh_Hans_CN.UTF-8".to_owned()));
        assert_eq!(apple_language_to_posix_lang("ja"), Some("ja.UTF-8".to_owned()));
        assert_eq!(apple_language_to_posix_lang("C"), None);
        assert_eq!(apple_language_to_posix_lang(""), None);
        assert_eq!(apple_language_to_posix_lang("ko;bad"), None);
    }
}

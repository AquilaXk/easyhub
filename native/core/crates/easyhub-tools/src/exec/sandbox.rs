//! Connects [`easyhub_sandboxing`] policies to [`SpawnRequest`] execution in `exec`.
//!
//! `SandboxPolicy::Unrestricted` is a zero-cost pass-through preserving existing behavior.
//! Restricted policies (`WorkspaceOnly`, `ReadOnly`) convert the target `SpawnRequest`
//! through [`SandboxManager::try_transform`] and fail closed on any error or unsupported host.

use std::collections::BTreeMap;
use std::ffi::OsString;

use easyhub_core_api::domain::process::CommandSpec as ProcessCommandSpec;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_sandboxing::CommandSpec as SandboxCommandSpec;
use easyhub_sandboxing::HostPlatform;
use easyhub_sandboxing::SandboxError;
use easyhub_sandboxing::SandboxManager;
use easyhub_sandboxing::SandboxPolicy;

const DEFAULT_POSIX_SHELL: &str = "/bin/sh";

/// Transforms `request` under `policy` for the current host OS.
/// Returns `Ok(request)` untouched when `policy` is [`SandboxPolicy::Unrestricted`].
pub fn apply_sandbox_to_spawn_request(request: SpawnRequest, policy: &SandboxPolicy) -> Result<SpawnRequest, SandboxError> {
    apply_sandbox_for_platform(request, policy, HostPlatform::current())
}

/// Platform-parameterized variant for deterministic cross-OS tests.
pub fn apply_sandbox_for_platform(mut request: SpawnRequest, policy: &SandboxPolicy, platform: HostPlatform) -> Result<SpawnRequest, SandboxError> {
    if !policy.is_restricted() {
        return Ok(request);
    }
    let (program, args) = lower_process_command(&request.command, platform);
    let mut env = BTreeMap::new();
    for (k, v) in &request.env.set {
        env.insert(OsString::from(k), OsString::from(v));
    }
    let sandbox_cmd = SandboxCommandSpec {
        program: OsString::from(program),
        args: args.into_iter().map(OsString::from).collect(),
        cwd: request.cwd.as_path().to_path_buf(),
        env,
    };
    let transformed = SandboxManager.try_transform_for_platform(sandbox_cmd, policy, platform)?;
    let new_program = transformed
        .command
        .program
        .into_string()
        .map_err(|_| SandboxError::PolicyBuildFailed { reason: "sandboxed program path is not valid UTF-8".to_owned() })?;
    let mut new_args = Vec::with_capacity(transformed.command.args.len());
    for arg in transformed.command.args {
        let text = arg.into_string().map_err(|_| SandboxError::PolicyBuildFailed { reason: "sandboxed argument is not valid UTF-8".to_owned() })?;
        new_args.push(text);
    }
    request.command = ProcessCommandSpec::Argv { program: new_program, args: new_args };
    Ok(request)
}

fn lower_process_command(command: &ProcessCommandSpec, platform: HostPlatform) -> (String, Vec<String>) {
    match command {
        ProcessCommandSpec::Argv { program, args } => (program.clone(), args.clone()),
        ProcessCommandSpec::Shell { script, shell } => match platform {
            HostPlatform::Windows => {
                let exe = shell.clone().unwrap_or_else(|| "powershell.exe".to_owned());
                (exe, vec!["-NoProfile".to_owned(), "-Command".to_owned(), script.clone()])
            }
            HostPlatform::MacOs | HostPlatform::Linux | HostPlatform::Other => {
                let exe = shell.clone().unwrap_or_else(|| DEFAULT_POSIX_SHELL.to_owned());
                (exe, vec!["-c".to_owned(), script.clone()])
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_protocol::ProcessHandle;

    use super::*;

    fn host_abs_path(posix: &str, windows: &str) -> std::path::PathBuf {
        if cfg!(windows) { std::path::PathBuf::from(windows) } else { std::path::PathBuf::from(posix) }
    }

    fn sample_request(cwd: &std::path::Path, command: ProcessCommandSpec) -> SpawnRequest {
        SpawnRequest {
            handle: ProcessHandle("sb-test".into()),
            command,
            cwd: AbsPath::new(cwd.to_path_buf()).expect("abs path"),
            env: EnvSpec { inherit: true, set: Vec::new(), remove: Vec::new() },
            pty: None,
            stdin_piped: false,
            output: OutputMode::Separate,
            owner: ProcessOwner::Internal,
            time_limit: None,
            no_child_processes: false,
        }
    }

    #[test]
    fn unrestricted_leaves_spawn_request_unchanged() {
        let cwd = host_abs_path("/tmp", r"C:\tmp");
        let req = sample_request(&cwd, ProcessCommandSpec::Shell { script: "echo ok".to_owned(), shell: Some("/bin/sh".to_owned()) });
        let out = apply_sandbox_for_platform(req.clone(), &SandboxPolicy::Unrestricted, HostPlatform::MacOs).expect("pass-through");
        assert_eq!(out, req);
    }

    #[test]
    fn macos_workspace_only_wraps_shell_request_with_seatbelt() {
        let cwd = host_abs_path("/tmp/ws", r"C:\tmp\ws");
        let req = sample_request(&cwd, ProcessCommandSpec::Shell { script: "echo ok".to_owned(), shell: None });
        let policy = SandboxPolicy::workspace_only("/tmp/ws");
        let out = apply_sandbox_for_platform(req, &policy, HostPlatform::MacOs).expect("wrapped");
        match out.command {
            ProcessCommandSpec::Argv { program, args } => {
                assert_eq!(program, easyhub_sandboxing::seatbelt::SEATBELT_EXECUTABLE);
                assert_eq!(args[0], "-p");
                assert!(args[1].contains("(allow file-write* (subpath \"/tmp/ws\"))"));
                assert_eq!(args[2], "--");
                assert_eq!(args[3], "/bin/sh");
                assert_eq!(args[4], "-c");
                assert_eq!(args[5], "echo ok");
            }
            ProcessCommandSpec::Shell { .. } => panic!("expected wrapped Argv command"),
        }
    }

    #[test]
    fn restricted_policy_fails_closed_on_unsupported_platform() {
        let cwd = host_abs_path("/tmp/ws", r"C:\tmp\ws");
        let req = sample_request(&cwd, ProcessCommandSpec::Argv { program: "/bin/true".to_owned(), args: Vec::new() });
        let err = apply_sandbox_for_platform(req, &SandboxPolicy::read_only(&cwd), HostPlatform::Other).unwrap_err();
        assert!(matches!(err, SandboxError::UnsupportedPlatform { .. }));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_seatbelt_enforces_workspace_only_and_read_only_on_real_kernel() {
        use easyhub_core_api::domain::process::ExitStatus;
        use easyhub_core_api::domain::process::ProcessEvent;
        use easyhub_core_api::domain::process::ProcessManager;

        if !easyhub_testkit::exists(std::path::Path::new(easyhub_sandboxing::seatbelt::SEATBELT_EXECUTABLE)) {
            return;
        }
        let temp = tempfile::tempdir().expect("tempdir");
        let root = easyhub_testkit::canonical(temp.path());
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        easyhub_testkit::create_dir_all(&workspace);
        easyhub_testkit::create_dir_all(&outside);

        let tokens = easyhub_rt::testing::tokens();
        let manager = easyhub_spawn::LocalProcessManager::new(tokens.spawn_io, easyhub_spawn::ProcessConfig::default());

        let run_script = |handle_id: &str, script: String, policy: &SandboxPolicy| {
            let req = SpawnRequest {
                handle: ProcessHandle(handle_id.into()),
                command: ProcessCommandSpec::Shell { script, shell: Some("/bin/sh".to_owned()) },
                cwd: AbsPath::new(workspace.clone()).expect("abs"),
                env: EnvSpec { inherit: true, set: Vec::new(), remove: Vec::new() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Separate,
                owner: ProcessOwner::Internal,
                time_limit: Some(std::time::Duration::from_secs(10)),
                no_child_processes: false,
            };
            apply_sandbox_to_spawn_request(req, policy).expect("apply sandbox")
        };

        // 1. WorkspaceOnly allows writes inside workspace.
        let inside_file = workspace.join("ok.txt");
        let ws_policy = SandboxPolicy::workspace_only(&workspace);
        let req_ok = run_script("sb-ws-ok", format!("echo inside > '{}'", inside_file.display()), &ws_policy);
        let (_, mut ev_ok) = manager.spawn_subscribed(req_ok).await.expect("spawn ok");
        let mut exit_ok = None;
        while let Some(ev) = ev_ok.next().await {
            if let ProcessEvent::Exited { exit, .. } = ev {
                exit_ok = Some(exit.status);
                break;
            }
        }
        assert_eq!(exit_ok, Some(ExitStatus::Code(0)), "write inside workspace must succeed");
        assert!(easyhub_testkit::exists(&inside_file));

        // 2. WorkspaceOnly denies writes outside workspace (kernel EPERM).
        let outside_file = outside.join("blocked.txt");
        let req_blocked = run_script("sb-ws-deny", format!("echo escape > '{}'", outside_file.display()), &ws_policy);
        let (_, mut ev_deny) = manager.spawn_subscribed(req_blocked).await.expect("spawn deny");
        let mut exit_deny = None;
        while let Some(ev) = ev_deny.next().await {
            if let ProcessEvent::Exited { exit, .. } = ev {
                exit_deny = Some(exit.status);
                break;
            }
        }
        assert_ne!(exit_deny, Some(ExitStatus::Code(0)), "write outside workspace must be blocked by Seatbelt");
        assert!(!easyhub_testkit::exists(&outside_file), "escaped file must not exist");

        // 3. ReadOnly denies writes even inside workspace.
        let ro_file = workspace.join("ro_blocked.txt");
        let ro_policy = SandboxPolicy::read_only(&workspace);
        let req_ro = run_script("sb-ro-deny", format!("echo nope > '{}'", ro_file.display()), &ro_policy);
        let (_, mut ev_ro) = manager.spawn_subscribed(req_ro).await.expect("spawn ro");
        let mut exit_ro = None;
        while let Some(ev) = ev_ro.next().await {
            if let ProcessEvent::Exited { exit, .. } = ev {
                exit_ro = Some(exit.status);
                break;
            }
        }
        assert_ne!(exit_ro, Some(ExitStatus::Code(0)), "write inside workspace must be blocked under ReadOnly");
        assert!(!easyhub_testkit::exists(&ro_file), "read-only file must not exist");

        // 4. Un-canonicalized `/var/folders/...` workspace path must remain readable & writable under WorkspaceOnly.
        let uncanon_ws = temp.path().join("workspace");
        let seed = uncanon_ws.join("seed.txt");
        easyhub_testkit::write(&seed, "hello-seatbelt");
        let uncanon_policy = SandboxPolicy::workspace_only(&uncanon_ws);
        let req_read = run_script("sb-uncanon-read", format!("cat '{}' > '{}'", seed.display(), uncanon_ws.join("copy.txt").display()), &uncanon_policy);
        let (_, mut ev_read) = manager.spawn_subscribed(req_read).await.expect("spawn uncanon");
        let mut exit_read = None;
        while let Some(ev) = ev_read.next().await {
            if let ProcessEvent::Exited { exit, .. } = ev {
                exit_read = Some(exit.status);
                break;
            }
        }
        assert_eq!(exit_read, Some(ExitStatus::Code(0)), "read+write under un-canonicalized /var workspace must succeed");
        assert_eq!(easyhub_testkit::read_string(uncanon_ws.join("copy.txt")), "hello-seatbelt");
    }
}

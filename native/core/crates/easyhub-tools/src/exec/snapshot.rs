use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::process::CommandSpec;
use easyhub_core_api::domain::process::EnvSpec;
use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::OutputMode;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use easyhub_protocol::ProcessHandle;
use easyhub_protocol::ThreadId;
use easyhub_protocol::ToolCallId;
use easyhub_rt::LaneToken;
use easyhub_rt::MaintenanceIo;
use easyhub_rt::SpawnIo;
use tokio_util::sync::CancellationToken;

use super::env::is_scrubbed;
use super::invocation::config_file;
use super::invocation::snapshot_has_payload;
use super::invocation::snapshot_script;

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);
/// Snapshots older than this belong to a dead instance.
const SNAPSHOT_STALE_MS: u128 = 60 * 60 * 1000;

#[derive(Default)]
pub struct Snapshots {
    cache: Mutex<HashMap<String, PathBuf>>,
    /// Shells whose snapshot failed: later calls fall through at once instead of paying another
    /// 10 s timeout each.
    failed: Mutex<HashSet<String>>,
    swept: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the rc file looks like now; part of the cache key, so editing it mid-session forces a
/// fresh snapshot.
fn rc_state<P: ReadProof>(lane: &P, path: &Path) -> (bool, u128, u64) {
    match easyhub_fsio::metadata(lane, path) {
        Ok(meta) => {
            let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
            (true, mtime, meta.len())
        }
        Err(_) => (false, 0, 0),
    }
}

fn sweep_stale<P: WriteProof>(lane: &P, dir: &Path) {
    let Ok(entries) = easyhub_fsio::read_dir(lane, dir) else { return };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("snapshot-") || !name.ends_with(".sh") {
            continue;
        }
        let old = entry
            .metadata(lane)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age.as_millis() > SNAPSHOT_STALE_MS);
        if old {
            let _ = easyhub_fsio::remove_file(lane, entry.path());
        }
    }
}

/// The login shell's environment: loader / secret / host variables scrubbed (it sources the
/// user's rc file, which can exfiltrate whatever it inherits), prompts blank so an interactive
/// sourcing prints no PS1 noise.
fn snapshot_env(shell_path: &str) -> EnvSpec {
    let remove = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).filter(|name| is_scrubbed(name)).collect();
    let set = [
        ("SHELL", shell_path),
        ("GIT_EDITOR", "true"),
        ("CLAUDECODE", "1"),
        ("PS1", ""),
        ("PS2", ""),
        ("PS3", ""),
        ("PS4", ""),
        ("PROMPT", ""),
        ("RPROMPT", ""),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    EnvSpec { inherit: true, set, remove }
}

fn fresh_snapshot_path(dir: &Path, shell_path: &str) -> PathBuf {
    let lower = shell_path.to_lowercase();
    let tag = if lower.contains("zsh") {
        "zsh"
    } else if lower.contains("bash") {
        "bash"
    } else {
        "sh"
    };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let suffix = {
        use sha2::Digest;
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let digest = sha2::Sha256::digest(format!("{stamp}:{}:{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)));
        digest.iter().take(3).map(|b| format!("{b:02x}")).collect::<String>()
    };
    dir.join(format!("snapshot-{tag}-{stamp}-{suffix}.sh"))
}

/// Where a snapshot is requested from.
pub struct SnapshotRequest<'a> {
    pub processes: &'a Arc<dyn ProcessManager>,
    /// A call's start: the rc-file probe and cache existence check.
    pub lane: SpawnIo,
    /// Snapshot directory setup, stale sweep, and failed-snapshot removal.
    pub maintenance: MaintenanceIo,
    pub cancel: &'a CancellationToken,
    pub shell_path: &'a str,
    pub data_dir: &'a Path,
    pub launcher_dir: &'a str,
    pub cwd: AbsPath,
    pub thread: ThreadId,
    pub call: ToolCallId,
}

impl Snapshots {
    /// The snapshot file for the shell, generating it on first use; `None` when generation failed
    /// (the command then runs without the snapshot prelude).
    pub async fn get(&self, request: SnapshotRequest<'_>) -> Option<PathBuf> {
        let home = dirs::home_dir()?.to_string_lossy().into_owned();
        let config = PathBuf::from(config_file(request.shell_path, &home));
        let dir = request.data_dir.join("shell-snapshots");
        let sweep = !self.swept.swap(true, Ordering::AcqRel);
        let (sweep_dir, config_probe) = (dir.clone(), config.clone());
        let probe = if sweep {
            request
                .maintenance
                .submit(request.cancel, move |lane| {
                    sweep_stale(lane, &sweep_dir);
                    rc_state(lane, &config_probe)
                })
                .ok()?
                .await
                .ok()?
        } else {
            request.lane.submit(request.cancel, move |lane| rc_state(lane, &config_probe)).ok()?.await.ok()?
        };
        let (config_exists, mtime, size) = probe;
        let key = format!("{}|{mtime}|{size}", request.shell_path);
        if lock(&self.failed).contains(&key) {
            return None;
        }
        let cached = lock(&self.cache).get(&key).cloned();
        if let Some(path) = cached {
            let probe = path.clone();
            let present = request.lane.submit(request.cancel, move |lane| easyhub_fsio::exists(lane, &probe).unwrap_or(false)).ok()?.await.ok()?;
            if present {
                return Some(path);
            }
        }
        let path = fresh_snapshot_path(&dir, request.shell_path);
        let made = path.clone();
        let make_dir = dir.clone();
        let _ = request
            .maintenance
            .submit(request.cancel, move |lane| {
                let _ = easyhub_fsio::create_dir_all(lane, &make_dir);
                made
            })
            .ok()?
            .await;
        let result = self.run(&request, &path, config_exists.then(|| config.to_string_lossy().into_owned())).await;
        self.record(key, &result, request.cancel.is_cancelled());
        result
    }

    /// A snapshot a stopped call never finished says nothing about the shell: only an uncancelled
    /// failure is remembered.
    fn record(&self, key: String, result: &Option<PathBuf>, cancelled: bool) {
        match result {
            Some(path) => {
                lock(&self.cache).insert(key, path.clone());
            }
            None if !cancelled => {
                lock(&self.failed).insert(key);
            }
            None => {}
        }
    }

    /// Runs the dump script in a login shell (`-c -l`: login mode runs the profile without
    /// bash-completion's `find` subshells, which leak on a timeout kill).
    async fn run(&self, request: &SnapshotRequest<'_>, path: &Path, config: Option<String>) -> Option<PathBuf> {
        let script = snapshot_script(request.shell_path, &path.to_string_lossy(), config.as_deref(), request.launcher_dir);
        let handle = ProcessHandle(format!("snapshot-{}", request.call));
        let spawn = SpawnRequest {
            handle: handle.clone(),
            command: CommandSpec::Argv { program: request.shell_path.to_owned(), args: vec!["-c".into(), "-l".into(), script] },
            cwd: request.cwd.clone(),
            env: snapshot_env(request.shell_path),
            pty: None,
            stdin_piped: false,
            output: OutputMode::Separate,
            owner: ProcessOwner::Tool { thread_id: request.thread.clone(), tool_call_id: request.call.clone() },
            time_limit: Some(SNAPSHOT_TIMEOUT),
            no_child_processes: false,
            sandbox: None,
        };
        let mut finished_ok = false;
        let spawned = tokio::select! {
            biased;
            () = request.cancel.cancelled() => false,
            () = easyhub_rt::time::sleep(SNAPSHOT_TIMEOUT) => false,
            res = request.processes.spawn(spawn) => res.is_ok(),
        };
        if spawned && let Ok(mut source) = request.processes.subscribe(&handle, Some(0)) {
            let mut stopped = false;
            loop {
                let event = tokio::select! {
                    event = source.next() => event,
                    () = request.cancel.cancelled(), if !stopped => {
                        stopped = true;
                        let _ = request.processes.kill(&handle);
                        continue;
                    }
                };
                let Some(event) = event else { break };
                if let ProcessEvent::Exited { exit, .. } = event {
                    finished_ok = !stopped && exit.killed.is_none() && exit.status == ExitStatus::Code(0);
                    break;
                }
            }
        }
        let target = path.to_owned();
        // The file's check runs whether or not the call was stopped: a stopped call's partial file goes too.
        request
            .maintenance
            .submit(&CancellationToken::new(), move |lane| {
                let keep = finished_ok && easyhub_fsio::read_to_string(lane, &target).is_ok_and(|content| snapshot_has_payload(&content));
                if keep {
                    Some(target)
                } else {
                    // A failure may leave a partly written file behind; an empty snapshot is rejected.
                    let _ = easyhub_fsio::remove_file(lane, &target);
                    None
                }
            })
            .ok()?
            .await
            .ok()?
    }

    /// Removes every snapshot this runtime made; the host calls it at graceful shutdown
    /// (`drainShellSnapshots`, Node's process-exit hook).
    pub async fn drain(&self, lane: MaintenanceIo, cancel: &CancellationToken) {
        let files: Vec<PathBuf> = std::mem::take(&mut *lock(&self.cache)).into_values().collect();
        if let Ok(job) = lane.submit(cancel, move |lane| {
            for file in files {
                let _ = easyhub_fsio::remove_file(lane, file);
            }
        }) {
            let _ = job.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_call_does_not_disable_the_shell_snapshot() {
        let snapshots = Snapshots::default();
        snapshots.record("bash|1|1".into(), &None, true);
        assert!(lock(&snapshots.failed).is_empty());
        snapshots.record("bash|1|1".into(), &None, false);
        assert!(lock(&snapshots.failed).contains("bash|1|1"));
    }

    /// A snapshot that would run for its whole 10 s limit ends when the call is stopped: the
    /// process is killed and its half-made file is gone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_call_ends_its_snapshot_process_at_once() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let shell = dir.path().join("slowbash");
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &shell, "#!/bin/sh\nexec sleep 30\n").unwrap();
        easyhub_fsio::set_permissions(&easyhub_fsio::Unlaned, &shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tokens = easyhub_rt::testing::tokens();
        let processes: Arc<dyn ProcessManager> = Arc::new(easyhub_spawn::LocalProcessManager::new(tokens.spawn_io, easyhub_spawn::ProcessConfig::default()));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let shell_path = shell.to_string_lossy().into_owned();
        let request = SnapshotRequest {
            processes: &processes,
            lane: tokens.spawn_io,
            maintenance: tokens.maintenance_io,
            cancel: &cancel,
            shell_path: &shell_path,
            data_dir: dir.path(),
            launcher_dir: "",
            cwd: AbsPath::new(dir.path()).unwrap(),
            thread: ThreadId::from("t"),
            call: ToolCallId::from("c"),
        };
        let target = dir.path().join("snapshot-sh-1-abc.sh");
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &target, "partial").unwrap();
        let started = std::time::Instant::now();
        let made = Snapshots::default().run(&request, &target, None).await;
        assert!(made.is_none() && !easyhub_fsio::exists(&easyhub_fsio::Unlaned, &target).unwrap());
        assert!(started.elapsed() < SNAPSHOT_TIMEOUT / 2, "the wait ended with the call, not at the snapshot's limit: {:?}", started.elapsed());
    }

    #[test]
    fn snapshot_paths_made_in_one_millisecond_differ() {
        let dir = Path::new("/tmp");
        let paths: HashSet<PathBuf> = (0..50).map(|_| fresh_snapshot_path(dir, "/bin/bash")).collect();
        assert_eq!(paths.len(), 50);
    }

    #[tokio::test]
    async fn drain_removes_every_snapshot_file_the_runtime_made() {
        let dir = tempfile::tempdir().unwrap();
        let snapshots = Snapshots::default();
        let file = dir.path().join("snapshot-bash-1-abc.sh");
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &file, "alias ll='ls -l'").unwrap();
        lock(&snapshots.cache).insert("bash|1|1".into(), file.clone());
        snapshots.drain(easyhub_rt::testing::tokens().maintenance_io, &CancellationToken::new()).await;
        assert!(!easyhub_fsio::exists(&easyhub_fsio::Unlaned, &file).unwrap());
        assert!(lock(&snapshots.cache).is_empty());
    }
}

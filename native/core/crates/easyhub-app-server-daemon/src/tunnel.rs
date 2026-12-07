//! Fail-closed tunnel manager wrapper for `cloudflared` and `tailscale funnel`.
//!
//! Always executes tunnel binaries directly via [`CommandSpec::Argv`] (`shell: false`) through
//! EasyHub's shared [`ProcessManager`], validates local loopback targets, ports, tokens, and
//! discovered HTTPS public URLs, bounds startup wait and captured log bytes, and guarantees
//! process tree cleanup on timeout, explicit stop, or drop.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::process::CommandSpec;
use easyhub_core_api::domain::process::EnvSpec;
use easyhub_core_api::domain::process::OutputMode;
use easyhub_core_api::domain::process::ProcessError;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::process::ProcessOwner;
use easyhub_core_api::domain::process::SpawnRequest;
use easyhub_protocol::ProcessHandle;
use easyhub_rt::time::timeout;

// WHY: bounds startup wait so a stalled tunnel binary cannot hang daemon operations indefinitely.
pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
// WHY: upper bound on caller-supplied startup timeout to enforce fail-closed liveness.
pub const MAX_STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
// WHY: minimum startup timeout so zero-duration timeouts fail validation rather than thrashing spawns.
pub const MIN_STARTUP_TIMEOUT: Duration = Duration::from_millis(100);
// WHY: bounds captured tunnel stdout/stderr during startup to prevent memory exhaustion.
pub const MAX_TUNNEL_LOG_BYTES: usize = 64 * 1024;
// WHY: bounds discovered public URL length before parsing and host suffix validation.
pub const MAX_PUBLIC_URL_BYTES: usize = 256;
// WHY: bounds tunnel binary path length and guards against malformed argv injection.
pub const MAX_BINARY_PATH_BYTES: usize = 512;
// WHY: bounds named cloudflared tunnel token passed through environment variables.
pub const MAX_TUNNEL_TOKEN_BYTES: usize = 2_048;
// WHY: Tailscale Funnel only permits HTTPS listeners on ports 443, 8443, and 10000.
pub const TAILSCALE_ALLOWED_HTTPS_PORTS: [u16; 3] = [443, 8443, 10_000];

static NEXT_TUNNEL_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelProvider {
    Cloudflared,
    TailscaleFunnel,
}

impl TunnelProvider {
    pub const fn default_binary(self) -> &'static str {
        match self {
            Self::Cloudflared => "cloudflared",
            Self::TailscaleFunnel => "tailscale",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunnelMode {
    CloudflaredQuick,
    CloudflaredNamed {
        /// Passed exclusively via `TUNNEL_TOKEN` env var, never on argv.
        token: String,
        /// Expected public HTTPS hostname (for example `agent.example.com`).
        public_hostname: String,
    },
    TailscaleFunnel {
        /// External HTTPS port exposed by Tailscale Funnel (`443`, `8443`, or `10000`).
        https_port: u16,
    },
}

impl TunnelMode {
    pub const fn provider(&self) -> TunnelProvider {
        match self {
            Self::CloudflaredQuick | Self::CloudflaredNamed { .. } => TunnelProvider::Cloudflared,
            Self::TailscaleFunnel { .. } => TunnelProvider::TailscaleFunnel,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TunnelConfig {
    pub mode: TunnelMode,
    pub local_host: String,
    pub local_port: u16,
    pub binary_override: Option<String>,
    pub startup_timeout: Duration,
}

impl TunnelConfig {
    pub fn cloudflared_quick(local_port: u16) -> Self {
        Self {
            mode: TunnelMode::CloudflaredQuick,
            local_host: "127.0.0.1".to_owned(),
            local_port,
            binary_override: None,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
        }
    }

    pub fn tailscale_funnel(local_port: u16, https_port: u16) -> Self {
        Self {
            mode: TunnelMode::TailscaleFunnel { https_port },
            local_host: "127.0.0.1".to_owned(),
            local_port,
            binary_override: None,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunnelState {
    Stopped,
    Starting { provider: TunnelProvider },
    Running { provider: TunnelProvider, public_url: String },
    Failed { reason: String },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TunnelError {
    #[error("local tunnel target port must be non-zero")]
    InvalidPort,
    #[error("tunnel local target host must be loopback, got {0:?}")]
    NonLoopbackTarget(String),
    #[error("invalid tunnel binary path: {0}")]
    InvalidBinary(String),
    #[error("invalid tunnel argument: {0}")]
    InvalidArgument(String),
    #[error("startup timeout {0:?} must be within {MIN_STARTUP_TIMEOUT:?}..={MAX_STARTUP_TIMEOUT:?}")]
    InvalidTimeout(Duration),
    #[error("tunnel is already active")]
    AlreadyRunning,
    #[error("tunnel failed to start: {0}")]
    SpawnFailed(String),
    #[error("tunnel timed out after {0:?} before becoming ready")]
    StartupTimeout(Duration),
    #[error("tunnel exited before becoming ready: {0}")]
    ExitedEarly(String),
}

/// Validated direct-exec launch plan (`shell: false`, never invokes a command interpreter).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedTunnelLaunch {
    pub provider: TunnelProvider,
    pub program: String,
    pub args: Vec<String>,
    pub env_set: Vec<(String, String)>,
    pub expected_public_url: Option<String>,
}

fn validate_loopback_host(raw: &str) -> Result<String, TunnelError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err(TunnelError::NonLoopbackTarget(raw.to_owned()));
    }
    if trimmed.eq_ignore_ascii_case("localhost") {
        return Ok("127.0.0.1".to_owned());
    }
    let unbracketed = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(trimmed);
    let Ok(ip) = unbracketed.parse::<IpAddr>() else {
        return Err(TunnelError::NonLoopbackTarget(raw.to_owned()));
    };
    if !ip.is_loopback() {
        return Err(TunnelError::NonLoopbackTarget(raw.to_owned()));
    }
    match ip {
        IpAddr::V4(v4) => Ok(v4.to_string()),
        IpAddr::V6(v6) => Ok(format!("[{v6}]")),
    }
}

fn validate_binary(binary: &str) -> Result<String, TunnelError> {
    if binary.is_empty() || binary.len() > MAX_BINARY_PATH_BYTES {
        return Err(TunnelError::InvalidBinary("binary path is empty or exceeds length cap".to_owned()));
    }
    if binary.starts_with('-') {
        return Err(TunnelError::InvalidBinary("binary path must not start with '-'".to_owned()));
    }
    if binary.bytes().any(|b| b == 0 || b.is_ascii_control()) {
        return Err(TunnelError::InvalidBinary("binary path contains control characters".to_owned()));
    }
    if binary.trim().is_empty() {
        return Err(TunnelError::InvalidBinary("binary path is blank".to_owned()));
    }
    Ok(binary.to_owned())
}

fn validate_hostname(host: &str) -> Result<String, TunnelError> {
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return Err(TunnelError::InvalidArgument(format!("invalid public hostname: {host:?}")));
    }
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err(TunnelError::InvalidArgument(format!("malformed public hostname: {host:?}")));
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err(TunnelError::InvalidArgument(format!("invalid hostname label in {host:?}")));
        }
        if !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(TunnelError::InvalidArgument(format!("illegal character in hostname {host:?}")));
        }
    }
    Ok(host.to_ascii_lowercase())
}

fn validate_token(token: &str) -> Result<String, TunnelError> {
    if token.is_empty() || token.len() > MAX_TUNNEL_TOKEN_BYTES {
        return Err(TunnelError::InvalidArgument("tunnel token is empty or exceeds length cap".to_owned()));
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(TunnelError::InvalidArgument("tunnel token contains whitespace or control characters".to_owned()));
    }
    Ok(token.to_owned())
}

/// Validates [`TunnelConfig`] and builds a `shell: false` argv launch plan.
pub fn build_tunnel_launch(config: &TunnelConfig) -> Result<ValidatedTunnelLaunch, TunnelError> {
    if config.local_port == 0 {
        return Err(TunnelError::InvalidPort);
    }
    if config.startup_timeout < MIN_STARTUP_TIMEOUT || config.startup_timeout > MAX_STARTUP_TIMEOUT {
        return Err(TunnelError::InvalidTimeout(config.startup_timeout));
    }
    let host = validate_loopback_host(&config.local_host)?;
    let provider = config.mode.provider();
    let program = match &config.binary_override {
        Some(custom) => validate_binary(custom)?,
        None => provider.default_binary().to_owned(),
    };

    let target_url = format!("http://{host}:{}", config.local_port);
    let (args, env_set, expected_public_url) = match &config.mode {
        TunnelMode::CloudflaredQuick => (vec!["tunnel".to_owned(), "--no-autoupdate".to_owned(), "--url".to_owned(), target_url], Vec::new(), None),
        TunnelMode::CloudflaredNamed { token, public_hostname } => {
            let token = validate_token(token)?;
            let hostname = validate_hostname(public_hostname)?;
            (
                vec!["tunnel".to_owned(), "--no-autoupdate".to_owned(), "run".to_owned()],
                vec![("TUNNEL_TOKEN".to_owned(), token)],
                Some(format!("https://{hostname}")),
            )
        }
        TunnelMode::TailscaleFunnel { https_port } => {
            if !TAILSCALE_ALLOWED_HTTPS_PORTS.contains(https_port) {
                return Err(TunnelError::InvalidArgument(format!(
                    "tailscale funnel https_port must be one of {TAILSCALE_ALLOWED_HTTPS_PORTS:?}, got {https_port}"
                )));
            }
            (vec!["funnel".to_owned(), "--bg=false".to_owned(), format!("--https={https_port}"), target_url], Vec::new(), None)
        }
    };

    for arg in &args {
        if arg.bytes().any(|b| b == 0 || b.is_ascii_control()) {
            return Err(TunnelError::InvalidArgument("argv contains control characters".to_owned()));
        }
    }

    Ok(ValidatedTunnelLaunch { provider, program, args, env_set, expected_public_url })
}

/// Validates and extracts an HTTPS public tunnel URL emitted by a tunnel process.
pub fn extract_public_url(provider: TunnelProvider, text: &str) -> Option<String> {
    let required_suffix = match provider {
        TunnelProvider::Cloudflared => ".trycloudflare.com",
        TunnelProvider::TailscaleFunnel => ".ts.net",
    };

    let mut cursor = text;
    while let Some(pos) = cursor.find("https://") {
        let candidate_slice = &cursor[pos..];
        let raw_end =
            candidate_slice.find(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | '\'' | '<' | '>' | ')' | ']' | ',')).unwrap_or(candidate_slice.len());
        let raw_url = candidate_slice[..raw_end].trim_end_matches('/');
        if let Some(validated) = validate_discovered_url(raw_url, required_suffix) {
            return Some(validated);
        }
        cursor = &candidate_slice["https://".len()..];
    }
    None
}

fn validate_discovered_url(raw_url: &str, required_suffix: &str) -> Option<String> {
    if raw_url.len() > MAX_PUBLIC_URL_BYTES {
        return None;
    }
    if raw_url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return None;
    }
    let after_scheme = raw_url.strip_prefix("https://")?;
    if after_scheme.contains('@') || after_scheme.contains('?') || after_scheme.contains('#') {
        return None;
    }
    let authority = after_scheme.split('/').next()?;
    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(port_str) = port_opt {
        let port: u16 = port_str.parse().ok()?;
        if port == 0 {
            return None;
        }
    }
    let normalized_host = validate_hostname(host).ok()?;
    let prefix = normalized_host.strip_suffix(required_suffix)?;
    if prefix.is_empty() || prefix.ends_with('.') {
        return None;
    }
    match port_opt {
        Some(port) => Some(format!("https://{normalized_host}:{port}")),
        None => Some(format!("https://{normalized_host}")),
    }
}

fn named_cloudflared_ready(line: &str) -> bool {
    line.contains("Registered tunnel connection")
}

struct ActiveTunnel {
    handle: ProcessHandle,
    state: TunnelState,
}

/// Manages at most one active external tunnel child process with tree-kill cleanup on stop/drop.
pub struct TunnelManager {
    processes: Arc<dyn ProcessManager>,
    inner: Mutex<ActiveTunnel>,
}

impl TunnelManager {
    pub fn new(processes: Arc<dyn ProcessManager>) -> Self {
        Self { processes, inner: Mutex::new(ActiveTunnel { handle: ProcessHandle("tunnel-idle".to_owned()), state: TunnelState::Stopped }) }
    }

    pub fn state(&self) -> TunnelState {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).state.clone()
    }

    /// Validates `config`, launches the tunnel binary (`shell: false`), and waits up to
    /// `config.startup_timeout` for readiness. Kills the child on timeout or early failure.
    pub async fn start(&self, config: &TunnelConfig, cwd: AbsPath) -> Result<String, TunnelError> {
        let launch = build_tunnel_launch(config)?;
        let handle = ProcessHandle(format!("easyhub-tunnel-{}", NEXT_TUNNEL_SEQ.fetch_add(1, Ordering::Relaxed)));

        {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            match &guard.state {
                TunnelState::Starting { .. } | TunnelState::Running { .. } => {
                    return Err(TunnelError::AlreadyRunning);
                }
                TunnelState::Stopped | TunnelState::Failed { .. } => {
                    guard.handle = handle.clone();
                    guard.state = TunnelState::Starting { provider: launch.provider };
                }
            }
        }

        let request = SpawnRequest {
            handle: handle.clone(),
            command: CommandSpec::Argv { program: launch.program.clone(), args: launch.args.clone() },
            cwd,
            env: EnvSpec { inherit: true, set: launch.env_set.clone(), remove: Vec::new() },
            pty: None,
            stdin_piped: false,
            output: OutputMode::Merged,
            owner: ProcessOwner::Internal,
            time_limit: None,
            no_child_processes: false,
            sandbox: None,
        };

        let spawned = self.processes.spawn_subscribed(request).await;
        let (_spawned, mut events) = match spawned {
            Ok(pair) => pair,
            Err(error) => {
                let reason = format_spawn_error(&launch.program, error);
                self.set_failed(&handle, reason.clone());
                return Err(TunnelError::SpawnFailed(reason));
            }
        };

        let ready_fut = async {
            let mut captured = String::new();
            let mut scanned_bytes = 0usize;
            while let Some(event) = events.next().await {
                match event {
                    ProcessEvent::Output { bytes, .. } => {
                        let chunk = String::from_utf8_lossy(&bytes);
                        let remaining = MAX_TUNNEL_LOG_BYTES.saturating_sub(captured.len());
                        if remaining > 0 {
                            let take_len = floor_char_boundary(&chunk, remaining);
                            captured.push_str(&chunk[..take_len]);
                        }
                        while let Some(rel_nl) = captured[scanned_bytes..].find('\n') {
                            let line_end = scanned_bytes + rel_nl;
                            let line = captured[scanned_bytes..line_end].trim_end_matches('\r');
                            scanned_bytes = line_end + 1;
                            if let Some(expected_url) = &launch.expected_public_url {
                                if named_cloudflared_ready(line) {
                                    return Ok(expected_url.clone());
                                }
                            } else if let Some(url) = extract_public_url(launch.provider, line) {
                                return Ok(url);
                            }
                        }
                    }
                    ProcessEvent::Exited { exit, .. } => {
                        let detail = format!("status={:?} killed={:?}", exit.status, exit.killed);
                        return Err(TunnelError::ExitedEarly(detail));
                    }
                }
            }
            Err(TunnelError::ExitedEarly("event stream closed before tunnel became ready".to_owned()))
        };

        match timeout(config.startup_timeout, ready_fut).await {
            Ok(Ok(public_url)) => {
                let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.handle == handle {
                    guard.state = TunnelState::Running { provider: launch.provider, public_url: public_url.clone() };
                }
                Ok(public_url)
            }
            Ok(Err(error)) => {
                let _ = self.processes.kill(&handle);
                self.set_failed(&handle, error.to_string());
                Err(error)
            }
            Err(_) => {
                let _ = self.processes.kill(&handle);
                let error = TunnelError::StartupTimeout(config.startup_timeout);
                self.set_failed(&handle, error.to_string());
                Err(error)
            }
        }
    }

    /// Stops any active tunnel process and transitions the state to [`TunnelState::Stopped`].
    pub fn stop(&self) {
        let handle_to_kill = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let kill = match &guard.state {
                TunnelState::Starting { .. } | TunnelState::Running { .. } => Some(guard.handle.clone()),
                TunnelState::Stopped | TunnelState::Failed { .. } => None,
            };
            guard.state = TunnelState::Stopped;
            kill
        };
        if let Some(handle) = handle_to_kill {
            let _ = self.processes.kill(&handle);
        }
    }

    fn set_failed(&self, handle: &ProcessHandle, reason: String) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.handle == *handle {
            guard.state = TunnelState::Failed { reason };
        }
    }
}

impl Drop for TunnelManager {
    fn drop(&mut self) {
        self.stop();
    }
}

fn format_spawn_error(program: &str, error: ProcessError) -> String {
    format!("{program}: {error}")
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use easyhub_core_api::domain::common::EventSource;
    use easyhub_core_api::domain::process::ExitStatus;
    use easyhub_core_api::domain::process::OutputStream;
    use easyhub_core_api::domain::process::ProcessExit;
    use easyhub_core_api::domain::process::ProcessInfo;
    use easyhub_core_api::domain::process::PtySize;
    use easyhub_core_api::domain::process::SpawnedProcess;
    use tokio::sync::mpsc;

    struct ChannelEvents(mpsc::UnboundedReceiver<ProcessEvent>);

    #[async_trait]
    impl EventSource<ProcessEvent> for ChannelEvents {
        async fn next(&mut self) -> Option<ProcessEvent> {
            self.0.recv().await
        }
    }

    enum ScriptedBehavior {
        EmitAndStayAlive(Vec<&'static str>),
        HangForever,
        ExitImmediately(i32),
    }

    struct FakeProcessManager {
        behavior: ScriptedBehavior,
        spawned_requests: Mutex<Vec<SpawnRequest>>,
        killed_handles: Mutex<Vec<ProcessHandle>>,
        _senders: Mutex<Vec<mpsc::UnboundedSender<ProcessEvent>>>,
    }

    impl FakeProcessManager {
        fn new(behavior: ScriptedBehavior) -> Arc<Self> {
            Arc::new(Self { behavior, spawned_requests: Mutex::new(Vec::new()), killed_handles: Mutex::new(Vec::new()), _senders: Mutex::new(Vec::new()) })
        }
    }

    #[async_trait]
    impl ProcessManager for FakeProcessManager {
        async fn spawn(&self, request: SpawnRequest) -> Result<SpawnedProcess, ProcessError> {
            let handle = request.handle.clone();
            self.spawned_requests.lock().unwrap().push(request);
            Ok(SpawnedProcess { handle, pid: 42_000 })
        }

        async fn spawn_subscribed(&self, request: SpawnRequest) -> Result<(SpawnedProcess, Box<dyn EventSource<ProcessEvent>>), ProcessError> {
            let handle = request.handle.clone();
            self.spawned_requests.lock().unwrap().push(request);
            let (tx, rx) = mpsc::unbounded_channel();
            match &self.behavior {
                ScriptedBehavior::EmitAndStayAlive(lines) => {
                    for (seq, line) in lines.iter().enumerate() {
                        let _ = tx.send(ProcessEvent::Output { seq: seq as u64, stream: OutputStream::Stdout, bytes: line.as_bytes().to_vec() });
                    }
                }
                ScriptedBehavior::HangForever => {}
                ScriptedBehavior::ExitImmediately(code) => {
                    let _ = tx.send(ProcessEvent::Exited { seq: 0, exit: ProcessExit { status: ExitStatus::Code(*code), killed: None } });
                }
            }
            self._senders.lock().unwrap().push(tx);
            Ok((SpawnedProcess { handle, pid: 42_000 }, Box::new(ChannelEvents(rx))))
        }

        fn subscribe(&self, _handle: &ProcessHandle, _from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
            Err(ProcessError::UnknownHandle)
        }

        fn subscribe_holding(&self, _handle: &ProcessHandle, _from_seq: Option<u64>) -> Result<Box<dyn EventSource<ProcessEvent>>, ProcessError> {
            Err(ProcessError::UnknownHandle)
        }

        async fn write_stdin(&self, _handle: &ProcessHandle, _bytes: Vec<u8>) -> Result<(), ProcessError> {
            Ok(())
        }

        fn close_stdin(&self, _handle: &ProcessHandle) -> Result<(), ProcessError> {
            Ok(())
        }

        fn resize_pty(&self, _handle: &ProcessHandle, _size: PtySize) -> Result<(), ProcessError> {
            Ok(())
        }

        fn kill(&self, handle: &ProcessHandle) -> Result<(), ProcessError> {
            self.killed_handles.lock().unwrap().push(handle.clone());
            Ok(())
        }

        fn list(&self) -> Vec<ProcessInfo> {
            Vec::new()
        }
    }

    #[test]
    fn launch_builder_validates_fail_closed_and_keeps_tokens_off_argv() {
        // Port 0 rejected.
        assert_eq!(build_tunnel_launch(&TunnelConfig::cloudflared_quick(0)), Err(TunnelError::InvalidPort));

        // Non-loopback host rejected.
        let mut bad_host = TunnelConfig::cloudflared_quick(8787);
        bad_host.local_host = "192.168.1.10".to_owned();
        assert!(matches!(build_tunnel_launch(&bad_host), Err(TunnelError::NonLoopbackTarget(_))));

        // Leading dash binary override rejected.
        let mut dash_bin = TunnelConfig::cloudflared_quick(8787);
        dash_bin.binary_override = Some("--malicious".to_owned());
        assert!(matches!(build_tunnel_launch(&dash_bin), Err(TunnelError::InvalidBinary(_))));

        // Invalid tailscale HTTPS port rejected.
        assert!(matches!(build_tunnel_launch(&TunnelConfig::tailscale_funnel(8787, 80)), Err(TunnelError::InvalidArgument(_))));

        // Valid tailscale funnel builds clean direct argv.
        let ts = build_tunnel_launch(&TunnelConfig::tailscale_funnel(8787, 443)).unwrap();
        assert_eq!(ts.program, "tailscale");
        assert_eq!(ts.args, vec!["funnel", "--bg=false", "--https=443", "http://127.0.0.1:8787"]);

        // Named cloudflared tunnel passes token ONLY in env_set, never argv.
        let named_cfg = TunnelConfig {
            mode: TunnelMode::CloudflaredNamed { token: "super-secret-tunnel-token-123".to_owned(), public_hostname: "agent.example.com".to_owned() },
            local_host: "localhost".to_owned(),
            local_port: 8787,
            binary_override: None,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
        };
        let named = build_tunnel_launch(&named_cfg).unwrap();
        assert_eq!(named.args, vec!["tunnel", "--no-autoupdate", "run"]);
        assert!(!named.args.iter().any(|arg| arg.contains("super-secret")));
        assert_eq!(named.env_set, vec![("TUNNEL_TOKEN".to_owned(), "super-secret-tunnel-token-123".to_owned())]);
        assert_eq!(named.expected_public_url.as_deref(), Some("https://agent.example.com"));
    }

    #[test]
    fn public_url_extractor_enforces_https_and_provider_domains() {
        let cf_log = "2026-12-08 INF |  https://quiet-river-42.trycloudflare.com/  |";
        assert_eq!(extract_public_url(TunnelProvider::Cloudflared, cf_log).as_deref(), Some("https://quiet-river-42.trycloudflare.com"));

        let ts_log = "Available on the internet:\nhttps://devbox.tail12345.ts.net/\n|-- proxy http://127.0.0.1:8787";
        assert_eq!(extract_public_url(TunnelProvider::TailscaleFunnel, ts_log).as_deref(), Some("https://devbox.tail12345.ts.net"));

        // Rejects http://, wrong suffix, userinfo, and query strings.
        assert_eq!(extract_public_url(TunnelProvider::Cloudflared, "http://foo.trycloudflare.com"), None);
        assert_eq!(extract_public_url(TunnelProvider::Cloudflared, "https://evil.example.com"), None);
        assert_eq!(extract_public_url(TunnelProvider::Cloudflared, "https://user:pass@foo.trycloudflare.com"), None);
        assert_eq!(extract_public_url(TunnelProvider::TailscaleFunnel, "https://foo.trycloudflare.com"), None);
    }

    #[tokio::test]
    async fn manager_runs_direct_argv_tracks_state_and_cleans_up_on_drop() {
        let fake = FakeProcessManager::new(ScriptedBehavior::EmitAndStayAlive(vec![
            "2026-12-08 INF Starting quick tunnel\n",
            "2026-12-08 INF | https://demo-",
            "box-1.trycloudflare.com |\n",
        ]));
        let mgr = TunnelManager::new(fake.clone());
        let cfg = TunnelConfig::cloudflared_quick(8787);
        let cwd = AbsPath::new(std::env::temp_dir()).unwrap();

        let url = mgr.start(&cfg, cwd.clone()).await.unwrap();
        assert_eq!(url, "https://demo-box-1.trycloudflare.com");
        assert_eq!(mgr.state(), TunnelState::Running { provider: TunnelProvider::Cloudflared, public_url: url });

        // Verify shell: false (CommandSpec::Argv).
        {
            let reqs = fake.spawned_requests.lock().unwrap();
            assert_eq!(reqs.len(), 1);
            assert!(matches!(reqs[0].command, CommandSpec::Argv { .. }));
        }

        // Starting while already running fails closed.
        assert_eq!(mgr.start(&cfg, cwd).await, Err(TunnelError::AlreadyRunning));

        // Dropping manager kills active child process.
        drop(mgr);
        assert_eq!(fake.killed_handles.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn manager_kills_child_on_startup_timeout_and_handles_early_exit() {
        let hanging = FakeProcessManager::new(ScriptedBehavior::HangForever);
        let mgr = TunnelManager::new(hanging.clone());
        let mut cfg = TunnelConfig::cloudflared_quick(8787);
        cfg.startup_timeout = Duration::from_millis(120);

        let err = mgr.start(&cfg, AbsPath::new(std::env::temp_dir()).unwrap()).await.unwrap_err();
        assert_eq!(err, TunnelError::StartupTimeout(Duration::from_millis(120)));
        assert_eq!(hanging.killed_handles.lock().unwrap().len(), 1);
        assert!(matches!(mgr.state(), TunnelState::Failed { .. }));

        let crashing = FakeProcessManager::new(ScriptedBehavior::ExitImmediately(2));
        let mgr2 = TunnelManager::new(crashing);
        let err2 = mgr2.start(&cfg, AbsPath::new(std::env::temp_dir()).unwrap()).await.unwrap_err();
        assert!(matches!(err2, TunnelError::ExitedEarly(_)));
        assert!(matches!(mgr2.state(), TunnelState::Failed { .. }));
    }
}

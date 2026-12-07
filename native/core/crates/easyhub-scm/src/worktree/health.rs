//! Active TCP health probe monitor for worktree services (`pending` / `healthy` / `unhealthy`).
//!
//! Uses `tokio::net::TcpStream::connect` with [`easyhub_rt::time`] timers so replay/virtual clocks
//! observe all deadlines and cancellation stops probes cleanly without leaking tasks.

use std::net::Ipv4Addr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;
use std::time::Duration;

use easyhub_rt::TaskClass;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

// WHY: Reject sub-10ms probe loops to avoid CPU spin on localhost.
pub const MIN_PROBE_INTERVAL: Duration = Duration::from_millis(10);
// WHY: Keep probe cadence bounded so stale service states converge within a minute.
pub const MAX_PROBE_INTERVAL: Duration = Duration::from_secs(60);
// WHY: Reject sub-5ms connect timeouts that produce false negatives under load.
pub const MIN_CONNECT_TIMEOUT: Duration = Duration::from_millis(5);
// WHY: Bound per-probe connect hang time so shutdown and transitions stay responsive.
pub const MAX_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
// WHY: Cap consecutive failure thresholds to prevent accidental infinite grace periods.
pub const MAX_FAILURE_THRESHOLD: u32 = 1_000;
// WHY: Cap stored diagnostic error text per snapshot.
const MAX_ERROR_BYTES: usize = 256;

/// Explicit finite-state status for a monitored TCP service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthStatus {
    Pending,
    Healthy,
    Unhealthy,
}

impl HealthStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Healthy => "healthy",
            Self::Unhealthy => "unhealthy",
        }
    }
}

/// Snapshot published by [`TcpHealthMonitor`] after each probe tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthSnapshot {
    pub status: HealthStatus,
    pub consecutive_failures: u32,
    pub probes_completed: u64,
    pub last_error: Option<String>,
}

impl Default for HealthSnapshot {
    fn default() -> Self {
        Self { status: HealthStatus::Pending, consecutive_failures: 0, probes_completed: 0, last_error: None }
    }
}

impl HealthSnapshot {
    /// Applies one probe outcome to the health FSM.
    pub fn record_probe(&mut self, outcome: Result<(), String>, startup_grace_failures: u32, unhealthy_threshold: u32) {
        self.probes_completed = self.probes_completed.saturating_add(1);
        match outcome {
            Ok(()) => {
                self.status = HealthStatus::Healthy;
                self.consecutive_failures = 0;
                self.last_error = None;
            }
            Err(error) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                self.last_error = Some(truncate_error(&error));
                self.status = match self.status {
                    HealthStatus::Pending => {
                        if self.consecutive_failures > startup_grace_failures {
                            HealthStatus::Unhealthy
                        } else {
                            HealthStatus::Pending
                        }
                    }
                    HealthStatus::Healthy => {
                        if self.consecutive_failures >= unhealthy_threshold {
                            HealthStatus::Unhealthy
                        } else {
                            HealthStatus::Healthy
                        }
                    }
                    HealthStatus::Unhealthy => HealthStatus::Unhealthy,
                };
            }
        }
    }
}

fn truncate_error(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.len() + ch.len_utf8() > MAX_ERROR_BYTES {
            break;
        }
        out.push(ch);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HealthProbeConfigError {
    #[error("probe target port must be non-zero")]
    ZeroPort,
    #[error("probe interval {0:?} out of bounds ({MIN_PROBE_INTERVAL:?}..={MAX_PROBE_INTERVAL:?})")]
    InvalidInterval(Duration),
    #[error("connect timeout {0:?} out of bounds ({MIN_CONNECT_TIMEOUT:?}..={MAX_CONNECT_TIMEOUT:?})")]
    InvalidConnectTimeout(Duration),
    #[error("startup_grace_failures {0} exceeds maximum {MAX_FAILURE_THRESHOLD}")]
    InvalidStartupGrace(u32),
    #[error("unhealthy_threshold {0} must be in 1..={MAX_FAILURE_THRESHOLD}")]
    InvalidUnhealthyThreshold(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TcpHealthProbeConfig {
    pub addr: SocketAddr,
    pub probe_interval: Duration,
    pub connect_timeout: Duration,
    /// Number of initial failed probes kept in [`HealthStatus::Pending`] before marking [`HealthStatus::Unhealthy`].
    pub startup_grace_failures: u32,
    /// Consecutive failures after [`HealthStatus::Healthy`] required to transition to [`HealthStatus::Unhealthy`].
    pub unhealthy_threshold: u32,
    /// Optional finite probe count bound (`None` runs until cancelled or dropped).
    pub max_probes: Option<u64>,
}

impl TcpHealthProbeConfig {
    pub fn loopback_v4(port: u16) -> Self {
        Self {
            addr: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
            probe_interval: Duration::from_millis(500),
            connect_timeout: Duration::from_millis(250),
            startup_grace_failures: 3,
            unhealthy_threshold: 2,
            max_probes: None,
        }
    }

    pub fn loopback_v6(port: u16) -> Self {
        Self { addr: SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port), ..Self::loopback_v4(port) }
    }

    pub fn validate(&self) -> Result<(), HealthProbeConfigError> {
        if self.addr.port() == 0 {
            return Err(HealthProbeConfigError::ZeroPort);
        }
        if self.probe_interval < MIN_PROBE_INTERVAL || self.probe_interval > MAX_PROBE_INTERVAL {
            return Err(HealthProbeConfigError::InvalidInterval(self.probe_interval));
        }
        if self.connect_timeout < MIN_CONNECT_TIMEOUT || self.connect_timeout > MAX_CONNECT_TIMEOUT {
            return Err(HealthProbeConfigError::InvalidConnectTimeout(self.connect_timeout));
        }
        if self.startup_grace_failures > MAX_FAILURE_THRESHOLD {
            return Err(HealthProbeConfigError::InvalidStartupGrace(self.startup_grace_failures));
        }
        if self.unhealthy_threshold == 0 || self.unhealthy_threshold > MAX_FAILURE_THRESHOLD {
            return Err(HealthProbeConfigError::InvalidUnhealthyThreshold(self.unhealthy_threshold));
        }
        Ok(())
    }
}

/// Performs one bounded active TCP connect probe against `addr`.
pub async fn probe_tcp_once(addr: SocketAddr, connect_timeout: Duration, cancel: &CancellationToken) -> Option<Result<(), String>> {
    let connect = easyhub_rt::time::timeout(connect_timeout, TcpStream::connect(addr));
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        result = connect => Some(match result {
            Ok(Ok(_stream)) => Ok(()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err(format!("tcp connect timed out after {}ms", connect_timeout.as_millis())),
        }),
    }
}

/// Handle to a running active TCP health monitor. Dropping this handle cancels its background task.
pub struct TcpHealthMonitor {
    cancel: CancellationToken,
    rx: watch::Receiver<HealthSnapshot>,
}

impl TcpHealthMonitor {
    /// Validates `config` and starts the background TCP probe loop linked to `parent_cancel`.
    pub fn spawn(config: TcpHealthProbeConfig, parent_cancel: &CancellationToken) -> Result<Self, HealthProbeConfigError> {
        config.validate()?;
        let cancel = parent_cancel.child_token();
        let (tx, rx) = watch::channel(HealthSnapshot::default());
        let loop_cancel = cancel.clone();
        drop(easyhub_rt::spawn("scm-worktree-tcp-health", TaskClass::Work, async move {
            let mut snapshot = HealthSnapshot::default();
            loop {
                if let Some(limit) = config.max_probes
                    && snapshot.probes_completed >= limit
                {
                    break;
                }
                let Some(outcome) = probe_tcp_once(config.addr, config.connect_timeout, &loop_cancel).await else {
                    break;
                };
                snapshot.record_probe(outcome, config.startup_grace_failures, config.unhealthy_threshold);
                if tx.send(snapshot.clone()).is_err() {
                    break;
                }
                if let Some(limit) = config.max_probes
                    && snapshot.probes_completed >= limit
                {
                    break;
                }
                tokio::select! {
                    biased;
                    () = loop_cancel.cancelled() => break,
                    () = easyhub_rt::time::sleep(config.probe_interval) => {}
                }
            }
        }));
        Ok(Self { cancel, rx })
    }

    pub fn snapshot(&self) -> HealthSnapshot {
        self.rx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<HealthSnapshot> {
        self.rx.clone()
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }
}

impl Drop for TcpHealthMonitor {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn fsm_transitions_cover_pending_healthy_unhealthy_and_recovery() {
        let mut snap = HealthSnapshot::default();
        assert_eq!(snap.status, HealthStatus::Pending);

        // Two startup failures remain Pending when startup_grace_failures == 2.
        snap.record_probe(Err("refused".into()), 2, 2);
        assert_eq!(snap.status, HealthStatus::Pending);
        snap.record_probe(Err("refused".into()), 2, 2);
        assert_eq!(snap.status, HealthStatus::Pending);

        // Third consecutive failure exceeds grace -> Unhealthy.
        snap.record_probe(Err("refused".into()), 2, 2);
        assert_eq!(snap.status, HealthStatus::Unhealthy);
        assert_eq!(snap.consecutive_failures, 3);

        // First success transitions immediately to Healthy and resets failure count.
        snap.record_probe(Ok(()), 2, 2);
        assert_eq!(snap.status, HealthStatus::Healthy);
        assert_eq!(snap.consecutive_failures, 0);
        assert_eq!(snap.last_error, None);

        // One failure below unhealthy_threshold (2) keeps Healthy; second transitions to Unhealthy.
        snap.record_probe(Err("reset".into()), 2, 2);
        assert_eq!(snap.status, HealthStatus::Healthy);
        snap.record_probe(Err("reset".into()), 2, 2);
        assert_eq!(snap.status, HealthStatus::Unhealthy);
    }

    #[test]
    fn rejects_out_of_bounds_config_fail_closed() {
        assert_eq!(TcpHealthProbeConfig::loopback_v4(0).validate(), Err(HealthProbeConfigError::ZeroPort));
        let mut cfg = TcpHealthProbeConfig::loopback_v4(8080);
        cfg.probe_interval = Duration::from_millis(1);
        assert!(matches!(cfg.validate(), Err(HealthProbeConfigError::InvalidInterval(_))));

        let mut cfg = TcpHealthProbeConfig::loopback_v4(8080);
        cfg.connect_timeout = Duration::from_secs(60);
        assert!(matches!(cfg.validate(), Err(HealthProbeConfigError::InvalidConnectTimeout(_))));

        let mut cfg = TcpHealthProbeConfig::loopback_v4(8080);
        cfg.unhealthy_threshold = 0;
        assert!(matches!(cfg.validate(), Err(HealthProbeConfigError::InvalidUnhealthyThreshold(0))));

        let mut cfg = TcpHealthProbeConfig::loopback_v4(8080);
        cfg.startup_grace_failures = MAX_FAILURE_THRESHOLD + 1;
        assert!(matches!(cfg.validate(), Err(HealthProbeConfigError::InvalidStartupGrace(_))));
    }

    #[tokio::test]
    async fn live_tcp_monitor_detects_healthy_and_unhealthy_transitions_and_cancels_cleanly() {
        let _ = easyhub_rt::testing::tokens();
        let listener = TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();

        let cfg = TcpHealthProbeConfig {
            addr,
            probe_interval: Duration::from_millis(20),
            connect_timeout: Duration::from_millis(100),
            startup_grace_failures: 1,
            unhealthy_threshold: 2,
            max_probes: None,
        };
        let monitor = TcpHealthMonitor::spawn(cfg, &cancel).unwrap();
        let mut rx = monitor.subscribe();

        easyhub_rt::time::timeout(Duration::from_secs(3), rx.wait_for(|s| s.status == HealthStatus::Healthy)).await.expect("should become healthy").unwrap();

        // Drop the listener so subsequent probes fail and transition to Unhealthy.
        drop(listener);
        easyhub_rt::time::timeout(Duration::from_secs(3), rx.wait_for(|s| s.status == HealthStatus::Unhealthy))
            .await
            .expect("should become unhealthy")
            .unwrap();

        let probes_before_stop = monitor.snapshot().probes_completed;
        cancel.cancel();
        easyhub_rt::time::sleep(Duration::from_millis(60)).await;
        let probes_after_stop = monitor.snapshot().probes_completed;
        assert!(probes_after_stop <= probes_before_stop + 1, "cancelled monitor must stop probing");
    }

    #[tokio::test]
    async fn startup_grace_stays_pending_then_turns_unhealthy_when_port_is_closed() {
        let _ = easyhub_rt::testing::tokens();
        // Reserve and immediately close a port so nothing is listening on it.
        let closed = TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0)).await.unwrap();
        let addr = closed.local_addr().unwrap();
        drop(closed);

        let cancel = CancellationToken::new();
        let cfg = TcpHealthProbeConfig {
            addr,
            probe_interval: Duration::from_millis(15),
            connect_timeout: Duration::from_millis(50),
            startup_grace_failures: 1,
            unhealthy_threshold: 1,
            max_probes: Some(3),
        };
        let monitor = TcpHealthMonitor::spawn(cfg, &cancel).unwrap();
        let mut rx = monitor.subscribe();

        // Wait until first probe finishes: still Pending because startup_grace_failures == 1.
        easyhub_rt::time::timeout(Duration::from_secs(3), rx.wait_for(|s| s.probes_completed >= 1)).await.unwrap().unwrap();
        if rx.borrow().probes_completed == 1 {
            assert_eq!(rx.borrow().status, HealthStatus::Pending);
        }

        easyhub_rt::time::timeout(Duration::from_secs(3), rx.wait_for(|s| s.status == HealthStatus::Unhealthy)).await.unwrap().unwrap();
        assert!(rx.borrow().last_error.is_some());
    }
}

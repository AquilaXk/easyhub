//! Per-worktree dual-stack (`127.0.0.1` + `::1`) port reservation and automatic release.
//!
//! Shares [`easyhub_workspace::pageserver::ports::FETCH_BLOCKED_PORTS`] so allocated service ports
//! are always reachable from Chromium and Fetch clients.

use std::collections::HashMap;
use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

pub use easyhub_workspace::pageserver::ports::FETCH_BLOCKED_PORTS;
pub use easyhub_workspace::pageserver::ports::is_fetch_blocked_port;

// WHY: Default allocation window sits above privileged ports and below Linux's ephemeral start (32768) where practical, while staying wide enough for parallel worktrees.
pub const DEFAULT_PORT_RANGE_START: u16 = 10_000;
// WHY: Upper bound keeps allocated ports inside standard non-privileged TCP space.
pub const DEFAULT_PORT_RANGE_END: u16 = 60_000;
// WHY: Bound total in-memory reservations so untrusted callers cannot exhaust memory.
pub const MAX_WORKTREE_PORT_RESERVATIONS: usize = 4_096;
// WHY: Bound reservations per worktree to prevent a single runaway worktree from starving others.
pub const MAX_PORTS_PER_WORKTREE: usize = 64;
// WHY: Bound synchronous loopback probe attempts per allocation call.
pub const MAX_PROBE_ATTEMPTS: usize = 256;
// WHY: Keep worktree and service identifiers compact and safe for logs/env keys.
const MAX_IDENTIFIER_BYTES: usize = 128;

/// Inclusive non-privileged port range used by [`WorktreePortAllocator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortRange {
    pub start: u16,
    pub end: u16,
}

impl Default for PortRange {
    fn default() -> Self {
        Self { start: DEFAULT_PORT_RANGE_START, end: DEFAULT_PORT_RANGE_END }
    }
}

impl PortRange {
    pub fn new(start: u16, end: u16) -> Result<Self, PortAllocError> {
        if start < 1024 || start > end {
            return Err(PortAllocError::InvalidRange { start, end });
        }
        Ok(Self { start, end })
    }

    fn len(self) -> usize {
        usize::from(self.end - self.start) + 1
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PortAllocError {
    #[error("invalid port range {start}..={end} (must satisfy 1024 <= start <= end)")]
    InvalidRange { start: u16, end: u16 },
    #[error("invalid worktree or service identifier: {field}")]
    InvalidIdentifier { field: &'static str },
    #[error("service {service:?} in worktree {worktree_id:?} already holds port {port}")]
    ServiceAlreadyAllocated { worktree_id: String, service: String, port: u16 },
    #[error("worktree port reservation capacity exceeded (limit: {limit})")]
    CapacityExceeded { limit: usize },
    #[error("no free fetch-safe dual-stack loopback port found after {attempts} attempts")]
    Exhausted { attempts: usize },
}

/// Checks whether a loopback port is free on both IPv4 (`127.0.0.1`) and IPv6 (`::1`).
pub trait PortProber: Send + Sync {
    /// Returns `true` only when `port` can be bound simultaneously on `127.0.0.1` and `[::1]`
    /// (allowing IPv6 `AddrNotAvailable`/`Unsupported` on IPv4-only hosts).
    fn is_port_free(&self, port: u16) -> bool;

    /// Asks the OS for an ephemeral port free on both stacks (fallback when range scanning fails).
    fn probe_ephemeral(&self) -> Option<u16>;
}

/// Production dual-stack loopback prober using synchronous `TcpListener::bind`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DualStackLoopbackProber;

fn bind_v4(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port))
}

fn bind_v6(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port))
}

fn v6_free_while_holding_v4(port: u16) -> bool {
    match bind_v6(port) {
        Ok(_listener) => true,
        Err(err) if matches!(err.kind(), ErrorKind::AddrNotAvailable | ErrorKind::Unsupported) => true,
        Err(_) => false,
    }
}

impl PortProber for DualStackLoopbackProber {
    fn is_port_free(&self, port: u16) -> bool {
        if port == 0 || is_fetch_blocked_port(port) {
            return false;
        }
        let Ok(_v4) = bind_v4(port) else {
            return false;
        };
        v6_free_while_holding_v4(port)
    }

    fn probe_ephemeral(&self) -> Option<u16> {
        let v4 = bind_v4(0).ok()?;
        let port = v4.local_addr().ok()?.port();
        if port == 0 || is_fetch_blocked_port(port) {
            return None;
        }
        v6_free_while_holding_v4(port).then_some(port)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ServiceKey {
    worktree_id: String,
    service: String,
}

#[derive(Clone, Debug)]
struct Reservation {
    lease_id: u64,
    port: u16,
}

struct RegistryState {
    next_lease_id: u64,
    next_cursor: u16,
    by_service: HashMap<ServiceKey, Reservation>,
    reserved_ports: HashSet<u16>,
    per_worktree_counts: HashMap<String, usize>,
}

struct AllocatorInner {
    range: PortRange,
    prober: Arc<dyn PortProber>,
    state: Mutex<RegistryState>,
}

impl AllocatorInner {
    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn release_lease(&self, worktree_id: &str, service: &str, lease_id: u64) -> bool {
        let key = ServiceKey { worktree_id: worktree_id.to_owned(), service: service.to_owned() };
        let mut state = self.lock();
        if state.by_service.get(&key).is_none_or(|res| res.lease_id != lease_id) {
            return false;
        }
        if let Some(removed) = state.by_service.remove(&key) {
            state.reserved_ports.remove(&removed.port);
            decrement_worktree_count(&mut state.per_worktree_counts, worktree_id);
            return true;
        }
        false
    }
}

fn decrement_worktree_count(counts: &mut HashMap<String, usize>, worktree_id: &str) {
    if let Some(count) = counts.get_mut(worktree_id) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            counts.remove(worktree_id);
        }
    }
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), PortAllocError> {
    if value.is_empty() || value.len() > MAX_IDENTIFIER_BYTES || value.bytes().any(|b| b.is_ascii_control()) || value.trim() != value {
        return Err(PortAllocError::InvalidIdentifier { field });
    }
    Ok(())
}

/// RAII handle for a reserved worktree service port. Automatically releases the port on drop.
pub struct WorktreePortLease {
    inner: Arc<AllocatorInner>,
    lease_id: u64,
    worktree_id: String,
    service: String,
    port: u16,
    released: bool,
}

impl WorktreePortLease {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn worktree_id(&self) -> &str {
        &self.worktree_id
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn ipv4_addr(&self) -> SocketAddr {
        SocketAddr::new(Ipv4Addr::LOCALHOST.into(), self.port)
    }

    pub fn ipv6_addr(&self) -> SocketAddr {
        SocketAddr::new(Ipv6Addr::LOCALHOST.into(), self.port)
    }

    /// Explicitly releases the reservation now rather than waiting for drop.
    pub fn release(mut self) -> bool {
        self.released = true;
        self.inner.release_lease(&self.worktree_id, &self.service, self.lease_id)
    }
}

impl Drop for WorktreePortLease {
    fn drop(&mut self) {
        if !self.released {
            self.inner.release_lease(&self.worktree_id, &self.service, self.lease_id);
        }
    }
}

/// Thread-safe per-worktree dual-stack port allocator with WHATWG port-blocking avoidance.
#[derive(Clone)]
pub struct WorktreePortAllocator {
    inner: Arc<AllocatorInner>,
}

impl Default for WorktreePortAllocator {
    fn default() -> Self {
        Self::new(PortRange::default())
    }
}

impl WorktreePortAllocator {
    pub fn new(range: PortRange) -> Self {
        Self::with_prober(range, Arc::new(DualStackLoopbackProber))
    }

    pub fn with_prober(range: PortRange, prober: Arc<dyn PortProber>) -> Self {
        Self {
            inner: Arc::new(AllocatorInner {
                range,
                prober,
                state: Mutex::new(RegistryState {
                    next_lease_id: 1,
                    next_cursor: range.start,
                    by_service: HashMap::new(),
                    reserved_ports: HashSet::new(),
                    per_worktree_counts: HashMap::new(),
                }),
            }),
        }
    }

    /// Allocates a fetch-safe dual-stack loopback port for `(worktree_id, service)`.
    ///
    /// If `preferred` is provided and is fetch-safe, unreserved, and free on both IPv4 and IPv6
    /// loopback, it is assigned directly; otherwise the allocator scans its configured range
    /// (bounded by [`MAX_PROBE_ATTEMPTS`]) and falls back to OS-assigned ephemeral ports.
    pub fn allocate(&self, worktree_id: &str, service: &str, preferred: Option<u16>) -> Result<WorktreePortLease, PortAllocError> {
        validate_identifier("worktree_id", worktree_id)?;
        validate_identifier("service", service)?;
        let key = ServiceKey { worktree_id: worktree_id.to_owned(), service: service.to_owned() };

        let mut state = self.inner.lock();
        if let Some(existing) = state.by_service.get(&key) {
            return Err(PortAllocError::ServiceAlreadyAllocated { worktree_id: worktree_id.to_owned(), service: service.to_owned(), port: existing.port });
        }
        if state.by_service.len() >= MAX_WORKTREE_PORT_RESERVATIONS {
            return Err(PortAllocError::CapacityExceeded { limit: MAX_WORKTREE_PORT_RESERVATIONS });
        }
        if state.per_worktree_counts.get(worktree_id).copied().unwrap_or(0) >= MAX_PORTS_PER_WORKTREE {
            return Err(PortAllocError::CapacityExceeded { limit: MAX_PORTS_PER_WORKTREE });
        }

        let mut attempts = 0usize;
        if let Some(port) = preferred.filter(|p| *p >= 1024 && !is_fetch_blocked_port(*p) && !state.reserved_ports.contains(p)) {
            attempts += 1;
            if self.inner.prober.is_port_free(port) {
                return Ok(self.commit_locked(&mut state, key, port));
            }
        }

        let range = self.inner.range;
        let scan_limit = range.len().min(MAX_PROBE_ATTEMPTS.saturating_sub(attempts));
        for _ in 0..scan_limit {
            let candidate = state.next_cursor;
            state.next_cursor = if candidate >= range.end { range.start } else { candidate + 1 };
            attempts += 1;
            if is_fetch_blocked_port(candidate) || state.reserved_ports.contains(&candidate) {
                continue;
            }
            if self.inner.prober.is_port_free(candidate) {
                return Ok(self.commit_locked(&mut state, key, candidate));
            }
        }

        let ephemeral_budget = MAX_PROBE_ATTEMPTS.saturating_sub(attempts).min(16);
        for _ in 0..ephemeral_budget {
            attempts += 1;
            if let Some(port) = self.inner.prober.probe_ephemeral()
                && port >= 1024
                && !is_fetch_blocked_port(port)
                && !state.reserved_ports.contains(&port)
            {
                return Ok(self.commit_locked(&mut state, key, port));
            }
        }

        Err(PortAllocError::Exhausted { attempts })
    }

    fn commit_locked(&self, state: &mut RegistryState, key: ServiceKey, port: u16) -> WorktreePortLease {
        let lease_id = state.next_lease_id;
        state.next_lease_id = state.next_lease_id.wrapping_add(1).max(1);
        state.reserved_ports.insert(port);
        *state.per_worktree_counts.entry(key.worktree_id.clone()).or_insert(0) += 1;
        state.by_service.insert(key.clone(), Reservation { lease_id, port });
        WorktreePortLease { inner: Arc::clone(&self.inner), lease_id, worktree_id: key.worktree_id, service: key.service, port, released: false }
    }

    /// Returns the currently reserved port for `(worktree_id, service)`, if any.
    pub fn port_of(&self, worktree_id: &str, service: &str) -> Option<u16> {
        let key = ServiceKey { worktree_id: worktree_id.to_owned(), service: service.to_owned() };
        self.inner.lock().by_service.get(&key).map(|r| r.port)
    }

    /// Lists all active `(service, port)` reservations for `worktree_id` sorted by service name.
    pub fn ports_for_worktree(&self, worktree_id: &str) -> Vec<(String, u16)> {
        let state = self.inner.lock();
        let mut entries: Vec<(String, u16)> =
            state.by_service.iter().filter(|(k, _)| k.worktree_id == worktree_id).map(|(k, v)| (k.service.clone(), v.port)).collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }

    /// Releases every port currently reserved by `worktree_id`. Returns the count released.
    pub fn release_worktree(&self, worktree_id: &str) -> usize {
        let mut state = self.inner.lock();
        let keys: Vec<ServiceKey> = state.by_service.keys().filter(|k| k.worktree_id == worktree_id).cloned().collect();
        let count = keys.len();
        for key in keys {
            if let Some(removed) = state.by_service.remove(&key) {
                state.reserved_ports.remove(&removed.port);
            }
        }
        state.per_worktree_counts.remove(worktree_id);
        count
    }

    pub fn active_reservation_count(&self) -> usize {
        self.inner.lock().by_service.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScriptedProber {
        busy: HashSet<u16>,
        ephemeral: Mutex<Vec<u16>>,
    }

    impl ScriptedProber {
        fn new(busy: impl IntoIterator<Item = u16>, ephemeral: Vec<u16>) -> Self {
            Self { busy: busy.into_iter().collect(), ephemeral: Mutex::new(ephemeral) }
        }
    }

    impl PortProber for ScriptedProber {
        fn is_port_free(&self, port: u16) -> bool {
            !is_fetch_blocked_port(port) && !self.busy.contains(&port)
        }

        fn probe_ephemeral(&self) -> Option<u16> {
            self.ephemeral.lock().unwrap().pop()
        }
    }

    #[test]
    fn skips_whatwg_blocked_and_busy_ports_and_auto_releases_on_drop() {
        // Range includes 10080 (WHATWG Fetch bad port) and 10081 (busy).
        let range = PortRange::new(10_080, 10_085).unwrap();
        let prober = Arc::new(ScriptedProber::new([10_081], Vec::new()));
        let alloc = WorktreePortAllocator::with_prober(range, prober);

        let lease_a = alloc.allocate("wt-1", "web", Some(10_080)).unwrap();
        assert_eq!(lease_a.port(), 10_082);
        assert!(!is_fetch_blocked_port(lease_a.port()));

        let lease_b = alloc.allocate("wt-2", "web", Some(10_082)).unwrap();
        assert_eq!(lease_b.port(), 10_083);

        assert_eq!(alloc.port_of("wt-1", "web"), Some(10_082));
        assert_eq!(alloc.active_reservation_count(), 2);

        drop(lease_a);
        assert_eq!(alloc.port_of("wt-1", "web"), None);
        assert_eq!(alloc.active_reservation_count(), 1);

        // Once dropped, 10082 can be reused cleanly.
        let lease_c = alloc.allocate("wt-3", "api", Some(10_082)).unwrap();
        assert_eq!(lease_c.port(), 10_082);
    }

    #[test]
    fn duplicate_service_allocation_is_rejected_and_release_worktree_frees_all() {
        let range = PortRange::new(20_000, 20_050).unwrap();
        let alloc = WorktreePortAllocator::with_prober(range, Arc::new(ScriptedProber::new([], Vec::new())));

        let _l1 = alloc.allocate("wt-a", "api", None).unwrap();
        let _l2 = alloc.allocate("wt-a", "web", None).unwrap();
        let dup = alloc.allocate("wt-a", "api", None);
        assert!(matches!(dup, Err(PortAllocError::ServiceAlreadyAllocated { .. })));

        assert_eq!(alloc.ports_for_worktree("wt-a").len(), 2);
        assert_eq!(alloc.release_worktree("wt-a"), 2);
        assert_eq!(alloc.active_reservation_count(), 0);
        // Dropping _l1 / _l2 after release_worktree must not affect a newer lease on the same name.
        let l3 = alloc.allocate("wt-a", "api", Some(20_000)).unwrap();
        drop(_l1);
        assert_eq!(alloc.port_of("wt-a", "api"), Some(l3.port()));
    }

    #[test]
    fn rejects_invalid_identifiers_ranges_and_enforces_per_worktree_cap() {
        assert!(PortRange::new(80, 9000).is_err());
        assert!(PortRange::new(9000, 8000).is_err());

        let alloc = WorktreePortAllocator::with_prober(PortRange::new(30_000, 31_000).unwrap(), Arc::new(ScriptedProber::new([], Vec::new())));
        assert!(matches!(alloc.allocate("", "web", None), Err(PortAllocError::InvalidIdentifier { field: "worktree_id" })));
        assert!(matches!(alloc.allocate("wt-1", "bad\nname", None), Err(PortAllocError::InvalidIdentifier { field: "service" })));
        assert!(matches!(alloc.allocate(" leading", "web", None), Err(PortAllocError::InvalidIdentifier { field: "worktree_id" })));

        let mut held = Vec::new();
        for idx in 0..MAX_PORTS_PER_WORKTREE {
            held.push(alloc.allocate("wt-cap", &format!("svc-{idx}"), None).unwrap());
        }
        assert!(matches!(alloc.allocate("wt-cap", "overflow", None), Err(PortAllocError::CapacityExceeded { limit }) if limit == MAX_PORTS_PER_WORKTREE));
    }

    #[test]
    fn exhausted_range_falls_back_to_ephemeral_or_fails_closed() {
        let range = PortRange::new(40_000, 40_002).unwrap();
        // Prober pops from the end: privileged port 80 and WHATWG-blocked 10080 must both be skipped.
        let prober = Arc::new(ScriptedProber::new([40_000, 40_001, 40_002], vec![45_123, 10_080, 80]));
        let alloc = WorktreePortAllocator::with_prober(range, prober);
        let lease = alloc.allocate("wt-eph", "svc", None).unwrap();
        assert_eq!(lease.port(), 45_123);

        let exhausted = alloc.allocate("wt-eph", "svc2", None);
        assert!(matches!(exhausted, Err(PortAllocError::Exhausted { .. })));
    }

    #[test]
    fn real_dual_stack_prober_avoids_bound_ipv4_and_ipv6_listeners() {
        let v4_busy = bind_v4(0).unwrap();
        let busy_v4_port = v4_busy.local_addr().unwrap().port();
        let alloc = WorktreePortAllocator::default();
        let lease = alloc.allocate("wt-real", "v4-test", Some(busy_v4_port)).unwrap();
        assert_ne!(lease.port(), busy_v4_port);
        assert!(!is_fetch_blocked_port(lease.port()));
        drop(v4_busy);

        if let Ok(v6_busy) = bind_v6(0) {
            let busy_v6_port = v6_busy.local_addr().unwrap().port();
            let lease6 = alloc.allocate("wt-real", "v6-test", Some(busy_v6_port)).unwrap();
            assert_ne!(lease6.port(), busy_v6_port);
            assert!(!is_fetch_blocked_port(lease6.port()));
        }
    }
}

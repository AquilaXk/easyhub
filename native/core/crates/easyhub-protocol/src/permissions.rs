//! Semantic daemon permissions (additive allowlist + attenuation-only bitmask).
//!
//! Nine coarse-but-semantic capabilities partition daemon operations into least-privilege
//! domains. Permissions are strictly additive (default deny) and sessions may only attenuate
//! (narrow) their effective set; widening or requesting a scope outside the ceiling fails closed.

use std::fmt;

use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;

// WHY: caps parsed permission arrays so hostile payloads cannot force unbounded allocations.
pub const MAX_PERMISSIONS_INPUT_LEN: usize = 32;

/// One semantic daemon permission scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum DaemonPermission {
    /// Read-only daemon metadata, health, status, usage, model catalog, and global app feed.
    DaemonRead = 1 << 0,
    /// Mutate daemon configuration, provider accounts, plugins, MCP servers, skills, and updates.
    DaemonManage = 1 << 1,
    /// Manage SSH/remote connections, port forwarding, tunnels, and remote host entries.
    TunnelManage = 1 << 2,
    /// Manage device pairing, principals, credentials, invites, and remote access policy.
    AccessManage = 1 << 3,
    /// Read projects, workspace files, git state, diffs, search results, and thread transcripts.
    WorkspaceRead = 1 << 4,
    /// Write workspace files, git mutations, threads/turns/rooms, approvals, and transfers.
    WorkspaceWrite = 1 << 5,
    /// Create/delete/update projects, worktrees, and workspace lifecycle resources.
    WorkspaceManage = 1 << 6,
    /// Manage schedules, webhooks, routines, and channel bridge automations.
    AutomationManage = 1 << 7,
    /// Spawn/control interactive terminals, child processes, browser automation, and computer use.
    HubExecute = 1 << 8,
}

impl DaemonPermission {
    /// All nine semantic permissions in canonical wire order.
    pub const ALL: [Self; 9] = [
        Self::DaemonRead,
        Self::DaemonManage,
        Self::TunnelManage,
        Self::AccessManage,
        Self::WorkspaceRead,
        Self::WorkspaceWrite,
        Self::WorkspaceManage,
        Self::AutomationManage,
        Self::HubExecute,
    ];

    #[inline]
    pub const fn bit(self) -> u16 {
        self as u16
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DaemonRead => "daemon.read",
            Self::DaemonManage => "daemon.manage",
            Self::TunnelManage => "tunnel.manage",
            Self::AccessManage => "access.manage",
            Self::WorkspaceRead => "workspace.read",
            Self::WorkspaceWrite => "workspace.write",
            Self::WorkspaceManage => "workspace.manage",
            Self::AutomationManage => "automation.manage",
            Self::HubExecute => "hub.execute",
        }
    }

    /// Parses an exact canonical permission name; unknown names return `None` (fail-closed).
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "daemon.read" => Some(Self::DaemonRead),
            "daemon.manage" => Some(Self::DaemonManage),
            "tunnel.manage" => Some(Self::TunnelManage),
            "access.manage" => Some(Self::AccessManage),
            "workspace.read" => Some(Self::WorkspaceRead),
            "workspace.write" => Some(Self::WorkspaceWrite),
            "workspace.manage" => Some(Self::WorkspaceManage),
            "automation.manage" => Some(Self::AutomationManage),
            "hub.execute" => Some(Self::HubExecute),
            _ => None,
        }
    }
}

impl fmt::Display for DaemonPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for DaemonPermission {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for DaemonPermission {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| serde::de::Error::custom(format!("unknown daemon permission: {raw}")))
    }
}

/// Bitmask mask covering all 9 valid [`DaemonPermission`] bits.
const ALL_BITS: u16 = 0x01FF;

/// Rejected attempt to request or widen permissions beyond an existing ceiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionEscalationError {
    pub ceiling: PermissionSet,
    pub requested: PermissionSet,
    /// Bits in `requested` that are not permitted by `ceiling`.
    pub denied: PermissionSet,
}

impl fmt::Display for PermissionEscalationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "permission escalation denied: {:?} exceeds ceiling {:?}", self.denied.names(), self.ceiling.names())
    }
}

impl std::error::Error for PermissionEscalationError {}

/// Compact 9-bit additive allowlist of [`DaemonPermission`]s.
///
/// Operations run in O(1) bit operations with zero heap allocation.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PermissionSet(u16);

impl PermissionSet {
    pub const EMPTY: Self = Self(0);
    pub const ALL: Self = Self(ALL_BITS);

    #[inline]
    pub const fn singleton(permission: DaemonPermission) -> Self {
        Self(permission.bit())
    }

    #[inline]
    pub const fn from_bits_checked(bits: u16) -> Option<Self> {
        if bits & !ALL_BITS == 0 { Some(Self(bits)) } else { None }
    }

    #[inline]
    pub const fn bits(self) -> u16 {
        self.0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    #[inline]
    pub const fn contains(self, permission: DaemonPermission) -> bool {
        (self.0 & permission.bit()) != 0
    }

    #[inline]
    pub const fn contains_all(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    #[inline]
    pub const fn is_subset_of(self, ceiling: Self) -> bool {
        (self.0 & !ceiling.0) == 0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    #[inline]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[inline]
    pub fn insert(&mut self, permission: DaemonPermission) {
        self.0 |= permission.bit();
    }

    #[inline]
    pub fn remove(&mut self, permission: DaemonPermission) {
        self.0 &= !permission.bit();
    }

    /// Attenuation-only narrowing: succeeds only when `requested` is a subset of `self`.
    /// Any bit outside `self` fails closed with [`PermissionEscalationError`].
    pub const fn attenuate(self, requested: Self) -> Result<Self, PermissionEscalationError> {
        let denied = requested.difference(self);
        if denied.is_empty() { Ok(requested) } else { Err(PermissionEscalationError { ceiling: self, requested, denied }) }
    }

    /// Parses a slice of permission strings fail-closed; rejects unknown strings or oversize slices.
    pub fn parse_names(names: &[String]) -> Result<Self, String> {
        if names.len() > MAX_PERMISSIONS_INPUT_LEN {
            return Err(format!("too many permissions (max {MAX_PERMISSIONS_INPUT_LEN})"));
        }
        let mut set = Self::EMPTY;
        for name in names {
            let perm = DaemonPermission::parse(name).ok_or_else(|| format!("unknown daemon permission: {name}"))?;
            set.insert(perm);
        }
        Ok(set)
    }

    /// Iterates granted permissions in canonical order.
    pub fn iter(self) -> impl Iterator<Item = DaemonPermission> {
        DaemonPermission::ALL.into_iter().filter(move |perm| self.contains(*perm))
    }

    /// Canonical list of permission scope names.
    pub fn names(self) -> Vec<&'static str> {
        self.iter().map(DaemonPermission::as_str).collect()
    }
}

impl From<DaemonPermission> for PermissionSet {
    fn from(permission: DaemonPermission) -> Self {
        Self::singleton(permission)
    }
}

impl FromIterator<DaemonPermission> for PermissionSet {
    fn from_iter<T: IntoIterator<Item = DaemonPermission>>(iter: T) -> Self {
        let mut set = Self::EMPTY;
        for perm in iter {
            set.insert(perm);
        }
        set
    }
}

impl fmt::Debug for PermissionSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}

impl Serialize for PermissionSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let names = self.names();
        names.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PermissionSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PermissionSetVisitor;

        impl<'de> serde::de::Visitor<'de> for PermissionSetVisitor {
            type Value = PermissionSet;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "an array of at most {MAX_PERMISSIONS_INPUT_LEN} daemon permission names")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut set = PermissionSet::EMPTY;
                let mut count = 0usize;
                while let Some(name) = seq.next_element::<String>()? {
                    count += 1;
                    if count > MAX_PERMISSIONS_INPUT_LEN {
                        return Err(serde::de::Error::custom(format!("too many permissions (max {MAX_PERMISSIONS_INPUT_LEN})")));
                    }
                    let perm = DaemonPermission::parse(&name).ok_or_else(|| serde::de::Error::custom(format!("unknown daemon permission: {name}")))?;
                    set.insert(perm);
                }
                Ok(set)
            }
        }

        deserializer.deserialize_seq(PermissionSetVisitor)
    }
}

/// Session-scoped attenuation tracker: starts at a ceiling and can only shrink over its lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionPermissions {
    ceiling: PermissionSet,
    effective: PermissionSet,
}

impl SessionPermissions {
    pub const fn new(ceiling: PermissionSet) -> Self {
        Self { ceiling, effective: ceiling }
    }

    pub const fn ceiling(&self) -> PermissionSet {
        self.ceiling
    }

    pub const fn effective(&self) -> PermissionSet {
        self.effective
    }

    /// Narrows the session's effective permissions. Attempting to request any permission not
    /// currently held (even one previously held in `ceiling`) fails closed.
    pub fn attenuate(&mut self, requested: PermissionSet) -> Result<PermissionSet, PermissionEscalationError> {
        let narrowed = self.effective.attenuate(requested)?;
        self.effective = narrowed;
        Ok(narrowed)
    }

    /// Applies an updated dynamic ceiling (e.g. principal permissions narrowed live) without ever
    /// widening `effective`.
    pub fn clamp_ceiling(&mut self, updated_ceiling: PermissionSet) {
        self.ceiling = updated_ceiling;
        self.effective = self.effective.intersection(updated_ceiling);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_permissions_roundtrip_and_reject_unknowns_fail_closed() {
        assert_eq!(DaemonPermission::ALL.len(), 9);
        assert_eq!(PermissionSet::ALL.len(), 9);
        for perm in DaemonPermission::ALL {
            assert_eq!(DaemonPermission::parse(perm.as_str()), Some(perm));
            assert!(PermissionSet::ALL.contains(perm));
        }
        assert_eq!(DaemonPermission::parse("admin.all"), None);
        assert!(serde_json::from_str::<PermissionSet>(r#"["daemon.read","bogus.scope"]"#).is_err());

        let subset: PermissionSet = [DaemonPermission::WorkspaceRead, DaemonPermission::DaemonRead].into_iter().collect();
        let json = serde_json::to_string(&subset).unwrap();
        assert_eq!(json, r#"["daemon.read","workspace.read"]"#);
        let decoded: PermissionSet = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, subset);
    }

    #[test]
    fn session_attenuation_only_narrows_and_blocks_widening() {
        let base: PermissionSet = [DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead, DaemonPermission::WorkspaceWrite].into_iter().collect();
        let mut session = SessionPermissions::new(base);

        // Requesting outside ceiling fails closed without mutating session.
        let escalate = base.union(PermissionSet::singleton(DaemonPermission::HubExecute));
        let err = session.attenuate(escalate).unwrap_err();
        assert_eq!(err.denied, PermissionSet::singleton(DaemonPermission::HubExecute));
        assert_eq!(session.effective(), base);

        // Narrowing to read-only succeeds.
        let read_only: PermissionSet = [DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead].into_iter().collect();
        assert_eq!(session.attenuate(read_only), Ok(read_only));
        assert_eq!(session.effective(), read_only);

        // Attempting to widen back up to previously held WorkspaceWrite fails closed.
        let widen = session.attenuate(base).unwrap_err();
        assert_eq!(widen.denied, PermissionSet::singleton(DaemonPermission::WorkspaceWrite));
        assert_eq!(session.effective(), read_only);

        // Dynamic ceiling clamp narrows effective immediately and never widens.
        session.clamp_ceiling(PermissionSet::singleton(DaemonPermission::DaemonRead));
        assert_eq!(session.effective(), PermissionSet::singleton(DaemonPermission::DaemonRead));
        session.clamp_ceiling(PermissionSet::ALL);
        assert_eq!(session.effective(), PermissionSet::singleton(DaemonPermission::DaemonRead));
    }

    #[test]
    fn oversize_permission_array_fails_closed() {
        let too_many = vec!["daemon.read".to_owned(); MAX_PERMISSIONS_INPUT_LEN + 1];
        assert!(PermissionSet::parse_names(&too_many).is_err());
        let json = serde_json::to_string(&too_many).unwrap();
        assert!(serde_json::from_str::<PermissionSet>(&json).is_err());
    }
}

//! Protocol version comparison and capability negotiation (`initialize` gate, P §4.4, and the
//! SSH install decision, LR §8.1).
//!
//! - [`order`] reports strict semantic-version precedence for installer/upgrade decisions.
//! - [`compatibility`] implements major-compatible protocol range negotiation (`0.minor` boundary
//!   for `0.x`, `major` boundary for `>= 1.x`), paired with fail-closed required-feature checks
//!   against `serverInfo.features`.

pub mod expiry;

use easyhub_app_protocol::v1::MAX_REQUIRED_FEATURES;
use easyhub_app_protocol::v1::is_valid_feature_name;
use semver::Version;

/// Where the client (or the installing desktop) stands relative to the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    ClientNewer,
    Equal,
    ClientOlder,
}

/// The `initialize` refusal a non-equal order maps to (`-32600 clientOutdated|serverOutdated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ClientOutdated,
    ServerOutdated,
}

impl Order {
    pub fn refusal(self) -> Option<Refusal> {
        match self {
            Order::Equal => None,
            Order::ClientOlder => Some(Refusal::ClientOutdated),
            Order::ClientNewer => Some(Refusal::ServerOutdated),
        }
    }
}

/// Protocol version compatibility outcome for `initialize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    ClientOutdated,
    ServerOutdated,
}

/// Full handshake compatibility outcome combining semver range + required capability flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandshakeDecision {
    Compatible,
    ClientOutdated,
    ServerOutdated,
    InvalidRequiredFeatures,
    UnsupportedFeature { missing_features: Vec<String> },
}

#[derive(Debug, thiserror::Error)]
#[error("not a semantic version: {0:?}")]
pub struct VersionParseError(pub String);

pub fn parse(text: &str) -> Result<Version, VersionParseError> {
    Version::parse(text).map_err(|_| VersionParseError(text.to_owned()))
}

/// Semantic-version precedence. Build metadata does not take part: two builds of one version
/// are `Equal`, and the dev-channel build rule is the installer's decision, not a version fact.
pub fn order(client: &Version, server: &Version) -> Order {
    match client.cmp_precedence(server) {
        std::cmp::Ordering::Greater => Order::ClientNewer,
        std::cmp::Ordering::Equal => Order::Equal,
        std::cmp::Ordering::Less => Order::ClientOlder,
    }
}

/// Major-compatible protocol range check used by `initialize`:
/// - For `>= 1.0.0`, the major version must match (`1.4.5` <-> `1.9.0` compatible; `1.x` vs `2.x` refused).
/// - For `0.x.y`, SemVer treats `minor` as the breaking line (`0.1.0` <-> `0.1.9` compatible; `0.0.1` < `0.1.0` < `0.2.0` refused).
pub fn compatibility(client: &Version, server: &Version) -> Compatibility {
    let client_line = if client.major == 0 { (0, client.minor) } else { (client.major, 0) };
    let server_line = if server.major == 0 { (0, server.minor) } else { (server.major, 0) };
    match client_line.cmp(&server_line) {
        std::cmp::Ordering::Equal => Compatibility::Compatible,
        std::cmp::Ordering::Less => Compatibility::ClientOutdated,
        std::cmp::Ordering::Greater => Compatibility::ServerOutdated,
    }
}

/// Evaluates both semver major compatibility and required `serverInfo.features` flags fail-closed.
pub fn negotiate(client_version: &str, server: &Version, required_features: Option<&[String]>, supported_features: &[String]) -> HandshakeDecision {
    let Ok(client) = parse(client_version) else {
        return HandshakeDecision::ClientOutdated;
    };
    match compatibility(&client, server) {
        Compatibility::Compatible => {}
        Compatibility::ClientOutdated => return HandshakeDecision::ClientOutdated,
        Compatibility::ServerOutdated => return HandshakeDecision::ServerOutdated,
    }
    // COMPAT(legacy-initialize-no-required-features): added in v0.1, remove after 2027-06-30
    let Some(required) = required_features else {
        return HandshakeDecision::Compatible;
    };
    if required.len() > MAX_REQUIRED_FEATURES || required.iter().any(|feature| !is_valid_feature_name(feature)) {
        return HandshakeDecision::InvalidRequiredFeatures;
    }
    let mut missing_features = Vec::new();
    for feature in required {
        if !supported_features.iter().any(|supported| supported == feature) && !missing_features.contains(feature) {
            missing_features.push(feature.clone());
        }
    }
    if missing_features.is_empty() { HandshakeDecision::Compatible } else { HandshakeDecision::UnsupportedFeature { missing_features } }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        parse(text).unwrap()
    }

    #[test]
    fn orders_by_precedence() {
        assert_eq!(order(&v("1.4.6"), &v("1.4.5")), Order::ClientNewer);
        assert_eq!(order(&v("1.4.6"), &v("1.4.6")), Order::Equal);
        assert_eq!(order(&v("1.4.5"), &v("1.4.6")), Order::ClientOlder);
        assert_eq!(order(&v("1.4.6"), &v("1.4.6-dev.2")), Order::ClientNewer);
        assert_eq!(order(&v("1.10.0"), &v("1.9.9")), Order::ClientNewer);
    }

    #[test]
    fn build_metadata_is_ignored() {
        assert_eq!(order(&v("1.4.6+aaa"), &v("1.4.6+bbb")), Order::Equal);
    }

    #[test]
    fn refusal_names_the_outdated_side() {
        assert_eq!(Order::Equal.refusal(), None);
        assert_eq!(Order::ClientOlder.refusal(), Some(Refusal::ClientOutdated));
        assert_eq!(Order::ClientNewer.refusal(), Some(Refusal::ServerOutdated));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("1.4").is_err());
    }

    #[test]
    fn major_compatible_ranges_allow_minor_and_patch_drift_and_reject_major_mismatch() {
        assert_eq!(compatibility(&v("1.4.5"), &v("1.4.6")), Compatibility::Compatible);
        assert_eq!(compatibility(&v("1.9.0"), &v("1.4.6")), Compatibility::Compatible);
        assert_eq!(compatibility(&v("1.9.0"), &v("2.0.0")), Compatibility::ClientOutdated);
        assert_eq!(compatibility(&v("2.0.0"), &v("1.9.0")), Compatibility::ServerOutdated);
        // Zero-major SemVer boundary uses minor version.
        assert_eq!(compatibility(&v("0.1.0"), &v("0.1.5")), Compatibility::Compatible);
        assert_eq!(compatibility(&v("0.1.5"), &v("0.1.0")), Compatibility::Compatible);
        assert_eq!(compatibility(&v("0.0.9"), &v("0.1.0")), Compatibility::ClientOutdated);
        assert_eq!(compatibility(&v("0.2.0"), &v("0.1.0")), Compatibility::ServerOutdated);
    }

    #[test]
    fn negotiate_rejects_unknown_or_invalid_required_features_fail_closed() {
        let supported = vec!["capability-negotiation".into(), "feed-ranges".into()];
        let server = v("1.4.6");
        assert_eq!(negotiate("1.5.0", &server, Some(&["feed-ranges".into()]), &supported), HandshakeDecision::Compatible);
        assert_eq!(negotiate("1.5.0", &server, None, &supported), HandshakeDecision::Compatible);
        assert_eq!(
            negotiate("1.5.0", &server, Some(&["future-flag".into()]), &supported),
            HandshakeDecision::UnsupportedFeature { missing_features: vec!["future-flag".into()] }
        );
        assert_eq!(negotiate("1.5.0", &server, Some(&["INVALID FLAG!".into()]), &supported), HandshakeDecision::InvalidRequiredFeatures);
        assert_eq!(negotiate("2.0.0", &server, Some(&["feed-ranges".into()]), &supported), HandshakeDecision::ServerOutdated);
    }

    /// The `initialize` gate of the daemon's server: major-compatible versions pass, incompatible
    /// major/0.minor lines and unreadable versions are refused fail-closed.
    #[test]
    fn the_initialize_gate_orders_a_client_by_major_compatibility_and_refuses_what_it_cannot_read() {
        use easyhub_app_server::VersionOrder;
        let core = env!("CARGO_PKG_VERSION");
        let parsed = v(core);
        let patch_newer = format!("{}.{}.{}", parsed.major, parsed.minor, parsed.patch + 5);
        let gate = crate::server::server_config(Default::default(), Default::default()).version_gate;
        let order = |version: &str| gate(&serde_json::from_value(serde_json::json!({ "name": "t", "version": version, "kind": "cli" })).unwrap());
        assert!(matches!(order(core), VersionOrder::Equal), "the same version");
        assert!(matches!(order(&patch_newer), VersionOrder::Equal), "patch drift within the compatible line is accepted");
        assert!(matches!(order(&format!("{core}+another.build")), VersionOrder::Equal), "a build-only difference is not a difference");
        assert!(matches!(order("0.0.1"), VersionOrder::ClientOlder), "an older compatibility line is told to update");
        assert!(matches!(order("999.0.0"), VersionOrder::ClientNewer), "a newer major version is told the server is outdated");
        assert!(matches!(order("1.4"), VersionOrder::ClientOlder), "a version that is not semver is treated as outdated");
    }
}

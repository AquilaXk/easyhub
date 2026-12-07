//! The public-address rule of the Node product's `ssrf-guard.mjs` (`_validateIpv4`, `_validateIpv6`), in its order: which
//! addresses a request meant for the public network may reach. Callers word their own refusals.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// What the rule refused: the address itself, or the IPv4 destination an IPv6 form carries (Node hands that one to the IPv4
/// rule, which names it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    Itself,
    Embedded(Ipv4Addr),
}

fn v4_not_public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    a == 127
        || a == 10
        || a == 0
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        // IANA special-purpose blocks that are not globally reachable.
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || (224..=239).contains(&a)
        || a >= 240
}

/// `_validateIpv6`, in its order. The first rule reads the address's text, as Node does: a first group written `ff..`,
/// `fc..`/`fd..` or `fe8..`-`feb..` matches whatever its leading zeros, so `fc::1` and `fe8::1` are refused as well as
/// `fc00::1` and `fe80::1`.
fn v6_refusal(ip: Ipv6Addr) -> Option<Refused> {
    let h = ip.segments();
    let quad = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    let embedded = |hi: u16, lo: u16| {
        let v4 = quad(hi, lo);
        v4_not_public(v4).then_some(Refused::Embedded(v4))
    };
    let first = format!("{:x}", h[0]);
    let by_text = first.starts_with("ff")
        || first.starts_with("fc")
        || first.starts_with("fd")
        || (first.starts_with("fe") && matches!(first.as_bytes().get(2), Some(b'8' | b'9' | b'a' | b'b')));
    // ::1, ::, multicast, unique-local, link-local.
    if ip == Ipv6Addr::LOCALHOST || ip == Ipv6Addr::UNSPECIFIED || by_text {
        return Some(Refused::Itself);
    }
    // IPv4-mapped (::ffff:a.b.c.d) in either textual form.
    if h[..5] == [0; 5]
        && h[5] == 0xffff
        && let refused @ Some(_) = embedded(h[6], h[7])
    {
        return refused;
    }
    // IPv4-translated (::ffff:0:0:0/96, RFC 2765): non-global; name an embedded non-public IPv4 if present.
    if h[..4] == [0; 4] && h[4] == 0xffff && h[5] == 0 {
        return embedded(h[6], h[7]).or(Some(Refused::Itself));
    }
    // Site-local, documentation, discard-only, local-use NAT64, Teredo (2001::/32),
    // Benchmarking (2001:2::/48), ORCHID (2001:10::/28), and ORCHIDv2 (2001:20::/28).
    if h[0] & 0xffc0 == 0xfec0
        || (h[0] == 0x2001 && h[1] == 0x0000)
        || (h[0] == 0x2001 && h[1] == 0x0002 && h[2] == 0x0000)
        || (h[0] == 0x2001 && matches!(h[1] & 0xfff0, 0x0010 | 0x0020))
        || (h[0] == 0x2001 && h[1] == 0x0db8)
        || (h[0] == 0x3fff && h[1] < 0x1000)
        || (h[0] == 0x0100 && h[1] == 0 && h[2] == 0 && h[3] == 0)
        || (h[0] == 0x64 && h[1] == 0xff9b && h[2] == 1)
    {
        return Some(Refused::Itself);
    }
    // Forms that carry an IPv4 destination: IPv4-compatible, NAT64, 6to4.
    if h[..6] == [0; 6]
        && let refused @ Some(_) = embedded(h[6], h[7])
    {
        return refused;
    }
    if h[0] == 0x64
        && h[1] == 0xff9b
        && h[2..6] == [0; 4]
        && let refused @ Some(_) = embedded(h[6], h[7])
    {
        return refused;
    }
    if h[0] == 0x2002 {
        return embedded(h[1], h[2]);
    }
    None
}

/// Whether the rule refuses `ip`, and which address a refusal names.
pub fn public_refusal(ip: IpAddr) -> Option<Refused> {
    match ip {
        IpAddr::V4(v4) => v4_not_public(v4).then_some(Refused::Itself),
        IpAddr::V6(v6) => v6_refusal(v6),
    }
}

/// Whether `ip` is a globally reachable address.
pub fn is_public(ip: IpAddr) -> bool {
    public_refusal(ip).is_none()
}

/// Extracts an embedded IPv4 address carried by IPv4-mapped (`::ffff:0:0/96`),
/// IPv4-translated (`::ffff:0:0:0/96`), well-known NAT64 (`64:ff9b::/96`),
/// local-use NAT64 (`64:ff9b:1::/48`, RFC 8215), 6to4 (`2002::/16`),
/// Teredo (`2001:0000::/32`, XOR-obfuscated client IPv4 in low 32 bits),
/// or deprecated IPv4-compatible (`::/96` excluding `::`/`::1`) IPv6 forms.
pub fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let h = ip.segments();
    let quad = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    if (h[..5] == [0; 5] && h[5] == 0xffff) || (h[..4] == [0; 4] && h[4] == 0xffff && h[5] == 0) {
        return Some(quad(h[6], h[7]));
    }
    if h[0] == 0x64 && h[1] == 0xff9b && (h[2..6] == [0; 4] || h[2] == 1) {
        return Some(quad(h[6], h[7]));
    }
    if h[0] == 0x2002 {
        return Some(quad(h[1], h[2]));
    }
    if h[0] == 0x2001 && h[1] == 0x0000 {
        return Some(quad(!h[6], !h[7]));
    }
    if h[..6] == [0; 6] && ip != Ipv6Addr::UNSPECIFIED && ip != Ipv6Addr::LOCALHOST {
        return Some(quad(h[6], h[7]));
    }
    None
}

/// Normalizes a hostname for SSRF/metadata comparison: converts Unicode IDNA dot separators
/// (`U+3002`, `U+FF0E`, `U+FF61`) to ASCII `.`, lowercases ASCII, and strips trailing dots.
pub fn normalize_domain_host(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\u{3002}' | '\u{ff0e}' | '\u{ff61}' => out.push('.'),
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    out.trim_end_matches('.').to_owned()
}

/// Whether `host` names a loopback or cloud-metadata hostname that public fetches must refuse
/// (`localhost`, `*.localhost`, `metadata.google.internal`, `metadata.goog`, with trailing dots or IDNA dot separators).
pub fn is_blocked_special_hostname(host: &str) -> bool {
    let norm = normalize_domain_host(host);
    norm.is_empty() || norm == "localhost" || norm.ends_with(".localhost") || norm == "metadata.google.internal" || norm == "metadata.goog"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_ipv6_transition_and_reserved_ranges_are_refused() {
        for addr in [
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "::ffff:0:127.0.0.1",
            "::ffff:0:169.254.169.254",
            "::ffff:0:8.8.8.8",
            "2001:2::1",
            "2001:10::1",
            "2001:1f:ffff::1",
            "2001:20::1",
            "2001:2f:ffff::1",
        ] {
            let ip: IpAddr = addr.parse().unwrap();
            assert!(!is_public(ip), "{addr} should be refused");
        }
        assert_eq!(public_refusal("::ffff:0:169.254.169.254".parse().unwrap()), Some(Refused::Embedded(Ipv4Addr::new(169, 254, 169, 254))));
        assert_eq!(embedded_ipv4("64:ff9b::169.254.169.254".parse().unwrap()), Some(Ipv4Addr::new(169, 254, 169, 254)));
        assert_eq!(embedded_ipv4("64:ff9b:1::169.254.169.254".parse().unwrap()), Some(Ipv4Addr::new(169, 254, 169, 254)));
        assert_eq!(embedded_ipv4("64:ff9b:1:abcd::169.254.170.2".parse().unwrap()), Some(Ipv4Addr::new(169, 254, 170, 2)));
        assert_eq!(embedded_ipv4("64:ff9b:2::169.254.169.254".parse().unwrap()), None);
        for allowed in ["2001:4860:4860::8888", "2606:4700:4700::1111", "::ffff:8.8.8.8", "2001:30::1"] {
            let ip: IpAddr = allowed.parse().unwrap();
            assert!(is_public(ip), "{allowed} should be allowed");
        }
    }

    #[test]
    fn special_hostnames_with_trailing_dots_or_idna_dots_are_blocked() {
        for host in [
            "localhost",
            "LOCALHOST.",
            "localhost..",
            "sub.localhost",
            "a.b.localhost.",
            "sub\u{3002}localhost",
            "metadata.google.internal",
            "metadata.google.internal.",
            "metadata\u{ff0e}google\u{ff61}internal",
            "metadata.goog",
        ] {
            assert!(is_blocked_special_hostname(host), "{host}");
        }
        for host in ["example.com", "notlocalhost", "localhost.example.com", "metadata.example.com"] {
            assert!(!is_blocked_special_hostname(host), "{host}");
        }
    }
}

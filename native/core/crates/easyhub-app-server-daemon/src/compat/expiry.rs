//! Parser and deterministic validator for compatibility-shim expiry tags:
//! `// COMPAT(<name>): added in v<version>, remove after YYYY-MM-DD`.

/// Parsed `COMPAT` expiry tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatTag {
    pub name: String,
    pub added_in: String,
    pub remove_after: CalendarDate,
}

/// Gregorian calendar date (`YYYY-MM-DD`) validated fail-closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CalendarDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl CalendarDate {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let bytes = trimmed.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        let year: u16 = trimmed[0..4].parse().ok()?;
        let month: u8 = trimmed[5..7].parse().ok()?;
        let day: u8 = trimmed[8..10].parse().ok()?;
        if !(2000..=2999).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        let max_day = days_in_month(year, month);
        if day == 0 || day > max_day {
            return None;
        }
        Some(Self { year, month, day })
    }

    pub fn is_expired_on(self, today: Self) -> bool {
        today > self
    }
}

fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompatTagError {
    Malformed(&'static str),
    InvalidDate(String),
}

fn is_valid_tag_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=64).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

fn is_valid_added_version(version: &str) -> bool {
    let Some(rest) = version.strip_prefix('v') else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    (1..=3).contains(&parts.len()) && parts.iter().all(|part| !part.is_empty() && part.len() <= 6 && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Parses one line containing a `COMPAT(...)` marker. Returns `None` if the line does not carry a
/// `COMPAT(` marker, `Some(Ok(tag))` if valid, or `Some(Err(..))` if malformed.
pub fn parse_compat_line(line: &str) -> Option<Result<CompatTag, CompatTagError>> {
    let start = line.find("COMPAT(")?;
    let rest = &line[start + "COMPAT(".len()..];
    let Some((name, after_name)) = rest.split_once("):") else {
        return Some(Err(CompatTagError::Malformed("expected `COMPAT(<name>): added in v<version>, remove after YYYY-MM-DD`")));
    };
    let name = name.trim();
    if !is_valid_tag_name(name) {
        return Some(Err(CompatTagError::Malformed("COMPAT name must be lowercase ASCII [a-z0-9_-] (1..=64 bytes)")));
    }
    let body = after_name.trim();
    let Some(after_added) = body.strip_prefix("added in ") else {
        return Some(Err(CompatTagError::Malformed("missing `added in v<version>` clause")));
    };
    let Some((version_part, after_comma)) = after_added.split_once(',') else {
        return Some(Err(CompatTagError::Malformed("missing `, remove after YYYY-MM-DD` clause")));
    };
    let added_in = version_part.trim();
    if !is_valid_added_version(added_in) {
        return Some(Err(CompatTagError::Malformed("version must match `v<major>[.<minor>[.<patch>]]`")));
    }
    let Some(after_remove) = after_comma.trim().strip_prefix("remove after ") else {
        return Some(Err(CompatTagError::Malformed("missing `remove after YYYY-MM-DD` clause")));
    };
    let date_token = after_remove.split_whitespace().next().unwrap_or("");
    let date_token = date_token.strip_suffix("*/").unwrap_or(date_token);
    let Some(remove_after) = CalendarDate::parse(date_token) else {
        return Some(Err(CompatTagError::InvalidDate(date_token.to_owned())));
    };
    Some(Ok(CompatTag { name: name.to_owned(), added_in: added_in.to_owned(), remove_after }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_compat_tags_and_evaluates_expiry() {
        let parsed = parse_compat_line("// COMPAT(legacy-initialize-no-required-features): added in v0.1, remove after 2027-06-30").unwrap().unwrap();
        assert_eq!(parsed.name, "legacy-initialize-no-required-features");
        assert_eq!(parsed.added_in, "v0.1");
        assert_eq!(parsed.remove_after, CalendarDate { year: 2027, month: 6, day: 30 });
        assert!(!parsed.remove_after.is_expired_on(CalendarDate::parse("2027-06-30").unwrap()));
        assert!(parsed.remove_after.is_expired_on(CalendarDate::parse("2027-07-01").unwrap()));

        let block = parse_compat_line("/* COMPAT(block-shim): added in v1.2, remove after 2027-06-30*/").unwrap().unwrap();
        assert_eq!(block.name, "block-shim");
        assert_eq!(block.remove_after, CalendarDate { year: 2027, month: 6, day: 30 });
    }

    #[test]
    fn validates_leap_years_and_rejects_malformed_tags() {
        assert!(CalendarDate::parse("2028-02-29").is_some());
        assert!(CalendarDate::parse("2027-02-29").is_none());
        assert!(CalendarDate::parse("2026-13-01").is_none());

        assert!(parse_compat_line("// regular comment").is_none());
        assert!(parse_compat_line("// COMPAT(bad): no date").unwrap().is_err());
        assert!(parse_compat_line("// COMPAT(BAD_CASE): added in v1, remove after 2027-01-01").unwrap().is_err());
        assert!(parse_compat_line("// COMPAT(ok-name): added in 1.0, remove after 2027-01-01").unwrap().is_err());
        assert!(parse_compat_line("// COMPAT(ok-name): added in v1.2, remove after 2027-02-29").unwrap().is_err());
    }
}

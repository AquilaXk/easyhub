//! The time zone a schedule runs in, resolved the way `Intl.DateTimeFormat` resolves a `timeZone` (Node's
//! `resolveScheduleTimezone` validated through it, and kept the spelling the user typed). One resolver serves
//! validation and arming, so a spelling is armed exactly when it is valid.
//!
//! What `Intl` accepted there (Node v22.20.0, ICU 77.1, CLDR 47, tzdata 2025b), and what this resolves:
//! - IANA names and links, in any letter case (the bundled tzdata, 2025b);
//! - fixed offsets `±HH`, `±HHMM`, `±HH:MM` with the sign `+`, `-` or U+2212, hours 00-23, minutes 00-59
//!   (`+24:00`, `+9`, `+09:60`, `UTC+9` are refused);
//! - the aliases ICU resolves that tzdata does not carry: CLDR 47 `common/bcp47/timezone.xml` aliases
//!   (`Canada/East-Saskatchewan`, `US/Pacific-New`), ICU's legacy three-letter ids (`PST`, `CST`, `ACT`, ...)
//!   and ICU's `SystemV/*` ids. The target of each is the zone ICU resolves it to (`resolvedOptions().timeZone`),
//!   confirmed against `Intl` offsets across 1970-2037 for the named targets. The `SystemV/*` ids with a daylight
//!   half keep ICU's fixed rule (daylight time from the last Sunday of April 02:00 standard to the last Sunday of
//!   October 02:00 daylight, every year), which no tzdata zone carries; it is applied to every instant, where ICU
//!   used other rules before 1976.

use easyhub_js::time::Tz;
use jiff::civil::Weekday;
use jiff::civil::{Date, DateTime as CivilDateTime};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

/// ICU legacy ids and CLDR aliases that are not tzdata names, with the zone ICU resolves each to.
const ALIASES: &[(&str, &str)] = &[
    ("Canada/East-Saskatchewan", "America/Regina"),
    ("US/Pacific-New", "America/Los_Angeles"),
    ("ACT", "Australia/Darwin"),
    ("AET", "Australia/Sydney"),
    ("AGT", "America/Buenos_Aires"),
    ("ART", "Africa/Cairo"),
    ("AST", "America/Anchorage"),
    ("BET", "America/Sao_Paulo"),
    ("BST", "Asia/Dhaka"),
    ("CAT", "Africa/Maputo"),
    ("CNT", "America/St_Johns"),
    ("CST", "America/Chicago"),
    ("CTT", "Asia/Shanghai"),
    ("EAT", "Africa/Nairobi"),
    ("ECT", "Europe/Paris"),
    ("IET", "America/Indianapolis"),
    ("IST", "Asia/Calcutta"),
    ("JST", "Asia/Tokyo"),
    ("MIT", "Pacific/Apia"),
    ("NET", "Asia/Yerevan"),
    ("NST", "Pacific/Auckland"),
    ("PLT", "Asia/Karachi"),
    ("PNT", "America/Phoenix"),
    ("PRT", "America/Puerto_Rico"),
    ("PST", "America/Los_Angeles"),
    ("SST", "Pacific/Guadalcanal"),
    ("VST", "Asia/Saigon"),
];

/// ICU's `SystemV/*` ids: the standard offset in hours west of UTC, and whether it has the daylight half.
const SYSTEM_V: &[(&str, i32, bool)] = &[
    ("SystemV/AST4", 4, false),
    ("SystemV/AST4ADT", 4, true),
    ("SystemV/CST6", 6, false),
    ("SystemV/CST6CDT", 6, true),
    ("SystemV/EST5", 5, false),
    ("SystemV/EST5EDT", 5, true),
    ("SystemV/HST10", 10, false),
    ("SystemV/MST7", 7, false),
    ("SystemV/MST7MDT", 7, true),
    ("SystemV/PST8", 8, false),
    ("SystemV/PST8PDT", 8, true),
    ("SystemV/YST9", 9, false),
    ("SystemV/YST9YDT", 9, true),
];

/// A resolved schedule zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleZone {
    Named(Tz),
    /// A fixed offset in seconds east of UTC.
    Fixed(i32),
    /// A `SystemV/*` zone with a daylight half; the standard offset in seconds east of UTC.
    Rule(i32),
}

impl From<Tz> for ScheduleZone {
    fn from(zone: Tz) -> Self {
        Self::Named(zone)
    }
}

/// The zone `name` (already trimmed) names, or `None` when `Intl` would refuse it.
pub fn resolve(name: &str) -> Option<ScheduleZone> {
    if let Some(offset) = fixed_offset(name) {
        return Some(ScheduleZone::Fixed(offset));
    }
    let named = |text: &str| text.parse::<Tz>().ok().or_else(|| easyhub_js::time::Tz::all().iter().copied().find(|z| z.name().eq_ignore_ascii_case(text)));
    if let Some(zone) = named(name) {
        return Some(ScheduleZone::Named(zone));
    }
    if let Some((_, target)) = ALIASES.iter().find(|(alias, _)| alias.eq_ignore_ascii_case(name)) {
        return named(target).map(ScheduleZone::Named);
    }
    let (_, west, daylight) = SYSTEM_V.iter().find(|(id, _, _)| id.eq_ignore_ascii_case(name))?;
    let standard = -west * 3600;
    Some(if *daylight { ScheduleZone::Rule(standard) } else { ScheduleZone::Fixed(standard) })
}

/// `±HH`, `±HHMM`, `±HH:MM`, in seconds east of UTC.
fn fixed_offset(text: &str) -> Option<i32> {
    let mut chars = text.chars();
    let sign = match chars.next()? {
        '+' => 1,
        '-' | '\u{2212}' => -1,
        _ => return None,
    };
    let digits = chars.as_str();
    if !digits.is_ascii() {
        return None;
    }
    let (hours, minutes) = match digits.len() {
        2 => (digits, "00"),
        4 => digits.split_at(2),
        5 if digits.as_bytes()[2] == b':' => (&digits[..2], &digits[3..]),
        _ => return None,
    };
    let number = |part: &str| (part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit())).then(|| part.parse::<i32>().ok()).flatten();
    let (hours, minutes) = (number(hours)?, number(minutes)?);
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + minutes * 60))
}

fn last_sunday(year: i16, month: i8) -> Option<Date> {
    let first_of_next = if month == 12 { Date::new(year.checked_add(1)?, 1, 1).ok()? } else { Date::new(year, month.checked_add(1)?, 1).ok()? };
    let mut day = first_of_next.yesterday().ok()?;
    while day.weekday() != Weekday::Sunday {
        day = day.yesterday().ok()?;
    }
    Some(day)
}

/// The UTC instant of 02:00 on the last Sunday of `month` in `year`, at the wall time `offset` seconds east of UTC.
fn rule_boundary(year: i16, month: i8, offset: i32) -> Option<CivilDateTime> {
    last_sunday(year, month)?.at(2, 0, 0, 0).checked_sub(Span::new().seconds(i64::from(offset))).ok()
}

/// Seconds east of UTC of a `Rule` zone at the UTC wall time `utc`.
fn rule_offset(standard: i32, utc: &CivilDateTime) -> i32 {
    match (rule_boundary(utc.year(), 4, standard), rule_boundary(utc.year(), 10, standard + 3600)) {
        (Some(start), Some(end)) if *utc >= start && *utc < end => standard + 3600,
        _ => standard,
    }
}

impl ScheduleZone {
    /// Seconds east of UTC at the Unix second `seconds`.
    pub(super) fn offset_at(self, seconds: i64) -> Option<i32> {
        let ts = Timestamp::from_second(seconds).ok()?;
        Some(match self {
            Self::Named(tz) => tz.zone().to_offset(ts).seconds(),
            Self::Fixed(offset) => offset,
            Self::Rule(standard) => {
                let utc = ts.to_zoned(TimeZone::UTC).datetime();
                rule_offset(standard, &utc)
            }
        })
    }

    /// The wall-clock time of this zone at the Unix second `seconds`.
    pub(super) fn local_datetime(self, seconds: i64) -> Option<CivilDateTime> {
        let ts = Timestamp::from_second(seconds).ok()?;
        match self {
            Self::Named(tz) => Some(ts.to_zoned(tz.zone()).datetime()),
            Self::Fixed(_) | Self::Rule(_) => {
                let offset = self.offset_at(seconds)?;
                let utc = ts.to_zoned(TimeZone::UTC).datetime();
                utc.checked_add(Span::new().seconds(i64::from(offset))).ok()
            }
        }
    }
}

/// Port of node-cron's `localTimeToTimestamp` (seconds since the epoch): the wall time read as UTC, corrected by
/// the zone's offset there and again by the offset at the result. When the two offsets differ and neither result
/// reads back as the wall time (a skipped one), the later of the two stands.
pub(super) fn resolve_local(zone: ScheduleZone, local: CivilDateTime) -> Option<i64> {
    let offset = |ts: i64| zone.offset_at(ts).map(i64::from);
    let reads_back = |ts: i64| zone.local_datetime(ts).is_some_and(|t| t == local);
    let guess = local.to_zoned(TimeZone::UTC).ok()?.timestamp().as_second();
    let first = offset(guess)?;
    let candidate1 = guess.checked_sub(first)?;
    let second = offset(candidate1)?;
    if second == first {
        return Some(candidate1);
    }
    let candidate2 = guess.checked_sub(second)?;
    Some(if reads_back(candidate1) {
        candidate1
    } else if reads_back(candidate2) {
        candidate2
    } else {
        candidate1.max(candidate2)
    })
}

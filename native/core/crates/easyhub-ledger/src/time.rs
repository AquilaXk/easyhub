//! Local calendar days. A usage "day" is the user's own day, so every conversion uses the
//! local time zone `easyhub_js::time` defines (the one copy of `Date`'s rules, DST gaps and
//! overlaps included, with its test override).

use jiff::Span;
use jiff::civil::Date;
use jiff::civil::DateTime;

use crate::error::LedgerError;
use crate::error::Result;

/// The largest integer a JavaScript number holds exactly; the open end of a window.
pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

fn epoch() -> DateTime {
    Date::new(1970, 1, 1).expect("the epoch is a date").at(0, 0, 0, 0)
}

/// `YYYY-MM-DD` of the local day containing `ts_ms`.
pub fn day_key(ts_ms: i64) -> String {
    let date = local_fields(ts_ms).date();
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

/// The compact integer a stored event keeps for its day (`20260101`).
pub fn day_number(day: &str) -> Result<i64> {
    let digits: String = day.chars().filter(|c| *c != '-').collect();
    digits.parse().map_err(|_| LedgerError::Invalid("a calendar day"))
}

pub fn parse_day(day: &str) -> Result<Date> {
    day.parse::<Date>().map_err(|_| LedgerError::Invalid("a calendar day"))
}

/// Epoch milliseconds of the local wall-clock time `local`, as `Date` resolves it: a repeated
/// time (clocks set back) is its first occurrence, and a time that does not exist (clocks set
/// forward) is read with the offset in force before the change, so it lands after the gap.
pub fn local_ms(local: DateTime) -> i64 {
    easyhub_js::time::local_to_utc_ms(
        i64::from(local.year()),
        i64::from(local.month()),
        i64::from(local.day()),
        i64::from(local.hour()),
        i64::from(local.minute()),
        i64::from(local.second()),
        i64::from(local.millisecond()),
    ) as i64
}

/// The local wall-clock fields of `ts_ms`.
pub fn local_fields(ts_ms: i64) -> DateTime {
    easyhub_js::time::local_fields(ts_ms as f64)
        .and_then(|f| {
            let date = Date::new(i16::try_from(f.year).ok()?, i8::try_from(f.month).ok()?, i8::try_from(f.day).ok()?).ok()?;
            let time = jiff::civil::Time::new(
                i8::try_from(f.hour).ok()?,
                i8::try_from(f.minute).ok()?,
                i8::try_from(f.second).ok()?,
                i32::try_from(i64::from(f.millisecond) * 1_000_000).ok()?,
            )
            .ok()?;
            Some(date.to_datetime(time))
        })
        .unwrap_or_else(epoch)
}

/// `new Date(ts); date.setDate(date.getDate() + days)`: the same local time of day, `days`
/// calendar dates away.
pub fn add_local_days(ts_ms: i64, days: i64) -> i64 {
    let local = local_fields(ts_ms);
    local_ms(local.checked_add(Span::new().days(days)).unwrap_or(local))
}

/// `new Date(ts); date.setHours(h, m, s, ms)` on the local day containing `ts_ms`.
pub fn set_local_time(ts_ms: i64, hours: u32, minutes: u32, seconds: u32, millis: u32) -> i64 {
    let day = local_fields(ts_ms).date();
    let time = (|| {
        let hour = i8::try_from(hours).ok()?;
        let minute = i8::try_from(minutes).ok()?;
        let second = i8::try_from(seconds).ok()?;
        let nanosecond = i32::try_from(i64::from(millis) * 1_000_000).ok()?;
        jiff::civil::Time::new(hour, minute, second, nanosecond).ok()
    })();
    let local = time.map_or_else(epoch, |time| day.to_datetime(time));
    local_ms(local)
}

/// Epoch milliseconds of local midnight starting `date`.
pub fn local_midnight_ms(date: Date) -> i64 {
    local_ms(date.at(0, 0, 0, 0))
}

/// Local midnight that ends `date`.
pub fn next_midnight_ms(date: Date) -> i64 {
    local_midnight_ms(date.tomorrow().unwrap_or(date))
}

//! The schedule row, its failure-streak rules and the structured rename refusals.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cron::CronExpr;
use super::store::Ts;

/// After a failure the next unattended fire waits `BACKOFF_BASE_MS * 2^(n-1)`; the
/// routine switches itself off at `PAUSE_AFTER_FAILURES` failures in a row.
pub const BACKOFF_BASE_MS: i64 = 60_000;
pub const PAUSE_AFTER_FAILURES: u32 = 5;
pub const HOME_QUEUE_LIMIT: usize = 200;

/// Node reads a row's owner as `row.owner_agent_id || 'lead'` (`schedules-db.mjs` and `webhooks-db.mjs` `rowToDef`): an empty
/// owner is Mixy's. It is applied where a row is read, so a row stored with an empty owner (an import that kept it as it was)
/// reads as `lead` too.
pub(crate) fn lead_if_empty<'de, D: serde::Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    let owner = String::deserialize(de)?;
    Ok(if owner.is_empty() { "lead".to_owned() } else { owner })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleStatus {
    #[default]
    Active,
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Schedule {
    pub name: String,
    pub description: String,
    pub when_at: Option<Ts>,
    pub when_cron: Option<String>,
    /// Fixed interval in milliseconds counted from `interval_anchor_at` (first run / creation).
    #[serde(alias = "everyMs")]
    pub when_every_ms: Option<i64>,
    /// Anchor timestamp for fixed-interval schedules so subsequent runs count from first run.
    pub interval_anchor_at: Option<Ts>,
    pub timezone: Option<String>,
    pub cwd: Option<String>,
    pub attachments: Option<Value>,
    pub delivery: Option<String>,
    pub prompt: String,
    pub enabled: bool,
    pub status: ScheduleStatus,
    pub last_fired_at: Option<Ts>,
    pub last_scheduled_at: Option<Ts>,
    pub last_started_at: Option<Ts>,
    pub last_success_at: Option<Ts>,
    pub last_failed_at: Option<Ts>,
    pub last_skipped_at: Option<Ts>,
    #[serde(deserialize_with = "lead_if_empty")]
    pub owner_agent_id: String,
    pub executor_agent_id: Option<String>,
    pub consecutive_failures: u32,
    pub result_delivery: Option<Value>,
    pub next_fire_at: Option<Ts>,
    pub deferred_until: Option<Ts>,
    pub skipped_until: Option<Ts>,
    pub created_at: Option<Ts>,
    pub updated_at: Option<Ts>,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            when_at: None,
            when_cron: None,
            when_every_ms: None,
            interval_anchor_at: None,
            timezone: None,
            cwd: None,
            attachments: None,
            delivery: None,
            prompt: String::new(),
            enabled: true,
            status: ScheduleStatus::Active,
            last_fired_at: None,
            last_scheduled_at: None,
            last_started_at: None,
            last_success_at: None,
            last_failed_at: None,
            last_skipped_at: None,
            owner_agent_id: "lead".into(),
            executor_agent_id: None,
            consecutive_failures: 0,
            result_delivery: None,
            next_fire_at: None,
            deferred_until: None,
            skipped_until: None,
            created_at: None,
            updated_at: None,
        }
    }
}

impl Schedule {
    /// Checks the row invariants: exactly one of `whenAt`, `whenCron`, or `whenEveryMs`,
    /// a valid cron expression (preserving custom expressions verbatim), and a known timezone.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() {
            return Err("schedule name is required".into());
        }
        if self.prompt.is_empty() {
            return Err("schedule prompt is required".into());
        }
        let triggers = usize::from(self.when_at.is_some()) + usize::from(self.when_cron.is_some()) + usize::from(self.when_every_ms.is_some());
        if triggers != 1 {
            return Err("exactly one of whenAt, whenCron, or whenEveryMs is required".into());
        }
        if let Some(cron) = &self.when_cron {
            CronExpr::parse(cron).map_err(|e| e.0)?;
        }
        if let Some(every_ms) = self.when_every_ms
            && !(1_000..=366 * 86_400 * 1_000).contains(&every_ms)
        {
            return Err("whenEveryMs must be between 1000 ms and 366 days".into());
        }
        if let Some(tz) = self.timezone.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            super::zone::resolve(tz).ok_or_else(|| format!("invalid schedule timezone \"{tz}\""))?;
        }
        Ok(())
    }

    /// Computes the next fire timestamp immediately (used on save and resume) for cron,
    /// fixed-interval (counted from first run), and one-shot schedules.
    pub fn compute_next_fire_at(&self, now: Ts, local_tz: easyhub_js::time::Tz) -> Option<Ts> {
        if !self.enabled || self.status == ScheduleStatus::Done {
            return None;
        }
        let base = self.skip_until(now).unwrap_or(now);
        if let Some(cron) = &self.when_cron {
            let expr = CronExpr::parse(cron).ok()?;
            let zone = match self.timezone.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                None => super::zone::ScheduleZone::Named(local_tz),
                Some(tz) => super::zone::resolve(tz)?,
            };
            return expr.next_after(base, zone);
        }
        if let Some(interval_ms) = self.when_every_ms.filter(|&ms| ms >= 1_000) {
            let anchor = self.interval_anchor_at.or(self.last_scheduled_at).or(self.created_at).unwrap_or(now);
            let anchor_ms = anchor.as_millisecond();
            let base_ms = base.as_millisecond();
            let next_ms = if base_ms < anchor_ms {
                anchor_ms
            } else {
                let elapsed = base_ms - anchor_ms;
                let steps = (elapsed / interval_ms) + 1;
                anchor_ms.saturating_add(steps.saturating_mul(interval_ms))
            };
            return Ts::from_millisecond(next_ms).ok();
        }
        self.when_at.map(|at| at.max(base))
    }

    /// Populates `next_fire_at` immediately while preserving custom `when_cron` text untouched.
    pub fn refresh_next_fire(&mut self, now: Ts, local_tz: easyhub_js::time::Tz) {
        if self.when_every_ms.is_some() && self.interval_anchor_at.is_none() {
            self.interval_anchor_at = self.last_scheduled_at.or(self.created_at).or(Some(now));
        }
        self.next_fire_at = self.compute_next_fire_at(now, local_tz);
    }

    /// The later of a still-future `deferredUntil` and `skippedUntil`, if any.
    pub fn skip_until(&self, now: Ts) -> Option<Ts> {
        [self.deferred_until, self.skipped_until].into_iter().flatten().filter(|t| *t > now).max()
    }
}

/// How long (ms) an unattended fire still waits after `consecutive_failures`, the latest
/// at `last_failed_at`; 0 when it may run.
pub fn backoff_remaining_ms(consecutive_failures: u32, last_failed_at: Option<Ts>, now: Ts) -> i64 {
    let Some(at) = last_failed_at else { return 0 };
    if consecutive_failures < 1 {
        return 0;
    }
    let wait = BACKOFF_BASE_MS.saturating_mul(1i64 << (consecutive_failures - 1).min(40));
    (at.as_millisecond().saturating_add(wait) - now.as_millisecond()).max(0)
}

pub const SCHEDULE_NAME_TAKEN: &str = "SCHEDULE_NAME_TAKEN";
pub const SCHEDULE_RENAME_RUNNING: &str = "SCHEDULE_RENAME_RUNNING";
pub const SCHEDULE_RENAME_RELOAD_FAILED: &str = "SCHEDULE_RENAME_RELOAD_FAILED";
pub const SCHEDULE_RENAME_UNCERTAIN: &str = "SCHEDULE_RENAME_UNCERTAIN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleError {
    NameTaken { name: String },
    RenameRunning { name: String },
    RenameReloadFailed { name: String, cause: String },
    RenameUncertain { cause: String },
    Store(String),
    Run(String),
}

impl ScheduleError {
    /// The code and public `name` detail a reply may carry; nothing else crosses.
    pub fn code_fields(&self) -> Option<(&'static str, Option<&str>)> {
        match self {
            Self::NameTaken { name } => Some((SCHEDULE_NAME_TAKEN, Some(name))),
            Self::RenameRunning { name } => Some((SCHEDULE_RENAME_RUNNING, Some(name))),
            Self::RenameReloadFailed { name, .. } => Some((SCHEDULE_RENAME_RELOAD_FAILED, Some(name))),
            Self::RenameUncertain { .. } => Some((SCHEDULE_RENAME_UNCERTAIN, None)),
            Self::Store(_) | Self::Run(_) => None,
        }
    }
}

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NameTaken { name } => write!(f, "A schedule named \"{name}\" already exists."),
            Self::RenameRunning { name } => {
                write!(f, "Schedule \"{name}\" is running. Rename it after the run finishes.")
            }
            Self::RenameReloadFailed { name, cause } => {
                write!(f, "Renamed to \"{name}\", but reloading the scheduler failed ({cause}); it is armed on the next reload.")
            }
            Self::RenameUncertain { cause } => {
                write!(f, "The rename may or may not have applied (the scheduler did not answer: {cause}). Check the schedule list.")
            }
            Self::Store(m) | Self::Run(m) => f.write_str(m),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Ts {
        s.parse().unwrap()
    }

    #[test]
    fn backoff_doubles_per_failure() {
        let failed = at("2025-01-01T00:00:00Z");
        let now = at("2025-01-01T00:00:30Z");
        assert_eq!(backoff_remaining_ms(0, Some(failed), now), 0);
        assert_eq!(backoff_remaining_ms(1, Some(failed), now), 30_000);
        assert_eq!(backoff_remaining_ms(3, Some(failed), now), 210_000);
        assert_eq!(backoff_remaining_ms(2, None, now), 0);
    }

    #[test]
    fn validate_requires_one_trigger() {
        let mut s = Schedule { name: "a".into(), prompt: "p".into(), ..Default::default() };
        assert!(s.validate().is_err());
        s.when_cron = Some("0 9 * * *".into());
        assert!(s.validate().is_ok());
        s.when_at = Some(at("2025-01-01T00:00:00Z"));
        assert!(s.validate().is_err());
        s.when_at = None;
        s.timezone = Some("Mars/Base".into());
        assert_eq!(s.validate().unwrap_err(), "invalid schedule timezone \"Mars/Base\"");
    }

    #[test]
    fn error_fields_expose_only_codes_and_names() {
        let e = ScheduleError::RenameReloadFailed { name: "n".into(), cause: "secret".into() };
        assert_eq!(e.code_fields(), Some((SCHEDULE_RENAME_RELOAD_FAILED, Some("n"))));
        assert_eq!(ScheduleError::Store("x".into()).code_fields(), None);
        assert_eq!(ScheduleError::RenameUncertain { cause: "c".into() }.code_fields(), Some((SCHEDULE_RENAME_UNCERTAIN, None)));
    }

    #[test]
    fn custom_cron_and_fixed_interval_compute_next_fire_immediately() {
        let now = at("2026-01-01T10:00:00Z");
        let utc = easyhub_js::time::Tz::UTC;

        // Custom cron expression is preserved verbatim and computes next_fire_at on save/resume.
        let mut custom = Schedule { name: "custom".into(), prompt: "check".into(), when_cron: Some("*/15 9-17 * * 1-5".into()), ..Default::default() };
        assert!(custom.validate().is_ok());
        custom.refresh_next_fire(now, utc);
        assert_eq!(custom.when_cron.as_deref(), Some("*/15 9-17 * * 1-5"));
        assert_eq!(custom.next_fire_at, Some(at("2026-01-01T10:15:00Z")));

        // Fixed-interval schedule counts from first run (anchor) and computes next_fire_at immediately.
        let mut interval = Schedule {
            name: "every-10m".into(),
            prompt: "poll".into(),
            when_every_ms: Some(600_000),
            interval_anchor_at: Some(at("2026-01-01T09:55:00Z")),
            ..Default::default()
        };
        assert!(interval.validate().is_ok());
        interval.refresh_next_fire(now, utc);
        assert_eq!(interval.next_fire_at, Some(at("2026-01-01T10:05:00Z")));
    }
}

impl std::error::Error for ScheduleError {}

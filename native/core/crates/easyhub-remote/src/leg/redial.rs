//! The redial schedule of the desktop leg (remote-relay-connection.ts): backoff doubling from
//! one second to thirty, immediate redials after the relay closed a stalled handshake, and a
//! reset once a leg has held.

use std::time::Duration;

pub const RETRY_MIN: Duration = Duration::from_secs(1);
pub const RETRY_MAX: Duration = Duration::from_secs(30);
/// The relay judged the leg dead while a joining phone waited on it.
pub const DESKTOP_HANDSHAKE_STALLED_CLOSE: u16 = 4010;
/// The relay is restarting; spread desktop reconnects across a randomized jitter window.
pub const RELAY_RESTART_CLOSE: u16 = 1012;
// WHY: Randomized restart jitter avoids thundering-herd reconnect storms when a relay restarts.
// COUPLING: Matches RECONNECT_JITTER_MIN_MS / RECONNECT_JITTER_MAX_MS in easyhub-relay.
pub const RESTART_JITTER_MIN_MS: u64 = 250;
pub const RESTART_JITTER_MAX_MS: u64 = 3_000;
const STALLED_IMMEDIATE_REDIALS: u32 = 2;
/// A leg that stays up this long is a recovery.
pub const STABLE_LEG: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct Redial {
    retry: Duration,
    stalled_streak: u32,
}

impl Default for Redial {
    fn default() -> Self {
        Self { retry: RETRY_MIN, stalled_streak: 0 }
    }
}

impl Redial {
    /// An open after ordinary drops restarts the backoff; after stalled-handshake closes it does
    /// not: the leg must hold first.
    pub fn on_open(&mut self) {
        if self.stalled_streak == 0 {
            self.retry = RETRY_MIN;
        }
    }

    /// The leg held for [`STABLE_LEG`].
    pub fn on_stable(&mut self) {
        self.stalled_streak = 0;
        self.retry = RETRY_MIN;
    }

    /// System resume: redial at once, from the smallest delay.
    pub fn on_resume(&mut self) {
        self.retry = RETRY_MIN;
    }

    /// The delay before the next dial after a leg closed with `code`.
    pub fn after_close(&mut self, code: Option<u16>) -> Duration {
        let stalled = code == Some(DESKTOP_HANDSHAKE_STALLED_CLOSE);
        if stalled {
            self.stalled_streak += 1;
        }
        if stalled && self.stalled_streak <= STALLED_IMMEDIATE_REDIALS {
            return Duration::ZERO;
        }
        let delay = self.retry;
        self.retry = (self.retry * 2).min(RETRY_MAX);
        delay
    }

    /// Like [`Self::after_close`], adding randomized jitter (`jitter_fraction` in `[0.0, 1.0)`) so
    /// desktop legs do not reconnect in lockstep on relay restarts or transient network drops.
    pub fn after_close_jittered(&mut self, code: Option<u16>, jitter_fraction: f64) -> Duration {
        let unit = if jitter_fraction.is_finite() { jitter_fraction.clamp(0.0, 0.999_999) } else { 0.5 };
        if code == Some(RELAY_RESTART_CLOSE) {
            self.retry = RETRY_MIN;
            let span = (RESTART_JITTER_MAX_MS - RESTART_JITTER_MIN_MS) as f64;
            let ms = RESTART_JITTER_MIN_MS + (unit * span).round() as u64;
            return Duration::from_millis(ms.clamp(RESTART_JITTER_MIN_MS, RESTART_JITTER_MAX_MS));
        }
        let base = self.after_close(code);
        if base.is_zero() {
            return base;
        }
        // Apply +0..+25% positive jitter bounded by RETRY_MAX so redials spread out
        // without ever firing sooner than the doubling backoff floor.
        let factor = 1.0 + unit * 0.25;
        let ms = ((base.as_millis() as f64) * factor).round() as u64;
        Duration::from_millis(ms).min(RETRY_MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DS-REM-6: after a long backoff, a system resume redials from the first delay.
    #[test]
    fn resume_restarts_the_backoff() {
        let mut redial = Redial::default();
        let delays: Vec<_> = (0..7).map(|_| redial.after_close(None)).collect();
        assert_eq!(delays.last(), Some(&RETRY_MAX));
        redial.on_resume();
        assert_eq!(redial.after_close(None), RETRY_MIN);
        assert_eq!(redial.after_close(None), RETRY_MIN * 2);
    }

    #[test]
    fn relay_restart_applies_randomized_jitter_within_window() {
        let mut redial = Redial::default();
        let low = redial.after_close_jittered(Some(RELAY_RESTART_CLOSE), 0.0);
        let mid = redial.after_close_jittered(Some(RELAY_RESTART_CLOSE), 0.5);
        let high = redial.after_close_jittered(Some(RELAY_RESTART_CLOSE), 0.999);
        assert_eq!(low, Duration::from_millis(RESTART_JITTER_MIN_MS));
        assert!(mid > low && mid < high);
        assert!(high <= Duration::from_millis(RESTART_JITTER_MAX_MS));
        // Ordinary backoff adds positive +0..+25% jitter above the base schedule, capped at RETRY_MAX.
        let ordinary_min = redial.after_close_jittered(None, 0.0);
        assert_eq!(ordinary_min, RETRY_MIN);
        let ordinary_high = redial.after_close_jittered(None, 0.999);
        assert!(ordinary_high > RETRY_MIN * 2 && ordinary_high <= Duration::from_millis(2_500));
    }
}

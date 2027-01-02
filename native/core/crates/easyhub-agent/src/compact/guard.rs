//! `CompactionGuard`: prevents runaway context-refill compaction loops within a single turn.
//!
//! Stops automatic compaction for the remainder of the turn with a wrap-up notice ONLY after
//! 3 consecutive context-refill cycles occur without forward progress. Purely read-only
//! exploration cycles never trip the guard, so long read-only investigations can compact
//! cleanly as many times as needed.

// WHY: 3 consecutive context-refill cycles without forward progress indicates a thrashing loop
// rather than productive multi-step execution.
pub const MAX_CONSECUTIVE_STALLED_REFILLS: u32 = 3;

/// Runtime notice injected when [`CompactionGuard`] pauses auto-compaction for the turn.
pub const COMPACTION_GUARD_WRAP_UP_NOTICE: &str = "[easyhub-runtime] Auto-compaction paused for this turn after 3 consecutive context refills without forward progress. Wrap up with your current findings or ask the user how to proceed.";

/// Per-turn guard against unproductive auto-compaction refill loops.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactionGuard {
    consecutive_stalled_cycles: u32,
    had_progress_since_compact: bool,
    had_mutating_since_compact: bool,
    had_read_only_since_compact: bool,
    paused_for_turn: bool,
}

impl CompactionGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets per-turn state when a fresh user turn starts.
    pub fn reset_for_turn(&mut self) {
        *self = Self::default();
    }

    /// Records tool activity observed between compactions.
    ///
    /// - `is_mutating`: true when the tool mutates workspace/external state (edit, write, exec, etc.).
    /// - `made_progress`: true when the call succeeded and advanced the task (e.g., successful write,
    ///   distinct evidence gathered, or todo advancement).
    pub fn record_activity(&mut self, is_mutating: bool, made_progress: bool) {
        if is_mutating {
            self.had_mutating_since_compact = true;
            if made_progress {
                self.had_progress_since_compact = true;
            }
        } else {
            self.had_read_only_since_compact = true;
        }
    }

    /// Whether automatic compaction is still permitted in this turn.
    pub fn auto_compaction_allowed(&self) -> bool {
        !self.paused_for_turn
    }

    /// Current consecutive stalled-refill count (for diagnostics and tests).
    pub fn stalled_cycles(&self) -> u32 {
        self.consecutive_stalled_cycles
    }

    /// Called when an automatic compaction cycle finishes. Returns `Some(wrap_up_notice)` on the
    /// cycle that trips the guard and stops auto-compaction for the remainder of the turn.
    pub fn on_auto_compaction(&mut self) -> Option<&'static str> {
        if self.paused_for_turn {
            return None;
        }
        let pure_read_only = self.had_read_only_since_compact && !self.had_mutating_since_compact;
        let made_progress = self.had_progress_since_compact;
        self.had_progress_since_compact = false;
        self.had_mutating_since_compact = false;
        self.had_read_only_since_compact = false;

        // Long read-only tasks (codebase exploration, log reading) never trip the guard.
        if pure_read_only {
            self.consecutive_stalled_cycles = 0;
            return None;
        }
        if made_progress {
            self.consecutive_stalled_cycles = 0;
            return None;
        }
        self.consecutive_stalled_cycles = self.consecutive_stalled_cycles.saturating_add(1);
        if self.consecutive_stalled_cycles >= MAX_CONSECUTIVE_STALLED_REFILLS {
            self.paused_for_turn = true;
            return Some(COMPACTION_GUARD_WRAP_UP_NOTICE);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_trips_only_after_three_consecutive_stalled_refills() {
        let mut guard = CompactionGuard::new();
        assert!(guard.auto_compaction_allowed());
        assert_eq!(guard.on_auto_compaction(), None);
        assert_eq!(guard.stalled_cycles(), 1);
        assert!(guard.auto_compaction_allowed());

        assert_eq!(guard.on_auto_compaction(), None);
        assert_eq!(guard.stalled_cycles(), 2);
        assert!(guard.auto_compaction_allowed());

        let notice = guard.on_auto_compaction().expect("3rd stalled cycle trips guard");
        assert!(notice.contains("3 consecutive context refills"));
        assert!(!guard.auto_compaction_allowed());

        guard.reset_for_turn();
        assert!(guard.auto_compaction_allowed());
        assert_eq!(guard.stalled_cycles(), 0);
    }

    #[test]
    fn guard_resets_on_progress_and_never_trips_during_long_read_only_tasks() {
        let mut guard = CompactionGuard::new();
        // 2 stalled cycles, then real progress resets counter.
        assert_eq!(guard.on_auto_compaction(), None);
        assert_eq!(guard.on_auto_compaction(), None);
        guard.record_activity(true, true);
        assert_eq!(guard.on_auto_compaction(), None);
        assert_eq!(guard.stalled_cycles(), 0);

        // 10 consecutive read-only cycles never trip the guard.
        for _ in 0..10 {
            guard.record_activity(false, false);
            assert_eq!(guard.on_auto_compaction(), None);
            assert!(guard.auto_compaction_allowed());
            assert_eq!(guard.stalled_cycles(), 0);
        }
    }
}

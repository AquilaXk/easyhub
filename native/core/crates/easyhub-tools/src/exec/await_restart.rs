//! Awaited background command lifecycle across daemon restarts.
//!
//! - Only an awaited command or active subagent keeps an answer open.
//! - Running awaited commands report as `"running"` (never prematurely announced as finished).
//! - Across restart, probes OS liveness via `easyhub_spawn::pid_probe` and delivers completion
//!   ONCE keyed by command identity regardless of `call_id`, without waking archived sessions
//!   or replaying old completions already delivered before restart.

use std::collections::BTreeMap;
use std::path::Path;

use easyhub_fsio::{ReadProof, WriteProof};
use easyhub_spawn::pid_probe::{PidState, probe_pid};
use serde::{Deserialize, Serialize};

/// Status of an awaited background command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AwaitedCommandStatus {
    Running,
    Completed,
    Failed,
}

/// Persisted record of an awaited command for restart-safe once-only completion delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaitedCommandRecord {
    /// Stable command/task identity independent of transient tool `call_id`.
    pub command_key: String,
    pub session_id: String,
    pub call_id: String,
    pub pid: Option<u32>,
    pub pid_start_time: Option<u64>,
    pub status: AwaitedCommandStatus,
    pub exit_code: Option<i32>,
    pub delivered: bool,
}

/// Completion notification emitted at most once per `command_key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwaitedCompletionNotice {
    pub command_key: String,
    pub session_id: String,
    pub status: AwaitedCommandStatus,
    pub exit_code: Option<i32>,
}

/// Returns `true` ONLY when an awaited command or an active subagent is still running,
/// so background non-awaited tasks never hold an answer open unexpectedly.
pub fn keeps_answer_open(active_awaited_commands: usize, active_subagents: usize) -> bool {
    active_awaited_commands > 0 || active_subagents > 0
}

/// Restart-durable tracker for awaited commands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaitedCommandTracker {
    records: BTreeMap<String, AwaitedCommandRecord>,
}

impl AwaitedCommandTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load<P: ReadProof>(lane: &P, path: &Path) -> Self {
        easyhub_fsio::read(lane, path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    pub fn save<P: WriteProof>(&self, lane: &P, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        easyhub_fsio::write(lane, path, &bytes)
    }

    /// Registers a newly awaited running command. If the same `command_key` is re-awaited with a
    /// different `call_id` after restart, updates `call_id` while preserving delivery state so an
    /// already-delivered completion is never replayed.
    pub fn register_awaited(&mut self, command_key: &str, session_id: &str, call_id: &str, pid: Option<u32>, pid_start_time: Option<u64>) {
        if let Some(existing) = self.records.get_mut(command_key) {
            existing.call_id = call_id.to_owned();
            if existing.pid.is_none() {
                existing.pid = pid;
                existing.pid_start_time = pid_start_time;
            }
            return;
        }
        self.records.insert(
            command_key.to_owned(),
            AwaitedCommandRecord {
                command_key: command_key.to_owned(),
                session_id: session_id.to_owned(),
                call_id: call_id.to_owned(),
                pid,
                pid_start_time,
                status: AwaitedCommandStatus::Running,
                exit_code: None,
                delivered: false,
            },
        );
    }

    /// Reports the current status of `command_key` (`"running"` while still executing).
    pub fn status_label(&self, command_key: &str) -> Option<&'static str> {
        self.records.get(command_key).map(|rec| match rec.status {
            AwaitedCommandStatus::Running => "running",
            AwaitedCommandStatus::Completed => "completed",
            AwaitedCommandStatus::Failed => "failed",
        })
    }

    /// Number of running awaited commands for `session_id`.
    pub fn active_awaited_count(&self, session_id: &str) -> usize {
        self.records.values().filter(|rec| rec.session_id == session_id && rec.status == AwaitedCommandStatus::Running).count()
    }

    /// Records completion of `command_key` and delivers a notice ONCE regardless of `call_id`,
    /// never waking an archived session and never replaying already-delivered completions.
    pub fn settle_and_take_notice(
        &mut self,
        command_key: &str,
        status: AwaitedCommandStatus,
        exit_code: Option<i32>,
        session_archived: bool,
    ) -> Option<AwaitedCompletionNotice> {
        if status == AwaitedCommandStatus::Running {
            return None;
        }
        let rec = self.records.get_mut(command_key)?;
        rec.status = status;
        rec.exit_code = exit_code;
        if rec.delivered || session_archived {
            // Mark archived completions as suppressed/delivered so they are never replayed later.
            rec.delivered = true;
            return None;
        }
        rec.delivered = true;
        Some(AwaitedCompletionNotice { command_key: rec.command_key.clone(), session_id: rec.session_id.clone(), status: rec.status, exit_code: rec.exit_code })
    }

    /// Reconciles persisted running commands after a daemon restart using `easyhub_spawn::pid_probe`.
    /// Commands whose PID is still running stay `"running"` (never prematurely announced); commands
    /// whose PID has exited emit a single completion notice unless already delivered or archived.
    pub fn reconcile_after_restart<F>(&mut self, is_session_archived: F) -> Vec<AwaitedCompletionNotice>
    where
        F: Fn(&str) -> bool,
    {
        let mut notices = Vec::new();
        for rec in self.records.values_mut() {
            if rec.delivered {
                continue;
            }
            if rec.status == AwaitedCommandStatus::Running
                && let Some(pid) = rec.pid
            {
                match probe_pid(pid, rec.pid_start_time) {
                    PidState::Running { .. } | PidState::Unknown => continue,
                    PidState::NotRunning => {
                        rec.status = AwaitedCommandStatus::Completed;
                    }
                }
            }
            if rec.status != AwaitedCommandStatus::Running {
                let archived = is_session_archived(&rec.session_id);
                rec.delivered = true;
                if !archived {
                    notices.push(AwaitedCompletionNotice {
                        command_key: rec.command_key.clone(),
                        session_id: rec.session_id.clone(),
                        status: rec.status,
                        exit_code: rec.exit_code,
                    });
                }
            }
        }
        notices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyhub_spawn::pid_probe::process_start_time;

    #[test]
    fn answer_open_guard_only_holds_for_awaited_commands_or_active_agents() {
        assert!(!keeps_answer_open(0, 0));
        assert!(keeps_answer_open(1, 0));
        assert!(keeps_answer_open(0, 1));
    }

    #[test]
    fn running_command_stays_running_and_restart_delivers_once_skipping_archived() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("awaited_cmds.json");

        let my_pid = std::process::id();
        let my_start = process_start_time(my_pid).ok().flatten();

        let mut tracker = AwaitedCommandTracker::new();
        // Live process (current test process) must stay "running" across restart.
        tracker.register_awaited("cmd-live", "sess-1", "call-a", Some(my_pid), my_start);
        // Dead/mismatched start-time process settles once after restart.
        tracker.register_awaited("cmd-exited", "sess-1", "call-b", Some(my_pid), Some(my_start.unwrap_or(1).wrapping_add(999_999)));
        // Archived session's exited command must NOT wake archived session.
        tracker.register_awaited("cmd-archived", "sess-arch", "call-c", Some(my_pid), Some(my_start.unwrap_or(1).wrapping_add(888_888)));

        assert_eq!(tracker.status_label("cmd-live"), Some("running"));
        assert_eq!(tracker.active_awaited_count("sess-1"), 2);

        tracker.save(&easyhub_fsio::Unlaned, &path).unwrap();
        let mut reloaded = AwaitedCommandTracker::load(&easyhub_fsio::Unlaned, &path);

        // Re-registering with a new call_id after restart keeps command_key identity.
        reloaded.register_awaited("cmd-exited", "sess-1", "call-b-new", Some(my_pid), Some(my_start.unwrap_or(1).wrapping_add(999_999)));

        let notices = reloaded.reconcile_after_restart(|sid| sid == "sess-arch");
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].command_key, "cmd-exited");
        assert_eq!(reloaded.status_label("cmd-live"), Some("running"), "live awaited command never prematurely announced");

        // Second reconciliation or duplicate settle never replays old completions.
        assert!(reloaded.reconcile_after_restart(|sid| sid == "sess-arch").is_empty());
        assert!(reloaded.settle_and_take_notice("cmd-exited", AwaitedCommandStatus::Completed, Some(0), false).is_none());
    }
}

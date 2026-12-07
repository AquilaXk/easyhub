//! The background agent tasks the report watchers read (`listBackgroundTasks({ surface: 'agent' })`
//! and `activeBackgroundTaskSessionIds({ surface: 'agent' })` of `runtime/shared/background-tasks.mjs`).
//! The registry itself is the agent crate's [`JobBoard`]; this is the adapter that reads it in the
//! shapes `AgentRegistry::agent_tasks` and `agent_task_owners` return.

use std::collections::HashSet;

use easyhub_agent::agent_tool::board::JobBoard;
use easyhub_agent::agent_tool::scope::Scope;

use super::chain::AgentTask;

/// The two registry reads over one board.
#[derive(Clone)]
pub struct BoardReads {
    board: JobBoard,
}

impl BoardReads {
    pub fn new(board: JobBoard) -> Self {
        Self { board }
    }

    /// `activeBackgroundTaskSessionIds({ surface: 'agent' })`.
    pub fn agent_task_owners(&self) -> HashSet<String> {
        self.board.running_owners()
    }

    /// `agentTaskRows(listBackgroundTasks)`: every agent task, oldest first, with the session its
    /// meta names (`task.sessionId`, absent when blank).
    pub fn agent_tasks(&self) -> Vec<AgentTask> {
        self.board
            .list_jobs(&Scope::default())
            .into_iter()
            .map(|job| AgentTask { running: !job.is_terminal(), session_id: job.meta.session_id.filter(|id| !id.is_empty()), task_id: job.task_id })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use easyhub_agent::agent_tool::board::{JobBoard, JobMeta, JobOwner, NewJob};
    use easyhub_agent::env::Clock;

    use super::BoardReads;
    use crate::task_reports::chain::{Pending, pending_work_of};

    struct FixedClock;
    impl Clock for FixedClock {
        fn now_ms(&self) -> i64 {
            1_700_000_000_000
        }
    }

    #[test]
    fn pending_dependency_wave_task_counts_as_running_in_chain_pending_work() {
        let board = JobBoard::new(Arc::new(FixedClock), None, None);
        let owner = JobOwner { caller_session_id: Some("lead".into()), owner_session_id: Some("lead".into()), host_pid: None };
        let _wave_a = board
            .register(NewJob {
                operation: "spawn".into(),
                owner: owner.clone(),
                meta: JobMeta { tag: Some("wave-a".into()), ..JobMeta::default() },
                ..NewJob::default()
            })
            .expect("register wave-a");
        let wave_b = board
            .register(NewJob {
                operation: "spawn".into(),
                owner,
                meta: JobMeta { tag: Some("wave-b".into()), depends_on: vec!["wave-a".into()], ..JobMeta::default() },
                ..NewJob::default()
            })
            .expect("register wave-b");

        let reads = BoardReads::new(board);
        let tasks = reads.agent_tasks();
        assert!(tasks.iter().any(|t| t.task_id == wave_b && t.running), "pending wave task must count as active: {tasks:?}");
        let pending = Pending { agent_tasks: tasks, ..Pending::default() };
        let chain_tasks: HashSet<String> = [wave_b].into_iter().collect();
        assert!(pending_work_of("lead", &pending, Some(&chain_tasks)));
    }
}

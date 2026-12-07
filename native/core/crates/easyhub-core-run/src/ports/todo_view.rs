//! `SessionSeams::todo_view`: the todo list, Goal and background work as the turn guards read
//! them. A thin binder over [`HostTodoView`]; the session id Node's `awaitingBackgroundWork`
//! takes is the thread's own id (`goal_lane::continuation_input` reads it the same way).

use std::sync::Arc;

use async_trait::async_trait;
use easyhub_agent::durable_context::{DurableContextInput, DurableContextSource};
use easyhub_agent::todo::TodoView;
use easyhub_protocol::ThreadId;
use easyhub_store::schema::record::Header;
use easyhub_tools::state::goal::GoalPort;
use easyhub_tools::state::todo::TodoStore;

use crate::run_host::guards::{HostTodoView, RunningWork};

/// What every session's guards read from, built once.
pub struct TodoViews {
    todos: Arc<dyn TodoStore>,
    goals: Arc<dyn GoalPort>,
    work: Arc<dyn RunningWork>,
}

impl TodoViews {
    pub fn new(todos: Arc<dyn TodoStore>, goals: Arc<dyn GoalPort>, work: Arc<dyn RunningWork>) -> Self {
        Self { todos, goals, work }
    }

    /// The seam: `todo_view(&ThreadId, &Header)`. The header names nothing the guards read.
    pub fn todo_view(&self, thread: &ThreadId, _header: &Header) -> Arc<dyn TodoView> {
        Arc::new(HostTodoView::new(thread.clone(), self.todos.clone(), self.goals.clone(), self.work.clone()))
    }

    /// Runtime durable-context state source reading active goal, todo list, and active delegations.
    pub fn durable_context_source(&self, thread: &ThreadId) -> Arc<dyn DurableContextSource> {
        Arc::new(HostDurableContextSource { thread: thread.clone(), todos: self.todos.clone(), goals: self.goals.clone(), work: self.work.clone() })
    }
}

struct HostDurableContextSource {
    thread: ThreadId,
    todos: Arc<dyn TodoStore>,
    goals: Arc<dyn GoalPort>,
    work: Arc<dyn RunningWork>,
}

#[async_trait]
impl DurableContextSource for HostDurableContextSource {
    async fn collect(&self) -> DurableContextInput {
        let active_goal_objective = self
            .goals
            .status(&self.thread)
            .await
            .ok()
            .and_then(|snapshot| snapshot.goal)
            .filter(|goal| goal.get("status").and_then(|s| s.as_str()) == Some("active"))
            .and_then(|goal| goal.get("objective").and_then(|o| o.as_str()).map(str::to_owned));

        let todo_list = self.todos.read(&self.thread).await;
        let task_notes_json = if todo_list.phases.is_empty() { None } else { serde_json::to_string(&todo_list).ok() };

        let mut delegations = Vec::new();
        for task in self.work.running(self.thread.as_str(), "agent", false) {
            delegations.push(format!("- [{}] {}: {}", task.surface, task.task_id, task.label));
        }
        let delegations_block = (!delegations.is_empty()).then(|| delegations.join("\n"));

        DurableContextInput { active_goal_objective, summary_text: None, delegations_block, skills_block: None, artifacts_block: None, task_notes_json }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use easyhub_agent::todo::TodoStatus;
    use easyhub_tools::orch::util::PortError;
    use easyhub_tools::state::goal::{GoalSettlement, GoalSnapshot};
    use easyhub_tools::state::todo::{TodoEdit, TodoList};
    use serde_json::json;

    use super::*;

    struct Todos(Mutex<TodoList>);

    #[async_trait]
    impl TodoStore for Todos {
        async fn read(&self, _: &ThreadId) -> TodoList {
            self.0.lock().unwrap().clone()
        }
        async fn update(&self, _: &ThreadId, _: &mut TodoEdit<'_>) -> Result<(), String> {
            Ok(())
        }
        fn note_user_wait(&self, _: &ThreadId) {}
        fn user_waiting(&self, _: &ThreadId) -> bool {
            false
        }
        fn turn_started(&self, _: &ThreadId) {}
    }

    struct Goal(Result<Option<&'static str>, ()>);

    #[async_trait]
    impl GoalPort for Goal {
        async fn status(&self, _: &ThreadId) -> Result<GoalSnapshot, PortError> {
            match self.0 {
                Ok(status) => {
                    Ok(GoalSnapshot { goal: status.map(|s| json!({ "id": "g", "status": s, "objective": "Ship durable wiring" })), remaining_ms: None })
                }
                Err(()) => Err(PortError::Cancelled),
            }
        }
        async fn create(&self, _: &ThreadId, _: String, _: Option<u64>) -> Result<GoalSnapshot, PortError> {
            unreachable!()
        }
        async fn settle(&self, _: &ThreadId, _: GoalSettlement) -> Result<GoalSnapshot, PortError> {
            unreachable!()
        }
        async fn extend(&self, _: &ThreadId, _: u64) -> Result<GoalSnapshot, PortError> {
            unreachable!()
        }
    }

    /// Running tasks as `(session, surface)`.
    struct Work(Vec<(&'static str, &'static str)>);

    #[async_trait]
    impl RunningWork for Work {
        async fn has_active(&self, session_id: &str, surface: &str, _: bool) -> bool {
            self.0.iter().any(|(s, sf)| *s == session_id && *sf == surface)
        }
        fn running(&self, session_id: &str, surface: &str, _: bool) -> Vec<easyhub_agent::agent_tool::flow::seams::RunningTask> {
            self.0
                .iter()
                .filter(|(s, sf)| *s == session_id && *sf == surface)
                .enumerate()
                .map(|(idx, (_, sf))| easyhub_agent::agent_tool::flow::seams::RunningTask {
                    task_id: format!("task-{idx}"),
                    surface: (*sf).to_owned(),
                    label: "research worker".to_owned(),
                })
                .collect()
        }
    }

    fn views(goal: Result<Option<&'static str>, ()>, work: Work) -> TodoViews {
        let list: TodoList = serde_json::from_value(json!({
            "phases": [{ "name": "p", "tasks": [{ "content": "a", "status": "in_progress" }] }],
            "updated_at_ms": 0,
        }))
        .unwrap();
        TodoViews::new(Arc::new(Todos(Mutex::new(list))), Arc::new(Goal(goal)), Arc::new(work))
    }

    #[tokio::test]
    async fn the_view_reads_the_threads_list_goal_and_work() {
        let header = Header::default();
        let view = views(Ok(Some("active")), Work(vec![("t1", "agent")])).todo_view(&ThreadId::from("t1"), &header);
        let phases = view.phases().await;
        assert_eq!(phases[0].tasks[0].content, "a");
        assert_eq!(phases[0].tasks[0].status, TodoStatus::InProgress);
        assert!(view.goal_active().await);
        assert!(view.awaiting_background_work().await, "an agent the thread started is running");
        let other = views(Ok(Some("blocked")), Work(vec![("t1", "agent")])).todo_view(&ThreadId::from("t2"), &header);
        assert!(!other.goal_active().await, "only an active Goal counts");
        assert!(!other.awaiting_background_work().await, "another thread's agent is not ours");
        let unreadable = views(Err(()), Work(vec![])).todo_view(&ThreadId::from("t1"), &header);
        assert!(!unreadable.goal_active().await, "a Goal that cannot be read is no active Goal");

        let source = views(Ok(Some("active")), Work(vec![("t1", "agent")])).durable_context_source(&ThreadId::from("t1"));
        let collected = source.collect().await;
        assert_eq!(collected.active_goal_objective.as_deref(), Some("Ship durable wiring"));
        assert!(collected.delegations_block.as_deref().is_some_and(|d| d.contains("research worker")));
        assert!(collected.task_notes_json.as_deref().is_some_and(|t| t.contains("in_progress")));
    }
}

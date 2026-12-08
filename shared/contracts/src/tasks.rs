//! Executable tasks extend canonical sidebar task identities. Execution finishing
//! is a fact about an attempt, not an acceptance verdict about its objective.
pub mod controls;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskLimits {
    pub model_attempts: u32,
    pub tool_calls: u32,
    pub parallel_workers: u16,
    pub elapsed_seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SubmitTask {
    /// Stable across an ambiguous acknowledgement; changed intent needs a new ID.
    pub operation_id: String,
    /// Selection and assignment, not permission to supply backend snapshots.
    /// Its chat identifies the caller, not the new task conversation.
    pub request: crate::runs::AgentChatIntent,
    pub acceptance_criteria: Vec<String>,
    /// Explicit caller choices; there is deliberately no default budget.
    pub limits: TaskLimits,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskHandle {
    pub task_id: i64,
    pub chat_id: i64,
    pub run_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskExecutionStatus {
    Queued,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl From<crate::runs::RunLifecycleState> for TaskExecutionStatus {
    fn from(state: crate::runs::RunLifecycleState) -> Self {
        use crate::runs::RunLifecycleState as State;
        match state {
            State::Queued => Self::Queued,
            State::Running => Self::Running,
            State::Cancelling => Self::Cancelling,
            State::Completed => Self::Completed,
            State::Failed => Self::Failed,
            State::Cancelled => Self::Cancelled,
            State::Interrupted => Self::Interrupted,
        }
    }
}

/// Bounded discovery; retrieve the full objective/criteria with task inspection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSummary {
    pub handle: TaskHandle,
    pub objective_preview: String,
    pub objective_truncated: bool,
    pub execution_status: TaskExecutionStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskPage {
    pub tasks: Vec<TaskSummary>,
    pub next_before: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskView {
    pub handle: TaskHandle,
    pub objective: String,
    pub acceptance_criteria: Vec<String>,
    pub caller_chat_id: Option<i64>,
    pub bot_id: Option<String>,
    pub execution_status: TaskExecutionStatus,
    pub error: Option<String>,
    pub limits: TaskLimits,
    pub model_attempts_used: u32,
    pub tool_calls_used: u32,
    pub deadline: i64,
    pub can_steer: bool,
    /// Persisted limit condition, distinct from a user-requested stop.
    pub limit_reason: Option<String>,
}

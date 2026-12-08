//! Receipt and application are different facts. Reading a result is not accepting a goal.
use super::{TaskExecutionStatus, TaskHandle};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SteerTask {
    pub task_id: i64,
    pub operation_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteeringReceipt {
    pub task_id: i64,
    pub sequence: i64,
    pub operation_id: String,
    pub message: String,
    pub received_at: i64,
    /// Canonical transcript anchor; None means received, not yet applied.
    pub applied_message_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskResult {
    pub handle: TaskHandle,
    pub execution_status: TaskExecutionStatus,
    /// A stable transcript high-water mark, not a generated result summary.
    pub through_message_id: i64,
    pub committed_at: i64,
}

use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
    tasks::TaskControlConnection,
};
use kanto_contracts::tasks::controls::{SteerTask, SteeringReceipt, TaskResult};
use serde_json::json;

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> TaskControlConnection for ServiceConnection<T> {
    async fn task_operation_id(&self) -> Result<String, ClientError> {
        let id: String = self.json("/api/tasks/operation", json!({})).await?;
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(id)
    }
    async fn steer_task(&self, input: SteerTask) -> Result<SteeringReceipt, ClientError> {
        let r: SteeringReceipt = self
            .json("/api/tasks/steer", json!({"input":input}))
            .await?;
        if r.task_id != input.task_id
            || r.operation_id != input.operation_id
            || r.message != input.message
            || r.sequence <= 0
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(r)
    }
    async fn task_steering(
        &self,
        id: i64,
        after: i64,
    ) -> Result<Vec<SteeringReceipt>, ClientError> {
        if id <= 0 || after < 0 {
            return Err(ClientError::InvalidRequest);
        }
        let receipts: Vec<SteeringReceipt> = self
            .json("/api/tasks/steering", json!({"task_id":id,"after":after}))
            .await?;
        let mut previous = after;
        for r in &receipts {
            if r.task_id != id || r.sequence <= previous || r.message.len() > 8192 {
                return Err(ClientError::InvalidResponse);
            }
            previous = r.sequence;
        }
        if receipts.len() > 64 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(receipts)
    }
    async fn task_result(&self, id: i64) -> Result<Option<TaskResult>, ClientError> {
        if id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let result: Option<TaskResult> = self
            .json("/api/tasks/result", json!({"task_id":id}))
            .await?;
        if result.as_ref().is_some_and(|r| {
            r.handle.task_id != id || !super::valid(&r.handle) || r.through_message_id < 0
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }
}

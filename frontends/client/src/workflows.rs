//! Workflow calls through the selected daemon transport.
use crate::connection::ClientError;
use kanto_contracts::workflows::*;
use std::future::Future;

pub trait WorkflowsConnection {
    fn start_workflow(
        &self,
        input: StartWorkflow,
    ) -> impl Future<Output = Result<kanto_contracts::tasks::TaskHandle, ClientError>>;
    fn inspect_workflow_run(
        &self,
        run_id: String,
    ) -> impl Future<Output = Result<WorkflowRunView, ClientError>>;
    fn stop_workflow_run(
        &self,
        run_id: String,
    ) -> impl Future<Output = Result<WorkflowRunView, ClientError>>;
    fn pause_workflow_run(
        &self,
        run_id: String,
        paused: bool,
    ) -> impl Future<Output = Result<WorkflowRunView, ClientError>>;
    fn list_workflow_definitions(
        &self,
        after: Option<String>,
    ) -> impl Future<Output = Result<WorkflowPage, ClientError>>;
    fn list_workflow_runs(
        &self,
        before: Option<WorkflowRunCursor>,
    ) -> impl Future<Output = Result<WorkflowRunPage, ClientError>>;
    fn load_workflow_definition(
        &self,
        reference: Reference,
    ) -> impl Future<Output = Result<WorkflowView, ClientError>>;
    fn save_workflow_definition(
        &self,
        request: SaveWorkflow,
    ) -> impl Future<Output = Result<WorkflowView, ClientError>>;
    fn retire_workflow_definition(
        &self,
        reference: Reference,
    ) -> impl Future<Output = Result<WorkflowView, ClientError>>;
}

impl<T: crate::service::Transport> WorkflowsConnection for crate::service::ServiceConnection<T> {
    async fn start_workflow(
        &self,
        input: StartWorkflow,
    ) -> Result<kanto_contracts::tasks::TaskHandle, ClientError> {
        let originating_chat = input.task.request.chat_id;
        let handle = self
            .json(
                "/api/workflows/runs/start",
                serde_json::json!({"input":input}),
            )
            .await?;
        crate::tasks::check_started_handle(handle, originating_chat)
    }
    async fn inspect_workflow_run(&self, run_id: String) -> Result<WorkflowRunView, ClientError> {
        let view: WorkflowRunView = self
            .json(
                "/api/workflows/runs/inspect",
                serde_json::json!({"run_id":run_id}),
            )
            .await?;
        if view.run_id != run_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn stop_workflow_run(&self, run_id: String) -> Result<WorkflowRunView, ClientError> {
        let view: WorkflowRunView = self
            .json_with(
                "/api/workflows/runs/stop",
                serde_json::json!({"run_id":run_id}),
                crate::service::Deadline::Unary(std::time::Duration::from_secs(45)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if view.run_id != run_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn pause_workflow_run(
        &self,
        run_id: String,
        paused: bool,
    ) -> Result<WorkflowRunView, ClientError> {
        let view: WorkflowRunView = self
            .json(
                "/api/workflows/runs/pause",
                serde_json::json!({"run_id":run_id,"paused":paused}),
            )
            .await?;
        if view.run_id != run_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn list_workflow_definitions(
        &self,
        after: Option<String>,
    ) -> Result<WorkflowPage, ClientError> {
        self.json(
            "/api/workflows/definitions/list",
            serde_json::json!({"after":after}),
        )
        .await
    }
    async fn list_workflow_runs(
        &self,
        before: Option<WorkflowRunCursor>,
    ) -> Result<WorkflowRunPage, ClientError> {
        self.json(
            "/api/workflows/runs/list",
            serde_json::json!({"before":before}),
        )
        .await
    }
    async fn load_workflow_definition(
        &self,
        reference: Reference,
    ) -> Result<WorkflowView, ClientError> {
        let view: WorkflowView = self
            .json(
                "/api/workflows/definitions/load",
                serde_json::json!({"reference":reference}),
            )
            .await?;
        if view.reference != reference {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn save_workflow_definition(
        &self,
        request: SaveWorkflow,
    ) -> Result<WorkflowView, ClientError> {
        let view: WorkflowView = self
            .json(
                "/api/workflows/definitions/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        if view.reference.id != request.id
            || Some(view.reference.revision) != request.expected_revision.checked_add(1)
            || view.definition != request.definition
            || view.retired
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn retire_workflow_definition(
        &self,
        reference: Reference,
    ) -> Result<WorkflowView, ClientError> {
        let view: WorkflowView = self
            .json(
                "/api/workflows/definitions/retire",
                serde_json::json!({"reference":reference}),
            )
            .await?;
        if view.reference != reference || !view.retired {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests;

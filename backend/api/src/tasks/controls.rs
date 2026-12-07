#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
use kanto_contracts::tasks::controls::{SteerTask, SteeringReceipt, TaskResult};

/// Allocates no work and grants no authority. Clients retain the ID before
/// submitting an effectful operation; this also avoids per-renderer RNG paths.
#[post("/api/tasks/operation", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn task_operation_id() -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(ServerFnError::new("Task access denied."));
        }
        return Ok(format!("{:032x}", rand::random::<u128>()));
    }
    #[cfg(not(feature = "server"))]
    {
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[post("/api/tasks/steer", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn steer_task(input: SteerTask) -> Result<SteeringReceipt, ServerFnError> {
    #[cfg(feature = "server")]
    {
        return kanto_runtime::tasks::steering::submit(&caller, &input)
            .await
            .map_err(super::submit_error);
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = input;
        Err(ServerFnError::new("Backend unavailable."))
    }
}
#[post("/api/tasks/steering", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn task_steering(
    task_id: i64,
    after: i64,
) -> Result<Vec<SteeringReceipt>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let c = crate::agent_runtime::run_context().await?;
        let c = c.run_context();
        return kanto_runtime::tasks::steering::list(c.database, &principal, task_id, after)
            .await
            .map_err(super::error);
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (task_id, after);
        Err(ServerFnError::new("Backend unavailable."))
    }
}
#[post("/api/tasks/result", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn task_result(task_id: i64) -> Result<Option<TaskResult>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let c = crate::agent_runtime::run_context().await?;
        let c = c.run_context();
        return kanto_runtime::tasks::delivery::inspect(c.database, &principal, task_id)
            .await
            .map_err(super::error);
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = task_id;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

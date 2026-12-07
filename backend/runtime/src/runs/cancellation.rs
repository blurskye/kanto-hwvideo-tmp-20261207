//! Cancellation: request, descendant interruption and cooperative polling.
//! The transition values come from [`crate::runs::lifecycle`]; this module owns
//! the cancellation intent and the descendant interruption order. Shutdown of
//! the owning runtime is a separate cooperative interrupt: it never rewrites
//! durable cancellation state and settles ambiguous work through the normal
//! interruption path.
use crate::identity::caller::AuthenticatedCaller;
use crate::resources::RuntimeLifecycle;
use crate::runs::{children, lifecycle, service};
use crate::storage::db::{queries::runs as repo, Database, Transaction};
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use std::time::Duration;

const CANCELLATION_POLL: Duration = Duration::from_millis(75);

#[derive(Debug)]
pub struct RunCancelled;

impl std::fmt::Display for RunCancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Run cancelled.")
    }
}

impl std::error::Error for RunCancelled {}

/// The owning runtime stopped before the attempt finished. Physical effects may
/// already have happened, so execution and effect owners must settle it as
/// interrupted/unknown rather than completed, failed-with-certainty or replayed.
#[derive(Debug)]
pub struct RuntimeStopping;

impl std::fmt::Display for RuntimeStopping {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "The run stopped before finishing. A tool may have already made changes. The work was not retried.",
        )
    }
}

impl std::error::Error for RuntimeStopping {}

/// Returns whether this call moved the run into `cancelling`.
pub async fn request_cancellation(database: &Database, run_id: &str) -> anyhow::Result<bool> {
    Ok(request_cancellation_count(database, run_id, None).await? > 0)
}

pub(crate) async fn request_cancellation_count(
    database: &Database,
    run_id: &str,
    caller: Option<&AuthenticatedCaller>,
) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    if let Some(caller) = caller {
        anyhow::ensure!(caller.resources().store.database.same_instance(database));
        caller.verify_in_transaction(&mut tx).await?;
    }
    let changed = request_cancellation_in(&mut tx, run_id).await?;
    tx.commit().await?;
    Ok(changed)
}

/// Stop a run as the current caller, or refuse without writing stop intent.
pub async fn request_cancellation_by(
    caller: &crate::identity::caller::AuthenticatedCaller,
    run_id: &str,
) -> anyhow::Result<bool> {
    let database = &caller.resources().store.database;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        repo::observation::scoped_state_in(&mut tx, caller.principal().user_id(), run_id)
            .await?
            .is_some(),
        "Run is unavailable."
    );
    let changed = request_cancellation_in(&mut tx, run_id).await?;
    tx.commit().await?;
    Ok(changed > 0)
}

pub(crate) async fn request_cancellation_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
) -> anyhow::Result<u64> {
    let event = serde_json::to_string(&AgentEvent::CancellationRequested)?;
    repo::request_agent_run_cancellation_in(tx, run_id, &event).await
}

/// Interrupt every descendant: reconcile the child's received public reasoning
/// under its own owner claim, settle its open tools, then finish the child run.
///
/// A descendant with a live owner is left untouched: that owner materializes
/// and settles its own segment, so recovery never projects over live work. A
/// descendant whose materialization fails stays nonterminal for a later retry
/// instead of being settled ahead of its received text.
pub async fn interrupt_descendants(
    database: &Database,
    data_dir: &std::path::Path,
    run_id: &str,
    _chat_id: i64,
    message: &str,
) -> anyhow::Result<()> {
    for child_id in repo::descendant_agent_runs(database, run_id).await? {
        // Cheap fast path: a terminal child has nothing left to reconcile.
        let child = service::inspect(database, &child_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Child run disappeared during recovery."))?;
        if lifecycle::is_terminal(child.status) {
            continue;
        }
        // Reconcile only under the child's own owner claim. `None` means a live
        // owner (in this process or another) holds the child; it owns
        // materialization and terminal settlement, so this caller must not
        // assume the child is quiescent or project over it.
        let Some(_owner) = crate::runs::coordinator::try_acquire_run_owner(data_dir, &child_id)?
        else {
            continue;
        };
        children::settle_unowned_child(database, &child_id, message).await?;
    }
    Ok(())
}

pub async fn ensure_not_cancelled(
    database: &Database,
    run_id: &str,
    lifecycle: &RuntimeLifecycle,
) -> anyhow::Result<()> {
    anyhow::ensure!(!lifecycle.is_stopping(), RuntimeStopping);
    match lifecycle::status(database, run_id).await? {
        Some(RunLifecycleState::Queued | RunLifecycleState::Running) => Ok(()),
        Some(
            RunLifecycleState::Cancelling
            | RunLifecycleState::Cancelled
            | RunLifecycleState::Interrupted,
        ) => Err(RunCancelled.into()),
        _ => anyhow::bail!("Run is no longer executable."),
    }
}

/// True once the run is cancelled or interrupted, or the runtime is stopping.
/// A run that finished normally is not cancelled. A failed status read counts
/// as cancelled, so the caller does nothing when it is in doubt.
pub async fn was_cancelled(
    database: &Database,
    run_id: &str,
    lifecycle: &RuntimeLifecycle,
) -> bool {
    if lifecycle.is_stopping() {
        return true;
    }
    match lifecycle::status(database, run_id).await {
        Ok(Some(
            RunLifecycleState::Cancelling
            | RunLifecycleState::Cancelled
            | RunLifecycleState::Interrupted,
        ))
        | Err(_) => true,
        Ok(_) => false,
    }
}

pub async fn wait_for_cancellation(
    database: &Database,
    run_id: &str,
    lifecycle: &RuntimeLifecycle,
) -> anyhow::Result<()> {
    loop {
        ensure_not_cancelled(database, run_id, lifecycle).await?;
        tokio::select! {
            _ = tokio::time::sleep(CANCELLATION_POLL) => {}
            _ = lifecycle.wait_for_stop() => return Err(RuntimeStopping.into()),
        }
    }
}

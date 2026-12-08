//! Owns saved executable tasks, request validation, dispatch, limits and control operations.
//! `admit`, `inspect`, `list` and `cancel` manage tasks, while
//! `dispatch::Dispatcher::start` picks up accepted work.
//! It does not implement the agent loop; `runs` executes attempts, and title-only
//! sidebar notes are not executable tasks.
mod admission;
pub(crate) mod deadline;
pub mod delivery;
pub mod dispatch;
pub mod limits;
pub mod steering;
#[cfg(test)]
mod tests;

use crate::identity::{caller::AuthenticatedCaller, Principal};
use crate::storage::db::migrations::tasks as task_migrations;
use crate::storage::db::queries::runs::observation;
use crate::storage::db::queries::tasks as task_queries;
use crate::storage::db::Database;
pub(crate) use admission::{admit, hash_validated_intent, intent_hash_for_workflow};
pub use admission::{admit_scheduled, intent_hash, validate, InvalidInput};
use kanto_contracts::tasks::{TaskHandle, TaskPage, TaskView};

/// A task request rejected before it changed the task or steering queue.
#[derive(Debug)]
pub struct Refused(pub(crate) &'static str);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Refused {}

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    task_migrations::migrate(database).await
}

/// Task inspection is scoped by principal in SQL; the admin check is the domain
/// authorization decision and the scoped read fails closed without it.
pub async fn inspect(
    database: &Database,
    principal: &Principal,
    id: i64,
) -> anyhow::Result<TaskView> {
    anyhow::ensure!(principal.is_admin(), "Task is unavailable.");
    task_queries::find_task_view(database, principal.user_id(), id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Task is unavailable."))
}

pub async fn list(
    database: &Database,
    principal: &Principal,
    before: Option<i64>,
) -> anyhow::Result<TaskPage> {
    anyhow::ensure!(
        principal.is_admin() && before.is_none_or(|id| id > 0),
        "Tasks are unavailable."
    );
    task_queries::list_tasks(database, principal.user_id(), before).await
}

/// Look up accepted work by operation ID without asserting that a retry matches.
pub async fn lookup_submission(
    database: &Database,
    principal: &Principal,
    operation: &str,
) -> anyhow::Result<Option<TaskHandle>> {
    anyhow::ensure!(principal.is_admin(), "Task is unavailable.");
    anyhow::ensure!(
        kanto_contracts::operation_id::valid(operation),
        "Invalid task operation ID."
    );
    match task_queries::find_submission(database, principal.user_id(), operation).await? {
        Some((id, _)) => Ok(Some(inspect(database, principal, id).await?.handle)),
        None => Ok(None),
    }
}

/// Read before asynchronous preparation so lost acknowledgements do not depend
/// on today's defaults/catalog. This never re-dispatches the accepted operation.
/// Older receipts lack the full intent hash. The admitted settings cannot tell
/// an explicit choice from an inherited default, so those receipts are lookup only.
pub async fn reconcile_submission(
    database: &Database,
    principal: &Principal,
    operation: &str,
    hash: &str,
) -> anyhow::Result<Option<TaskHandle>> {
    match task_queries::find_submission(database, principal.user_id(), operation).await? {
        None => Ok(None),
        Some((id, original)) => {
            anyhow::ensure!(
                original == hash,
                Refused("Operation ID already belongs to different task intent.")
            );
            Ok(Some(inspect(database, principal, id).await?.handle))
        }
    }
}

#[derive(Debug)]
pub(crate) struct RunNotVisible;

impl std::fmt::Display for RunNotVisible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Run is unavailable.")
    }
}
impl std::error::Error for RunNotVisible {}

/// A run is controlled and inspected only by its execution principal, and only
/// while that principal still owns its chat, project, bot and task. Ordinary chat
/// history is shared, but a run another administrator started is not.
pub async fn authorize_run(
    database: &Database,
    principal: &Principal,
    run: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(run_in_scope(database, principal, run).await?, RunNotVisible);
    Ok(())
}

/// Missing and out-of-scope runs are indistinguishable; storage failures are not absence.
pub async fn run_in_scope(
    database: &Database,
    principal: &Principal,
    run: &str,
) -> anyhow::Result<bool> {
    if !principal.is_admin() {
        return Ok(false);
    }
    let mut tx = database.transaction().await?;
    let state = observation::scoped_state_in(&mut tx, principal.user_id(), run).await?;
    tx.commit().await?;
    Ok(state.is_some())
}

pub async fn authorize_chat(
    database: &Database,
    principal: &Principal,
    chat: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.transaction().await?;
    let is_task = authorize_chat_in(&mut tx, principal, chat).await?;
    tx.commit().await?;
    Ok(is_task)
}

pub(crate) async fn authorize_chat_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &Principal,
    chat: i64,
) -> anyhow::Result<bool> {
    let owners = task_queries::views::task_chat_owners_in(tx, chat).await?;
    if !owners
        .iter()
        .all(|owner| principal.is_admin() && principal.user_id() == owner)
    {
        return Err(crate::conversations::ChatUnavailable.into());
    }
    Ok(!owners.is_empty())
}

pub async fn cancel(
    caller: &crate::identity::caller::AuthenticatedCaller,
    task_id: i64,
) -> anyhow::Result<TaskView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    // A task stays stoppable by its owner even after its bot is deleted.
    let run = task_queries::views::owned_run_in(&mut tx, principal.user_id(), task_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Task is unavailable."))?;
    crate::runs::cancellation::request_cancellation_in(&mut tx, &run).await?;
    tx.commit().await?;
    inspect(database, principal, task_id).await
}

//! Terminal result outbox. Settlement joins the run/event transaction, before
//! observers can see completion. Results remain available for inspection.
use crate::identity::Principal;
use crate::storage::db::queries::tasks::delivery as delivery_queries;
use crate::storage::db::Database;
use kanto_contracts::tasks::controls::TaskResult;

pub async fn inspect(
    database: &Database,
    principal: &Principal,
    task: i64,
) -> anyhow::Result<Option<TaskResult>> {
    super::inspect(database, principal, task).await?;
    delivery_queries::find_result(database, task, principal.user_id()).await
}

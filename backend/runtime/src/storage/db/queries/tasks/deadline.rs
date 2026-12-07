//! Deadline lookup for a task's root run.
use crate::storage::db::Database;

/// `(task_id, deadline)` when this run belongs to an executable task.
pub async fn find_watch(database: &Database, run: &str) -> anyhow::Result<Option<(i64, i64)>> {
    let q = "select task_id,deadline from task_executions where run_id=$1";
    Ok({
        let p = database.pool();
        sqlx::query_as(q).bind(run).fetch_optional(p).await?
    })
}

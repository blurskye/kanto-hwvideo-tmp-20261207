//! Task budget reads, atomic reservations and limit-reason writes. These count
//! attempts/operations; the domain decides to stop the run when a reservation
//! loses.
use crate::storage::db::Database;

/// `(task_id, root_run_id)` for the task owning this run, if any.
pub async fn task_for_run(database: &Database, run: &str) -> anyhow::Result<Option<(i64, String)>> {
    let lookup="with recursive attempts(task_id,run_id,id) as (select task_id,run_id,run_id from task_executions union all select a.task_id,a.run_id,r.previous_run_id from attempts a join agent_runs r on r.id=a.id where r.previous_run_id is not null) select a.task_id,a.run_id from attempts a join agent_runs r on coalesce(r.root_run_id,r.id)=a.id where r.id=$1";
    Ok({
        let p = database.pool();
        sqlx::query_as(lookup).bind(run).fetch_optional(p).await?
    })
}

/// True while the task is past its deadline and any owned run still runs. A wait for
/// a person does not count. The reason is recorded once, but every scan keeps
/// reporting expiry, so a cancellation that failed is retried by the next scan.
pub async fn expire(database: &Database, task: i64) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let run: Option<String> =
        sqlx::query_scalar("select run_id from task_executions where task_id=$1")
            .bind(task)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let Some(run) = run else {
        return Ok(false);
    };
    let waiting = super::super::runs::questions::waiting_seconds_in(&mut tx, &run).await?;
    let expired: bool = sqlx::query_scalar("select exists(select 1 from task_executions t where t.task_id=$1 and t.deadline<=unixepoch()-$2 and exists(with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=t.run_id union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select 1 from agent_runs r where coalesce(r.root_run_id,r.id) in (select id from attempts) and r.lifecycle_status in ('queued','running','cancelling')))")
        .bind(task)
        .bind(waiting)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    if expired {
        sqlx::query("update task_executions set limit_reason='Elapsed-time limit reached' where task_id=$1 and limit_reason is null")
            .bind(task)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    tx.commit().await?;
    Ok(expired)
}

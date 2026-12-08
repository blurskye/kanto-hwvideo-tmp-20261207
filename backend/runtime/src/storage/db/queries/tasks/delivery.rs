//! Terminal result outbox: settlement inside the run/event transaction, scoped
//! read.
use crate::storage::db::Database;
use kanto_contracts::tasks::{controls::TaskResult, TaskHandle};

pub async fn settle(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    run: &str,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("insert into task_results(task_id,run_id,chat_id,status,through_message_id,committed_at) select t.task_id,r.id,r.chat_id,r.lifecycle_status,coalesce((select max(m.id) from messages m where m.chat_id=r.chat_id),0),$2 from task_executions t join agent_runs r on r.id=t.run_id where r.id=$1 and r.lifecycle_status in ('completed','failed','cancelled','interrupted') on conflict(task_id,run_id) do nothing")
        .bind(run).bind(now).execute(&mut **tx).await?;
    Ok(())
}

pub async fn find_result(
    database: &Database,
    task: i64,
    principal_id: &str,
) -> anyhow::Result<Option<TaskResult>> {
    let q="select d.run_id,d.chat_id,d.status,d.through_message_id,d.committed_at from task_results d join task_executions t on t.task_id=d.task_id and t.run_id=d.run_id join users u on u.id=t.principal_id where d.task_id=$1 and t.principal_id=$2 and u.enabled=true and u.role='admin'";
    let row: Option<(String, i64, String, i64, i64)> = {
        let p = database.pool();
        sqlx::query_as(q)
            .bind(task)
            .bind(principal_id)
            .fetch_optional(p)
            .await?
    };
    row.map(|row| decode_result(task, row)).transpose()
}

fn decode_result(
    task: i64,
    (run_id, chat_id, status, through_message_id, committed_at): (String, i64, String, i64, i64),
) -> anyhow::Result<TaskResult> {
    Ok(TaskResult {
        handle: TaskHandle {
            task_id: task,
            run_id,
            chat_id,
        },
        execution_status: super::views::status_value(&status)?,
        through_message_id,
        committed_at,
    })
}

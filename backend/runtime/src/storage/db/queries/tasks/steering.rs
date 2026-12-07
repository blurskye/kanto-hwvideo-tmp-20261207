//! Ordered steering for chats, tasks and workers, applied at the same run boundary.
use crate::storage::db::{Database, Transaction};

/// `(sequence, operation_id, message, received_at, applied_message_id)`.
pub type SteeringRow = (i64, String, String, i64, Option<i64>);

/// Tasks keep the queue they were installed with. Workers have no task row,
/// so their queue is keyed by run.
pub enum SteeringTarget {
    Task(i64),
    Run(String),
}

impl SteeringTarget {
    /// SQLite compares this text with the INTEGER task_id column and stores it
    /// as an integer, so one key type serves both queues.
    fn key(&self) -> String {
        match self {
            Self::Task(task) => task.to_string(),
            Self::Run(run) => run.clone(),
        }
    }
}

/// Root chats run under an admin; workers can also have a different enabled role.
pub async fn target_for_run(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<SteeringTarget>> {
    let row: Option<(Option<i64>,)> = sqlx::query_as(
        "select t.task_id from agent_runs r join users u on u.id=json_extract(r.request_json,'$.execution_principal') left join task_executions t on t.run_id=r.id where r.id=$1 and (u.role='admin' or r.parent_run_id is not null)",
    )
    .bind(run)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    Ok(row.map(|(task,)| match task {
        Some(task) => SteeringTarget::Task(task),
        None => SteeringTarget::Run(run.to_owned()),
    }))
}

/// Resolve the task's current attempt in the writer that queues steering.
pub async fn task_run(
    tx: &mut Transaction<'_>,
    task: i64,
    principal: &str,
) -> anyhow::Result<Option<(String, String)>> {
    Ok(sqlx::query_as("select r.id,r.request_json from task_executions t join agent_runs r on r.id=t.run_id join users u on u.id=t.principal_id where t.task_id=$1 and t.principal_id=$2 and u.enabled=true and u.role='admin'")
        .bind(task).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub async fn active_chat_run(
    tx: &mut Transaction<'_>,
    chat: i64,
    principal: &str,
) -> anyhow::Result<Option<(String, String)>> {
    Ok(sqlx::query_as("select r.id,r.request_json from agent_runs r where r.chat_id=$1 and json_extract(r.request_json,'$.execution_principal')=$2 and (r.parent_run_id is null or not exists(select 1 from agent_runs p where p.id=r.parent_run_id and p.chat_id=r.chat_id)) and r.lifecycle_status in ('queued','running') and r.phase not in ('settling','checks') order by r.created_at desc,r.rowid desc limit 1")
        .bind(chat).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub async fn chat_submission(
    tx: &mut Transaction<'_>,
    chat: i64,
    principal: &str,
    operation: &str,
) -> anyhow::Result<Option<(String, String)>> {
    Ok(sqlx::query_as("select s.message,s.attachments_json from worker_steering s join agent_runs r on r.id=s.run_id where r.chat_id=$1 and s.principal_id=$2 and s.operation_id=$3 union all select s.message,s.attachments_json from task_steering s join task_executions t on t.task_id=s.task_id join agent_runs r on r.id=t.run_id where r.chat_id=$1 and s.principal_id=$2 and s.operation_id=$3 limit 1")
        .bind(chat).bind(principal).bind(operation).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn applied_attachment(
    db: &Database,
    run: &str,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<kanto_contracts::attachments::Attachment>> {
    let row: Option<String> = sqlx::query_scalar("select a.value from worker_steering s,json_each(s.attachments_json) a where s.run_id=$1 and s.principal_id=$2 and json_extract(a.value,'$.file.id')=$3 and s.applied_message_id is not null union all select a.value from task_executions t join task_steering s on s.task_id=t.task_id,json_each(s.attachments_json) a where t.run_id=$1 and s.principal_id=$2 and json_extract(a.value,'$.file.id')=$3 and s.applied_message_id is not null limit 1")
        .bind(run).bind(principal).bind(id).fetch_optional(db.pool()).await?;
    Ok(row.as_deref().map(serde_json::from_str).transpose()?)
}

/// `task_id` for this root run, if this run belongs to an executable task.
pub async fn task_id_for_run(database: &Database, run: &str) -> anyhow::Result<Option<i64>> {
    Ok(
        sqlx::query_scalar("select task_id from task_executions where run_id=$1")
            .bind(run)
            .fetch_optional(database.pool())
            .await?,
    )
}

pub async fn list_steering(
    database: &Database,
    task: i64,
    after: i64,
    principal: &str,
) -> anyhow::Result<Vec<SteeringRow>> {
    Ok(sqlx::query_as("select s.sequence,s.operation_id,s.message,s.received_at,s.applied_message_id from task_steering s join task_executions t on t.task_id=s.task_id join users u on u.id=t.principal_id where s.task_id=$1 and s.sequence>$2 and t.principal_id=$3 and u.enabled=true and u.role='admin' order by s.sequence limit 64")
        .bind(task).bind(after).bind(principal).fetch_all(database.pool()).await?)
}

/// Lock the run row so submit/apply serialize with cancellation and terminal settlement.
pub async fn lock_run(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<()> {
    sqlx::query("update agent_runs set updated_at=updated_at where id=$1")
        .bind(run)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Tasks still need an enabled admin. A worker runs under the principal that
/// admitted its root, so that account must be enabled but need not be admin.
pub async fn find_state(
    tx: &mut Transaction<'_>,
    run: &str,
    principal: &str,
) -> anyhow::Result<Option<(String, String)>> {
    Ok(sqlx::query_as("select r.lifecycle_status,r.phase from agent_runs r join users u on u.id=json_extract(r.request_json,'$.execution_principal') where r.id=$1 and u.id=$2 and u.enabled=true and (u.role='admin' or r.parent_run_id is not null)")
        .bind(run).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub async fn find_by_operation(
    tx: &mut Transaction<'_>,
    target: &SteeringTarget,
    operation: &str,
) -> anyhow::Result<Option<SteeringRow>> {
    let query = match target {
        SteeringTarget::Task(_) => "select sequence,operation_id,message,received_at,applied_message_id from task_steering where task_id=$1 and operation_id=$2",
        SteeringTarget::Run(_) => "select sequence,operation_id,message,received_at,applied_message_id from worker_steering where run_id=$1 and operation_id=$2",
    };
    Ok(sqlx::query_as(query)
        .bind(target.key())
        .bind(operation)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?)
}

// Tasks may continue under a different run; chat steering stays with its run.
macro_rules! task_pending {
    () => {
        "where task_id=$1 and applied_message_id is null
           and (substr(operation_id,1,5)<>'chat:' or substr(operation_id,1,length($2))=$2)"
    };
}

pub async fn pending_count(
    tx: &mut Transaction<'_>,
    target: &SteeringTarget,
    run: &str,
) -> anyhow::Result<i64> {
    let query = match target {
        SteeringTarget::Task(_) => sqlx::query_scalar(concat!(
            "select count(*) from task_steering ",
            task_pending!()
        ))
        .bind(target.key())
        .bind(format!("chat:{run}:")),
        SteeringTarget::Run(_) => sqlx::query_scalar(
            "select count(*) from worker_steering where run_id=$1 and applied_message_id is null",
        )
        .bind(target.key()),
    };
    Ok(query.fetch_one(&mut **tx.transaction_mut()).await?)
}

pub async fn next_sequence(
    tx: &mut Transaction<'_>,
    target: &SteeringTarget,
) -> anyhow::Result<i64> {
    let query = match target {
        SteeringTarget::Task(_) => {
            "select coalesce(max(sequence),0)+1 from task_steering where task_id=$1"
        }
        SteeringTarget::Run(_) => {
            "select coalesce(max(sequence),0)+1 from worker_steering where run_id=$1"
        }
    };
    Ok(sqlx::query_scalar(query)
        .bind(target.key())
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

pub async fn insert(
    tx: &mut Transaction<'_>,
    target: &SteeringTarget,
    sequence: i64,
    operation: &str,
    message: &str,
    principal: &str,
    now: i64,
    attachments_json: Option<&str>,
) -> anyhow::Result<()> {
    let query = match target {
        SteeringTarget::Task(_) => "insert into task_steering(task_id,sequence,operation_id,message,principal_id,received_at,attachments_json) values($1,$2,$3,$4,$5,$6,$7)",
        SteeringTarget::Run(_) => "insert into worker_steering(run_id,sequence,operation_id,message,principal_id,received_at,attachments_json) values($1,$2,$3,$4,$5,$6,$7)",
    };
    sqlx::query(query)
        .bind(target.key())
        .bind(sequence)
        .bind(operation)
        .bind(message)
        .bind(principal)
        .bind(now)
        .bind(attachments_json)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Lock the run only while it is still running; sealing after a terminal write
/// must not apply late steering.
pub async fn lock_running(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<u64> {
    Ok(sqlx::query(
        "update agent_runs set updated_at=updated_at where id=$1 and lifecycle_status='running'",
    )
    .bind(run)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected())
}

/// The chat that receives steering. Same authority rule as `find_state`.
pub async fn run_chat(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar("select r.chat_id from agent_runs r join users u on u.id=json_extract(r.request_json,'$.execution_principal') where r.id=$1 and u.enabled=true and (u.role='admin' or r.parent_run_id is not null)")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub async fn pending_rows(
    tx: &mut Transaction<'_>,
    target: &SteeringTarget,
    run: &str,
) -> anyhow::Result<Vec<(i64, String, Option<String>)>> {
    let query = match target {
        SteeringTarget::Task(_) => sqlx::query_as(concat!(
            "select sequence,message,attachments_json from task_steering ",
            task_pending!(),
            " order by sequence limit 64"
        ))
        .bind(target.key())
        .bind(format!("chat:{run}:")),
        SteeringTarget::Run(_) => sqlx::query_as("select sequence,message,attachments_json from worker_steering where run_id=$1 and applied_message_id is null order by sequence limit 64")
            .bind(target.key()),
    };
    Ok(query.fetch_all(&mut **tx.transaction_mut()).await?)
}

pub async fn mark_applied(
    tx: &mut Transaction<'_>,
    target: &SteeringTarget,
    sequence: i64,
    message: i64,
) -> anyhow::Result<()> {
    let query = match target {
        SteeringTarget::Task(_) => {
            "update task_steering set applied_message_id=$3 where task_id=$1 and sequence=$2"
        }
        SteeringTarget::Run(_) => {
            "update worker_steering set applied_message_id=$3 where run_id=$1 and sequence=$2"
        }
    };
    sqlx::query(query)
        .bind(target.key())
        .bind(sequence)
        .bind(message)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

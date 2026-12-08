//! Queued-run rebinding and execution lookup.
use crate::storage::db::Database;
use crate::storage::db::{with_transaction, Transaction};

pub async fn load_agent_run(
    database: &Database,
    id: &str,
) -> anyhow::Result<Option<(String, String)>> {
    let q = "select lifecycle_status,request_json from agent_runs where id=$1";
    Ok({
        let p = database.pool();
        sqlx::query_as(q).bind(id).fetch_optional(p).await?
    })
}

pub async fn agent_run_execution(
    database: &Database,
    id: &str,
) -> anyhow::Result<Option<(String, String, Option<String>, String, i64)>> {
    let q = "select lifecycle_status,request_json,parent_run_id,root_run_id,depth from agent_runs where id=$1";
    Ok({
        let p = database.pool();
        sqlx::query_as(q).bind(id).fetch_optional(p).await?
    })
}

pub(crate) async fn running_request_in(
    tx: &mut Transaction<'_>,
    run: &str,
    chat: i64,
) -> anyhow::Result<crate::runs::context::AdmittedRunRequest> {
    let raw: Option<String> = sqlx::query_scalar(
        "select request_json from agent_runs where id=$1 and chat_id=$2 \
         and lifecycle_status='running' and cancel_requested_at is null",
    )
    .bind(run)
    .bind(chat)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    let raw = raw.ok_or_else(|| anyhow::anyhow!("The run has stopped or is unavailable."))?;
    crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&raw)
}

/// Bind a chosen project to a still-queued run exactly once, with authorization
/// predicates evaluated in the same statement. Callers execute this inside the
/// project-selection transaction.
const REBIND_QUEUED_RUN_SQL: &str = "update agent_runs set request_json=$1 where id=$2 and chat_id=$3 and request_json=$4 and lifecycle_status in ('queued','running') and exists(select 1 from users where id=$5 and enabled=true and role='admin') and exists(select 1 from project_directories d join workspaces w on w.id=d.directory_id left join project_owners o on o.project_id=d.project_id where d.principal_id=$5 and w.principal_id=$5 and d.project_id=$6 and d.directory_id=$7 and (o.principal_id is null or o.principal_id=$5))";

/// Rebind a queued/running run's frozen request to a newly authorized project
/// directory. Authority is rechecked in SQL, so a revoked principal cannot win a
/// race. Returns the number of affected rows; the caller owns the transaction.
#[allow(clippy::too_many_arguments)]
pub async fn rebind_queued_run(
    tx: &mut Transaction<'_>,
    request_json: &str,
    run_id: &str,
    chat_id: i64,
    original_json: &str,
    principal_id: &str,
    project_id: i64,
    directory_id: &str,
) -> anyhow::Result<u64> {
    with_transaction!(tx, |conn| Ok(sqlx::query(REBIND_QUEUED_RUN_SQL)
        .bind(request_json)
        .bind(run_id)
        .bind(chat_id)
        .bind(original_json)
        .bind(principal_id)
        .bind(project_id)
        .bind(directory_id)
        .execute(&mut **conn)
        .await?
        .rows_affected()))
}

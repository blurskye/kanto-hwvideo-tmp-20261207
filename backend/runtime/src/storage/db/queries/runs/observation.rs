//! Authenticated run observation in one read snapshot. Never starts execution.
use crate::storage::db::Transaction;

/// Run rows the principal bound as `$1` may observe now: `r` is the run and `c`
/// its chat. Single-run observation and workflow run listing share these two
/// fragments, so their ownership rules cannot drift apart.
pub(crate) const VISIBLE_RUN_FROM: &str = "agent_runs r join chats c on c.id=r.chat_id join users u on u.id=$1 and u.enabled=true and u.role='admin'";
pub(crate) const VISIBLE_RUN_WHERE: &str = "case when json_valid(r.request_json) then json_extract(r.request_json,'$.execution_principal')=$1 and not exists(select 1 from project_owners o where o.project_id=c.project_id and o.principal_id<>$1) and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$1)) and (json_extract(r.request_json,'$.bot_id') is null or exists(select 1 from bots b where b.id=json_extract(r.request_json,'$.bot_id') and b.principal_id=$1)) and (json_extract(r.request_json,'$.workspace_id') is null or exists(select 1 from workspaces w where w.id=json_extract(r.request_json,'$.workspace_id') and w.principal_id=$1)) and not exists(select 1 from task_executions t where t.run_id=coalesce(r.root_run_id,r.id) and t.principal_id<>$1) else false end";

/// Current principal/chat/task/Bot/workspace ownership. An accepted execution
/// snapshot is provenance, not permission to ignore today's resource owners.
pub(crate) async fn scoped_state_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    run: &str,
) -> anyhow::Result<Option<String>> {
    scoped_state(tx, principal, run, false).await
}

pub(crate) async fn scoped_workflow_state_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    run: &str,
) -> anyhow::Result<Option<String>> {
    scoped_state(tx, principal, run, true).await
}

async fn scoped_state(
    tx: &mut Transaction<'_>,
    principal: &str,
    run: &str,
    workflow_only: bool,
) -> anyhow::Result<Option<String>> {
    let mut sql = sqlx::QueryBuilder::new("select r.lifecycle_status from ");
    sql.push(VISIBLE_RUN_FROM)
        .push(" where r.id=$2 and ")
        .push(VISIBLE_RUN_WHERE);
    if workflow_only {
        sql.push(" and json_type(r.request_json,'$.workflow')='object'");
    }
    sql.build_query_scalar()
        .bind(principal)
        .bind(run)
        .fetch_optional(&mut **tx.transaction_mut())
        .await
        .map_err(|_| anyhow::anyhow!("Run observation is unavailable."))
}

/// Exact run/transcript/event high-water marks from the authorized read snapshot.
pub(crate) async fn snapshot_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<(i64, i64, i64, i64, String)>> {
    sqlx::query_as("select r.chat_id,coalesce((select max(e.sequence) from agent_run_events e where e.run_id=r.id),0),coalesce((select max(m.id) from messages m where m.chat_id=r.chat_id),0),coalesce((select max(e.sequence) from agent_run_events e where e.run_id=r.id and json_extract(e.event_json,'$.type')='assistant_message_completed'),0),coalesce(json_extract(r.request_json,'$.mode'),'build') from agent_runs r where r.id=$1")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await
        .map_err(|_| anyhow::anyhow!("Run snapshot observation is unavailable."))
}

/// One event per downstream pull: never allocate all remaining history for a
/// slow reader. Status and this row are observed in the SAME snapshot, so an
/// empty terminal snapshot cannot race a separately committed final event.
pub(crate) async fn next_event_in(
    tx: &mut Transaction<'_>,
    run: &str,
    after: i64,
) -> anyhow::Result<Option<(i64, String)>> {
    sqlx::query_as("select sequence,event_json from agent_run_events where run_id=$1 and sequence>$2 order by sequence limit 1")
        .bind(run).bind(after).fetch_optional(&mut **tx.transaction_mut()).await
        .map_err(|_| anyhow::anyhow!("Run event observation is unavailable."))
}

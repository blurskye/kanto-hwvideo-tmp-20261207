//! Definition/version persistence. No workflow scheduling or effect dispatch.
use super::runs::observation::{VISIBLE_RUN_FROM, VISIBLE_RUN_WHERE};
use crate::storage::db::Transaction;
use kanto_contracts::{
    runs::RunLifecycleState,
    workflows::{Definition, Reference, WorkflowRunCursor, WorkflowRunSummary, WorkflowView},
};

pub(crate) async fn authorize(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<()> {
    super::credentials::named::authorize(tx, principal, None, true).await
}
fn decode(
    id: String,
    revision: i64,
    payload: String,
    retired: bool,
) -> anyhow::Result<WorkflowView> {
    anyhow::ensure!(
        payload.len() <= crate::workflows::MAX_DEFINITION_BYTES && revision > 0,
        "Stored workflow exceeds codec bounds."
    );
    let definition: Definition = serde_json::from_str(&payload)?;
    crate::workflows::validate_fields(&definition)?;
    Ok(WorkflowView {
        reference: Reference { id, revision },
        definition,
        retired,
    })
}
pub(crate) async fn current(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<WorkflowView>> {
    let row: Option<(i64,String,bool)> = sqlx::query_as("select revision,definition_json,retired from workflow_definitions where principal_id=$1 and id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|(revision, payload, retired)| decode(id.into(), revision, payload, retired))
        .transpose()
}
pub(crate) async fn load(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &Reference,
) -> anyhow::Result<Option<WorkflowView>> {
    let row: Option<(String,bool)> = sqlx::query_as("select v.definition_json,d.retired from workflow_definition_versions v join workflow_definitions d on d.id=v.workflow_id and d.principal_id=v.principal_id where d.principal_id=$1 and v.workflow_id=$2 and v.revision=$3")
        .bind(principal).bind(&reference.id).bind(reference.revision).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|(payload, retired)| decode(reference.id.clone(), reference.revision, payload, retired))
        .transpose()
}
pub(crate) async fn list(
    tx: &mut Transaction<'_>,
    principal: &str,
    after: Option<&str>,
    limit: usize,
) -> anyhow::Result<Vec<WorkflowView>> {
    let rows: Vec<(String,i64,String,bool)> = sqlx::query_as("select id,revision,definition_json,retired from workflow_definitions where principal_id=$1 and ($2 is null or id>$2) order by id limit $3")
        .bind(principal).bind(after).bind(i64::try_from(limit)?).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter()
        .map(|(id, revision, payload, retired)| decode(id, revision, payload, retired))
        .collect()
}
/// Newest-first captured runs visible to `principal`. Ownership comes only from
/// the shared run-visibility fragments. The keyset is `(created_at, run_id)`, and
/// `limit` includes the caller's sentinel row. Scripts, args and results stay in
/// SQLite; only the summary columns leave the database.
pub(crate) async fn list_runs(
    tx: &mut Transaction<'_>,
    principal: &str,
    before: Option<&WorkflowRunCursor>,
    limit: usize,
) -> anyhow::Result<Vec<WorkflowRunSummary>> {
    let mut sql = sqlx::QueryBuilder::new("with captured as (select r.id as run_id,r.chat_id,cast(strftime('%s',r.created_at) as integer) as created_at,json_extract(r.request_json,'$.workflow.reference.id') as reference_id,json_extract(r.request_json,'$.workflow.reference.revision') as revision,json_extract(r.request_json,'$.workflow.definition.title') as title,r.lifecycle_status,r.workflow_paused from ");
    sql.push(VISIBLE_RUN_FROM)
        .push(" where json_extract(r.request_json,'$.workflow') is not null and ")
        .push(VISIBLE_RUN_WHERE)
        .push(") select run_id,chat_id,created_at,reference_id,revision,title,lifecycle_status,workflow_paused from captured where ($2 is null or created_at<$2 or (created_at=$2 and run_id<$3)) order by created_at desc,run_id desc limit $4");
    let rows: Vec<(String, i64, i64, String, i64, String, String, i64)> = sql
        .build_query_as()
        .bind(principal)
        .bind(before.map(|cursor| cursor.created_at))
        .bind(before.map(|cursor| cursor.run_id.as_str()))
        .bind(i64::try_from(limit)?)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    rows.into_iter().map(decode_run).collect()
}

#[cfg(test)]
#[path = "workflows/run_list_tests.rs"]
mod run_list_tests;
fn decode_run(
    row: (String, i64, i64, String, i64, String, String, i64),
) -> anyhow::Result<WorkflowRunSummary> {
    let (run_id, chat_id, created_at, id, revision, title, status, paused) = row;
    anyhow::ensure!(
        revision > 0 && title.len() <= 256,
        "Stored workflow run exceeds codec bounds."
    );
    let status: RunLifecycleState = status
        .parse()
        .map_err(|_| anyhow::anyhow!("Stored workflow run has an unknown lifecycle state."))?;
    Ok(WorkflowRunSummary {
        run_id,
        chat_id,
        reference: Reference { id, revision },
        title,
        paused: paused != 0 && status.is_active(),
        status,
        created_at,
    })
}
/// Conditional current-version write and append share the domain's transaction.
pub(crate) async fn publish(
    tx: &mut Transaction<'_>,
    principal: &str,
    expected: i64,
    view: &WorkflowView,
) -> anyhow::Result<bool> {
    let payload = serde_json::to_string(&view.definition)?;
    let now = crate::storage::unix_timestamp()? as i64;
    let changed = if expected == 0 {
        sqlx::query("insert into workflow_definitions(id,principal_id,revision,definition_json,retired,updated_at) values($1,$2,$3,$4,false,$5) on conflict(principal_id,id) do nothing")
            .bind(&view.reference.id).bind(principal).bind(view.reference.revision).bind(&payload).bind(now)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected()
    } else {
        sqlx::query("update workflow_definitions set revision=$1,definition_json=$2,updated_at=$3 where principal_id=$4 and id=$5 and revision=$6 and retired=false")
            .bind(view.reference.revision).bind(&payload).bind(now).bind(principal).bind(&view.reference.id).bind(expected)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected()
    };
    if changed != 1 {
        return Ok(false);
    }
    sqlx::query("insert into workflow_definition_versions(workflow_id,revision,definition_json,created_at,principal_id) values($1,$2,$3,$4,$5)")
        .bind(&view.reference.id).bind(view.reference.revision).bind(payload).bind(now).bind(principal).execute(&mut **tx.transaction_mut()).await?;
    Ok(true)
}
pub(crate) async fn retire(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &Reference,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("update workflow_definitions set retired=true where principal_id=$1 and id=$2 and revision=$3")
        .bind(principal).bind(&reference.id).bind(reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}

#[cfg(test)]
pub(crate) async fn fixture_principal(
    database: &crate::storage::db::Database,
    id: &str,
) -> crate::identity::Principal {
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values($1,$1,'admin',true,1,1)")
        .bind(id).execute(database.pool()).await.unwrap();
    crate::identity::Principal::verified(id.into(), "admin".into())
}

/// Canonical run result; no independent workflow execution store.
pub(crate) async fn run_result(
    database: &crate::storage::db::Database,
    run: &str,
) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("select content from worker_results where run_id=$1")
            .bind(run)
            .fetch_optional(database.pool())
            .await?,
    )
}

pub(crate) async fn run_error(
    database: &crate::storage::db::Database,
    run: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "select substr(error,1,4096) from agent_runs where id=$1",
    )
    .bind(run)
    .fetch_optional(database.pool())
    .await?
    .flatten())
}

/// Pausing needs an active run. Resume always clears the flag, even after the
/// run has finished.
pub(crate) async fn set_run_paused_in(
    tx: &mut Transaction<'_>,
    run: &str,
    paused: bool,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("update agent_runs set workflow_paused=$2 where id=$1 and (lifecycle_status in ('queued','running','cancelling') or $2=0)")
        .bind(run).bind(i64::from(paused)).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}

pub(crate) async fn run_paused(
    database: &crate::storage::db::Database,
    run: &str,
) -> anyhow::Result<bool> {
    let paused: Option<i64> =
        sqlx::query_scalar("select workflow_paused from agent_runs where id=$1")
            .bind(run)
            .fetch_optional(database.pool())
            .await?;
    Ok(paused.is_some_and(|value| value != 0))
}

/// Read inside the child admission writer, so a pause that commits first is seen
/// there, and a later pause waits for that admission to commit.
pub(crate) async fn run_paused_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<bool> {
    let paused: Option<i64> =
        sqlx::query_scalar("select workflow_paused from agent_runs where id=$1")
            .bind(run)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    Ok(paused.is_some_and(|value| value != 0))
}

pub(crate) async fn worker_answer(
    database: &crate::storage::db::Database,
    run: &str,
) -> anyhow::Result<Option<String>> {
    let answer: Option<String> = sqlx::query_scalar("select content from messages where chat_id=(select chat_id from agent_runs where id=$1 and lifecycle_status='completed') and role='assistant' order by id desc limit 1")
        .bind(run).fetch_optional(database.pool()).await?;
    anyhow::ensure!(
        answer.as_ref().is_none_or(|a| a.len() <= 128 * 1024),
        "Worker answer exceeds 128 KiB."
    );
    Ok(answer)
}

/// Result, public transcript and completion receipt commit together. Recovery
/// may interrupt the run but cannot replay the script or lose its final value.
pub(crate) async fn finish_script(
    database: &crate::storage::db::Database,
    run: &str,
    chat: i64,
    output: &str,
) -> anyhow::Result<()> {
    use crate::conversations::StoredMessage;
    use kanto_contracts::runs::AgentEvent;
    let mut tx = database.write_transaction().await?;
    sqlx::query(
        "insert into worker_results(run_id,content) values($1,$2) on conflict(run_id) do nothing",
    )
    .bind(run)
    .bind(output)
    .execute(&mut **tx.transaction_mut())
    .await?;
    super::runs::events::append_in(
        &mut tx,
        run,
        AgentEvent::AssistantDelta {
            text: output.into(),
        },
    )
    .await?;
    super::conversations::save_message_in(
        &mut tx,
        &StoredMessage {
            steered: false,
            bot_id: None,
            id: 0,
            chat_id: chat,
            role: "assistant".into(),
            content: output.into(),
            attachments: Vec::new(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            provider_payload_json: None,
            tool_presentation_json: None,
        },
    )
    .await?;
    super::runs::events::append_in(&mut tx, run, AgentEvent::AssistantMessageCompleted).await?;
    tx.commit().await
}

/// A script cannot retry an ambiguous child operation just because the child
/// reached a terminal lifecycle value. Cancellation alone does not imply an
/// unknown effect; unfinished tools are recorded as unknown on cancellation.
pub(crate) async fn worker_has_unknown_effects(
    database: &crate::storage::db::Database,
    run: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("with recursive subtree(id) as (select id from agent_runs where id=$1 union select r.id from agent_runs r join subtree s on r.parent_run_id=s.id or r.previous_run_id=s.id) select exists(select 1 from agent_runs r join subtree s on s.id=r.id where r.lifecycle_status='interrupted') or exists(select 1 from agent_run_events e join subtree s on s.id=e.run_id where json_extract(e.event_json,'$.type')='tool_result' and json_extract(e.event_json,'$.outcome')='unknown') or exists(select 1 from background_jobs j join subtree s on s.id=j.started_by_run_id where j.status='interrupted')")
        .bind(run).fetch_one(database.pool()).await?)
}

/// A task caller was previously provenance only. Workflow reports additionally
/// enter that conversation, so its current owner/resource scope must match.
pub(crate) async fn require_report_recipient_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<()> {
    let allowed: bool = sqlx::query_scalar("select exists(select 1 from chats c join users u on u.id=$1 and u.enabled=1 and u.role='admin' where c.id=$2 and not exists(select 1 from project_owners o where o.project_id=c.project_id and o.principal_id<>$1) and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$1)) and not exists(select 1 from agent_runs r where r.chat_id=c.id and r.rowid=(select max(latest.rowid) from agent_runs latest where latest.chat_id=c.id) and json_extract(r.request_json,'$.execution_principal') is not $1))")
        .bind(principal).bind(chat).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        allowed,
        "Workflow report caller is unavailable to this principal."
    );
    Ok(())
}

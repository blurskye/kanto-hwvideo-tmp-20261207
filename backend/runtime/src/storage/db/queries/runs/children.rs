//! Transactional child-run admission writes. The run domain decides whether the
//! root/parent state and worker budget allow admission; these functions perform
//! the locks, scoped reads and inserts inside the caller's transaction.
//!
//! The root lock runs before the parent lock, as subtree cancellation does. In
//! SQLite that first write acquires the writer reservation before any read
//! snapshot, serializing child admission with subtree cancellation.

use crate::storage::db::{with_transaction, Database, Transaction};

/// Read a child's close-out state without requiring an executable snapshot.
pub(crate) async fn recovery_snapshot(
    database: &Database,
    child: &str,
) -> anyhow::Result<Option<(String, i64, String)>> {
    Ok(sqlx::query_as(
        "select lifecycle_status,chat_id,request_json from agent_runs where id=$1 and parent_run_id is not null",
    )
    .bind(child)
    .fetch_optional(database.pool())
    .await?)
}

/// A completed root is still alive for its background workers, which keep
/// delegating under their own running parent; a stopped root is not.
pub async fn lock_root(tx: &mut Transaction<'_>, root: &str) -> anyhow::Result<u64> {
    with_transaction!(tx, |conn| {
        Ok(sqlx::query(
        "update agent_runs set attempt=attempt where id=$1 and lifecycle_status in ('running','completed')"
    )
    .bind(root)
    .execute(&mut **conn)
    .await?
    .rows_affected(),)
    })
}

pub async fn lock_parent(
    tx: &mut Transaction<'_>,
    parent: &str,
    parent_json: &str,
    parent_depth: i64,
    principal: &str,
) -> anyhow::Result<u64> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query("update agent_runs set attempt=attempt where id=$1 and request_json=$2 and depth=$3 and lifecycle_status='running' and exists(select 1 from users where id=$4 and enabled=true and role='admin')")
            .bind(parent)
            .bind(parent_json)
            .bind(parent_depth)
            .bind(principal)
            .execute(&mut **conn)
            .await?
            .rows_affected(),
    )
    })
}

pub async fn worker_limit(tx: &mut Transaction<'_>, root: &str) -> anyhow::Result<Option<i64>> {
    Ok(super::super::tasks::accepted_work_limits_in(tx, root)
        .await?
        .worker_limit)
}

pub async fn active_worker_count(tx: &mut Transaction<'_>, root: &str) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query_scalar("with recursive roots(id) as (select $1 union select r.previous_run_id from agent_runs r join roots a on r.id=a.id where r.previous_run_id is not null and r.parent_run_id is null union select r.id from agent_runs r join roots a on r.previous_run_id=a.id where r.parent_run_id is null) select count(*) from agent_runs where root_run_id in (select id from roots) and parent_run_id is not null and json_extract(request_json,'$.workflow') is null and lifecycle_status in ('queued','running','cancelling')")
            .bind(root)
            .fetch_one(&mut **conn)
            .await?,
    )
    })
}

pub async fn project_for_directory(
    tx: &mut Transaction<'_>,
    directory: &str,
    principal: &str,
) -> anyhow::Result<Option<i64>> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query_scalar("select d.project_id from project_directories d join workspaces w on w.id=d.directory_id where d.directory_id=$1 and d.principal_id=$2 and w.principal_id=$2")
            .bind(directory)
            .bind(principal)
            .fetch_optional(&mut **conn)
            .await?,
    )
    })
}

/// Whether the directory is this principal's private scratch folder, which a
/// worker may share with its parent without a project record.
pub async fn is_scratch_directory(
    tx: &mut Transaction<'_>,
    directory: &str,
    principal: &str,
) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| {
        Ok(sqlx::query_scalar("select exists(select 1 from scratch_folders s join workspaces w on w.id=s.workspace_id where s.workspace_id=$1 and w.principal_id=$2)")
            .bind(directory)
            .bind(principal)
            .fetch_one(&mut **conn)
            .await?)
    })
}

pub async fn insert_chat(
    tx: &mut Transaction<'_>,
    title: &str,
    project: Option<i64>,
) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "insert into chats(title,project_id) values($1,$2) returning id"
    )
    .bind(title)
    .bind(project)
    .fetch_one(&mut **conn)
    .await?,))
}

pub async fn insert_message(
    tx: &mut Transaction<'_>,
    chat: i64,
    prompt: &str,
) -> anyhow::Result<i64> {
    super::super::conversations::save_message_in(
        tx,
        &crate::conversations::StoredMessage {
            steered: false,
            bot_id: None,
            id: 0,
            chat_id: chat,
            role: "user".into(),
            content: prompt.into(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            provider_payload_json: None,
            tool_presentation_json: None,
            attachments: Vec::new(),
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_child_run(
    tx: &mut Transaction<'_>,
    id: &str,
    chat: i64,
    request_json: &str,
    parent: &str,
    root: &str,
    depth: i64,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,parent_run_id,root_run_id,depth,reasoning_protocol) values($1,$2,$3,'queued','queued','queued',$4,$5,$6,1)")
            .bind(id)
            .bind(chat)
            .bind(request_json)
            .bind(parent)
            .bind(root)
            .bind(depth)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn worktree_in_use(
    database: &crate::storage::db::Database,
    owner: &str,
    path: &str,
) -> anyhow::Result<bool> {
    // A detached background job outlives its worker's turn, so a checkout that a
    // running job uses is kept too.
    Ok(sqlx::query_scalar("select exists(select 1 from agent_runs where id<>$1 and json_extract(request_json,'$.worktree.path')=$2 and lifecycle_status in ('queued','running','cancelling')) or exists(select 1 from background_jobs j join agent_runs r on r.id=j.started_by_run_id where j.status='running' and json_extract(r.request_json,'$.worktree.path')=$2)")
        .bind(owner).bind(path).fetch_one(database.pool()).await?)
}

/// The final answer, including any worktree note. Reports publish this text,
/// because the last assistant message lacks that note.
pub async fn save_result(
    database: &crate::storage::db::Database,
    run: &str,
    result: &str,
) -> anyhow::Result<()> {
    sqlx::query("insert into worker_results(run_id,content) values($1,$2) on conflict(run_id) do update set content=excluded.content")
        .bind(run)
        .bind(result)
        .execute(database.pool())
        .await?;
    Ok(())
}

pub async fn continuable_chat(
    tx: &mut Transaction<'_>,
    previous: &str,
    principal: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar("select r.chat_id from agent_runs r where r.id=$1 and json_extract(r.request_json,'$.execution_principal')=$2 and r.parent_run_id is not null and r.lifecycle_status in ('completed','failed','cancelled','interrupted') and not exists(select 1 from agent_runs s where s.previous_run_id=r.id or (s.chat_id=r.chat_id and s.lifecycle_status in ('queued','running','cancelling')))")
        .bind(previous).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub async fn link_attempt(
    tx: &mut Transaction<'_>,
    run: &str,
    previous: &str,
) -> anyhow::Result<()> {
    sqlx::query("update agent_runs set previous_run_id=$2 where id=$1")
        .bind(run)
        .bind(previous)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// The nearest scripted boundary, including this run. Reporting and settlement
/// stay within this actual ancestry, not a caller-supplied root label.
pub(crate) async fn workflow_ancestor(
    database: &crate::storage::db::Database,
    run: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("with recursive ancestors(id,parent_run_id,request_json) as (select id,parent_run_id,request_json from agent_runs where id=$1 union all select r.id,r.parent_run_id,r.request_json from agent_runs r join ancestors a on r.id=a.parent_run_id) select id from ancestors where json_extract(request_json,'$.workflow') is not null limit 1")
        .bind(run).fetch_optional(database.pool()).await?)
}

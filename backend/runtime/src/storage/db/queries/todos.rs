//! A chat's todo list: one row per chat holding the whole list the agent last sent.

use crate::storage::db::{with_transaction, Database, Transaction};
use crate::storage::unix_timestamp;
use kanto_contracts::todos::Todo;

#[cfg(test)]
mod tests;

pub async fn migrate_chat_todos(database: &Database) -> anyhow::Result<()> {
    let query = "create table if not exists chat_todos(chat_id integer primary key references chats(id) on delete cascade,todos_json text not null,updated_at text not null)";
    sqlx::query(query).execute(database.pool()).await?;
    Ok(())
}

pub async fn load_todos(database: &Database, chat_id: i64) -> anyhow::Result<Vec<Todo>> {
    let mut tx = database.transaction().await?;
    let todos = load_todos_in(&mut tx, chat_id).await?;
    tx.commit().await?;
    Ok(todos)
}

pub(crate) async fn load_todos_in(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<Vec<Todo>> {
    let raw: Option<String> =
        sqlx::query_scalar("select todos_json from chat_todos where chat_id=$1")
            .bind(chat_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    raw.map_or(Ok(Vec::new()), |raw| {
        serde_json::from_str(&raw).map_err(Into::into)
    })
}

/// A tool must still own the running chat when it reaches the writer.
pub(crate) async fn require_run_in(
    tx: &mut Transaction<'_>,
    run: &str,
    chat_id: i64,
) -> anyhow::Result<()> {
    let (principal, revision): (Option<String>, Option<i64>) = sqlx::query_as(
        "select json_extract(r.request_json,'$.execution_principal'),
                json_extract(r.request_json,'$.tool_policy_revision')
         from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id)
         where r.id=$1 and r.chat_id=$2 and r.lifecycle_status='running' and r.cancel_requested_at is null
         and root.cancel_requested_at is null and (root.lifecycle_status='running'
             or (r.id<>root.id and root.lifecycle_status='completed'))",
    )
    .bind(run)
    .bind(chat_id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?
    .ok_or_else(|| anyhow::anyhow!("Run stopped; the todo list was not changed."))?;
    super::runs::original_authority::require_current_run_in(tx, run).await?;
    let principal = principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("This run has no authenticated tool authority."))?;
    let policy = super::tool_policy_settings::load(tx, principal).await?;
    anyhow::ensure!(
        policy.revision == revision.unwrap_or(0),
        "Tool permissions changed since admission; admit fresh intent."
    );
    Ok(())
}

/// Replace the chat's list. An empty list removes the row.
pub async fn save_todos(database: &Database, chat_id: i64, todos: &[Todo]) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    save_todos_in(&mut tx, chat_id, todos).await?;
    tx.commit().await
}

pub(crate) async fn save_todos_in(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    todos: &[Todo],
) -> anyhow::Result<()> {
    if todos.is_empty() {
        sqlx::query("delete from chat_todos where chat_id=$1")
            .bind(chat_id)
            .execute(&mut **tx.transaction_mut())
            .await?;
        return Ok(());
    }
    sqlx::query("insert into chat_todos(chat_id,todos_json,updated_at) values($1,$2,$3) on conflict(chat_id) do update set todos_json=excluded.todos_json,updated_at=excluded.updated_at")
        .bind(chat_id)
        .bind(serde_json::to_string(todos)?)
        .bind(unix_timestamp()?.to_string())
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Give a fork the list its copied transcript ends with, not the source's later list.
pub async fn rebuild_todos(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        use futures_util::TryStreamExt;
        let mut todos = Vec::new();
        {
            let mut calls = sqlx::query_as::<_, (String, Option<String>)>(
                "
                select tool_name, case tool_name
                    when 'todo_write' then content
                    else json_extract(tool_presentation_json,'$.arguments') end
                from messages where chat_id=$1 and tool_success=1
                and tool_name in ('todo_write','propose_plan') order by id",
            )
            .bind(chat_id)
            .fetch(&mut **conn);
            while let Some((name, payload)) = calls.try_next().await? {
                let Some(payload) = payload else { continue };
                if name == "todo_write" {
                    if let Ok(list) = serde_json::from_str(&payload) {
                        todos = list;
                    }
                } else {
                    kanto_contracts::todos::apply(&mut todos, &name, &payload);
                }
            }
        }
        if !todos.is_empty() {
            sqlx::query("insert into chat_todos(chat_id,todos_json,updated_at) values($1,$2,$3)")
                .bind(chat_id)
                .bind(serde_json::to_string(&todos)?)
                .bind(unix_timestamp()?.to_string())
                .execute(&mut **conn)
                .await?;
        }
        Ok(())
    })
}

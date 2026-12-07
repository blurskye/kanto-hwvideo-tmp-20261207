//! Per-chat tool state: deferred tools the model has loaded with `tool_search`,
//! and the private scratch folder of a chat that has no project.

use crate::storage::db::{Database, Transaction};

/// Deferred tools loaded so far in this chat.
pub async fn loaded_tools(database: &Database, chat_id: i64) -> anyhow::Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("select tool_name from chat_loaded_tools where chat_id=$1")
            .bind(chat_id)
            .fetch_all(database.pool())
            .await?,
    )
}

pub async fn load_tools(database: &Database, chat_id: i64, names: &[String]) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    for name in names {
        sqlx::query("insert or ignore into chat_loaded_tools(chat_id,tool_name) values($1,$2)")
            .bind(chat_id)
            .bind(name)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    tx.commit().await
}

/// The workspace row of this chat's scratch folder, if it has one.
pub async fn scratch_workspace(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("select workspace_id from scratch_folders where chat_id=$1")
            .bind(chat_id)
            .fetch_optional(database.pool())
            .await?,
    )
}

/// Mark a workspace as a scratch folder so project pickers never list it.
pub(crate) async fn register_scratch(
    tx: &mut Transaction<'_>,
    workspace_id: &str,
) -> anyhow::Result<()> {
    let inserted = sqlx::query("insert into scratch_folders(workspace_id) values($1)")
        .bind(workspace_id)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    anyhow::ensure!(inserted == 1, "Scratch workspace was not registered.");
    Ok(())
}

/// Tie a scratch folder to the chat it was created for, and return the folder the chat
/// uses for `workspace_id` after this write. A chat already tied to a scratch folder keeps
/// that one, so a different id comes back and the caller must not use `workspace_id`. A
/// directory that is not a scratch folder is returned unchanged.
pub async fn attach_scratch(
    tx: &mut Transaction<'_>,
    workspace_id: &str,
    chat_id: i64,
) -> anyhow::Result<String> {
    let scratch: bool =
        sqlx::query_scalar("select exists(select 1 from scratch_folders where workspace_id=$1)")
            .bind(workspace_id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    if !scratch {
        return Ok(workspace_id.to_owned());
    }
    // The `not exists` keeps an existing tie, since chat_id is unique.
    sqlx::query("update scratch_folders set chat_id=$2 where workspace_id=$1 and chat_id is null and not exists(select 1 from scratch_folders where chat_id=$2)")
        .bind(workspace_id)
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    let attached: Option<String> =
        sqlx::query_scalar("select workspace_id from scratch_folders where chat_id=$1")
            .bind(chat_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    attached.ok_or_else(|| anyhow::anyhow!("Scratch folder could not be tied to this chat."))
}

pub(crate) async fn has_bots(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from chat_bots where chat_id=$1)")
            .bind(chat_id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

/// Whether a chat may take a scratch folder. A chat with a project, bot, connector or task
/// keeps its own controls, so it may not.
pub async fn unbound_chat(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from chats c where c.id=$1 and c.project_id is null and not exists(select 1 from chat_bots cb where cb.chat_id=c.id) and not exists(select 1 from connector_conversations k where k.chat_id=c.id) and not exists(select 1 from task_executions t join agent_runs r on coalesce(r.root_run_id,r.id)=t.run_id where r.chat_id=c.id))",
    )
    .bind(chat_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

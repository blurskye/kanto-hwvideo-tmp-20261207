//! Workspace bindings read/written in the project owner's acceptance transaction.
use crate::storage::db::Transaction;
use kanto_contracts::projects::{ChatWorkspace, PrepareChatWorkspace};

pub(crate) async fn workspace_path_exists(
    tx: &mut Transaction<'_>,
    path: &str,
) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from workspaces where path=$1)")
            .bind(path)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) async fn unbound_scratch_path(
    tx: &mut Transaction<'_>,
    principal: &str,
    directory: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("select w.path from workspaces w join scratch_folders s on s.workspace_id=w.id where w.id=$1 and w.principal_id=$2 and s.chat_id is null")
        .bind(directory).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

/// A temp folder's recorded place and identity, when it is one of the person's.
pub(crate) async fn scratch_identity(
    tx: &mut Transaction<'_>,
    principal: &str,
    directory: &str,
) -> anyhow::Result<Option<(String, String, String)>> {
    Ok(sqlx::query_as("select w.path,w.device,w.inode from workspaces w join scratch_folders s on s.workspace_id=w.id where w.id=$1 and w.principal_id=$2")
        .bind(directory).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

/// Every temp folder: id, path, device and inode.
pub(crate) async fn scratch_folders(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<Vec<(String, String, String, String)>> {
    Ok(sqlx::query_as("select w.id,w.path,w.device,w.inode from workspaces w join scratch_folders s on s.workspace_id=w.id")
        .fetch_all(&mut **tx.transaction_mut()).await?)
}

/// Points a temp folder at the folder made for it, unless something changed it meanwhile.
pub(crate) async fn move_scratch(
    tx: &mut Transaction<'_>,
    directory: &str,
    from: (&str, &str, &str),
    to: (&str, &str, &str),
) -> anyhow::Result<()> {
    let moved = sqlx::query("update workspaces set path=$1,device=$2,inode=$3 where id=$4 and path=$5 and device=$6 and inode=$7 and id in (select workspace_id from scratch_folders)")
        .bind(to.0).bind(to.1).bind(to.2)
        .bind(directory).bind(from.0).bind(from.1).bind(from.2)
        .execute(&mut **tx.transaction_mut()).await?
        .rows_affected();
    anyhow::ensure!(moved == 1, "This chat's temp folder changed meanwhile.");
    Ok(())
}

/// The person's dictation folder, while its project row still exists.
pub(crate) async fn dictation_folder_in(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select d.workspace_id from dictation_folders d join workspaces w on w.id=d.workspace_id and w.principal_id=d.principal_id where d.principal_id=$1",
    )
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

/// Records the person's dictation folder, replacing one whose project row is gone.
pub(crate) async fn save_dictation_folder(
    tx: &mut Transaction<'_>,
    principal: &str,
    workspace: &str,
) -> anyhow::Result<()> {
    sqlx::query("insert into dictation_folders(principal_id,workspace_id) values($1,$2) on conflict(principal_id) do update set workspace_id=excluded.workspace_id")
        .bind(principal)
        .bind(workspace)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn delete_unbound_scratch(
    tx: &mut Transaction<'_>,
    directory: &str,
) -> anyhow::Result<()> {
    let deleted =
        sqlx::query("delete from scratch_folders where workspace_id=$1 and chat_id is null")
            .bind(directory)
            .execute(&mut **tx.transaction_mut())
            .await?
            .rows_affected();
    anyhow::ensure!(deleted == 1, "Scratch folder is no longer unbound.");
    sqlx::query("delete from workspaces where id=$1")
        .bind(directory)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn prepared(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &PrepareChatWorkspace,
) -> anyhow::Result<Option<i64>> {
    let saved: Option<(i64, i64)> = sqlx::query_as("select requested_chat,chat_id from chat_workspace_acquisitions where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(&request.operation_id).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((requested, _)) = saved {
        anyhow::ensure!(
            requested == request.chat_id,
            "Workspace request belongs to another chat."
        );
    }
    Ok(saved.map(|(_, chat)| chat))
}

pub(crate) async fn accept(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    requested_chat: i64,
    chat: i64,
) -> anyhow::Result<()> {
    sqlx::query("insert into chat_workspace_acquisitions(principal_id,operation_id,requested_chat,chat_id) values($1,$2,$3,$4)")
        .bind(principal).bind(operation).bind(requested_chat).bind(chat)
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn binding(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<(ChatWorkspace, String, String)>> {
    let row: Option<(String, String, String, String)> = sqlx::query_as("select w.id,w.path,w.device,w.inode from scratch_folders s join workspaces w on w.id=s.workspace_id where s.chat_id=$1 and w.principal_id=$2")
        .bind(chat).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(row.map(|(directory_id, path, device, inode)| {
        (
            ChatWorkspace {
                chat_id: chat,
                directory_id,
                path,
            },
            device,
            inode,
        )
    }))
}

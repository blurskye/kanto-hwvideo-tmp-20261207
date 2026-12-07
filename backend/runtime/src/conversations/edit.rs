//! Authorized sidebar mutations. One transaction owns the comparison and change.
use crate::{
    identity::Principal,
    storage::db::queries::{conversations as conversation_queries, settings_context_memory},
};
use kanto_contracts::conversations::edit::{ChatAction, ChatEdit, ChatEditSnapshot};

#[cfg(test)]
mod tests;

/// Read the values needed to confirm an edit without loading chat history.
pub async fn snapshot(
    db: &crate::storage::db::Database,
    principal: &Principal,
    chat_id: i64,
) -> anyhow::Result<Option<ChatEditSnapshot>> {
    anyhow::ensure!(
        principal.is_admin() && chat_id > 0,
        "Chat editing is not authorized"
    );
    let mut tx = db.transaction().await?;
    if settings_context_memory::authorize(&mut tx, principal.user_id(), Some(chat_id))
        .await
        .is_err()
    {
        tx.rollback().await?;
        return Ok(None);
    }
    let snapshot = conversation_queries::edit::snapshot(&mut tx, chat_id).await?;
    tx.commit().await?;
    Ok(snapshot)
}

pub async fn apply(
    store: &crate::storage::installed::DurableStore,
    principal: &Principal,
    request: &ChatEdit,
) -> anyhow::Result<bool> {
    anyhow::ensure!(
        principal.is_admin() && request.valid(),
        "Chat editing is not authorized"
    );
    let db = &store.database;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut removed_logs = Vec::new();
    let mut removed_sessions = Vec::new();
    let mut removed_chats = Vec::new();
    let mut tx = db.write_transaction().await?;
    // Bot, task and project owners decide who may rename or delete a chat. An
    // unowned or missing chat reads as changed, so the answer reveals nothing more.
    if settings_context_memory::authorize(&mut tx, principal.user_id(), Some(request.chat_id))
        .await
        .is_err()
    {
        tx.rollback().await?;
        return Ok(false);
    }
    let row = conversation_queries::edit::chat_row(&mut tx, request.chat_id).await?;
    if row != Some((request.expected_title.clone(), request.expected_project_id)) {
        tx.rollback().await?;
        return Ok(false);
    }
    conversation_queries::sidebar::publish_chat_change(&mut tx, request.chat_id).await?;
    match &request.action {
        ChatAction::Rename { title } => {
            conversation_queries::edit::rename(&mut tx, request.chat_id, title.trim()).await?;
        }
        ChatAction::Delete { last_message_id } => {
            let last =
                conversation_queries::edit::last_message_id(&mut tx, request.chat_id).await?;
            // Never cascade into a chat with work of its own, or remove a
            // running/queued/cancelling task behind its owner.
            let blocked =
                conversation_queries::edit::blocked_related_runs(&mut tx, request.chat_id).await?;
            if last != *last_message_id || blocked > 0 {
                tx.rollback().await?;
                return Ok(false);
            }
            // Finished worker chats (subagents, the memory agent) are not listed on
            // their own, so they are removed with the chat that started them.
            let mut chats =
                conversation_queries::edit::worker_chats(&mut tx, request.chat_id).await?;
            chats.push(request.chat_id);
            // Saved files and their project/principal grants remain intact.
            for chat in chats {
                if !conversation_queries::calls::delete_chat_in(&mut tx, chat).await? {
                    tx.rollback().await?;
                    return Ok(false);
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                removed_logs.extend(
                    crate::storage::db::queries::background_jobs::completed_ids_in(&mut tx, chat)
                        .await?,
                );
                removed_sessions.extend(
                    crate::storage::db::queries::runs::provider_sessions::for_chat_in(
                        &mut tx, chat,
                    )
                    .await?,
                );
                conversation_queries::edit::detach_chat_attachments(&mut tx, chat).await?;
                conversation_queries::edit::delete(&mut tx, chat).await?;
                removed_chats.push(chat);
            }
        }
    }
    conversation_queries::sidebar::bump_version(&mut tx).await?;
    tx.commit().await?;
    for session in removed_sessions {
        let Some(id) = crate::providers::session::private_data_id(&session) else {
            tracing::warn!("Invalid deleted chat's provider session directory");
            continue;
        };
        if let Err(error) =
            crate::providers::session::remove_private_data(store.data_dir(), id).await
        {
            tracing::warn!(%error, "Could not remove deleted chat's provider session data");
        }
    }
    for chat in removed_chats {
        let path = store
            .data_dir()
            .join("provider-session-workspaces")
            .join(chat.to_string());
        if let Err(error) = tokio::fs::remove_dir_all(path).await {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "Could not remove deleted chat's provider workspace");
            }
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Err(error) =
        crate::execution::command::jobs::remove_logs(store.data_dir(), &removed_logs)
    {
        tracing::warn!(%error, "Could not open deleted chat's command logs");
    }
    Ok(true)
}

#[cfg(test)]
mod mutation_tests;

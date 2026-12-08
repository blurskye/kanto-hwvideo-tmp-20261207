//! Canonical conversation operations for ingress, admission and background
//! owners. Conversation membership is canonical machine state: the ingestion
//! boundary authenticates the caller. User preference writes check the caller
//! and chat ownership in the same writer as the change.

use super::{ChatUnavailable, StoredMessage};
use crate::{
    identity::caller::AuthenticatedCaller,
    storage::db::{queries, Database},
};
use kanto_contracts::conversations::sessions::{ChatRuntimeSelection, StoredChatSummary};

pub async fn create_chat(database: &Database, title: &str) -> anyhow::Result<i64> {
    queries::conversations::create_chat(database, title).await
}

/// Create an ordinary chat and its optional lead bot in one authorized writer.
pub async fn create_owned_chat(
    caller: &AuthenticatedCaller,
    title: &str,
    bot_id: Option<&str>,
) -> anyhow::Result<i64> {
    let principal = caller.principal();
    anyhow::ensure!(principal.is_admin(), "Chat creation is not authorized.");
    if bot_id.is_some_and(|id| id.is_empty() || id.len() > 256) {
        return Err(ChatUnavailable.into());
    }
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let chat = queries::conversations::insert_chat_in(&mut tx, title, None).await?;
    if let Some(bot_id) = bot_id {
        if !queries::bots::bind_in(&mut tx, principal.user_id(), chat, bot_id).await? {
            return Err(ChatUnavailable.into());
        }
    }
    queries::conversations::sidebar::publish_chat_change(&mut tx, chat).await?;
    tx.commit().await?;
    Ok(chat)
}

pub async fn create_chat_in_project(
    database: &Database,
    title: &str,
    project: Option<i64>,
) -> anyhow::Result<i64> {
    queries::conversations::create_chat_in_project(database, title, project).await
}

pub async fn load_todos(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Vec<kanto_contracts::todos::Todo>> {
    queries::todos::load_todos(database, chat_id).await
}

pub async fn list_chats(database: &Database) -> anyhow::Result<Vec<StoredChatSummary>> {
    queries::conversations::list_chats(database).await
}

/// Read summary rows for chat IDs already authorized by the caller.
pub async fn chat_summaries(
    database: &Database,
    principal: &crate::identity::Principal,
    ids: &[i64],
) -> anyhow::Result<Vec<StoredChatSummary>> {
    anyhow::ensure!(principal.is_admin(), "Chat browsing is not authorized");
    queries::conversations::sidebar::summaries_for_ids(database, principal.user_id(), ids).await
}

/// Mark messages seen by the signed-in person, not by the current device.
pub async fn mark_read(
    caller: &crate::identity::caller::AuthenticatedCaller,
    chat_id: i64,
    through: i64,
) -> anyhow::Result<bool> {
    if chat_id <= 0 || through <= 0 {
        return Ok(false);
    }
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| crate::attachments::Failure::Forbidden)?;
    let found = queries::conversations::chats::mark_seen_in(
        &mut tx,
        caller.principal().user_id(),
        chat_id,
        through,
    )
    .await?;
    tx.commit().await?;
    Ok(found)
}

pub async fn load_chat(database: &Database, chat_id: i64) -> anyhow::Result<Vec<StoredMessage>> {
    queries::conversations::load_chat(database, chat_id).await
}

pub async fn save_message(database: &Database, message: &StoredMessage) -> anyhow::Result<i64> {
    queries::conversations::save_message(database, message).await
}

/// Test fixture only: renames a chat without principal authority. Ingress renames
/// through `conversations::edit`, which checks the chat's owners.
#[cfg(any(test, feature = "test-support"))]
pub async fn update_chat_title(
    database: &Database,
    chat_id: i64,
    title: &str,
) -> anyhow::Result<()> {
    let title: String = title.trim().chars().take(80).collect();
    let title = if title.is_empty() {
        "Untitled chat"
    } else {
        &title
    };
    let mut tx = database.write_transaction().await?;
    anyhow::ensure!(
        queries::conversations::chat_row(&mut tx, chat_id)
            .await?
            .is_some(),
        "chat does not exist"
    );
    queries::conversations::rename(&mut tx, chat_id, title).await?;
    tx.commit().await
}

/// Test fixture only: binds a chat without principal authority. Ingress must use
/// `projects::selection::select`, which checks the chat's owners in its transaction.
#[cfg(any(test, feature = "test-support"))]
pub async fn set_chat_project_id(
    database: &Database,
    chat_id: i64,
    project_id: Option<i64>,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    anyhow::ensure!(
        queries::conversations::set_chat_project(&mut tx, project_id, chat_id).await? == 1,
        "chat does not exist"
    );
    tx.commit().await
}

/// Save a chat's next model and agent without changing its access preference.
pub async fn save_chat_runtime(
    caller: &AuthenticatedCaller,
    selection: &ChatRuntimeSelection,
) -> anyhow::Result<()> {
    anyhow::ensure!(selection.chat_id > 0, ChatUnavailable);
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| ChatUnavailable)?;
    queries::settings_context_memory::authorize(
        &mut tx,
        caller.principal().user_id(),
        Some(selection.chat_id),
    )
    .await
    .map_err(|_| ChatUnavailable)?;
    queries::conversations::save_chat_runtime_in(&mut tx, selection).await?;
    tx.commit().await
}

pub async fn load_chat_runtime(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Option<ChatRuntimeSelection>> {
    queries::conversations::load_chat_runtime(database, chat_id).await
}

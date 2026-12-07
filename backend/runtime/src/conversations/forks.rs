//! Authorized branch creation. The fork spans the chat, message, selection,
//! goal and todo owners. This module runs their query steps in one transaction.

use crate::{
    identity::caller::AuthenticatedCaller,
    storage::db::queries::{bots, conversations as conversation_queries},
};
use kanto_contracts::conversations::sessions::StoredChatSummary;

#[derive(Debug)]
pub struct ChatUnavailable;

impl std::fmt::Display for ChatUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chat is unavailable.")
    }
}
impl std::error::Error for ChatUnavailable {}

/// Fork a chat through a message.
pub async fn fork_chat(
    caller: &AuthenticatedCaller,
    chat_id: i64,
    through_message_id: i64,
) -> anyhow::Result<StoredChatSummary> {
    let database = &caller.resources().store.database;
    // Writer admission first: credential and ownership checks must see changes
    // committed while this fork was waiting.
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let principal = caller.principal().user_id();
    let original = conversation_queries::fork_source(&mut tx, chat_id, principal).await?;
    let (title, project_id) = original.ok_or(ChatUnavailable)?;
    let task_owners =
        crate::storage::db::queries::tasks::views::task_chat_owners_in(&mut tx, chat_id).await?;
    anyhow::ensure!(
        task_owners.iter().all(|owner| owner.as_str() == principal),
        ChatUnavailable
    );
    anyhow::ensure!(
        !conversation_queries::fork_has_active_run(&mut tx, chat_id).await?,
        "Wait for this chat's current response to finish before forking it."
    );
    anyhow::ensure!(
        conversation_queries::message_in_chat(&mut tx, chat_id, through_message_id).await?,
        "Choose a message in this chat to fork from."
    );
    anyhow::ensure!(
        !conversation_queries::fork_has_open_tool_exchange(&mut tx, chat_id, through_message_id)
            .await?,
        "This message asked for tools whose results come later. Fork from a message after them."
    );
    let fork_title = format!("{} (fork)", title.trim());
    let fork_id = conversation_queries::insert_fork(&mut tx, &fork_title, project_id).await?;
    conversation_queries::copy_fork_bots(&mut tx, fork_id, chat_id).await?;
    let last_message_id =
        conversation_queries::copy_fork_messages(&mut tx, fork_id, chat_id, through_message_id)
            .await?;
    conversation_queries::copy_fork_selection(&mut tx, fork_id, chat_id).await?;
    conversation_queries::copy_fork_goal(&mut tx, fork_id, chat_id).await?;
    crate::storage::db::queries::todos::rebuild_todos(&mut tx, fork_id).await?;
    let bot_ids = bots::chat_bot_ids_in(&mut tx, fork_id).await?;
    let summary = conversation_queries::fork_summary(
        fork_id,
        fork_title,
        project_id,
        bot_ids,
        last_message_id,
    );
    tx.commit().await?;
    Ok(summary)
}

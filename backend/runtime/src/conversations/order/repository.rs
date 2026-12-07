mod browse;
use crate::{
    conversations::ChatUnavailable,
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{
        queries::{conversations::sidebar, settings_context_memory},
        Database,
    },
};
use anyhow::Result;
pub use browse::{match_count, page, place};
use kanto_contracts::conversations::sessions::{ChatProjectChange, StoredChatSummary};
pub use sidebar::MoveChat;

pub async fn migrate(db: &Database) -> Result<()> {
    sidebar::migrate(db).await
}

// Authorization and expected membership are checked in the same write. A folder
// move never registers/opens a directory or changes the principal's default.
pub async fn move_chat(
    caller: &AuthenticatedCaller,
    request: &ChatProjectChange,
) -> Result<MoveChat> {
    anyhow::ensure!(request.valid(), "Invalid chat project");
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let principal = caller.principal().user_id();
    settings_context_memory::authorize(&mut tx, principal, Some(request.chat_id))
        .await
        .map_err(|_| ChatUnavailable)?;
    let result = sidebar::move_chat(
        &mut tx,
        request.chat_id,
        request.project_id,
        request.expected_project_id,
        principal,
    )
    .await?;
    if result == MoveChat::Moved {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests;

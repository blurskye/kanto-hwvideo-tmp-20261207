//! Who is in a chat. A chat starts with at most one bot; more can join, and the
//! first stays the lead. A connector or task chat keeps its one bot.
use crate::identity::Principal;
use crate::storage::db::{queries::bots as bot_queries, Database};
use anyhow::{ensure, Result};

/// Put another of the person's bots in a chat. Returns the chat's bot ids, lead first.
/// A bot with no grant to the chat's project is refused here, not when it is first asked.
pub async fn add(
    database: &Database,
    principal: &Principal,
    chat_id: i64,
    bot_id: &str,
) -> Result<Vec<String>> {
    ensure!(
        principal.is_admin(),
        "Only an administrator can change a chat's bots."
    );
    bot_queries::add_to_chat(database, principal.user_id(), chat_id, bot_id).await
}

/// Take a bot out of a chat. The last one leaving makes it a plain chat again.
/// Returns the chat's bot ids afterwards.
pub async fn remove(
    database: &Database,
    principal: &Principal,
    chat_id: i64,
    bot_id: &str,
) -> Result<Vec<String>> {
    ensure!(
        principal.is_admin(),
        "Only an administrator can change a chat's bots."
    );
    bot_queries::remove_from_chat(database, principal.user_id(), chat_id, bot_id).await
}

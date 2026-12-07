//! Goal validation and the conflict policy around the goal row. The SQL lives
//! in `crate::storage::db::queries::conversations::goals`.

use super::{ChatUnavailable, GoalConflict};
use crate::{
    identity::caller::AuthenticatedCaller,
    storage::db::{queries::conversations as queries, Database, Transaction},
};
use anyhow::Result;
use kanto_contracts::conversations::ChatGoal;

#[derive(Debug)]
pub struct InvalidGoal;

impl std::fmt::Display for InvalidGoal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("A goal must contain 1–8192 bytes of text.")
    }
}

impl std::error::Error for InvalidGoal {}

fn normalize_goal(value: &str) -> Result<&str> {
    let value = value.trim();
    anyhow::ensure!(
        !value.is_empty() && value.len() <= 8192 && !value.contains('\0'),
        InvalidGoal
    );
    Ok(value)
}

/// Creating the conversation and its first goal is one mutation. A failed goal
/// insert must not leave an orphan conversation behind.
pub async fn create_chat_goal(caller: &AuthenticatedCaller, value: &str) -> Result<ChatGoal> {
    let value = normalize_goal(value)?;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let goal = queries::create_chat_goal(&mut tx, value).await?;
    tx.commit().await?;
    Ok(goal)
}

/// Authorized chat transport reads the current goal for one chat.
pub async fn load_chat_goal(database: &Database, chat_id: i64) -> Result<ChatGoal> {
    queries::load_chat_goal(database, chat_id).await
}

/// Update a saved chat's goal only while the caller and revision still match.
pub async fn save_chat_goal(
    caller: &AuthenticatedCaller,
    chat_id: i64,
    expected_revision: u64,
    value: Option<&str>,
) -> Result<ChatGoal> {
    anyhow::ensure!(chat_id > 0, ChatUnavailable);
    let value = value.map(normalize_goal).transpose()?;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        queries::sidebar::chat_viewers(&mut tx, &[chat_id])
            .await?
            .iter()
            .any(|viewer| viewer == caller.principal().user_id()),
        ChatUnavailable
    );
    save_in(tx, chat_id, expected_revision, value).await
}

async fn save_in(
    mut tx: Transaction<'_>,
    chat_id: i64,
    expected_revision: u64,
    value: Option<&str>,
) -> Result<ChatGoal> {
    let goal = queries::save_chat_goal(&mut tx, chat_id, expected_revision, value)
        .await?
        .ok_or(GoalConflict)?;
    queries::sidebar::publish_chat_change(&mut tx, chat_id).await?;
    tx.commit().await?;
    Ok(goal)
}

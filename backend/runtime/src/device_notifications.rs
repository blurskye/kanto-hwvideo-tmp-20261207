//! Reads the durable notification feed. Fact writers enqueue notifications in
//! the same transaction as the question, run settlement or schedule result.
use crate::{
    identity::Principal,
    storage::db::{queries::device_notifications as queries, Database},
};
use kanto_contracts::device_notifications::*;

/// A restored database no longer reaches the caller's cursor.
#[derive(Debug)]
pub struct CursorReset;

impl std::fmt::Display for CursorReset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notification cursor requires a fresh baseline.")
    }
}

impl std::error::Error for CursorReset {}

pub async fn page(
    database: &Database,
    principal: &Principal,
    runtime_id: &str,
    request: NotificationPageRequest,
) -> anyhow::Result<NotificationPage> {
    anyhow::ensure!(
        (1..=32).contains(&request.limit) && request.after.is_none_or(|v| v <= i64::MAX as u64),
        "Invalid notification page."
    );
    let mut tx = database.transaction().await?;
    queries::authorize(&mut tx, principal.user_id()).await?;
    queries::page(
        &mut tx,
        principal.user_id(),
        runtime_id,
        request.after,
        request.limit,
    )
    .await
}

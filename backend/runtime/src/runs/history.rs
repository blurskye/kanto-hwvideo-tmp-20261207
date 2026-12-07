//! The run list across chats for a time window. It reads stored runs only and never
//! starts or changes one.
use crate::identity::Principal;
use crate::storage::db::{queries::runs::history, Database};
use kanto_contracts::runs::history::{RunListRequest, RunPage, MAX_ACTIVE_CHATS};

#[derive(Debug)]
pub enum Failure {
    Invalid(&'static str),
    Forbidden,
    Unavailable,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Invalid(reason) => reason,
            Self::Forbidden => "Run access is not authorized.",
            Self::Unavailable => "Runs are unavailable.",
        })
    }
}

impl std::error::Error for Failure {}

/// Chats with active work that is visible to the caller. An oversized set is unavailable.
pub async fn active_chats(database: &Database, principal: &Principal) -> Result<Vec<i64>, Failure> {
    if !principal.is_admin() {
        return Err(Failure::Forbidden);
    }
    let chats = history::active_chats(database, principal.user_id(), MAX_ACTIVE_CHATS as i64 + 1)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if chats.len() > MAX_ACTIVE_CHATS {
        return Err(Failure::Unavailable);
    }
    Ok(chats)
}

/// Newest-first runs this administrator may see that overlap the window. `next_before`
/// continues the same window; it is `None` once the oldest run has been returned.
pub async fn list(
    database: &Database,
    principal: &Principal,
    request: RunListRequest,
) -> Result<RunPage, Failure> {
    list_filtered(database, principal, request, false).await
}

pub async fn list_active_roots(
    database: &Database,
    principal: &Principal,
    request: RunListRequest,
) -> Result<RunPage, Failure> {
    list_filtered(database, principal, request, true).await
}

async fn list_filtered(
    database: &Database,
    principal: &Principal,
    request: RunListRequest,
    active_roots: bool,
) -> Result<RunPage, Failure> {
    if let Some(reason) = request.invalid() {
        return Err(Failure::Invalid(reason));
    }
    if !principal.is_admin() {
        return Err(Failure::Forbidden);
    }
    let (runs, more) = history::page(database, principal.user_id(), &request, active_roots)
        .await
        .map_err(|_| Failure::Unavailable)?;
    let next_before = runs.last().filter(|_| more).map(|run| run.created_at);
    Ok(RunPage { runs, next_before })
}

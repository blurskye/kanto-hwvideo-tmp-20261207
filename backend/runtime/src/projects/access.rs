//! The access level a person last picked in each project, and for chats with no
//! project. New chats there start with it; without one they use the setup default.
use crate::{
    identity::caller::AuthenticatedCaller,
    storage::db::queries::projects::remembered_access as queries,
};
use anyhow::{ensure, Result};
use kanto_contracts::{projects::RememberedAccess, runs::access::AccessScope};

/// The project is not one of the person's projects.
#[derive(Debug)]
pub struct UnknownProject;

impl std::fmt::Display for UnknownProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Choose a project from the list.")
    }
}

impl std::error::Error for UnknownProject {}

pub async fn remembered(caller: &AuthenticatedCaller) -> Result<RememberedAccess> {
    let principal = caller.principal();
    ensure!(principal.is_admin(), "Project access is not authorized.");
    let mut tx = caller.resources().store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let access = queries::read(&mut tx, principal.user_id()).await?;
    tx.commit().await?;
    Ok(access)
}

/// Remember one choice. `None` is chats with no project.
pub async fn remember(
    caller: &AuthenticatedCaller,
    project_id: Option<&str>,
    scope: AccessScope,
) -> Result<()> {
    let principal = caller.principal();
    ensure!(principal.is_admin(), "Project access is not authorized.");
    // '' is the key for chats with no project, never a project id.
    let key = match project_id {
        None => "",
        Some(id) if !id.is_empty() && id.len() <= 256 => id,
        Some(_) => return Err(UnknownProject.into()),
    };
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    if !queries::save(&mut tx, principal.user_id(), key, scope, now).await? {
        return Err(UnknownProject.into());
    }
    tx.commit().await
}

#[cfg(all(test, unix))]
mod tests;

//! Creation of project records for an authenticated caller.
use crate::identity::caller::AuthenticatedCaller;
use crate::storage::db::queries::projects;

/// A Unix location grants access to the prepared directory. Otherwise the
/// project is a shared record without a directory grant.
pub async fn create_for_caller(
    caller: &AuthenticatedCaller,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<i64> {
    #[cfg(unix)]
    let prepared = location
        .map(|path| super::selection::prepare_creation(caller.principal(), title, path))
        .transpose()?;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    #[cfg(unix)]
    if let Some((title, directory)) = prepared {
        let selection =
            super::selection::create_in(&mut tx, caller.principal(), &title, &directory).await?;
        let id = selection
            .record
            .ok_or_else(|| anyhow::anyhow!("Couldn't save the project."))?
            .id;
        caller.verify_in_transaction(&mut tx).await?;
        tx.commit().await?;
        return Ok(id);
    }
    let title = clean_title(title, "Untitled project");
    let location = location.map(str::trim).filter(|value| !value.is_empty());
    let id = projects::create_project_in(&mut tx, &title, location).await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(id)
}

/// Create a shared sidebar project without registering a directory grant.
#[cfg(test)]
pub(crate) async fn create_shared(
    database: &crate::storage::db::Database,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<i64> {
    let title = clean_title(title, "Untitled project");
    let location = location.map(str::trim).filter(|value| !value.is_empty());
    crate::storage::db::queries::projects::create_project(database, &title, location).await
}

pub(crate) fn clean_title(title: &str, fallback: &str) -> String {
    let title: String = title.trim().chars().take(80).collect();
    if title.is_empty() {
        fallback.into()
    } else {
        title
    }
}

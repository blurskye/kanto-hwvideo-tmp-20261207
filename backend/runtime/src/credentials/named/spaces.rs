//! Authenticated namespace settings. IDs and grants are resolved on this machine.
use super::{queries, query_failure, validate_id, Failure, NamedSecrets, MAX_LISTED_SECRETS};
use crate::identity::{caller::AuthenticatedCaller, Principal};
use kanto_contracts::{
    projects::SavedProjectIdentity,
    secrets::{ProjectSecretSpaces, SecretSpace},
};

impl NamedSecrets {
    /// List the caller's user-created namespaces without exposing their values.
    pub async fn list_spaces(&self, principal: &Principal) -> Result<Vec<SecretSpace>, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        queries::spaces::list(&mut tx, principal.user_id())
            .await
            .map_err(query_failure)
    }

    /// Create a namespace or rename one without changing its ID.
    pub async fn save_space(
        caller: &AuthenticatedCaller,
        id: Option<String>,
        name: String,
    ) -> Result<SecretSpace, Failure> {
        if let Some(id) = &id {
            validate_id(id)?;
        }
        let name = name.trim();
        let key = name.to_lowercase();
        if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
            return Err(Failure::Invalid);
        }
        if key == "yours" {
            return Err(Failure::SpaceNameTaken);
        }
        let owner = caller.principal().user_id();
        let mut tx = caller
            .resources()
            .store
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| Failure::Forbidden)?;
        queries::authorize(&mut tx, owner, None, true)
            .await
            .map_err(query_failure)?;
        let saved = queries::spaces::save(&mut tx, owner, id, name.into(), &key)
            .await
            .map_err(|error| match query_failure(error) {
                Failure::Conflict => Failure::SpaceNameTaken,
                other => other,
            })?;
        tx.commit().await.map_err(query_failure)?;
        Ok(saved)
    }

    /// Delete a namespace, its saved values, and all its grants in one write.
    pub async fn delete_space(caller: &AuthenticatedCaller, id: String) -> Result<(), Failure> {
        validate_id(&id)?;
        let resources = caller.resources();
        let _guard = resources.credentials.operations().lock().await;
        let mut tx = resources
            .store
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| Failure::Forbidden)?;
        let owner = caller.principal().user_id();
        queries::authorize(&mut tx, owner, None, true)
            .await
            .map_err(query_failure)?;
        let now = i64::try_from(crate::storage::unix_timestamp().map_err(query_failure)?)
            .map_err(|_| Failure::Unavailable)?;
        queries::spaces::delete(&mut tx, owner, &id, now)
            .await
            .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)
    }

    /// Read the whole-namespace grants of an owned project.
    pub async fn project_spaces(
        &self,
        principal: &Principal,
        project: SavedProjectIdentity,
    ) -> Result<ProjectSecretSpaces, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        let owner = principal.user_id();
        authorize_project(&mut tx, owner, &project).await?;
        let spaces = queries::spaces::project_grants(&mut tx, owner, Some(&project.directory_id))
            .await
            .map_err(query_failure)?;
        Ok(ProjectSecretSpaces { project, spaces })
    }

    /// Replace the whole-namespace grants of an owned project.
    pub async fn set_project_spaces(
        caller: &AuthenticatedCaller,
        mut request: ProjectSecretSpaces,
    ) -> Result<ProjectSecretSpaces, Failure> {
        if request.spaces.len() > MAX_LISTED_SECRETS {
            return Err(Failure::Invalid);
        }
        let mut seen = std::collections::HashSet::new();
        request.spaces.retain(|id| seen.insert(id.clone()));
        for id in &request.spaces {
            validate_id(id)?;
        }
        let mut tx = caller
            .resources()
            .store
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| Failure::Forbidden)?;
        let owner = caller.principal().user_id();
        authorize_project(&mut tx, owner, &request.project).await?;
        queries::spaces::set_project_grants(
            &mut tx,
            owner,
            request.project.project_id,
            &request.spaces,
        )
        .await
        .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)?;
        Ok(request)
    }
}

async fn authorize_project(
    tx: &mut crate::storage::db::Transaction<'_>,
    owner: &str,
    project: &SavedProjectIdentity,
) -> Result<(), Failure> {
    validate_id(&project.directory_id)?;
    if project.project_id <= 0 {
        return Err(Failure::Invalid);
    }
    queries::authorize(tx, owner, None, true)
        .await
        .map_err(query_failure)?;
    if !crate::storage::db::queries::projects::visible_workspace_in(
        tx,
        owner,
        Some(&project.directory_id),
        None,
    )
    .await
    .map_err(query_failure)?
    .is_some_and(|(directory, _, _)| directory.record_id == Some(project.project_id))
    {
        return Err(Failure::Forbidden);
    }
    if crate::storage::db::queries::projects::visible_project_location_in(
        tx,
        owner,
        project.project_id,
    )
    .await
    .map_err(query_failure)?
    .is_none()
    {
        return Err(Failure::Forbidden);
    }
    Ok(())
}

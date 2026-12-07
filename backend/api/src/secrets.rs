//! Exposes named-secret metadata, write-only secret updates, revocation and audit pages.
//! Reads and revision-checked writes pass the verified user to the runtime.
//! It does not return secret values or resolve them for tools;
//! `kanto_runtime::credentials::named` owns protection and consumer access checks.
use dioxus::prelude::*;
use kanto_contracts::secrets::*;

#[post("/api/settings/secrets/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_secrets(
    project_id: Option<String>,
    after: Option<String>,
) -> Result<SecretList, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list(&principal, project_id.as_deref(), after.as_deref(), now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (project_id, after);
        unreachable!("generated transport")
    }
}
#[post("/api/settings/secrets/bot/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_bot_secrets(
    bot_id: String,
    after: Option<String>,
) -> Result<SecretList, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list_bot(&principal, &bot_id, after.as_deref(), now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (bot_id, after);
        unreachable!("generated transport")
    }
}
#[post("/api/settings/secrets/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_secret(id: String) -> Result<Option<SecretView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .load(&principal, &id, now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = id;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/secrets/save", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn save_secret(request: SaveSecretRequest) -> Result<SecretView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .save(&principal, request, now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/secrets/ssh/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_ssh_keys() -> Result<Vec<SshKeyCandidate>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list_ssh_keys(&principal)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/settings/secrets/ssh/import", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn import_ssh_keys(keys: Vec<SshKeySelection>) -> Result<SshKeyImport, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .import_ssh_keys(&principal, keys, now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = keys;
        unreachable!("generated transport")
    }
}

#[post("/api/settings/secrets/projects/grant", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn set_project_secret_grant(
    request: SetProjectSecretGrant,
) -> Result<SetProjectSecretGrant, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::credentials::named::NamedSecrets::set_project_grant(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/settings/secrets/revoke", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn revoke_secret(request: ChangeSecretRequest) -> Result<SecretView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .revoke(&principal, &request.reference, now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/secrets/delete", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn delete_secret(request: ChangeSecretRequest) -> Result<SecretView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .delete(&principal, &request.reference, now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/secrets/audit", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn secret_audit(
    id: String,
    before: Option<i64>,
) -> Result<SecretAuditPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .audit(&principal, &id, before)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (id, before);
        unreachable!("generated transport")
    }
}
/// List user-created namespaces on this machine.
#[post("/api/settings/secrets/spaces/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_secret_spaces() -> Result<Vec<SecretSpace>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list_spaces(&principal)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// List metadata in one user-created namespace.
#[post("/api/settings/secrets/spaces/secrets", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_space_secrets(
    id: String,
    after: Option<String>,
) -> Result<SecretList, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list_space_secrets(&principal, &id, after.as_deref(), now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// Create a namespace (no ID) or rename an existing one.
#[post("/api/settings/secrets/spaces/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_secret_space(
    id: Option<String>,
    name: String,
) -> Result<SecretSpace, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::credentials::named::NamedSecrets::save_space(&caller, id, name)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// Remove a namespace and its grants and secret values.
#[post("/api/settings/secrets/spaces/delete", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn delete_secret_space(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::credentials::named::NamedSecrets::delete_space(&caller, id)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// Read the namespaces given whole to a saved project.
#[post("/api/settings/secrets/projects/spaces", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn project_secret_spaces(
    project: kanto_contracts::projects::SavedProjectIdentity,
) -> Result<ProjectSecretSpaces, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .project_spaces(&principal, project)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// Replace the namespaces given whole to a saved project.
#[post("/api/settings/secrets/projects/spaces/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn set_project_secret_spaces(
    request: ProjectSecretSpaces,
) -> Result<ProjectSecretSpaces, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::credentials::named::NamedSecrets::set_project_spaces(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[cfg(feature = "server")]
pub(crate) async fn owner() -> Result<kanto_runtime::credentials::named::NamedSecrets, ServerFnError>
{
    let store = crate::resources::store().await.map_err(|_| unavailable())?;
    let custody = crate::resources::credentials().map_err(|_| unavailable())?;
    Ok(kanto_runtime::credentials::named::NamedSecrets::new(
        store.database.clone(),
        custody,
    ))
}
#[cfg(feature = "server")]
fn now() -> Result<i64, ServerFnError> {
    kanto_runtime::storage::unix_timestamp()
        .ok()
        .and_then(|n| i64::try_from(n).ok())
        .ok_or_else(unavailable)
}
#[cfg(feature = "server")]
fn unavailable() -> ServerFnError {
    ServerFnError::ServerError {
        code: 503,
        message: "Couldn't confirm the secret was saved.".into(),
        details: None,
    }
}
#[cfg(feature = "server")]
pub(crate) fn public_error(error: kanto_runtime::credentials::named::Failure) -> ServerFnError {
    use kanto_runtime::credentials::named::Failure;
    ServerFnError::ServerError {
        code: match error {
            Failure::Invalid => 400,
            Failure::Forbidden => 403,
            Failure::Conflict | Failure::SpaceNameTaken => 409,
            Failure::Unavailable => 503,
        },
        message: error.to_string(),
        details: None,
    }
}

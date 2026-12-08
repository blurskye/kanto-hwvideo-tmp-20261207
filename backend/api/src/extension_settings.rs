//! Exposes extension installation, configuration, version history, rollback and removal requests.
//! `list_extensions`, `install_extension`, `configure_extension`,
//! `rollback_extension` and `uninstall_extension` are the main entry points.
//! It does not invoke arbitrary extension functions;
//! `kanto_runtime::extensions::settings` owns installation and permission rules.
use dioxus::prelude::*;
use kanto_contracts::extension_settings::*;
#[post("/api/settings/extensions/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_extensions(after: Option<String>) -> Result<ExtensionPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list(&principal, after.as_deref())
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = after;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/extensions/install", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn install_extension(request: InstallExtension) -> Result<ExtensionView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .install(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/extensions/configure", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn configure_extension(
    request: ConfigureExtension,
) -> Result<ExtensionView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .configure(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/extensions/versions", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn extension_versions(
    reference: ExtensionRef,
    before: Option<i64>,
) -> Result<ExtensionVersionPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .versions(&principal, &reference, before)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (reference, before);
        unreachable!("generated transport")
    }
}
#[post("/api/settings/extensions/rollback", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn rollback_extension(
    request: RollbackExtension,
) -> Result<ExtensionView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .rollback(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/extensions/uninstall", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn uninstall_extension(reference: ExtensionRef) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .uninstall(&caller, reference)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = reference;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/extensions/instructions", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn inspect_extension_instructions(
    reference: ExtensionRef,
) -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .inspect_instructions(&principal, &reference)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = reference;
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
async fn owner() -> Result<kanto_runtime::extensions::settings::ExtensionSettings, ServerFnError> {
    let store = crate::resources::store().await.map_err(error)?;
    Ok(kanto_runtime::extensions::settings::ExtensionSettings::new(
        store.database.clone(),
    ))
}
#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::extensions::settings::Failure;
    use kanto_runtime::identity::caller::CallerRevoked;
    let (code, message) = if error.is::<CallerRevoked>() {
        (403, error.to_string())
    } else if let Some(failure) = error.downcast_ref::<Failure>() {
        (
            match failure {
                Failure::Invalid | Failure::InvalidGrant | Failure::InvalidVersion => 400,
                Failure::NotFound => 404,
                Failure::Conflict => 409,
                Failure::Forbidden => 403,
            },
            failure.to_string(),
        )
    } else {
        (
            503,
            "Extension storage is unavailable. Your edits were kept; try again later.".into(),
        )
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}

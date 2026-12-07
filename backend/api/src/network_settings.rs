//! Exposes outbound network settings, proxy secret references and configuration checks.
//! `load_network_settings`, `save_network_settings` and `check_network_settings`
//! call the runtime network-settings owner with a verified user and revision.
//! It does not run probes directly or replace active provider sessions;
//! `kanto_runtime::configuration::network` owns settings validation and application.
use dioxus::prelude::*;
use kanto_contracts::network_settings::*;

#[post("/api/settings/network/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_network_settings() -> Result<NetworkSettingsView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner().await?.load(&principal).await.map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}
#[post("/api/settings/network/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_network_settings(
    request: SaveNetworkSettingsRequest,
) -> Result<NetworkSettingsView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .save(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/network/check", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn check_network_settings(expected_revision: i64) -> Result<NetworkCheck, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .check(&principal, expected_revision, now()?)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = expected_revision;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/network/user-agent/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_user_agent_settings() -> Result<UserAgentView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(|_| unavailable())?;
        kanto_runtime::configuration::network::user_agent::load(&store.database, &principal)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}
#[post("/api/settings/network/user-agent/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_user_agent_settings(
    request: SaveUserAgentSettings,
) -> Result<UserAgentView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::configuration::network::user_agent::save(
            &caller,
            request.expected_revision,
            request.settings,
            now()?,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}

#[cfg(feature = "server")]
async fn owner() -> Result<kanto_runtime::configuration::network::NetworkSettings, ServerFnError> {
    let store = crate::resources::store().await.map_err(|_| unavailable())?;
    let custody = crate::resources::credentials().map_err(|_| unavailable())?;
    Ok(kanto_runtime::configuration::network::NetworkSettings::new(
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
        message: "Couldn't confirm the network settings.".into(),
        details: None,
    }
}
#[cfg(feature = "server")]
fn public_error(error: kanto_runtime::credentials::named::Failure) -> ServerFnError {
    use kanto_runtime::credentials::named::Failure;
    let (code, message) = match error {
        Failure::Invalid => (
            400,
            "Network configuration is invalid or requests an unsupported transport.",
        ),
        Failure::Forbidden => (
            403,
            "Network configuration or the proxy credential is not authorized.",
        ),
        Failure::Conflict | Failure::SpaceNameTaken => (
            409,
            "Network settings changed. Reload and check your edits.",
        ),
        Failure::Unavailable => (503, "Couldn't confirm the network settings."),
    };
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

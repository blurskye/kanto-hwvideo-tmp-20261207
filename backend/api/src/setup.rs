//! Authenticated setup state and metadata-only writes.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::setup::{SetupDefaults, SetupOutcome, SetupState};
#[cfg(feature = "server")]
use kanto_runtime::identity::caller::AuthenticatedCaller;

#[post("/api/setup/status", caller: Extension<AuthenticatedCaller>)]
pub async fn setup_status() -> Result<SetupState, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::setup::status(&caller).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/setup/projects/suggest", caller: Extension<AuthenticatedCaller>)]
pub async fn suggest_project_folders(
) -> Result<Vec<kanto_contracts::setup::SuggestedProjectFolder>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::setup::suggest_project_folders(&caller)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/setup/complete", caller: Extension<AuthenticatedCaller>)]
pub async fn complete_setup(outcome: SetupOutcome) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(error)?;
        kanto_runtime::setup::set_outcome(&resources, &caller, Some(outcome))
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/setup/reset", caller: Extension<AuthenticatedCaller>)]
pub async fn reset_setup() -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(error)?;
        kanto_runtime::setup::set_outcome(&resources, &caller, None)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/setup/defaults", caller: Extension<AuthenticatedCaller>)]
pub async fn save_setup_defaults(defaults: SetupDefaults) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(error)?;
        kanto_runtime::setup::save_defaults(&resources, &caller, defaults)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[cfg(feature = "server")]
fn error(_: anyhow::Error) -> ServerFnError {
    ServerFnError::new("Couldn't update setup. Try again.")
}

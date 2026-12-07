//! Authenticated Settings for the separate model-only listener.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::model_serving::*;
#[cfg(feature = "server")]
use kanto_runtime::identity::caller::AuthenticatedCaller;

#[post("/api/settings/model-serving/load", caller: Extension<AuthenticatedCaller>)]
pub async fn model_serving() -> Result<ModelServingView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::model_serving::view(&caller)
            .await
            .map_err(refused)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[post("/api/settings/model-serving/save", caller: Extension<AuthenticatedCaller>)]
pub async fn save_model_serving(
    settings: ModelServingSettings,
) -> Result<ModelServingSettings, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::model_serving::save(&caller, settings)
            .await
            .map_err(refused)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[post("/api/settings/model-serving/keys/create", caller: Extension<AuthenticatedCaller>)]
pub async fn create_serving_key(
    request: CreateServingKey,
) -> Result<CreatedServingKey, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::model_serving::create_key(&caller, request)
            .await
            .map_err(refused)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[post("/api/settings/model-serving/keys/revoke", caller: Extension<AuthenticatedCaller>)]
pub async fn revoke_serving_key(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::model_serving::revoke_key(&caller, &id)
            .await
            .map_err(refused)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[cfg(feature = "server")]
fn refused(_: anyhow::Error) -> ServerFnError {
    ServerFnError::ServerError {
        code: 409,
        message: "Could not apply model serving settings. Refresh and check the selection.".into(),
        details: None,
    }
}

//! Exposes media preferences, available media models, foreground media operations and
//! inspection of saved media operations. `load_media_settings`, `save_media_settings`,
//! `media_choices`, `start_media_operation`, `cancel_media_operation`,
//! `inspect_media_operation` and `media_transcript` are the entry points. Runtime
//! configuration owns preferences and `kanto_runtime::providers::operations::media`
//! owns authorized media effects; this module only maps the public calls onto them.
use dioxus::prelude::*;
use kanto_contracts::media_settings::*;
#[post("/api/settings/media/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_media_settings() -> Result<MediaSettingsView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(|_| unavailable())?;
        kanto_runtime::configuration::media_settings::load(&resources.store.database, &principal)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/settings/media/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_media_settings(
    request: SaveMediaSettings,
) -> Result<MediaSettingsView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::configuration::media_settings::save(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/media/choices", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn media_choices() -> Result<MediaChoices, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(|_| unavailable())?;
        kanto_runtime::providers::operations::media::choices(&resources.store.database, &principal)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/media/inspect", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn inspect_media_operation(
    request: MediaOperationRequest,
) -> Result<Option<MediaOperationView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        match owner()?.inspect(&principal, &request.operation_id).await {
            Ok(view) => Ok(Some(view)),
            Err(kanto_runtime::configuration::media_settings::Failure::NotAccepted) => Ok(None),
            Err(error) => Err(public_error(error)),
        }
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/media/transcript", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn media_transcript(
    request: MediaOperationRequest,
) -> Result<TranscriptionResult, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()?
            .transcript(&principal, &request.operation_id)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
/// Starts a foreground operation the user asked for. The call returns once the
/// operation has settled, or with its unknown state; it is never resent.
#[post("/api/media/start", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn start_media_operation(
    request: MediaIntent,
) -> Result<MediaOperationView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(|_| unavailable())?;
        kanto_runtime::providers::operations::media::foreground::start_owned(
            &resources, caller.0, request,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
/// Turns a short composer recording into text with the saved transcription model. No
/// chat is needed and the clip is not kept.
#[post("/api/media/dictate", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn dictate(request: Dictation) -> Result<DictationResult, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(|_| unavailable())?;
        kanto_runtime::providers::operations::media::dictation::dictate_owned(
            &resources, caller.0, request,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/media/cancel", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn cancel_media_operation(
    request: MediaOperationRequest,
) -> Result<MediaCancellation, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let operation = match owner()?.cancel(&caller, &request.operation_id).await {
            Ok(view) => Some(view),
            Err(kanto_runtime::configuration::media_settings::Failure::NotAccepted) => None,
            Err(error) => return Err(public_error(error)),
        };
        Ok(MediaCancellation {
            operation_id: request.operation_id,
            operation,
        })
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[cfg(feature = "server")]
fn owner() -> Result<kanto_runtime::providers::operations::media::MediaEffects, ServerFnError> {
    let resources = crate::resources::current().map_err(|_| unavailable())?;
    Ok(
        kanto_runtime::providers::operations::media::MediaEffects::new(
            resources.store.database.clone(),
            resources.credentials,
            resources.handles.blobs,
            resources.data_dir,
        ),
    )
}
#[cfg(feature = "server")]
fn unavailable() -> ServerFnError {
    public_error(kanto_runtime::configuration::media_settings::Failure::Unavailable)
}
#[cfg(feature = "server")]
fn public_error(error: kanto_runtime::configuration::media_settings::Failure) -> ServerFnError {
    use kanto_runtime::configuration::media_settings::Failure;
    let code = match error {
        Failure::Invalid | Failure::PoolAlias | Failure::TimestampsUnsupported => 400,
        Failure::Forbidden | Failure::Authentication => 403,
        Failure::RateLimited => 429,
        Failure::Conflict | Failure::NotAccepted => 409,
        Failure::Unsupported => 422,
        Failure::Unavailable | Failure::Unknown => 503,
    };
    ServerFnError::ServerError {
        code,
        message: error.to_string(),
        details: None,
    }
}

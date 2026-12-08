//! Revision-bound editor ingress shared by HTTP, Iroh and verified in-process calls.
//! There is intentionally no fallback to the legacy unconditional file writer.
#[cfg(feature = "server")]
use crate::auth::http::ContinuationAuthority;
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::projects::editor::{FileSnapshot, FileTarget, SaveFile, SaveOutcome};
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

#[post("/api/projects/editor/open", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn open_file(target: FileTarget) -> Result<FileSnapshot, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        let projects = super::service().await?;
        let continuation = live_authority(continuation.0);
        #[cfg(test)]
        let continuation = tests::pause_before_disclosure(continuation);
        kanto_runtime::projects::editor::open(&projects, &principal, target, continuation)
            .await
            .map_err(super::file_error)
    }
    #[cfg(not(all(feature = "server", unix)))]
    Err(ServerFnError::new(
        "Revision-bound editor files require a supported Unix runtime.",
    ))
}

#[post("/api/projects/editor/save", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn save_file(request: SaveFile) -> Result<SaveOutcome, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        let resources = crate::resources::current().map_err(super::error)?;
        let continuation = live_authority(continuation.0);
        let request = kanto_runtime::projects::editor::ValidatedSaveFile::new(request)
            .map_err(super::file_error)?;
        kanto_runtime::projects::editor::save(&resources, &principal, request, continuation)
            .await
            .map_err(super::file_error)
    }
    #[cfg(not(all(feature = "server", unix)))]
    Err(ServerFnError::new(
        "Revision-bound editor files require a supported Unix runtime.",
    ))
}

#[cfg(all(feature = "server", unix))]
fn live_authority(
    captured: ContinuationAuthority,
) -> kanto_runtime::projects::effect::LiveAuthority {
    std::sync::Arc::new(move || {
        let captured = captured.clone();
        Box::pin(async move { captured.revalidate().await })
    })
}

#[cfg(all(test, feature = "server", unix))]
mod tests;

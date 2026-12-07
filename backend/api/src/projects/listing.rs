//! One registered listing route shared by HTTP, Iroh and SSR dispatch.
#[cfg(feature = "server")]
use crate::auth::http::ContinuationAuthority;
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::projects::file_tree::{DirectoryListing, ListDirectory};
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

#[post("/api/projects/files/list", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn list_directory(request: ListDirectory) -> Result<DirectoryListing, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        let resources = crate::resources::current().map_err(super::error)?;
        let captured = continuation.0;
        let continuation: kanto_runtime::projects::effect::LiveAuthority =
            std::sync::Arc::new(move || {
                let captured = captured.clone();
                Box::pin(async move { captured.revalidate().await })
            });
        kanto_runtime::projects::listing::list(&resources, &principal, request, continuation)
            .await
            .map_err(super::file_error)
    }
    #[cfg(not(all(feature = "server", unix)))]
    Err(ServerFnError::new(
        "Project file listing requires a supported Unix runtime.",
    ))
}
#[cfg(all(test, feature = "server", unix))]
mod tests;

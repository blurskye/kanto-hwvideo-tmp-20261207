//! Exposes attachment upload, listing, preview, reading, claiming and removal requests.
//! Listing, preview and reads pass the verified user and installed resources to the runtime.
//! It does not implement attachment access rules or blob storage;
//! `kanto_runtime::attachments` owns those behaviors.
#[cfg(feature = "server")]
use base64::{engine::general_purpose::STANDARD, Engine as _};
use dioxus::prelude::*;
pub use kanto_contracts::attachments::*;
#[cfg(feature = "server")]
pub(crate) mod media;
#[cfg(all(test, feature = "server", unix))]
mod tests;
pub mod transfers;

#[cfg(feature = "server")]
async fn service_context() -> Result<crate::resources::RuntimeResources, ServerFnError> {
    crate::resources::current().map_err(public_error)
}

#[post("/api/attachments/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_attachments(
    project_directory_id: String,
    after: Option<String>,
) -> Result<Vec<Attachment>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = service_context().await?;
        kanto_runtime::attachments::service::list(
            &resources.store.database,
            &principal,
            &project_directory_id,
            after.as_deref(),
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/directory", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn attachment_directory(id: String) -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = service_context().await?;
        kanto_runtime::attachments::service::directory(&resources.store.database, &principal, &id)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}

#[post("/api/attachments/preview", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn preview_attachment(
    project_directory_id: String,
    id: String,
    expanded: Option<bool>,
) -> Result<AttachmentPreview, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = service_context().await?;
        kanto_runtime::attachments::service::preview(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles.blobs,
            &principal,
            &project_directory_id,
            &id,
            expanded.unwrap_or(false),
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/read", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn read_attachment(
    project_directory_id: String,
    id: String,
    offset: u64,
) -> Result<AttachmentChunk, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = service_context().await?;
        let (total, bytes) = kanto_runtime::attachments::service::read_bytes(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles.blobs,
            &principal,
            &project_directory_id,
            &id,
            offset,
        )
        .await
        .map_err(public_error)?;
        Ok(AttachmentChunk {
            id,
            offset,
            total,
            data_base64: STANDARD.encode(bytes),
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/retire", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn retire_attachment(
    project_directory_id: String,
    id: String,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::attachments::service::retire(&caller, &project_directory_id, &id)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/claim", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn claim_attachment(
    project_directory_id: String,
    id: String,
) -> Result<Attachment, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = service_context().await?;
        kanto_runtime::attachments::service::claim(
            &resources.store.database,
            &principal,
            &project_directory_id,
            &id,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
/// Repository failure markers are shared with the runtime owner so repository
/// errors and this transport mapping stay one type.
#[cfg(feature = "server")]
pub(crate) use kanto_runtime::attachments::Failure;
#[cfg(feature = "server")]
fn public_error(error: anyhow::Error) -> ServerFnError {
    let (code, message) = match error.downcast_ref::<Failure>() {
        Some(Failure::Forbidden) => (403, "Attachment access is not authorized."),
        Some(Failure::Invalid) => (
            400,
            "Attachment input, media or payload exceeds supported bounds.",
        ),
        None => (
            503,
            "Couldn't confirm the file change. Check saved files before trying again.",
        ),
    };
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

#[post("/api/attachments/copy", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn copy_attachment(request: CopyAttachment) -> Result<Attachment, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = service_context().await?;
        kanto_runtime::attachments::service::copy(&resources, &caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}

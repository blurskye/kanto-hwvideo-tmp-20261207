//! Thin ingress for the runtime-owned transfer assembler.
use super::*;

#[post("/api/attachments/start", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn start_upload(request: UploadStart) -> Result<UploadProgress, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        resources
            .store
            .attachment_uploads
            .start(&resources, &caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/append", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn append_upload(
    project_directory_id: String,
    id: String,
    offset: u64,
    data_base64: String,
) -> Result<UploadProgress, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        resources
            .store
            .attachment_uploads
            .append(
                &resources,
                &caller,
                &project_directory_id,
                &id,
                offset,
                &data_base64,
            )
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/finish", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn finish_upload(
    project_directory_id: String,
    id: String,
) -> Result<Attachment, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        resources
            .store
            .attachment_uploads
            .finish(&resources, &caller, &project_directory_id, &id)
            .await
            .map_err(|error| {
                if error.is::<kanto_runtime::attachments::uploads::FinishRetry>() {
                    return ServerFnError::ServerError {
                        code: 507,
                        message: "Couldn't save the file yet.".into(),
                        details: None,
                    };
                }
                public_error(error)
            })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
#[post("/api/attachments/cancel", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn cancel_upload(project_directory_id: String, id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        resources
            .store
            .attachment_uploads
            .cancel(&resources, &caller, &project_directory_id, &id)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}

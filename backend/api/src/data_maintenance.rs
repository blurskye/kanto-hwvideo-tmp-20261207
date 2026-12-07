//! Exposes storage usage, retention, cleanup, backup, import and diagnostic requests.
//! `storage_usage`, `preview_cleanup`, `apply_cleanup`, `export_backup` and
//! `apply_import` capture the caller's session and pass it to the maintenance owner.
//! It does not perform cleanup or backup itself;
//! `kanto_runtime::storage::maintenance` owns those operations and preservation checks.
use dioxus::prelude::*;
use kanto_contracts::data_maintenance::*;

#[cfg(feature = "server")]
async fn owner(
    authority: crate::auth::http::ContinuationAuthority,
) -> Result<
    (
        kanto_runtime::storage::maintenance::Maintenance,
        crate::auth::http::ContinuationAuthority,
    ),
    ServerFnError,
> {
    authority
        .revalidate()
        .await
        .map_err(|_| ServerFnError::ServerError {
            code: 401,
            message: "Your session expired. Sign in again.".into(),
            details: None,
        })?;
    let resources = crate::resources::current().map_err(public_error)?;
    let default = resources.data_dir.join("blobs").display().to_string();
    let root = resources
        .credential_store
        .effective_setting("KANTO_STORAGE_PATH", &default)
        .map_err(public_error)?
        .value;
    Ok((
        kanto_runtime::storage::maintenance::Maintenance::new(
            resources.store.database,
            kanto_runtime::storage::maintenance::MaintenanceRoots {
                local_files: root.into(),
                data_dir: resources.data_dir,
            },
        ),
        authority,
    ))
}
#[cfg(feature = "server")]
impl kanto_runtime::storage::maintenance::MaintenanceAuthority
    for crate::auth::http::ContinuationAuthority
{
    async fn revalidate(&self) -> anyhow::Result<()> {
        crate::auth::http::ContinuationAuthority::revalidate(self).await
    }
}
#[cfg(feature = "server")]
pub(crate) fn public_error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::storage::maintenance::Failure;
    let (code, message) = match error.downcast_ref::<Failure>() {
        Some(failure) => (
            match failure {
                Failure::Forbidden => 403,
                Failure::Conflict | Failure::Cancelled => 409,
                Failure::Expired => 410,
                Failure::ActiveWork => 423,
                Failure::Invalid
                | Failure::Bounds
                | Failure::Verification
                | Failure::AgentLimit
                | Failure::ConfigurationSize => 400,
                Failure::Busy => 429,
            },
            failure.to_string(),
        ),
        None => (
            503,
            "Couldn't confirm the cleanup. Check the result before running it again.".into(),
        ),
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}
macro_rules! read_operation {
    ($name:ident,$path:literal,$method:ident,$result:ty)=>{
        #[post($path, principal:dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, continuation:dioxus::server::axum::Extension<crate::auth::http::ContinuationAuthority>)]
        pub async fn $name()->Result<$result,ServerFnError> {
            #[cfg(feature="server")]
            {
                let (owner,authority)=owner(continuation.0).await?;
                let value=owner.$method(&principal).await.map_err(public_error)?;
                authority.revalidate().await.map_err(public_error)?;
                return Ok(value);
            }
            #[cfg(not(feature="server"))]
            unreachable!("generated authenticated transport")
        }
    };
}
macro_rules! write_operation {
    ($name:ident,$path:literal,$method:ident,$request:ty,$result:ty)=>{
        #[post($path, principal:dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, continuation:dioxus::server::axum::Extension<crate::auth::http::ContinuationAuthority>)]
        pub async fn $name(request:$request)->Result<$result,ServerFnError> {
            #[cfg(feature="server")]
            {
                let (owner,authority)=owner(continuation.0).await?;
                return owner.$method(&principal,request,&authority).await.map_err(public_error);
            }
            #[cfg(not(feature="server"))]
            {let _=request;unreachable!("generated authenticated transport")}
        }
    };
}
read_operation!(
    storage_usage,
    "/api/data-maintenance/usage",
    usage,
    StorageUsageView
);
write_operation!(
    save_retention,
    "/api/data-maintenance/retention/save",
    save_retention,
    SaveRetentionRequest,
    RetentionPolicy
);
write_operation!(
    preview_cleanup,
    "/api/data-maintenance/cleanup/preview",
    preview_cleanup,
    CleanupPreviewRequest,
    CleanupPreview
);
write_operation!(
    apply_cleanup,
    "/api/data-maintenance/cleanup/apply",
    apply_cleanup,
    ApplyCleanupRequest,
    CleanupResult
);
write_operation!(
    cancel_cleanup,
    "/api/data-maintenance/cleanup/cancel",
    cancel_cleanup,
    ApplyCleanupRequest,
    CleanupResult
);
write_operation!(
    export_backup,
    "/api/data-maintenance/backup/export",
    export,
    ExportRequest,
    PortableBackup
);
write_operation!(
    preview_import,
    "/api/data-maintenance/import/preview",
    preview_import,
    ImportPreviewRequest,
    ImportPreview
);
write_operation!(
    apply_import,
    "/api/data-maintenance/import/apply",
    apply_import,
    ApplyImportRequest,
    Option<ImportResult>
);
write_operation!(
    cancel_import,
    "/api/data-maintenance/import/cancel",
    cancel_import,
    ApplyImportRequest,
    ImportResult
);
#[post("/api/data-maintenance/diagnostics", principal:dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, state:dioxus::server::axum::Extension<crate::auth::http::HttpState>, continuation:dioxus::server::axum::Extension<crate::auth::http::ContinuationAuthority>)]
pub async fn diagnostics_bundle() -> Result<DiagnosticsView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let runtime_id = state.runtime_id.clone();
        let (owner, authority) = owner(continuation.0).await?;
        let value = owner
            .diagnostics(&principal, &runtime_id)
            .await
            .map_err(public_error)?;
        authority.revalidate().await.map_err(public_error)?;
        return Ok(value);
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    #[test]
    fn public_errors_never_return_raw_driver_urls_bodies_or_keys() {
        let value = public_error(anyhow::anyhow!(
            "https://reader:credential@private.test/?api_key=secret body=protected"
        ));
        let rendered = value.to_string();
        assert!(!rendered.contains("credential"));
        assert!(!rendered.contains("private.test"));
        assert!(!rendered.contains("protected"));
    }
}

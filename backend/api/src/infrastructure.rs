//! Reports effective storage and memory-index settings without exposing credentials.
use dioxus::prelude::*;
pub use kanto_contracts::infrastructure::InfrastructureSettings;

#[post("/api/infrastructure/settings", principal:dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_infrastructure_settings() -> Result<InfrastructureSettings, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let owner = maintenance(&principal).await?;
        return load_inner(&owner, &principal).await;
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[cfg(feature = "server")]
async fn maintenance(
    principal: &kanto_runtime::identity::Principal,
) -> Result<kanto_runtime::storage::maintenance::Maintenance, ServerFnError> {
    let resources = crate::resources::current().map_err(safe_error)?;
    crate::configuration::authorized(principal.user_id()).await?;
    Ok(kanto_runtime::storage::maintenance::Maintenance::new(
        resources.store.database,
        kanto_runtime::storage::maintenance::MaintenanceRoots {
            local_files: resources.data_dir.join("blobs"),
            data_dir: resources.data_dir,
        },
    ))
}
#[cfg(feature = "server")]
async fn load_inner(
    owner: &kanto_runtime::storage::maintenance::Maintenance,
    principal: &kanto_runtime::identity::Principal,
) -> Result<InfrastructureSettings, ServerFnError> {
    let credential_store = crate::resources::credential_store().map_err(safe_error)?;
    let data_dir = crate::resources::data_dir().map_err(safe_error)?;
    let default = data_dir.join("blobs").display().to_string();
    let (_, database_source) =
        kanto_runtime::storage::installed::database_url_and_source(&data_dir, &credential_store)
            .map_err(safe_error)?;
    let storage = credential_store
        .effective_setting("KANTO_STORAGE_KIND", "embedded")
        .map_err(safe_error)?;
    let path = credential_store
        .effective_setting("KANTO_STORAGE_PATH", &default)
        .map_err(safe_error)?;
    let vector = credential_store
        .effective_setting("KANTO_VECTOR_KIND", "edge")
        .map_err(safe_error)?;
    let (revision, write_state) = owner
        .infrastructure_revision(principal)
        .await
        .map_err(safe_error)?;
    Ok(InfrastructureSettings {
        database_kind: "sqlite".into(),
        database_source: source_label(database_source).into(),
        storage_kind: if storage.value == "embedded" {
            "embedded"
        } else {
            "unsupported"
        }
        .into(),
        storage_source: source_label(storage.source).into(),
        storage_path: path.value,
        vector_kind: if vector.value == "edge" {
            vector.value
        } else {
            "unsupported".into()
        },
        vector_source: source_label(vector.source).into(),
        storage_path_source: source_label(path.source).into(),
        revision,
        write_state,
    })
}
#[cfg(feature = "server")]
fn source_label(source: kanto_runtime::credentials::store::ValueSource) -> &'static str {
    use kanto_runtime::credentials::store::ValueSource;
    match source {
        ValueSource::Environment => "environment",
        ValueSource::Default => "default",
    }
}
#[cfg(feature = "server")]
fn safe_error(error: impl std::fmt::Display) -> ServerFnError {
    // Never stringify a credential store, driver, protected URL or upstream error.
    let _ = error;
    ServerFnError::new("Couldn't read the storage settings.")
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    #[test]
    fn errors_do_not_return_credentials() {
        let error = safe_error("https://u:secret@host.test raw-protected-body").to_string();
        assert!(!error.contains("secret"));
        assert!(!error.contains("host.test"));
        assert!(!error.contains("raw-protected-body"));
    }
}

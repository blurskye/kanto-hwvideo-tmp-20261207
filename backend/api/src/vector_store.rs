//! Exposes vector-search backend status from the current runtime's settings.
//! It does not implement vector storage, indexing or search;
//! `kanto_runtime::memory::vector_store` owns those behaviors.
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
pub use kanto_contracts::memory::VectorBackendStatus;

#[post("/api/vectors/status")]
pub async fn vector_backend_status() -> Result<VectorBackendStatus, ServerFnError> {
    let credential_store = current_credential_store()?;
    kanto_runtime::memory::vector_store::backend_status(&credential_store).map_err(server_error)
}

#[cfg(feature = "server")]
fn current_credential_store(
) -> Result<kanto_runtime::credentials::store::CredentialStore, ServerFnError> {
    crate::resources::credential_store().map_err(server_error)
}

#[cfg(feature = "server")]
fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}

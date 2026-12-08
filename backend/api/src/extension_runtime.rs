//! Exposes a summary of installed extension manifests under the runtime's extension directory.
//! `list_installed_extensions` uses the runtime's `ExtensionSettings` to load those summaries.
//! It does not offer arbitrary WebAssembly invocation; extension settings use
//! `extension_settings` and tool execution follows runtime policy.
use dioxus::prelude::*;
use kanto_contracts::extensions::InstalledExtensionSummary;
fn retired() -> ServerFnError {
    ServerFnError::ServerError {
        code: 503,
        message: "Extension inventory is unavailable.".into(),
        details: None,
    }
}
#[post("/api/extensions/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_installed_extensions() -> Result<Vec<InstalledExtensionSummary>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(|_| retired())?;
        kanto_runtime::extensions::settings::ExtensionSettings::new(store.database.clone())
            .bootstrap_manifests(&principal)
            .await
            .map_err(|_| retired())
    }
    #[cfg(not(feature = "server"))]
    {
        unreachable!("generated transport")
    }
}

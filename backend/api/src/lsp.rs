//! Exposes administrator registration and listing of trusted language-server configurations.
//! `register_lsp_server` and `list_lsp_servers` use the runtime's protected registry.
//! Authorized document operations belong to `projects::language`.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
pub use kanto_contracts::lsp::*;
pub use kanto_contracts::projects::language::TrustedServerView;
#[cfg(feature = "server")]
use kanto_runtime::{identity::Principal, integrations::lsp};

#[post("/api/lsp/register", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn register_lsp_server(
    config: LspServerConfig,
    if_absent: Option<bool>,
) -> Result<LspResult, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let result = if if_absent == Some(true) {
            lsp::register_server_if_absent(&caller, config).await
        } else {
            lsp::register_server(&caller, config).await
        };
        return result.map_err(error);
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls authenticated backend")
}
#[post("/api/lsp/list-servers", principal: Extension<Principal>)]
pub async fn list_lsp_servers() -> Result<Vec<TrustedServerView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(ServerFnError::new("LSP configuration is not authorized."));
        }
        let servers = kanto_runtime::integrations::lsp::read_registry(
            &crate::resources::data_dir().map_err(error)?,
        )
        .map_err(error)?;
        // A safe view cannot be round-tripped to overwrite protected fields.
        return Ok(servers
            .into_iter()
            .map(|server| TrustedServerView {
                configured_arguments: !server.args.is_empty(),
                configured_environment: !server.env.is_empty(),
                id: server.id,
                language_id: server.language_id,
                command: server.command,
                file_extensions: server.file_extensions,
            })
            .collect());
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls authenticated backend")
}
/// The servers the editor offers, with where each one is installed on this daemon's machine.
#[post("/api/lsp/known-servers", principal: Extension<Principal>)]
pub async fn list_known_lsp_servers() -> Result<Vec<KnownLspServer>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(ServerFnError::new("LSP configuration is not authorized."));
        }
        return Ok(kanto_runtime::integrations::lsp::known_servers());
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls authenticated backend")
}
#[cfg(feature = "server")]
fn error(_: anyhow::Error) -> ServerFnError {
    ServerFnError::new("LSP registry operation failed; check trusted server configuration and protected runtime storage.")
}

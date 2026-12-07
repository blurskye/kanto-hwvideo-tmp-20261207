//! Exposes saved MCP server settings, tool discovery and discovery-status requests.
//! `list_mcp_settings`, `save_mcp_settings`, `configure_mcp_settings`,
//! `discover_mcp_settings` and `inspect_mcp_discovery` are the main entry points.
//! It does not implement MCP sessions or invoke arbitrary tools;
//! `kanto_runtime::integrations::mcp` owns transport, discovery and invocation.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::{
    extract::{rejection::JsonRejection, Extension},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use kanto_contracts::mcp_settings::*;
#[post("/api/settings/mcp/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_mcp_settings(after: Option<String>) -> Result<McpPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list(&principal, after.as_deref())
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = after;
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
#[derive(serde::Deserialize)]
pub(crate) struct SaveBody {
    request: SaveMcpServer,
}

#[cfg(feature = "server")]
pub(crate) async fn save_mcp_settings(
    Extension(caller): Extension<kanto_runtime::identity::caller::AuthenticatedCaller>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    body: Result<Json<SaveBody>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => {
            let status = if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return save_refusal(status, "Invalid MCP server settings.");
        }
    };
    match settings(resources).save(&caller, body.request).await {
        Ok(saved) => Json(saved).into_response(),
        Err(error) => match self::error(error) {
            ServerFnError::ServerError { code, message, .. } => save_refusal(
                StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                &message,
            ),
            _ => save_refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Couldn't save MCP settings.",
            ),
        },
    }
}

#[cfg(feature = "server")]
fn save_refusal(status: StatusCode, message: &str) -> Response {
    let code = status.as_u16();
    let error = ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    };
    // Match the generated Dioxus error envelope without exposing extractor details.
    let body = serde_json::json!({
        "code": code,
        "message": error.to_string(),
        "data": error,
    });
    (status, Json(body)).into_response()
}
#[post("/api/settings/mcp/import", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn import_mcp_settings(
    request: ImportMcpServers,
) -> Result<Vec<McpServerView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner().await?.import(&caller, request).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}

#[post("/api/settings/mcp/configure", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn configure_mcp_settings(
    request: ConfigureMcpServer,
) -> Result<McpServerView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .configure(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/mcp/discover", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn discover_mcp_settings(
    request: DiscoverMcpTools,
) -> Result<McpServerView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .discover(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/mcp/remove", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn remove_mcp_settings(reference: McpRef) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .remove(&caller, reference)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = reference;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/mcp/discovery", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn inspect_mcp_discovery(
    operation_id: String,
) -> Result<Option<McpDiscoveryView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .discovery(&principal, &operation_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = operation_id;
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
async fn owner() -> Result<kanto_runtime::integrations::mcp::settings::McpSettings, ServerFnError> {
    let resources = crate::resources::current().map_err(error)?;
    Ok(settings(resources))
}
#[cfg(feature = "server")]
fn settings(
    resources: crate::resources::RuntimeResources,
) -> kanto_runtime::integrations::mcp::settings::McpSettings {
    kanto_runtime::integrations::mcp::settings::McpSettings::new(
        resources.store.database,
        resources.credentials,
        resources.handles.mcp_stdio,
        resources.data_dir,
    )
}
#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::integrations::mcp::settings::{Failure, RevisionConflict};

    let (code, message) = match error.downcast_ref::<Failure>() {
        Some(Failure::Invalid) => (400, error.to_string()),
        Some(Failure::Forbidden) => (403, error.to_string()),
        Some(Failure::Unconfirmed) => (503, error.to_string()),
        None if error.is::<RevisionConflict>() => (409, RevisionConflict.to_string()),
        None => (503, "Couldn't load MCP settings.".into()),
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}

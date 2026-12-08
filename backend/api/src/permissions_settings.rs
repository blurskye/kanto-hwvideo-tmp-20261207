//! Exposes administrator reads and revision-checked updates of saved tool-access rules.
//! `load_tool_policy` and `save_tool_policy` call the runtime's `ToolPolicies` owner.
//! It does not authorize or execute individual tool calls;
//! `kanto_runtime::policy` and `kanto_runtime::tools` enforce those decisions.
use dioxus::prelude::*;
use kanto_contracts::tools::policy::*;
#[post("/api/settings/permissions/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_tool_policy() -> Result<ToolPolicyView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner().await?.load(&principal).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        unreachable!("generated transport")
    }
}
#[post("/api/settings/permissions/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_tool_policy(request: SaveToolPolicy) -> Result<ToolPolicyView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner().await?.save(&caller, request).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
async fn owner() -> Result<kanto_runtime::policy::settings::ToolPolicies, ServerFnError> {
    let store = crate::resources::store().await.map_err(error)?;
    Ok(kanto_runtime::policy::settings::ToolPolicies::new(
        store.database.clone(),
    ))
}
#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    if error.is::<kanto_runtime::policy::settings::InvalidToolPolicy>() {
        return ServerFnError::ServerError {
            code: 400,
            message: "Check the tool restrictions and try again.".into(),
            details: None,
        };
    }
    ServerFnError::ServerError {
        code: if error.is::<kanto_runtime::policy::settings::ToolPolicyRevisionConflict>() {
            409
        } else {
            503
        },
        message:
            "Couldn't confirm the tool permissions. Your edits were kept; reload and try again."
                .into(),
        details: None,
    }
}

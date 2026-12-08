//! Exposes revision-checked machine configuration reads, writes and operation-status requests.
//! `load_configuration`, `save_configuration`, `submit_configuration_operation`
//! and `configuration_operation_status` verify the caller and map runtime results.
//! It does not prepare agent runs or store provider secrets;
//! `kanto_runtime::configuration`, `runs` and `credentials` own the underlying rules.
use dioxus::prelude::*;
pub use kanto_contracts::configuration::*;
use kanto_contracts::providers::model_rules::ModelRulesSnapshot;
#[cfg(all(test, feature = "server", unix))]
mod tests;

#[post("/api/app/configuration/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_configuration() -> Result<Configuration, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = authorized(principal.user_id()).await?;
        kanto_runtime::configuration::service::load(&store.database, &principal)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}
#[post("/api/app/configuration/save", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_configuration(
    configuration: Configuration,
) -> Result<Configuration, ServerFnError> {
    #[cfg(feature = "server")]
    {
        // Caller is backend-only proof minted by actual HTTP/ApplicationRpc
        // authentication (also used by the SSR router), never public intent.
        let resources = crate::resources::current().map_err(public_error)?;
        if caller.principal() != &*principal || !caller.runtime_matches(&resources) {
            return Err(ServerFnError::ServerError {
                code: 403,
                message: "Configuration caller does not match this runtime request.".into(),
                details: None,
            });
        }
        kanto_runtime::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = configuration;
        unreachable!("generated transport")
    }
}
#[post("/api/app/configuration/agents/delete-preview", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn preview_agent_deletion(id: String) -> Result<AgentDeletion, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = authorized(principal.user_id()).await?;
        kanto_runtime::configuration::service::preview_agent_deletion(
            &store.database,
            &principal,
            &id,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = id;
        unreachable!("generated transport")
    }
}

#[post("/api/app/configuration/agents/delete", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn delete_agent(request: DeleteAgent) -> Result<DeletedAgent, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        authorized(caller.principal().user_id()).await?;
        kanto_runtime::configuration::service::delete_agent(&resources, &caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}

/// Read only the model rules and their edit revision.
#[post("/api/app/model-rules/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_model_rules() -> Result<ModelRulesSnapshot, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = authorized(principal.user_id()).await?;
        let configuration =
            kanto_runtime::configuration::service::load(&store.database, &principal)
                .await
                .map_err(public_error)?;
        Ok(ModelRulesSnapshot {
            revision: configuration.revision,
            rules: configuration.preferences.model_rules,
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// Replace the sparse rules at the observed revision. Omitted fields inherit.
#[post("/api/app/model-rules/save", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_model_rules(
    snapshot: ModelRulesSnapshot,
) -> Result<ModelRulesSnapshot, ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::configuration::service;
        let resources = crate::resources::current().map_err(public_error)?;
        if caller.principal() != &*principal || !caller.runtime_matches(&resources) {
            return Err(original_error(
                403,
                "This request is for a different machine.",
            ));
        }
        caller.verify().await.map_err(public_error)?;
        let mut configuration = service::load(&resources.store.database, &principal)
            .await
            .map_err(public_error)?;
        if configuration.revision != snapshot.revision {
            return Err(public_error(service::Failure::Conflict.into()));
        }
        configuration.preferences.model_rules = snapshot.rules;
        let saved = service::save_verified(&resources, &caller, configuration)
            .await
            .map_err(public_error)?;
        Ok(ModelRulesSnapshot {
            revision: saved.revision,
            rules: saved.preferences.model_rules,
        })
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = snapshot;
        unreachable!("generated transport")
    }
}

/// Frontends submit once, then read only this original reference after ACK loss.
#[post("/api/app/configuration/operations/submit", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>, state: dioxus::server::axum::Extension<crate::auth::http::HttpState>)]
pub async fn submit_configuration_operation(
    submitted: operations::SubmitConfigurationOperation,
) -> Result<operations::ConfigurationOperationStatus, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        if caller.principal() != &*principal
            || !caller.runtime_matches(&resources)
            || state.data_dir != resources.data_dir
            || state.runtime_id != submitted.reference.runtime_id
        {
            return Err(original_error(
                403,
                "This request is for a different machine.",
            ));
        }
        kanto_runtime::configuration::service::original::submit(
            &resources,
            &caller,
            &state.runtime_id,
            submitted,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = submitted;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

/// No new write/admission/preparation is performed by a status observation.
#[post("/api/app/configuration/operations/status", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>, state: dioxus::server::axum::Extension<crate::auth::http::HttpState>)]
pub async fn configuration_operation_status(
    reference: operations::ConfigurationOperationReference,
) -> Result<operations::ConfigurationOperationStatus, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(public_error)?;
        if caller.principal() != &*principal
            || !caller.runtime_matches(&resources)
            || state.data_dir != resources.data_dir
            || state.runtime_id != reference.runtime_id
        {
            return Err(original_error(
                403,
                "This request is for a different machine.",
            ));
        }
        kanto_runtime::configuration::service::original::status(
            &resources,
            &caller,
            &state.runtime_id,
            reference,
        )
        .await
        .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = reference;
        Err(ServerFnError::new("Backend unavailable."))
    }
}
#[cfg(feature = "server")]
fn original_error(code: u16, message: &str) -> ServerFnError {
    if let Ok(status) = dioxus::fullstack::StatusCode::from_u16(code) {
        dioxus::fullstack::FullstackContext::commit_http_status(status, Some(message.to_owned()));
    }
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

#[cfg(feature = "server")]
pub(crate) async fn authorized(
    principal: &str,
) -> Result<kanto_runtime::storage::installed::DurableStore, ServerFnError> {
    let store = crate::resources::store().await.map_err(public_error)?;
    if store
        .identity()
        .user_role(principal)
        .await
        .map_err(public_error)?
        .as_deref()
        != Some("admin")
    {
        return Err(ServerFnError::ServerError {
            code: 403,
            message: "Machine configuration requires an enabled administrator.".into(),
            details: None,
        });
    }
    Ok(store)
}
#[cfg(feature = "server")]
fn public_error(error: anyhow::Error) -> ServerFnError {
    if error.is::<kanto_runtime::configuration::service::original::ReferenceConflict>() {
        return original_error(
            409,
            "This change conflicts with an earlier one. Reload and try again.",
        );
    }
    let (code, message) =
        match error.downcast_ref::<kanto_runtime::configuration::service::Failure>() {
            Some(kanto_runtime::configuration::service::Failure::Conflict) => (
                409,
                "Settings changed on the machine. Reload and check your edits.",
            ),
            Some(kanto_runtime::configuration::service::Failure::Invalid) => {
                return original_error(
                    400,
                    "Configuration is invalid or exceeds its supported bounds.",
                );
            }
            Some(kanto_runtime::configuration::service::Failure::AgentMissing) => {
                (404, "Agent not found.")
            }
            Some(kanto_runtime::configuration::service::Failure::NoAgentSuccessor) => {
                (409, "No other main agent can take over.")
            }
            None => (503, "Couldn't confirm the settings change."),
        };
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

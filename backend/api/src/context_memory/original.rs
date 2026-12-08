//! Typed ingress; actual auth middleware supplies caller and installed identity.
use dioxus::prelude::*;
use kanto_contracts::memory::operations::*;
#[cfg(all(test, feature = "server", unix))]
mod tests;

#[post("/api/settings/context/memory/operations/submit", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>, state: dioxus::server::axum::Extension<crate::auth::http::HttpState>)]
pub async fn submit_memory_operation(
    submitted: SubmitMemoryOperation,
) -> Result<MemoryOperationStatus, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(failure)?;
        verify(&resources, &principal, &caller, &state)?;
        kanto_runtime::memory::service::original::submit(
            &resources,
            &caller,
            &state.runtime_id,
            submitted,
        )
        .await
        .map_err(failure)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = submitted;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/context/memory/operations/status", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>, state: dioxus::server::axum::Extension<crate::auth::http::HttpState>)]
pub async fn memory_operation_status(
    reference: MemoryOperationReference,
) -> Result<MemoryOperationStatus, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(failure)?;
        verify(&resources, &principal, &caller, &state)?;
        kanto_runtime::memory::service::original::status(
            &resources,
            &caller,
            &state.runtime_id,
            reference,
        )
        .await
        .map_err(failure)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = reference;
        unreachable!("generated authenticated transport")
    }
}
#[cfg(feature = "server")]
fn verify(
    resources: &kanto_runtime::resources::RuntimeResources,
    principal: &kanto_runtime::identity::Principal,
    caller: &kanto_runtime::identity::caller::AuthenticatedCaller,
    state: &crate::auth::http::HttpState,
) -> Result<(), ServerFnError> {
    if caller.principal() != principal
        || !caller.runtime_matches(resources)
        || state.data_dir != resources.data_dir
    {
        return Err(error(403, "This request is for a different machine."));
    }
    Ok(())
}
#[cfg(feature = "server")]
fn failure(failure: anyhow::Error) -> ServerFnError {
    use kanto_runtime::{
        identity::caller::CallerRevoked,
        memory::service::original::{InvalidReference, ReferenceConflict},
    };

    if let Some(reference) = failure.downcast_ref::<InvalidReference>() {
        let code = match reference {
            InvalidReference::Shape => 400,
            InvalidReference::Machine => 403,
        };
        error(code, &reference.to_string())
    } else if failure.is::<ReferenceConflict>() {
        error(
            409,
            "This memory change conflicts with an earlier one. Reload and try again.",
        )
    } else if failure.is::<CallerRevoked>() {
        error(
            403,
            "This sign-in or paired device is no longer authorized.",
        )
    } else {
        error(
            503,
            "Couldn't confirm the memory change. Reload to check before trying again.",
        )
    }
}
#[cfg(feature = "server")]
fn error(code: u16, message: &str) -> ServerFnError {
    if let Ok(status) = dioxus::fullstack::StatusCode::from_u16(code) {
        dioxus::fullstack::FullstackContext::commit_http_status(status, Some(message.to_owned()));
    }
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

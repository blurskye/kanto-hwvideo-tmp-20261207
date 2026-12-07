//! Exposes authenticated hook configuration, activity and explicit test requests.
//! `list_hooks`, `save_hook`, `enable_hook`, `preview_hook_test` and `test_hook`
//! pass verified callers and installed effect adapters to the runtime.
//! It does not expose raw commands or implement hook dispatch;
//! `kanto_runtime::hooks` and `hooks_effects` own the rules and effects.
#[cfg(feature = "server")]
use crate::auth::http::ContinuationAuthority;
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::hooks::*;
#[cfg(feature = "server")]
use kanto_runtime::{
    hooks::HookInstallation,
    identity::{
        caller::{AuthenticatedCaller, CallerRevoked},
        Principal,
    },
};

#[post("/api/hooks/identity", principal: Extension<Principal>)]
pub async fn hook_identity() -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::hooks::require_admin(&store.database, &principal)
            .await
            .map_err(error)?;
        Ok(principal.user_id().to_owned())
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[post("/api/hooks/list", principal: Extension<Principal>)]
pub async fn list_hooks(after: Option<String>) -> Result<Vec<HookDefinition>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::hooks::list(&store.database, &principal, after.as_deref())
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = after;
        unreachable!("authenticated backend operation")
    }
}
#[post("/api/hooks/save", caller: Extension<AuthenticatedCaller>, installation: Option<Extension<HookInstallation>>)]
pub async fn save_hook(request: HookSaveRequest) -> Result<HookDefinition, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let installation = installation.map(|v| v.0).unwrap_or_default();
        kanto_runtime::hooks::save(&caller, request, &installation)
            .await
            .map_err(write_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/enable", caller: Extension<AuthenticatedCaller>, installation: Option<Extension<HookInstallation>>)]
pub async fn enable_hook(request: HookEnableRequest) -> Result<HookDefinition, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let installation = installation.map(|v| v.0).unwrap_or_default();
        kanto_runtime::hooks::enable(&caller, request, &installation)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/delete", caller: Extension<AuthenticatedCaller>)]
pub async fn delete_hook(request: HookDeleteRequest) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::hooks::delete(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/duplicate", caller: Extension<AuthenticatedCaller>)]
pub async fn duplicate_hook(
    request: HookDuplicateRequest,
) -> Result<HookDefinition, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::hooks::duplicate(&caller, request)
            .await
            .map_err(write_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/import", caller: Extension<AuthenticatedCaller>)]
pub async fn import_hooks(
    request: HookImportRequest,
) -> Result<Vec<HookDefinition>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::hooks::import(&caller, request)
            .await
            .map_err(write_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/activity", principal: Extension<Principal>)]
pub async fn hook_activity(
    request: HookActivityRequest,
) -> Result<HookActivityPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::hooks::activity(&store.database, &principal, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/test/preview", principal: Extension<Principal>, installation: Option<Extension<HookInstallation>>)]
pub async fn preview_hook_test(
    id: String,
    expected_revision: i64,
) -> Result<HookTestPreview, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        let installation = installation.map(|v| v.0).unwrap_or_default();
        kanto_runtime::hooks::preview_test(
            &store.database,
            &principal,
            id,
            expected_revision,
            &installation,
        )
        .await
        .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/hooks/test", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>, installation: Option<Extension<HookInstallation>>)]
pub async fn test_hook(request: HookTestRequest) -> Result<HookGateView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(test_error)?;
        let captured = continuation.0;
        let live: kanto_runtime::projects::effect::LiveAuthority = std::sync::Arc::new(move || {
            let captured = captured.clone();
            Box::pin(async move { captured.revalidate().await })
        });
        let installation = installation.map(|v| v.0).unwrap_or_default();
        kanto_runtime::hooks::test(&resources, &principal, request, &installation, live)
            .await
            .map_err(test_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[cfg(feature = "server")]
fn test_error(failure: anyhow::Error) -> ServerFnError {
    if failure.is::<kanto_runtime::hooks::TestRefused>() {
        ServerFnError::ServerError {
            code: 409,
            message: failure.to_string(),
            details: None,
        }
    } else {
        ServerFnError::ServerError {
            code: 503,
            message: "Couldn't confirm the hook test. Inspect Activity before testing again."
                .into(),
            details: None,
        }
    }
}

#[cfg(feature = "server")]
fn write_error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::hooks::HookWriteError;

    let (code, message) = match error.downcast_ref::<HookWriteError>() {
        Some(HookWriteError::Conflict) => (409, "The hook or mutation ID changed."),
        Some(HookWriteError::Invalid(message)) => (422, *message),
        None if error.is::<CallerRevoked>() => (403, "The caller was revoked."),
        None => (
            503,
            "Couldn't confirm the hook write. Retry the same change.",
        ),
    };
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    if error.is::<CallerRevoked>() {
        return ServerFnError::ServerError {
            code: 403,
            message: error.to_string(),
            details: None,
        };
    }
    // Driver/process bodies are never rendered/logged. Typed support preview is
    // the safe explanatory path; retained forms survive conflicts and denials.
    ServerFnError::ServerError {
        code: 409,
        message: "Couldn't save the hook. Your edits were kept; reload and try again.".into(),
        details: None,
    }
}

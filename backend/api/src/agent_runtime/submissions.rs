//! Authenticated original composer identity. Only runtime's winning admission
//! starts execution; receipt/status observations never start or retransmit.
#[cfg(feature = "server")]
use crate::auth::http::HttpState;
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::{
    extract::rejection::JsonRejection,
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
#[cfg(feature = "server")]
use kanto_contracts::runs::submissions::{
    ComposerRefusal, ProviderSignInRequired, SendUnsentMessage, SubmitComposerRun,
};
use kanto_contracts::runs::submissions::{
    ComposerSubmissionReference, ComposerSubmissionStatus, RetryOutcome, RetryRequest,
    UnsentMessage,
};
#[cfg(feature = "server")]
use kanto_runtime::{identity::caller::AuthenticatedCaller, identity::Principal};

#[cfg(feature = "server")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ComposerBody {
    submitted: SubmitComposerRun,
}

#[cfg(feature = "server")]
pub(crate) async fn submit_original_composer(
    Extension(principal): Extension<Principal>,
    Extension(state): Extension<HttpState>,
    Extension(caller): Extension<AuthenticatedCaller>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    body: Result<Json<ComposerBody>, JsonRejection>,
) -> Response {
    let submitted = match body {
        Ok(Json(body)) => body.submitted,
        Err(error) if error.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        }
        Err(_) => {
            return (StatusCode::BAD_REQUEST, "Invalid execution intent.").into_response();
        }
    };
    if !submitted.reference.is_valid() {
        return (
            StatusCode::BAD_REQUEST,
            "Invalid composer submission identity.",
        )
            .into_response();
    }
    if !caller.runtime_matches(&resources)
        || caller.principal() != &principal
        || state.data_dir != resources.data_dir
        || submitted.reference.runtime_id != state.runtime_id
    {
        return (
            StatusCode::FORBIDDEN,
            "Composer caller no longer owns this runtime.",
        )
            .into_response();
    }
    let context = resources.run_context().with_authenticated_admission(caller);
    match kanto_runtime::runs::admission::submissions::admit_original_composer_submission(
        &context,
        &principal,
        &state.runtime_id,
        submitted,
    )
    .await
    {
        Ok(admitted) => Json(admitted).into_response(),
        Err(error) => composer_refusal(error),
    }
}

#[cfg(feature = "server")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnsentBody {
    sent: SendUnsentMessage,
}

/// Retry a message a signed-out send kept. Same caller checks and refusals as a
/// submit; still signed out answers with the same kept message.
#[cfg(feature = "server")]
pub(crate) async fn send_unsent_message(
    Extension(principal): Extension<Principal>,
    Extension(state): Extension<HttpState>,
    Extension(caller): Extension<AuthenticatedCaller>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    body: Result<Json<UnsentBody>, JsonRejection>,
) -> Response {
    let Ok(Json(UnsentBody { sent })) = body else {
        return (StatusCode::BAD_REQUEST, "Invalid execution intent.").into_response();
    };
    if !sent.reference.is_valid() || sent.message.chat_id <= 0 || sent.message.message_id <= 0 {
        return (
            StatusCode::BAD_REQUEST,
            "Invalid composer submission identity.",
        )
            .into_response();
    }
    if !caller.runtime_matches(&resources)
        || caller.principal() != &principal
        || state.data_dir != resources.data_dir
        || sent.reference.runtime_id != state.runtime_id
    {
        return (
            StatusCode::FORBIDDEN,
            "Composer caller no longer owns this runtime.",
        )
            .into_response();
    }
    let context = resources.run_context().with_authenticated_admission(caller);
    match kanto_runtime::runs::admission::unsent::send(
        &context,
        &principal,
        &state.runtime_id,
        sent.reference,
        sent.message,
    )
    .await
    {
        Ok(admitted) => Json(admitted).into_response(),
        Err(error) => composer_refusal(error),
    }
}

/// Remove a kept message instead of sending it.
#[post("/api/v3/agent/unsent/discard", principal: Extension<Principal>)]
pub async fn discard_unsent_message(message: UnsentMessage) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(super::server_error)?;
        kanto_runtime::runs::admission::unsent::discard(
            &resources.store.database,
            &principal,
            message,
        )
        .await
        .map_err(admission_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = message;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[cfg(feature = "server")]
fn composer_refusal(error: anyhow::Error) -> Response {
    let status = admission_status(&error);
    if let Some(refusal) = error.downcast_ref::<ProviderSignInRequired>() {
        return (
            status,
            Json(ComposerRefusal::ProviderSignInRequired(refusal.clone())),
        )
            .into_response();
    }
    (status, error.to_string()).into_response()
}

#[cfg(all(test, feature = "server"))]
#[tokio::test]
async fn sign_in_refusal_exposes_the_account_as_json() {
    let refusal = ProviderSignInRequired {
        provider_id: "openai".into(),
        account_id: "codex".into(),
        provider_label: "OpenAI".into(),
        saved: Some(UnsentMessage {
            chat_id: 7,
            message_id: 9,
        }),
    };
    let reply = composer_refusal(refusal.clone().into());
    assert_eq!(reply.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bytes = dioxus::server::axum::body::to_bytes(reply.into_body(), 4096)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<ComposerRefusal>(&bytes).unwrap(),
        ComposerRefusal::ProviderSignInRequired(refusal),
    );
}

// Keep literals aligned with contracts::daemon::admission. Never fall back to
// the non-deduplicating start route.
#[post("/api/v3/agent/composer/submission/status", principal: Extension<Principal>, state: Extension<HttpState>, caller: Extension<AuthenticatedCaller>)]
pub async fn original_composer_status(
    reference: ComposerSubmissionReference,
) -> Result<ComposerSubmissionStatus, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !reference.is_valid() {
            return Err(reject(400, "Invalid composer submission identity."));
        }
        let resources = crate::resources::current().map_err(super::server_error)?;
        if !caller.runtime_matches(&resources)
            || caller.principal() != &principal.0
            || state.data_dir != resources.data_dir
            || reference.runtime_id != state.runtime_id
        {
            return Err(reject(403, "Composer caller no longer owns this runtime."));
        }
        let context = resources
            .run_context()
            .with_authenticated_admission(caller.0);
        kanto_runtime::runs::admission::submissions::original_composer_submission_status(
            &context,
            &principal,
            &state.runtime_id,
            &reference,
        )
        .await
        .map_err(admission_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = reference;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[cfg(feature = "server")]
fn reject(status: u16, message: &str) -> ServerFnError {
    if let Ok(code) = dioxus::fullstack::StatusCode::from_u16(status) {
        dioxus::fullstack::FullstackContext::commit_http_status(code, Some(message.to_owned()));
    }
    ServerFnError::ServerError {
        message: message.to_owned(),
        code: status,
        details: None,
    }
}
#[cfg(feature = "server")]
pub(super) fn admission_error(error: anyhow::Error) -> ServerFnError {
    reject(admission_status(&error).as_u16(), &error.to_string())
}

#[cfg(feature = "server")]
fn admission_status(error: &anyhow::Error) -> StatusCode {
    use kanto_contracts::runs::submissions::{
        ComposerSubmissionConflict, ComposerSubmissionUnconfirmed,
    };
    if error.is::<ComposerSubmissionConflict>() {
        StatusCode::CONFLICT
    } else if error.is::<ComposerSubmissionUnconfirmed>() {
        StatusCode::SERVICE_UNAVAILABLE
    } else if error.is::<kanto_runtime::runs::admission::ModelUnavailable>() {
        StatusCode::GONE
    } else if error.is::<ProviderSignInRequired>() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else if kanto_runtime::runs::admission::is_refusal(error) {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    }
}

#[post("/api/v3/agent/run/retry", principal: Extension<Principal>, state: Extension<HttpState>, caller: Extension<AuthenticatedCaller>)]
pub async fn retry_run(request: RetryRequest) -> Result<RetryOutcome, ServerFnError> {
    #[cfg(feature = "server")]
    {
        retry_operation(request, principal, state, caller, false).await
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[post("/api/v3/agent/run/retry/status", principal: Extension<Principal>, state: Extension<HttpState>, caller: Extension<AuthenticatedCaller>)]
pub async fn retry_status(request: RetryRequest) -> Result<RetryOutcome, ServerFnError> {
    #[cfg(feature = "server")]
    {
        retry_operation(request, principal, state, caller, true).await
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[cfg(feature = "server")]
async fn retry_operation(
    request: RetryRequest,
    principal: Extension<Principal>,
    state: Extension<HttpState>,
    caller: Extension<AuthenticatedCaller>,
    read_only: bool,
) -> Result<RetryOutcome, ServerFnError> {
    use kanto_runtime::runs::admission::retry;
    let resources = crate::resources::current().map_err(super::server_error)?;
    if !caller.runtime_matches(&resources)
        || caller.principal() != &principal.0
        || state.data_dir != resources.data_dir
        || request.runtime_id != state.runtime_id
    {
        return Err(reject(403, "Open this chat on the right machine."));
    }
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.0);
    let result = if read_only {
        retry::status(&context, &principal, &state.runtime_id, &request).await
    } else {
        retry::admit(&context, &principal, &state.runtime_id, request).await
    };
    result.map_err(|error| {
        if error.is::<retry::Unconfirmed>() {
            reject(503, &error.to_string())
        } else {
            super::server_error(error)
        }
    })
}

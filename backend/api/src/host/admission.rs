//! Read generated JSON RPC bodies fallibly and validate public admission intent.
//! Dioxus maps serde failures to 500; malformed caller input is a 400 instead.
//! This layer neither constructs authority nor performs admission or effects.
use dioxus::server::axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, FromRequest, Request},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use kanto_contracts::{
    daemon::admission,
    runs::{
        submissions::{ComposerSubmissionReference, RetryRequest},
        AgentChatIntent,
    },
    tasks::SubmitTask,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunBody {
    request: AgentChatIntent,
    composer_draft: Option<kanto_contracts::conversations::drafts::ComposerDraft>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskBody {
    input: SubmitTask,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ComposerStatusBody {
    reference: ComposerSubmissionReference,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryBody {
    request: RetryRequest,
}

pub(super) async fn decode(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let kind = match path {
        admission::START_RUN => 0,
        admission::SUBMIT_TASK => 1,
        admission::COMPOSER_STATUS => 3,
        admission::RETRY_RUN | admission::RETRY_STATUS => 4,
        _ => 5,
    };
    // The generated JSON decoder unwraps the body extractor. Read it fallibly
    // here and pass the same Bytes allocation through to the decoder.
    let (parts, body) = request.into_parts();
    let mut read = Request::new(body);
    DefaultBodyLimit::max(super::MAX_APPLICATION_BODY).apply(&mut read);
    let bytes = match Bytes::from_request(read, &()).await {
        Ok(bytes) => bytes,
        Err(error) => return error.into_response(),
    };
    let valid = match kind {
        0 => serde_json::from_slice::<RunBody>(&bytes)
            .map(|body| drop((body.request, body.composer_draft)))
            .is_ok(),
        1 => serde_json::from_slice::<TaskBody>(&bytes)
            .map(|body| drop(body.input))
            .is_ok(),
        3 => serde_json::from_slice::<ComposerStatusBody>(&bytes)
            .map(|body| drop(body.reference))
            .is_ok(),
        4 => serde_json::from_slice::<RetryBody>(&bytes)
            .map(|b| b.request.is_valid())
            .unwrap_or(false),
        _ => true,
    };
    if !valid {
        return (StatusCode::BAD_REQUEST, "Invalid execution intent.").into_response();
    }
    // Pass exact bytes/extensions to the registered handler. This decoder does
    // not authenticate, admit, reconcile or replace any caller snapshot.
    next.run(Request::from_parts(parts, bytes.into())).await
}

//! `/api/projects/access`: GET reads the access remembered per project, PUT saves one choice.
use dioxus::server::axum::{
    extract::{Extension, Json},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use kanto_contracts::projects::RememberAccess;
use kanto_runtime::{
    identity::caller::{AuthenticatedCaller, CallerRevoked},
    projects::access::{self, UnknownProject},
};

pub(crate) async fn read(Extension(caller): Extension<AuthenticatedCaller>) -> Response {
    match access::remembered(&caller).await {
        Ok(remembered) => Json(remembered).into_response(),
        Err(error) => failure(&error),
    }
}

pub(crate) async fn save(
    Extension(caller): Extension<AuthenticatedCaller>,
    Json(input): Json<RememberAccess>,
) -> Response {
    match access::remember(&caller, input.project_id.as_deref(), input.access_scope).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure(&error),
    }
}

fn failure(error: &anyhow::Error) -> Response {
    if error.is::<UnknownProject>() {
        StatusCode::NOT_FOUND
    } else if error.is::<CallerRevoked>() {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    }
    .into_response()
}

#[cfg(all(test, unix))]
mod tests;

use dioxus::server::axum::{
    extract::{Extension, Json, Path},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use kanto_contracts::runs::{ResumeAtReset, ResumeRun};
use kanto_runtime::{
    identity::caller::AuthenticatedCaller, resources::RuntimeResources, runs::admission::resume,
};

pub(crate) async fn set_at_reset(
    Extension(resources): Extension<RuntimeResources>,
    Extension(caller): Extension<AuthenticatedCaller>,
    Path(run): Path<String>,
    Json(request): Json<ResumeAtReset>,
) -> Response {
    if !caller.runtime_matches(&resources) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    result(resume::set_at_reset(&context, caller.principal(), &run, request.on).await)
}

pub(crate) async fn on_account(
    Extension(resources): Extension<RuntimeResources>,
    Extension(caller): Extension<AuthenticatedCaller>,
    Path(run): Path<String>,
    Json(request): Json<ResumeRun>,
) -> Response {
    if !caller.runtime_matches(&resources) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    result(resume::on_account(&context, caller.principal(), &run, &request.account_id).await)
}

fn result(value: anyhow::Result<impl serde::Serialize>) -> Response {
    match value {
        Ok(value) => Json(value).into_response(),
        Err(error) if kanto_runtime::runs::admission::is_refusal(&error) => {
            StatusCode::CONFLICT.into_response()
        }
        Err(error) => {
            eprintln!("Run continuation: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

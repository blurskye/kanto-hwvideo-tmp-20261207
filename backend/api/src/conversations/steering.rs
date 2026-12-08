use dioxus::server::axum::{
    extract::{Extension, Json, Path},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use kanto_contracts::conversations::steering::{ChatSteerConflict, SteerChat};
use kanto_runtime::{
    attachments::Failure,
    identity::caller::{AuthenticatedCaller, CallerRevoked},
    tasks::steering::{self, ChatFailure},
};

pub(crate) async fn steer_chat(
    Extension(caller): Extension<AuthenticatedCaller>,
    Path(chat): Path<i64>,
    Json(input): Json<SteerChat>,
) -> Response {
    match steering::submit_chat(&caller, chat, &input).await {
        Ok(true) => Json(()).into_response(),
        Ok(false) => (StatusCode::CONFLICT, Json(ChatSteerConflict::RunChanged)).into_response(),
        Err(error) if error.is::<CallerRevoked>() => StatusCode::UNAUTHORIZED.into_response(),
        Err(error) => match (
            error.downcast_ref::<ChatFailure>(),
            error.downcast_ref::<Failure>(),
        ) {
            (_, Some(Failure::Forbidden)) => StatusCode::FORBIDDEN.into_response(),
            (Some(ChatFailure::Invalid | ChatFailure::WorkflowDoesNotAcceptSteering), _)
            | (_, Some(Failure::Invalid)) => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
            (Some(ChatFailure::QueueFull), _) => StatusCode::TOO_MANY_REQUESTS.into_response(),
            _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        },
    }
}

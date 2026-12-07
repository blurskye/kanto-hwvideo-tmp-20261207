use dioxus::server::axum::{
    extract::{Extension, Json, Path},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use kanto_contracts::conversations::sessions::MarkChatRead;
use kanto_runtime::{
    attachments::Failure, conversations::service, identity::caller::AuthenticatedCaller,
};

pub(crate) async fn mark_read(
    Extension(caller): Extension<AuthenticatedCaller>,
    Path(chat_id): Path<i64>,
    Json(input): Json<MarkChatRead>,
) -> Response {
    match service::mark_read(&caller, chat_id, input.through).await {
        Ok(true) => Json(()).into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) if matches!(error.downcast_ref::<Failure>(), Some(Failure::Forbidden)) => {
            StatusCode::FORBIDDEN.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

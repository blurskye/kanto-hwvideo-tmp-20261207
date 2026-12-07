//! Authenticated question resolution ingress.
use dioxus::prelude::*;
use kanto_contracts::runs::questions::PendingQuestion;

#[cfg(all(test, feature = "server"))]
mod tests;

#[post("/api/agent/run/question/answer", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn answer_question(
    question_id: String,
    answers: Vec<Vec<String>>,
) -> Result<PendingQuestion, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if caller.principal() != &*principal {
            return Err(ServerFnError::new("Question access is not authorized."));
        }
        let resources = super::run_context().await?;
        kanto_runtime::runs::questions::answer(
            &resources,
            &caller,
            kanto_contracts::runs::questions::AnswerQuestion {
                question_id,
                answers,
            },
        )
        .await
        .map_err(|error| {
            if error.is::<kanto_runtime::runs::questions::AnswerConflict>() {
                let message = error.to_string();
                dioxus::fullstack::FullstackContext::commit_http_status(
                    dioxus::fullstack::StatusCode::CONFLICT,
                    Some(message.clone()),
                );
                ServerFnError::ServerError {
                    code: 409,
                    message,
                    details: None,
                }
            } else {
                super::server_error(error)
            }
        })
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (question_id, answers);
        unreachable!("the generated client invokes the backend")
    }
}

#[cfg(feature = "server")]
use dioxus::server::axum::{
    extract::{Extension, Json},
    http::StatusCode,
    response::{IntoResponse, Response},
};
#[cfg(feature = "server")]
use kanto_contracts::runs::questions::DismissQuestion;
#[cfg(feature = "server")]
use kanto_runtime::{identity::caller::AuthenticatedCaller, resources::RuntimeResources};

#[cfg(feature = "server")]
pub(crate) async fn dismiss_question(
    Extension(resources): Extension<RuntimeResources>,
    Extension(caller): Extension<AuthenticatedCaller>,
    Json(request): Json<DismissQuestion>,
) -> Response {
    use kanto_contracts::runs::questions::QuestionDismissConflict;
    use kanto_runtime::runs::questions::{dismiss, DismissFailure};

    match dismiss(&resources, &caller, request).await {
        Ok(question) => Json(question).into_response(),
        Err(DismissFailure::Forbidden) => StatusCode::FORBIDDEN.into_response(),
        Err(DismissFailure::QuestionNotPending) => (
            StatusCode::CONFLICT,
            Json(QuestionDismissConflict::QuestionNotPending),
        )
            .into_response(),
        Err(DismissFailure::Other(error)) => {
            eprintln!("Question dismissal: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

//! Read/set/clear user goals. Agents read a frozen goal but do not mutate it.

#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
use kanto_contracts::conversations::ChatGoal;

#[post("/api/conversations/goal", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_goal(chat_id: i64) -> Result<ChatGoal, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        kanto_runtime::conversations::goals::load_chat_goal(&store.database, chat_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[post("/api/conversations/goal/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_goal(
    chat_id: i64,
    expected_revision: u64,
    value: Option<String>,
) -> Result<ChatGoal, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::conversations::goals::save_chat_goal(
            &caller,
            chat_id,
            expected_revision,
            value.as_deref(),
        )
        .await
        .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[post("/api/conversations/goal/create", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn create_goal(value: String) -> Result<ChatGoal, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::conversations::goals::create_chat_goal(&caller, &value)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::{
        conversations::{goals::InvalidGoal, ChatUnavailable, GoalConflict},
        identity::caller::CallerRefusal,
    };

    let (code, message) = if error.is::<InvalidGoal>() {
        (400, error.to_string())
    } else if error.is::<GoalConflict>() {
        (409, error.to_string())
    } else if error.is::<ChatUnavailable>() {
        (404, error.to_string())
    } else if CallerRefusal::is_invalid(&error) {
        (403, error.to_string())
    } else {
        (
            503,
            "Goal storage is unavailable; no change was acknowledged.".into(),
        )
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}

//! Current saved todos are independent of the transcript's loaded window.
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
use kanto_contracts::todos::Todo;

#[post("/api/conversations/todos", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_todos(chat_id: i64) -> Result<Vec<Todo>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let error = |_| ServerFnError::new("Todo storage is unavailable.");
        let store = crate::resources::store().await.map_err(error)?;
        super::access::authorize_chat(&store.database, &principal, chat_id).await?;
        kanto_runtime::conversations::service::load_todos(&store.database, chat_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}

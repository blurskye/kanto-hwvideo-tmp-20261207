//! Shared HTTP/Iroh ingress for explicitly confirmed chat actions.
use dioxus::prelude::*;
use kanto_contracts::conversations::edit::{ChatEdit, ChatEditSnapshot};

#[post("/api/conversations/edit-snapshot", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn chat_edit_snapshot(chat_id: i64) -> Result<ChatEditSnapshot, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(reject(403, "Chat editing is not authorized."));
        }
        if chat_id <= 0 {
            return Err(reject(400, "Choose a saved chat."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| reject(503, "Chat storage is unavailable."))?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        kanto_runtime::conversations::edit::snapshot(&store.database, &principal, chat_id)
            .await
            .map_err(|_| reject(503, "Could not load the chat."))?
            .ok_or_else(|| reject(404, "Chat is unavailable."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/conversations/edit", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn edit_chat(request: ChatEdit) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(reject(403, "Chat editing is not authorized."));
        }
        if !request.valid() {
            return Err(reject(400, "Use a chat name of 1–80 characters."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| reject(503, "Chat storage is unavailable."))?;
        crate::conversations::access::authorize_chat(&store.database, &principal, request.chat_id)
            .await?;
        if !kanto_runtime::conversations::edit::apply(&store, &principal, &request)
            .await
            .map_err(|_| {
                reject(
                    503,
                    "Chat change was not confirmed. Reload before retrying.",
                )
            })?
        {
            return Err(reject(409, "The chat changed, or active/linked work prevents deletion. Reload before retrying."));
        }
        Ok(())
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[cfg(feature = "server")]
fn reject(code: u16, message: &str) -> ServerFnError {
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

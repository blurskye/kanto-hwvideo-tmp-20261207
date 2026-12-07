//! Persistent order for the existing administrator-shared chat sidebar.
use dioxus::prelude::*;
use kanto_contracts::conversations::sessions::ChatProjectChange;
#[cfg(feature = "server")]
use kanto_runtime::{conversations::order as repository, identity::caller::CallerRevoked};
#[cfg(feature = "server")]
pub(crate) use repository::migrate;

#[post("/api/conversations/project", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn move_chat(request: ChatProjectChange) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !request.valid() {
            return Err(rejected(400, "Invalid chat project."));
        }
        let result = repository::move_chat(&caller, &request)
            .await
            .map_err(|error| {
                write_error(
                    error,
                    "Chat project was not confirmed. Reload before retrying.",
                )
            })?;
        match result {
            repository::MoveChat::Moved => Ok(()),
            repository::MoveChat::Changed => Err(rejected(
                409,
                "The chat or authorized project changed. Reload before moving it.",
            )),
            repository::MoveChat::HasAttachments => Err(rejected(
                422,
                "Chats with attachments can't move to another project.",
            )),
        }
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}
#[post("/api/conversations/page", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn chat_page(
    request: kanto_contracts::conversations::browse::ChatPageRequest,
) -> Result<kanto_contracts::conversations::browse::ChatPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(rejected(403, "Chat browsing is not authorized."));
        }
        if !request.valid() {
            return Err(rejected(400, "Invalid chat page."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| rejected(503, "Chat storage is unavailable."))?;
        repository::page(&store.database, &principal, &request)
            .await
            .map_err(|_| rejected(503, "Could not load chats."))?
            .ok_or_else(|| rejected(409, "Chat order changed. Refresh the list."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/conversations/page/count", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn chat_match_count(
    request: kanto_contracts::conversations::browse::ChatMatchCount,
) -> Result<u64, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(rejected(403, "Chat browsing is not authorized."));
        }
        if !request.valid() {
            return Err(rejected(400, "Invalid chat search."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| rejected(503, "Chat storage is unavailable."))?;
        repository::match_count(&store.database, &principal, &request)
            .await
            .map_err(|_| rejected(503, "Could not count chats."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/conversations/place", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn place_chat(
    request: kanto_contracts::conversations::browse::ChatPlacement,
) -> Result<i64, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !request.valid() {
            return Err(rejected(400, "Invalid chat placement."));
        }
        repository::place(&caller, &request)
            .await
            .map_err(|error| write_error(error, "Chat order was not confirmed."))?
            .ok_or_else(|| rejected(409, "Chat order changed. Refresh before reordering."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[cfg(feature = "server")]
fn write_error(error: anyhow::Error, message: &str) -> ServerFnError {
    if error.is::<CallerRevoked>() {
        rejected(403, "Chat organization is not authorized.")
    } else if error.is::<kanto_runtime::conversations::ChatUnavailable>() {
        rejected(404, "Chat is unavailable.")
    } else {
        rejected(503, message)
    }
}

#[cfg(feature = "server")]
fn rejected(code: u16, message: &str) -> ServerFnError {
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

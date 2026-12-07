//! Authorized, bounded graphical transcript reads. Full history stays in execution.
use dioxus::prelude::*;
use kanto_contracts::conversations::transcript::*;
#[cfg(feature = "server")]
use kanto_runtime::conversations::transcript as repository;

#[post("/api/conversations/transcript", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn transcript_page(request: TranscriptRequest) -> Result<TranscriptPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(rejected(403, "Transcript access denied."));
        }
        if !request.valid() {
            return Err(rejected(400, "Invalid transcript page."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| rejected(503, "Transcript storage unavailable."))?;
        let project = crate::conversations::access::authorize_chat(
            &store.database,
            &principal,
            request.chat_id,
        )
        .await?;
        let project = request.before.is_none().then_some(project);
        repository::page(&store.database, &principal, &request, project)
            .await
            .map_err(|_| rejected(503, "Could not load transcript."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/conversations/content", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn content_page(request: ContentRequest) -> Result<ContentPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(rejected(403, "Transcript access denied."));
        }
        if !request.valid() {
            return Err(rejected(400, "Invalid content page."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| rejected(503, "Transcript storage unavailable."))?;
        crate::conversations::access::authorize_chat(&store.database, &principal, request.chat_id)
            .await?;
        repository::content(&store.database, &principal, &request)
            .await
            .map_err(|_| rejected(503, "Could not load content."))?
            .ok_or_else(|| rejected(404, "Message unavailable."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/conversations/presentation", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn tool_presentation(
    chat_id: i64,
    message_id: i64,
) -> Result<Option<String>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(rejected(403, "Transcript access denied."));
        }
        if chat_id <= 0 || message_id <= 0 {
            return Err(rejected(400, "Invalid message."));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| rejected(503, "Transcript storage unavailable."))?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        repository::presentation(&store.database, &principal, chat_id, message_id)
            .await
            .map_err(|_| rejected(503, "Could not load tool details."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[cfg(feature = "server")]
fn rejected(code: u16, message: &str) -> ServerFnError {
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

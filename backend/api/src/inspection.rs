//! Exposes administrator-only pages of recorded model context and request metrics.
//! `inspect_context` validates page requests and reads the runtime conversation owner.
//! It does not regenerate model context or provide ordinary chat transcripts;
//! `kanto_runtime::conversations::inspection` stores context and `conversations::transcript`
//! exposes transcript pages.
use dioxus::prelude::*;
use kanto_contracts::inspection::*;

#[post("/api/agent/context/inspect", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn inspect_context(request: InspectionRequest) -> Result<InspectionPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !caller.principal().is_admin() {
            return Err(ServerFnError::ServerError {
                code: 403,
                message: "You can't view this chat's context.".into(),
                details: None,
            });
        }
        if !request.valid() {
            return Err(ServerFnError::ServerError {
                code: 400,
                message: "Invalid context page.".into(),
                details: None,
            });
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| ServerFnError::new("Context isn't available right now."))?;
        crate::conversations::access::authorize_chat(
            &store.database,
            caller.principal(),
            request.chat_id,
        )
        .await?;
        kanto_runtime::conversations::inspection::page_for_caller(&caller, &request)
            .await
            .map_err(|_| ServerFnError::new("Couldn't load the context."))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

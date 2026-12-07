//! Thin typed ingress; composition supplies one runtime owner and verified caller.
use dioxus::prelude::*;
#[cfg(all(feature = "server", unix))]
use dioxus::server::axum::Extension;
use kanto_contracts::projects::language::*;
#[cfg(all(feature = "server", unix))]
use kanto_runtime::projects::language::{LanguageRefusal, LanguageService, LiveLanguageCaller};
#[cfg(all(feature = "server", unix))]
use std::sync::Arc;

#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/open", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn open_language_document(
    request: OpenDocument,
) -> Result<DocumentOpened, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.open(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/change", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn change_language_document(
    request: ChangeDocument,
) -> Result<DocumentVersion, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.change(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/syntax", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn project_syntax(request: SyntaxRequest) -> Result<SyntaxView, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.syntax(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/lsp", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn project_language_operation(
    request: LanguageRequest,
) -> Result<LanguageReply, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.lsp(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/validate-edits", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn validate_language_edits(
    request: ValidateEdits,
) -> Result<Vec<BufferEditProposal>, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.validate_edits(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/close", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn close_language_document(request: DocumentVersion) -> Result<(), ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.close(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
#[cfg(any(unix, not(feature = "server")))]
#[post("/api/projects/language/cancel", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn cancel_language_request(request: CancelLanguageRequest) -> Result<(), ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner.cancel(&caller, request).await.map_err(error);
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Project language services require a supported backend.",
        ))
    }
}
// No project folder opens here, so the editor's language routes refuse.
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/open")]
pub async fn open_language_document(
    request: OpenDocument,
) -> Result<DocumentOpened, ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/change")]
pub async fn change_language_document(
    request: ChangeDocument,
) -> Result<DocumentVersion, ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/syntax")]
pub async fn project_syntax(request: SyntaxRequest) -> Result<SyntaxView, ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/lsp")]
pub async fn project_language_operation(
    request: LanguageRequest,
) -> Result<LanguageReply, ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/validate-edits")]
pub async fn validate_language_edits(
    request: ValidateEdits,
) -> Result<Vec<BufferEditProposal>, ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/close")]
pub async fn close_language_document(request: DocumentVersion) -> Result<(), ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/projects/language/cancel")]
pub async fn cancel_language_request(request: CancelLanguageRequest) -> Result<(), ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        kanto_runtime::projects::FILES_UNAVAILABLE,
    ))
}

#[cfg(all(feature = "server", unix))]
fn error(error: anyhow::Error) -> ServerFnError {
    // Domain errors here contain no server stderr/protocol bodies/credentials.
    if let Some(refusal) = error.downcast_ref::<LanguageRefusal>() {
        return ServerFnError::ServerError {
            code: refusal.status,
            message: refusal.message.into(),
            details: None,
        };
    }
    ServerFnError::new(error.to_string())
}

#[cfg(all(test, feature = "server", unix))]
mod tests {
    use super::*;

    #[test]
    fn a_refused_language_request_is_a_client_error_with_its_message() {
        let refused = error(
            LanguageRefusal {
                status: 400,
                message: "Invalid language chat context.",
            }
            .into(),
        );
        assert!(matches!(
            refused,
            ServerFnError::ServerError { code: 400, ref message, .. }
                if message == "Invalid language chat context."
        ));
    }
}

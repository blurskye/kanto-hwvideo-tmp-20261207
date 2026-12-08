//! Authenticated read-only stored evidence; composition supplies the parser owner.
use dioxus::prelude::*;
#[cfg(all(feature = "server", unix))]
use dioxus::server::axum::Extension;
use kanto_contracts::conversations::captured_syntax::*;
#[cfg(all(feature = "server", unix))]
use kanto_runtime::projects::language::{LanguageService, LiveLanguageCaller};
#[cfg(all(feature = "server", unix))]
use std::sync::Arc;

#[cfg(any(unix, not(feature = "server")))]
#[post("/api/conversations/captured-syntax", caller: Extension<LiveLanguageCaller>, owner: Extension<Arc<LanguageService>>)]
pub async fn captured_tool_syntax(
    request: CapturedSyntaxRequest,
) -> Result<CapturedSyntaxView, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        return owner
            .captured_syntax(&caller, request)
            .await
            .map_err(|_| ServerFnError::new("Highlighting isn't available; the file changed."));
    }
    #[cfg(not(all(feature = "server", unix)))]
    {
        let _ = request;
        Err(ServerFnError::new(
            "Highlighting isn't available on this machine.",
        ))
    }
}

// The parser owner needs project files, which don't open here yet.
#[cfg(all(feature = "server", not(unix)))]
#[post("/api/conversations/captured-syntax")]
pub async fn captured_tool_syntax(
    request: CapturedSyntaxRequest,
) -> Result<CapturedSyntaxView, ServerFnError> {
    let _ = request;
    Err(ServerFnError::new(
        "Highlighting isn't available on this machine.",
    ))
}

//! Prompt settings on the authenticated selected machine.
use dioxus::prelude::*;
use kanto_contracts::prompts::*;

#[post("/api/app/prompts/list", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn list() -> Result<LibraryView, ServerFnError> {
    kanto_runtime::configuration::prompts::library(&caller, None)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/read", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn read(id: String) -> Result<LibraryView, ServerFnError> {
    kanto_runtime::configuration::prompts::library(&caller, Some(id))
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save(request: SavePrompt) -> Result<LibraryView, ServerFnError> {
    kanto_runtime::configuration::prompts::save_prompt(&caller, request)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/delete", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn delete(request: DeletePrompt) -> Result<LibraryView, ServerFnError> {
    kanto_runtime::configuration::prompts::delete_prompt(&caller, request)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/file/exists", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn prompt_file_exists(project_id: String, path: String) -> Result<bool, ServerFnError> {
    kanto_runtime::configuration::prompts::prompt_file_exists(&caller, project_id, path)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/stack/read", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn read_stack(owner: StackOwner) -> Result<StackView, ServerFnError> {
    kanto_runtime::configuration::prompts::stack(&caller, owner)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/stack/preview", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn preview_stack(owner: StackOwner) -> Result<AssembledPromptStack, ServerFnError> {
    kanto_runtime::configuration::prompts::preview(&caller, owner)
        .await
        .map_err(public_error)
}

/// Assemble the prompt of a bot that has not been saved yet.
#[post("/api/app/prompts/stack/preview-draft", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn preview_draft_stack(
    draft: DraftBotPrompt,
) -> Result<AssembledPromptStack, ServerFnError> {
    kanto_runtime::configuration::prompts::preview_draft(&caller, draft)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/stack/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_stack(request: SaveStack) -> Result<StackView, ServerFnError> {
    kanto_runtime::configuration::prompts::save_stack(&caller, request)
        .await
        .map_err(public_error)
}

#[post("/api/app/prompts/stack/reorder", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn reorder_stack(request: ReorderStack) -> Result<StackView, ServerFnError> {
    kanto_runtime::configuration::prompts::reorder_stack(&caller, request)
        .await
        .map_err(public_error)
}

#[cfg(feature = "server")]
fn public_error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::configuration::{prompts::Failure, service};
    use kanto_runtime::identity::caller::CallerRefusal;
    let (code, message) = match error.downcast_ref::<Failure>() {
        Some(Failure::Forbidden) => (403, error.to_string()),
        Some(Failure::Missing) => (404, error.to_string()),
        Some(Failure::Conflict) => (409, error.to_string()),
        Some(Failure::Invalid) => (400, error.to_string()),
        None if CallerRefusal::is_invalid(&error) => (401, "Prompt access expired.".into()),
        None if matches!(
            error.downcast_ref::<service::Failure>(),
            Some(service::Failure::Invalid)
        ) =>
        {
            (400, Failure::Invalid.to_string())
        }
        None => (503, "Couldn't confirm the prompt settings.".into()),
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}

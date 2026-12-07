//! Prompt editing over the selected machine transport.
use crate::connection::ClientError;
use kanto_contracts::prompts::*;
use std::future::Future;

pub trait PromptStackPreviewConnection {
    /// Assemble a bot's local draft on the selected machine without saving it.
    fn preview_draft_prompt_stack(
        &self,
        draft: DraftBotPrompt,
    ) -> impl Future<Output = Result<AssembledPromptStack, ClientError>>;

    fn preview_prompt_stack(
        &self,
        owner: StackOwner,
    ) -> impl Future<Output = Result<AssembledPromptStack, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> PromptStackPreviewConnection
    for crate::service::ServiceConnection<T>
{
    async fn preview_draft_prompt_stack(
        &self,
        draft: DraftBotPrompt,
    ) -> Result<AssembledPromptStack, ClientError> {
        let preview: AssembledPromptStack = self
            .json(
                "/api/app/prompts/stack/preview-draft",
                serde_json::json!({ "draft": draft }),
            )
            .await?;
        ensure_response(
            preview.memory == Some(draft.memory)
                && preview.remind_every <= 1000
                && preview.system.len() <= MAX_PROMPT_BODY_BYTES
                && preview.reminder.len() <= MAX_PROMPT_BODY_BYTES,
            preview,
        )
    }

    async fn preview_prompt_stack(
        &self,
        owner: StackOwner,
    ) -> Result<AssembledPromptStack, ClientError> {
        let preview: AssembledPromptStack = self
            .json(
                "/api/app/prompts/stack/preview",
                serde_json::json!({ "owner": owner }),
            )
            .await?;
        ensure_response(
            preview.remind_every <= 1000
                && preview.system.len() <= MAX_PROMPT_BODY_BYTES
                && preview.reminder.len() <= MAX_PROMPT_BODY_BYTES,
            preview,
        )
    }
}

pub trait PromptConnection {
    /// Check one relative prompt path in an explicitly selected registered project.
    fn prompt_file_exists(
        &self,
        project_id: &str,
        path: &str,
    ) -> impl Future<Output = Result<bool, ClientError>>;
    fn list_prompts(&self) -> impl Future<Output = Result<LibraryView, ClientError>>;
    fn read_prompt(&self, id: &str) -> impl Future<Output = Result<LibraryView, ClientError>>;
    fn save_prompt(
        &self,
        request: SavePrompt,
    ) -> impl Future<Output = Result<LibraryView, ClientError>>;
    fn delete_prompt(
        &self,
        request: DeletePrompt,
    ) -> impl Future<Output = Result<LibraryView, ClientError>>;
    fn read_prompt_stack(
        &self,
        owner: StackOwner,
    ) -> impl Future<Output = Result<StackView, ClientError>>;
    fn save_prompt_stack(
        &self,
        request: SaveStack,
    ) -> impl Future<Output = Result<StackView, ClientError>>;
    fn reorder_prompt_stack(
        &self,
        request: ReorderStack,
    ) -> impl Future<Output = Result<StackView, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> PromptConnection for crate::service::ServiceConnection<T> {
    async fn prompt_file_exists(&self, project_id: &str, path: &str) -> Result<bool, ClientError> {
        if project_id.is_empty()
            || project_id.len() > 128
            || !kanto_contracts::configuration::TailFile::valid_path(path)
        {
            return Err(ClientError::InvalidRequest);
        }
        self.json(
            "/api/app/prompts/file/exists",
            serde_json::json!({ "project_id": project_id, "path": path }),
        )
        .await
    }

    async fn list_prompts(&self) -> Result<LibraryView, ClientError> {
        let view: LibraryView = self
            .json("/api/app/prompts/list", serde_json::json!({}))
            .await?;
        ensure_response(view.revision > 0, view)
    }

    async fn read_prompt(&self, id: &str) -> Result<LibraryView, ClientError> {
        let view: LibraryView = self
            .json("/api/app/prompts/read", serde_json::json!({"id":id}))
            .await?;
        ensure_response(view.revision > 0 && is_prompt(&view, id), view)
    }

    async fn save_prompt(&self, request: SavePrompt) -> Result<LibraryView, ClientError> {
        let revision = next_revision(request.expected_revision)?;
        let view: LibraryView = self
            .json(
                "/api/app/prompts/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        ensure_response(
            view.revision == revision && is_prompt(&view, &request.id),
            view,
        )
    }

    async fn delete_prompt(&self, request: DeletePrompt) -> Result<LibraryView, ClientError> {
        let revision = next_revision(request.expected_revision)?;
        let view: LibraryView = self
            .json(
                "/api/app/prompts/delete",
                serde_json::json!({"request":request}),
            )
            .await?;
        ensure_response(
            view.revision == revision && !view.prompts.iter().any(|p| p.id == request.id),
            view,
        )
    }

    async fn read_prompt_stack(&self, owner: StackOwner) -> Result<StackView, ClientError> {
        let view: StackView = self
            .json(
                "/api/app/prompts/stack/read",
                serde_json::json!({"owner":owner}),
            )
            .await?;
        ensure_response(view.revision > 0 && view.owner == owner, view)
    }

    async fn save_prompt_stack(&self, request: SaveStack) -> Result<StackView, ClientError> {
        let revision = next_revision(request.expected_revision)?;
        let view: StackView = self
            .json(
                "/api/app/prompts/stack/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        ensure_response(
            view.revision == revision && view.owner == request.owner,
            view,
        )
    }

    async fn reorder_prompt_stack(&self, request: ReorderStack) -> Result<StackView, ClientError> {
        let revision = next_revision(request.expected_revision)?;
        let view: StackView = self
            .json(
                "/api/app/prompts/stack/reorder",
                serde_json::json!({"request":request}),
            )
            .await?;
        ensure_response(
            view.revision == revision && view.owner == request.owner,
            view,
        )
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn ensure_response<T>(valid: bool, response: T) -> Result<T, ClientError> {
    valid
        .then_some(response)
        .ok_or(ClientError::InvalidResponse)
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn is_prompt(view: &LibraryView, id: &str) -> bool {
    matches!(view.prompts.as_slice(), [prompt] if prompt.id == id)
        && view.uses.iter().all(|usage| usage.prompt_id == id)
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn next_revision(revision: i64) -> Result<i64, ClientError> {
    revision
        .checked_add(1)
        .filter(|_| revision > 0)
        .ok_or(ClientError::InvalidRequest)
}

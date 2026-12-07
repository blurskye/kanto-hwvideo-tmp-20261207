//! Typed Settings hooks operations on the captured authenticated transport.
use crate::connection::{ClientError, ClientSession, Reply};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{Deadline, MAX_RESPONSE};
use kanto_contracts::hooks::*;
use std::future::Future;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use std::time::Duration;

/// A check hook may run for up to five minutes; leave room for its reply.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
const CHECK_DEADLINE: Duration = Duration::from_secs(330);

pub trait HooksConnection {
    fn hook_identity(&self) -> impl Future<Output = Result<String, ClientError>>;
    fn hooks(&self) -> impl Future<Output = Result<Vec<HookDefinition>, ClientError>>;
    fn save_hook(
        &self,
        request: HookSaveRequest,
    ) -> impl Future<Output = Result<HookDefinition, ClientError>>;
    fn enable_hook(
        &self,
        request: HookEnableRequest,
    ) -> impl Future<Output = Result<HookDefinition, ClientError>>;
    fn delete_hook(
        &self,
        request: HookDeleteRequest,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn duplicate_hook(
        &self,
        request: HookDuplicateRequest,
    ) -> impl Future<Output = Result<HookDefinition, ClientError>>;
    fn import_hooks(
        &self,
        request: HookImportRequest,
    ) -> impl Future<Output = Result<Vec<HookDefinition>, ClientError>>;
    fn hook_activity(
        &self,
        request: HookActivityRequest,
    ) -> impl Future<Output = Result<HookActivityPage, ClientError>>;
    fn preview_hook_test(
        &self,
        id: String,
        expected_revision: i64,
    ) -> impl Future<Output = Result<HookTestPreview, ClientError>>;
    fn test_hook(
        &self,
        request: HookTestRequest,
    ) -> impl Future<Output = Result<HookGateView, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> HooksConnection for crate::service::ServiceConnection<T> {
    async fn hook_identity(&self) -> Result<String, ClientError> {
        self.json("/api/hooks/identity", serde_json::json!({}))
            .await
    }
    async fn hooks(&self) -> Result<Vec<HookDefinition>, ClientError> {
        let mut result: Vec<HookDefinition> = Vec::new();
        loop {
            let after = result.last().map(|hook| hook.id.as_str());
            let page: Vec<HookDefinition> = self
                .json("/api/hooks/list", serde_json::json!({"after":after}))
                .await?;
            if page.len() > HOOK_LIST_PAGE_SIZE
                || result.len() + page.len() > MAX_HOOKS
                || page
                    .iter()
                    .any(|hook| hook.revision <= 0 || hook.id.is_empty())
                || page
                    .first()
                    .is_some_and(|hook| after.is_some_and(|id| hook.id.as_str() <= id))
                || page.windows(2).any(|pair| pair[0].id >= pair[1].id)
            {
                return Err(ClientError::InvalidResponse);
            }
            let more = page.len() == HOOK_LIST_PAGE_SIZE;
            result.extend(page);
            if !more {
                result.sort_unstable_by(|a, b| {
                    a.draft.order.cmp(&b.draft.order).then(a.id.cmp(&b.id))
                });
                return Ok(result);
            }
        }
    }
    async fn save_hook(&self, request: HookSaveRequest) -> Result<HookDefinition, ClientError> {
        let value: HookDefinition = self
            .json("/api/hooks/save", serde_json::json!({"request":request}))
            .await?;
        if value.id != request.id
            || Some(value.revision) != request.expected_revision.checked_add(1)
            || value.draft != request.draft
            || request.expected_revision == 0 && value.enabled
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
    async fn enable_hook(&self, request: HookEnableRequest) -> Result<HookDefinition, ClientError> {
        let value: HookDefinition = self
            .json("/api/hooks/enable", serde_json::json!({"request":request}))
            .await?;
        if value.id != request.id
            || Some(value.revision) != request.expected_revision.checked_add(1)
            || value.enabled != request.enabled
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
    async fn delete_hook(&self, request: HookDeleteRequest) -> Result<(), ClientError> {
        self.json("/api/hooks/delete", serde_json::json!({"request":request}))
            .await
    }
    async fn duplicate_hook(
        &self,
        request: HookDuplicateRequest,
    ) -> Result<HookDefinition, ClientError> {
        let value: HookDefinition = self
            .json(
                "/api/hooks/duplicate",
                serde_json::json!({"request":request}),
            )
            .await?;
        if value.id != request.new_id || value.revision != 1 || value.enabled {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
    async fn import_hooks(
        &self,
        request: HookImportRequest,
    ) -> Result<Vec<HookDefinition>, ClientError> {
        let values: Vec<HookDefinition> = self
            .json("/api/hooks/import", serde_json::json!({"request":request}))
            .await?;
        if values.len() != request.definitions.len()
            || values
                .iter()
                .zip(&request.definitions)
                .any(|(v, r)| v.id != r.id || v.draft != r.draft || v.revision != 1 || v.enabled)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(values)
    }
    async fn hook_activity(
        &self,
        request: HookActivityRequest,
    ) -> Result<HookActivityPage, ClientError> {
        let page: HookActivityPage = self
            .json(
                "/api/hooks/activity",
                serde_json::json!({"request":request}),
            )
            .await?;
        let limit = usize::from(request.limit);
        if page.invocations.len() > limit
            || page.next_before.is_some_and(|next| {
                page.invocations.len() != limit
                    || page.invocations.last().map(|v| v.sequence) != Some(next)
            })
            || page
                .invocations
                .windows(2)
                .any(|w| w[0].sequence <= w[1].sequence)
            || page.invocations.iter().any(|v| {
                v.sequence <= 0
                    || request
                        .before_sequence
                        .is_some_and(|before| v.sequence >= before)
                    || request.hook_id.as_ref().is_some_and(|id| &v.hook_id != id)
                    || v.stdout
                        .as_ref()
                        .is_some_and(|s| s.len() > MAX_OUTPUT_BYTES)
                    || v.stderr
                        .as_ref()
                        .is_some_and(|s| s.len() > MAX_OUTPUT_BYTES)
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn preview_hook_test(
        &self,
        id: String,
        expected_revision: i64,
    ) -> Result<HookTestPreview, ClientError> {
        let preview: HookTestPreview = self
            .json(
                "/api/hooks/test/preview",
                serde_json::json!({"id":id,"expected_revision":expected_revision}),
            )
            .await?;
        if preview.definition.id != id || preview.definition.revision != expected_revision {
            return Err(ClientError::InvalidResponse);
        }
        Ok(preview)
    }
    async fn test_hook(&self, request: HookTestRequest) -> Result<HookGateView, ClientError> {
        let result: HookGateView = self
            .json_with(
                "/api/hooks/test",
                serde_json::json!({"request":request}),
                Deadline::Unary(CHECK_DEADLINE),
                MAX_RESPONSE,
            )
            .await?;
        if result.invocations.iter().any(|v| {
            !v.is_test
                || v.hook_id != request.id
                || v.definition_revision != request.expected_revision
                || v.event_id != request.operation_id
                || v.original_outcome.is_some()
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }
}
impl<C: HooksConnection> ClientSession<C> {
    pub async fn hooks(&self) -> Reply<Vec<HookDefinition>> {
        self.reply(self.connection().hooks().await)
    }
    pub async fn save_hook(&self, request: HookSaveRequest) -> Reply<HookDefinition> {
        self.reply(self.connection().save_hook(request).await)
    }
    pub async fn test_hook(&self, request: HookTestRequest) -> Reply<HookGateView> {
        self.reply(self.connection().test_hook(request).await)
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};
    #[tokio::test]
    async fn activity_is_paged_and_no_raw_execute_endpoint_exists() {
        let connection = InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/hooks/activity");
            assert!(!streaming);
            assert_eq!(body["request"]["before_sequence"], 42);
            let bytes = serde_json::to_vec(&HookActivityPage {
                invocations: vec![],
                next_before: None,
            })
            .unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert!(connection
            .hook_activity(HookActivityRequest {
                hook_id: None,
                before_sequence: Some(42),
                limit: 10
            })
            .await
            .unwrap()
            .invocations
            .is_empty());
    }
    #[test]
    fn a_b_a_session_rejects_the_old_reply_even_with_identical_labels() {
        let context = crate::connection::ResourceContext {
            runtime_id: "a".into(),
            principal_id: "p".into(),
            project_directory_id: None,
        };
        let a = ClientSession::new((), context.clone());
        let reply = a.reply(Ok(1));
        let _b = ClientSession::new(
            (),
            crate::connection::ResourceContext {
                runtime_id: "b".into(),
                ..context.clone()
            },
        );
        let again = ClientSession::new((), context);
        assert_eq!(reply.into_current(&again), Err(ClientError::StaleContext));
    }
}

//! Typed Git calls through the selected transport. Backend owns all Git decisions.
use crate::connection::{ClientError, ClientSession, Reply};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
use kanto_contracts::projects::git::*;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;
use std::{future::Future, sync::Arc};
mod operations;

pub trait GitConnection {
    fn git_query(
        &self,
        request: GitQueryRequest,
    ) -> impl Future<Output = Result<GitQueryResult, ClientError>>;
    fn git_preview(
        &self,
        request: GitPreviewRequest,
    ) -> impl Future<Output = Result<GitPreview, ClientError>>;
    fn git_apply(
        &self,
        request: GitApplyRequest,
    ) -> impl Future<Output = Result<GitApplyResult, ClientError>>;
}

/// Create a fresh selection when navigating chat/checkout, including A → B → A.
/// Clone to capture an operation; never recreate it just because a request rerenders.
#[derive(Clone)]
pub struct GitSelection {
    chat_id: Option<i64>,
    epoch: Arc<()>,
}
impl GitSelection {
    pub fn new(chat_id: Option<i64>) -> Self {
        Self {
            chat_id,
            epoch: Arc::new(()),
        }
    }
    pub fn chat_id(&self) -> Option<i64> {
        self.chat_id
    }
}
pub struct GitReply<T> {
    selection: GitSelection,
    reply: Reply<T>,
}
impl<T> GitReply<T> {
    pub fn into_current<C>(
        self,
        current: &ClientSession<C>,
        selection: &GitSelection,
    ) -> Result<T, ClientError> {
        if self.selection.chat_id != selection.chat_id
            || !Arc::ptr_eq(&self.selection.epoch, &selection.epoch)
        {
            return Err(ClientError::StaleContext);
        }
        self.reply.into_current(current)
    }
}
impl<C: GitConnection> ClientSession<C> {
    pub fn git_scope(&self, chat_id: Option<i64>) -> Result<GitScope, ClientError> {
        let context = self.context();
        if context.runtime_id.is_empty() || chat_id.is_some_and(|id| id <= 0) {
            return Err(ClientError::InvalidRequest);
        }
        Ok(GitScope {
            runtime_id: context.runtime_id.clone(),
            project_directory_id: context
                .project_directory_id
                .clone()
                .ok_or(ClientError::InvalidRequest)?,
            chat_id,
        })
    }
    pub async fn query_git(
        &self,
        selection: &GitSelection,
        query: GitQuery,
        expected_state: Option<String>,
    ) -> GitReply<GitQueryResult> {
        let chat_id = selection.chat_id;
        let result = async {
            let scope = self.git_scope(chat_id)?;
            if matches!(
                query,
                GitQuery::Checkout | GitQuery::Context | GitQuery::Refs
            ) && expected_state.is_some()
            {
                return Err(ClientError::InvalidRequest);
            }
            if let GitQuery::Operations(query) = &query {
                if expected_state.is_some() || !operations::valid_query(query) {
                    return Err(ClientError::InvalidRequest);
                }
            }
            if let GitQuery::Graph { cursor, limit } = &query {
                if expected_state.is_some()
                    || !(1..=100).contains(limit)
                    || cursor
                        .as_ref()
                        .is_some_and(|c| c.skip > 100_000 || !history_guard_valid(&c.guard))
                {
                    return Err(ClientError::InvalidRequest);
                }
            }
            let result = self
                .connection()
                .git_query(GitQueryRequest {
                    scope: scope.clone(),
                    query: query.clone(),
                    expected_state,
                })
                .await?;
            validate_query_reply(&scope, &query, &result)?;
            if let GitQueryResult::Operations(result) = &result {
                if !operations::principal_matches(&self.context().principal_id, result) {
                    return Err(ClientError::InvalidResponse);
                }
            }
            Ok(result)
        }
        .await;
        GitReply {
            selection: selection.clone(),
            reply: self.reply(result),
        }
    }
    pub async fn preview_git(
        &self,
        selection: &GitSelection,
        operation: GitOperation,
    ) -> GitReply<GitPreview> {
        let chat_id = selection.chat_id;
        let result = async {
            let scope = self.git_scope(chat_id)?;
            let preview = self
                .connection()
                .git_preview(GitPreviewRequest {
                    scope: scope.clone(),
                    operation: operation.clone(),
                })
                .await?;
            if preview.scope != scope
                || preview.operation != operation
                || !operations::valid_id(&preview.request_id)
            {
                return Err(ClientError::InvalidResponse);
            }
            Ok(preview)
        }
        .await;
        GitReply {
            selection: selection.clone(),
            reply: self.reply(result),
        }
    }
    /// Does not retry uncertain acknowledgements and never saves editor content.
    pub async fn apply_git(
        &self,
        selection: &GitSelection,
        preview: GitPreview,
        _confirmed: bool,
    ) -> GitReply<GitApplyResult> {
        let chat_id = selection.chat_id;
        let result = async {
            let scope = self.git_scope(chat_id)?;
            if scope != preview.scope {
                return Err(ClientError::StaleContext);
            }
            if !operations::valid_id(&preview.request_id) {
                return Err(ClientError::InvalidRequest);
            }
            let expected = preview.expected_state.clone();
            let request_id = preview.request_id.clone();
            let operation = preview.operation.clone();
            let result = self
                .connection()
                .git_apply(GitApplyRequest {
                    request_id: request_id.clone(),
                    scope: scope.clone(),
                    operation: preview.operation,
                    expected_state: preview.expected_state,
                })
                .await?;
            if let GitApplyResult::Applied {
                request_id: applied_id,
                previous_state,
                snapshot,
            } = &result
            {
                if applied_id != &request_id
                    || previous_state != &expected
                    || snapshot.scope != scope
                {
                    return Err(ClientError::InvalidResponse);
                }
            }
            if let GitApplyResult::Recorded { operation: record } = &result {
                if !operations::valid_record(&scope, record)
                    || record.request_id != request_id
                    || record.operation.as_ref() != Some(&operation)
                    || record.preview_fingerprint != expected
                    || record.principal_id != self.context().principal_id
                {
                    return Err(ClientError::InvalidResponse);
                }
            }
            Ok(result)
        }
        .await;
        GitReply {
            selection: selection.clone(),
            reply: self.reply(result),
        }
    }
}

fn history_guard_valid(guard: &GitHistoryGuard) -> bool {
    valid_state(&guard.state)
}

fn valid_state(state: &str) -> bool {
    state.len() == 64
        && state
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_query(request: &GitQueryRequest) -> Result<(), ClientError> {
    let valid = match &request.query {
        GitQuery::Checkout | GitQuery::Context | GitQuery::Refs | GitQuery::Worktrees => {
            request.expected_state.is_none()
        }
        GitQuery::Operations(query) => {
            request.expected_state.is_none() && operations::valid_query(query)
        }
        GitQuery::Graph { cursor, limit } => {
            request.expected_state.is_none()
                && (1..=100).contains(limit)
                && cursor
                    .as_ref()
                    .is_none_or(|c| c.skip <= 100_000 && valid_state(&c.guard.state))
        }
        GitQuery::Snapshot => true,
    };
    if valid {
        Ok(())
    } else {
        Err(ClientError::InvalidRequest)
    }
}
fn validate_query_reply(
    scope: &GitScope,
    query: &GitQuery,
    result: &GitQueryResult,
) -> Result<(), ClientError> {
    let valid = match (query, result) {
        (GitQuery::Context, GitQueryResult::Context(view)) => context::valid_reply(scope, view),
        (
            GitQuery::Checkout | GitQuery::Context,
            GitQueryResult::NoRepository { scope: returned },
        ) => returned == scope,
        (
            GitQuery::Checkout,
            GitQueryResult::Checkout {
                scope: returned,
                checkouts,
            },
        ) => {
            returned == scope
                && checkouts.first().is_some_and(|tree| tree.main)
                && checkouts.iter().skip(1).all(|tree| !tree.main)
        }
        (GitQuery::Snapshot, GitQueryResult::Snapshot(snapshot)) => {
            &snapshot.scope == scope && valid_state(&snapshot.state)
        }
        (GitQuery::Refs, GitQueryResult::Refs(refs)) => &refs.scope == scope,
        (
            GitQuery::Worktrees,
            GitQueryResult::Worktrees {
                scope: returned,
                worktrees,
            },
        ) => {
            returned == scope
                && worktrees.first().is_some_and(|worktree| worktree.main)
                && worktrees.iter().skip(1).all(|worktree| !worktree.main)
        }
        (GitQuery::Operations(query), GitQueryResult::Operations(result)) => {
            operations::valid_reply(scope, query, result)
        }
        (GitQuery::Graph { cursor, limit }, GitQueryResult::Graph(page)) => {
            let skip = cursor.as_ref().map_or(0, |c| c.skip);
            let mut object_ids = std::collections::BTreeSet::new();
            &page.scope == scope
                && valid_state(&page.guard.state)
                && page.commits.len() <= usize::from(*limit)
                && page
                    .commits
                    .iter()
                    .all(|commit| object_ids.insert(&commit.object_id))
                && cursor.as_ref().is_none_or(|c| c.guard == page.guard)
                && page.next_cursor.as_ref().is_none_or(|c| {
                    c.guard == page.guard
                        && c.skip <= 100_000
                        && !page.commits.is_empty()
                        && Some(c.skip) == skip.checked_add(page.commits.len() as u32)
                })
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(ClientError::InvalidResponse)
    }
}

mod context;

#[cfg(test)]
mod graph_tests;

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ServiceConnection<T> {
    async fn bind_git_principal(&self) -> Result<Option<Self>, ClientError> {
        if self.0.expected_principal().is_some() {
            return Ok(None);
        }
        let transport = self.0.bind_principal().await?;
        if transport.expected_principal().is_none() {
            return Err(ClientError::StaleContext);
        }
        Ok(Some(Self(transport)))
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> GitConnection for ServiceConnection<T> {
    async fn git_query(&self, request: GitQueryRequest) -> Result<GitQueryResult, ClientError> {
        validate_query(&request)?;
        let bound = if matches!(&request.query, GitQuery::Operations(_)) {
            self.bind_git_principal().await?
        } else {
            None
        };
        let connection = bound.as_ref().unwrap_or(self);
        let reply = connection
            .json("/api/projects/git/query", json!({"request":request}))
            .await?;
        validate_query_reply(&request.scope, &request.query, &reply)?;
        if let GitQueryResult::Operations(result) = &reply {
            if !connection
                .0
                .expected_principal()
                .is_some_and(|principal| operations::principal_matches(principal, result))
            {
                return Err(ClientError::InvalidResponse);
            }
        }
        if let (Some(expected), GitQueryResult::Snapshot(snapshot)) =
            (&request.expected_state, &reply)
        {
            if expected != &snapshot.state {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(reply)
    }

    async fn git_preview(&self, request: GitPreviewRequest) -> Result<GitPreview, ClientError> {
        let preview: GitPreview = self
            .json("/api/projects/git/preview", json!({"request":request}))
            .await?;
        if preview.scope != request.scope
            || preview.operation != request.operation
            || !operations::valid_id(&preview.request_id)
            || preview.expected_state.is_empty()
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(preview)
    }

    async fn git_apply(&self, request: GitApplyRequest) -> Result<GitApplyResult, ClientError> {
        if !operations::valid_id(&request.request_id) {
            return Err(ClientError::InvalidRequest);
        }
        let bound = self.bind_git_principal().await?;
        let connection = bound.as_ref().unwrap_or(self);
        let reply = connection
            .json("/api/projects/git/apply", json!({"request":request}))
            .await?;
        let valid = match &reply {
            GitApplyResult::Applied {
                request_id,
                previous_state,
                snapshot,
            } => {
                request_id == &request.request_id
                    && previous_state == &request.expected_state
                    && snapshot.scope == request.scope
                    && valid_state(&snapshot.state)
            }
            GitApplyResult::Recorded { operation } => {
                operations::valid_record(&request.scope, operation)
                    && connection.0.expected_principal() == Some(operation.principal_id.as_str())
                    && operation.request_id == request.request_id
                    && operation.operation.as_ref() == Some(&request.operation)
                    && operation.preview_fingerprint == request.expected_state
            }
            GitApplyResult::Uncertain { .. } => true,
        };
        if !valid {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }
}

#[cfg(all(
    test,
    any(
        feature = "native-client",
        feature = "browser-client",
        feature = "iroh-client",
        feature = "in-process-client"
    )
))]
mod contract_tests;

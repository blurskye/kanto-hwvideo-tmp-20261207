//! Typed pool operations over existing HTTP/Iroh/SSR transports and session epochs.
use crate::connection::{ClientError, ClientSession, Reply};
use kanto_contracts::providers::pools::*;
use std::future::Future;

pub trait PoolsConnection {
    fn list_pools(&self, request: ListPools)
        -> impl Future<Output = Result<PoolPage, ClientError>>;
    fn load_pool(&self, pool_id: String) -> impl Future<Output = Result<PoolView, ClientError>>;
    fn save_pool(&self, request: SavePool) -> impl Future<Output = Result<PoolView, ClientError>>;
    fn retire_pool(
        &self,
        request: PoolRevision,
    ) -> impl Future<Output = Result<PoolView, ClientError>>;
    fn duplicate_pool(
        &self,
        request: DuplicatePool,
    ) -> impl Future<Output = Result<PoolView, ClientError>>;
    fn preflight_pool(
        &self,
        request: PreflightPool,
    ) -> impl Future<Output = Result<PoolPreflight, ClientError>>;
    fn pool_activity(
        &self,
        request: PoolActivityRequest,
    ) -> impl Future<Output = Result<PoolActivityPage, ClientError>>;
}
fn valid(view: &PoolView) -> bool {
    !view.id.is_empty()
        && view.id.len() <= 256
        && view.revision > 0
        && view.configuration.members.len() <= 128
        && view.configuration.aliases.len() <= 64
        && view.configuration.aliases.iter().all(|a| {
            a.id.as_ref().is_some_and(|id| !id.is_empty())
                && a.targets.len() <= 128
                && a.targets
                    .iter()
                    .all(|t| t.id.as_ref().is_some_and(|id| !id.is_empty()))
        })
}
fn matches_draft(actual: &PoolDraft, wanted: &PoolDraft) -> bool {
    let mut adjusted = wanted.clone();
    if adjusted.aliases.len() != actual.aliases.len() {
        return false;
    }
    for (wanted, actual) in adjusted.aliases.iter_mut().zip(&actual.aliases) {
        if wanted.id.is_none() {
            wanted.id = actual.id.clone();
        }
        if wanted.targets.len() != actual.targets.len() {
            return false;
        }
        for (wanted, actual) in wanted.targets.iter_mut().zip(&actual.targets) {
            if wanted.id.is_none() {
                wanted.id = actual.id.clone();
            }
        }
    }
    &adjusted == actual
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> PoolsConnection for crate::service::ServiceConnection<T> {
    async fn list_pools(&self, request: ListPools) -> Result<PoolPage, ClientError> {
        if !(1..=100).contains(&request.limit) {
            return Err(ClientError::InvalidRequest);
        }
        let page: PoolPage = self
            .json(
                "/api/provider/pools/list",
                serde_json::json!({"request":request}),
            )
            .await?;
        if page.pools.len() > usize::from(request.limit)
            || page.pools.iter().any(|p| !valid(p))
            || page.pools.windows(2).any(|p| p[0].id >= p[1].id)
            || page
                .pools
                .first()
                .is_some_and(|p| request.after.as_ref().is_some_and(|a| p.id <= *a))
            || page
                .next_after
                .as_ref()
                .is_some_and(|next| page.pools.last().is_none_or(|p| &p.id != next))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn load_pool(&self, pool_id: String) -> Result<PoolView, ClientError> {
        let view: PoolView = self
            .json(
                "/api/provider/pools/load",
                serde_json::json!({"pool_id":pool_id}),
            )
            .await?;
        if !valid(&view) || view.id != pool_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn save_pool(&self, request: SavePool) -> Result<PoolView, ClientError> {
        let next = request
            .expected_revision
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let view: PoolView = self
            .json(
                "/api/provider/pools/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        if !valid(&view)
            || view.revision != next
            || view.retired
            || request.pool_id.as_ref().is_some_and(|id| id != &view.id)
            || !matches_draft(&view.configuration, &request.draft)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn retire_pool(&self, request: PoolRevision) -> Result<PoolView, ClientError> {
        let next = request
            .expected_revision
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let view: PoolView = self
            .json(
                "/api/provider/pools/retire",
                serde_json::json!({"request":request}),
            )
            .await?;
        if !valid(&view) || view.id != request.pool_id || view.revision != next || !view.retired {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn duplicate_pool(&self, request: DuplicatePool) -> Result<PoolView, ClientError> {
        let view: PoolView = self
            .json(
                "/api/provider/pools/duplicate",
                serde_json::json!({"request":request}),
            )
            .await?;
        if !valid(&view)
            || view.id == request.source.pool_id
            || view.revision != 1
            || view.retired
            || view.default_provider.is_some()
            || !view.configuration.paused
            || view.configuration.label != request.label
            || view.configuration.slug != request.slug
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn pool_activity(
        &self,
        request: PoolActivityRequest,
    ) -> Result<PoolActivityPage, ClientError> {
        if !(1..=100).contains(&request.limit) || request.after_sequence > i64::MAX as u64 {
            return Err(ClientError::InvalidRequest);
        }
        let page: PoolActivityPage = self
            .json(
                "/api/provider/pools/activity",
                serde_json::json!({"request":request}),
            )
            .await?;
        if page.pool_id != request.pool_id
            || page.changes.len() > usize::from(request.limit)
            || page
                .changes
                .iter()
                .any(|c| c.sequence <= request.after_sequence || c.revision <= 0)
            || page
                .changes
                .windows(2)
                .any(|c| c[0].sequence >= c[1].sequence)
            || page
                .next_after
                .is_some_and(|after| page.changes.last().is_none_or(|c| c.sequence != after))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn preflight_pool(&self, request: PreflightPool) -> Result<PoolPreflight, ClientError> {
        let view: PoolPreflight = self
            .json(
                "/api/provider/pools/preflight",
                serde_json::json!({"request":request}),
            )
            .await?;
        if view.selection != request.selection || view.routes.len() > 128 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}
impl<C: PoolsConnection> ClientSession<C> {
    pub async fn list_pools(&self, request: ListPools) -> Reply<PoolPage> {
        self.reply(self.connection().list_pools(request).await)
    }
    pub async fn load_pool(&self, id: String) -> Reply<PoolView> {
        self.reply(self.connection().load_pool(id).await)
    }
    pub async fn save_pool(&self, request: SavePool) -> Reply<PoolView> {
        self.reply(self.connection().save_pool(request).await)
    }
    pub async fn retire_pool(&self, request: PoolRevision) -> Reply<PoolView> {
        self.reply(self.connection().retire_pool(request).await)
    }
    pub async fn duplicate_pool(&self, request: DuplicatePool) -> Reply<PoolView> {
        self.reply(self.connection().duplicate_pool(request).await)
    }
    pub async fn preflight_pool(&self, request: PreflightPool) -> Reply<PoolPreflight> {
        self.reply(self.connection().preflight_pool(request).await)
    }
    pub async fn pool_activity(&self, request: PoolActivityRequest) -> Reply<PoolActivityPage> {
        self.reply(self.connection().pool_activity(request).await)
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::connection::ResourceContext;
    use crate::in_process::{InProcessBody, InProcessConnection};
    fn view() -> PoolView {
        PoolView {
            id: "p".into(),
            revision: 1,
            retired: false,
            default_provider: None,
            configuration: PoolDraft {
                slug: "p".into(),
                label: "Pool".into(),
                ..Default::default()
            },
        }
    }
    #[tokio::test]
    async fn typed_save_checks_ack_and_preserves_exact_unicode_description() {
        let mut draft = view().configuration;
        draft.description = "日本語\r\n🙂\n\n".into();
        let expected = draft.clone();
        let c = InProcessConnection::from_dispatch(move |path, body, streaming| {
            assert_eq!(path, "/api/provider/pools/save");
            assert!(!streaming);
            assert_eq!(
                body["request"]["draft"]["description"],
                expected.description
            );
            let mut saved = view();
            saved.configuration = expected.clone();
            let bytes = serde_json::to_vec(&saved).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let saved = c
            .save_pool(SavePool {
                pool_id: None,
                expected_revision: 0,
                draft: draft.clone(),
            })
            .await
            .unwrap();
        assert_eq!(
            saved.configuration.description.as_bytes(),
            draft.description.as_bytes()
        );
    }
    #[tokio::test]
    async fn a_b_a_late_pool_read_is_stale_even_with_same_labels() {
        let c = InProcessConnection::from_dispatch(|_, _, _| {
            let bytes = serde_json::to_vec(&view()).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let context = ResourceContext {
            runtime_id: "A".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        };
        let first = ClientSession::new(c.clone(), context.clone());
        let reply = first.load_pool("p".into()).await;
        let current = ClientSession::new(c, context);
        assert_eq!(reply.into_current(&current), Err(ClientError::StaleContext));
    }
    #[tokio::test]
    async fn wrong_revision_is_not_save_success() {
        let c = InProcessConnection::from_dispatch(|_, _, _| {
            let mut saved = view();
            saved.revision = 5;
            let bytes = serde_json::to_vec(&saved).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(
            c.save_pool(SavePool {
                pool_id: Some("p".into()),
                expected_revision: 1,
                draft: view().configuration
            })
            .await,
            Err(ClientError::InvalidResponse)
        );
    }
}

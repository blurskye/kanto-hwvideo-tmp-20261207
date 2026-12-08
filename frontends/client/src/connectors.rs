//! Typed connector Settings operations over the existing authenticated transport.
use crate::connection::{ClientError, ClientSession, Reply};
use kanto_contracts::connectors::*;
use std::future::Future;

pub trait ConnectorConnection {
    fn sender_grants(
        &self,
        request: SenderGrantRequest,
    ) -> impl Future<Output = Result<SenderGrantPage, ClientError>>;
    fn save_sender_grant(
        &self,
        request: SaveSenderGrant,
    ) -> impl Future<Output = Result<SenderGrantReceipt, ClientError>>;
    fn revoke_sender_grant(
        &self,
        request: RevokeSenderGrant,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn connectors(&self) -> impl Future<Output = Result<Vec<ConnectorView>, ClientError>>;
    fn save_connector(
        &self,
        request: SaveConnector,
    ) -> impl Future<Output = Result<ConnectorView, ClientError>>;
    fn switch_connector(
        &self,
        request: SwitchConnector,
    ) -> impl Future<Output = Result<BotConnectorBinding, ClientError>>;
    fn connector_lifecycle(
        &self,
        request: ConnectorLifecycle,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn check_connector(
        &self,
        request: ConnectorRevision,
    ) -> impl Future<Output = Result<CredentialCheck, ClientError>>;
    fn issue_connector_pair_code(
        &self,
        request: ConnectorRevision,
    ) -> impl Future<Output = Result<ConnectorPairCode, ClientError>> {
        async move {
            let _ = request;
            Err(ClientError::Incompatible)
        }
    }
    fn connector_pair_candidates(
        &self,
        request: ConnectorRevision,
    ) -> impl Future<Output = Result<Vec<ConnectorPairCandidate>, ClientError>> {
        async move {
            let _ = request;
            Err(ClientError::Incompatible)
        }
    }
    fn test_connector_message(
        &self,
        request: TestConnectorMessage,
    ) -> impl Future<Output = Result<DeliveryView, ClientError>>;
    fn connector_delivery(
        &self,
        request: ConnectorDeliveryRequest,
    ) -> impl Future<Output = Result<Option<DeliveryView>, ClientError>>;
    fn connector_activity(
        &self,
        request: ConnectorActivityRequest,
    ) -> impl Future<Output = Result<ConnectorActivityPage, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ConnectorConnection for ServiceConnection<T> {
    async fn sender_grants(
        &self,
        request: SenderGrantRequest,
    ) -> Result<SenderGrantPage, ClientError> {
        if !(1..=100).contains(&request.limit) {
            return Err(ClientError::InvalidRequest);
        }
        let limit = usize::from(request.limit);
        let after = request.after.clone();
        let page: SenderGrantPage = self
            .json(
                "/api/connectors/grants/list",
                serde_json::json!({"request":request}),
            )
            .await?;
        if page.items.len() > limit
            || page.items.iter().any(|g| {
                g.revision <= 0
                    || !g.id.starts_with("grant_")
                    || after.as_ref().is_some_and(|a| &g.id <= a)
                    || g.restrictions.validate().is_err()
            })
            || page.items.windows(2).any(|w| w[0].id >= w[1].id)
            || page.next_after != page.items.last().map(|g| g.id.clone())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn save_sender_grant(
        &self,
        request: SaveSenderGrant,
    ) -> Result<SenderGrantReceipt, ClientError> {
        if !request.confirmed
            || request.restrictions.validate().is_err()
            || request
                .expected_revision
                .is_some_and(|r| r <= 0 || r >= i64::MAX - 1)
        {
            return Err(ClientError::InvalidRequest);
        }
        let revision = request.expected_revision.unwrap_or(0) + 1;
        let receipt: SenderGrantReceipt = self
            .json(
                "/api/connectors/grants/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        if receipt.revision != revision
            || !receipt.id.starts_with("grant_")
            || receipt.id.len() != 70
            || !receipt.id[6..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(receipt)
    }
    async fn revoke_sender_grant(&self, request: RevokeSenderGrant) -> Result<(), ClientError> {
        if !request.confirmed
            || request.expected_revision <= 0
            || request.expected_revision >= i64::MAX - 1
        {
            return Err(ClientError::InvalidRequest);
        }
        self.json(
            "/api/connectors/grants/revoke",
            serde_json::json!({"request":request}),
        )
        .await
    }
    async fn connectors(&self) -> Result<Vec<ConnectorView>, ClientError> {
        let items: Vec<ConnectorView> = self
            .json("/api/connectors/list", serde_json::json!({}))
            .await?;
        if items.len() > 128 || items.iter().any(|item| item.definition.revision <= 0) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(items)
    }
    async fn save_connector(&self, request: SaveConnector) -> Result<ConnectorView, ClientError> {
        if request
            .expected_revision
            .is_some_and(|r| r <= 0 || r >= i64::MAX - 1)
        {
            return Err(ClientError::InvalidRequest);
        }
        let id = request.id.clone();
        let revision = request.expected_revision.unwrap_or(0) + 1;
        let view: ConnectorView = self
            .json(
                "/api/connectors/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        let unchanged = request.expected_revision == Some(view.definition.revision)
            && request
                .replacement
                .as_ref()
                .is_none_or(|write| write.bot_token.is_empty())
            && request.draft == view.definition.draft;
        if id.as_ref().is_some_and(|id| id != &view.definition.id)
            || (view.definition.revision != revision && !unchanged)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn switch_connector(
        &self,
        request: SwitchConnector,
    ) -> Result<BotConnectorBinding, ClientError> {
        if request.expected_binding_revision < 0
            || request.expected_binding_revision >= i64::MAX - 1
        {
            return Err(ClientError::InvalidRequest);
        }
        let bot = request.bot_id.clone();
        let id = request.connection_id.clone();
        let revision = request.expected_binding_revision + 1;
        let binding: BotConnectorBinding = self
            .json(
                "/api/connectors/switch",
                serde_json::json!({"request":request}),
            )
            .await?;
        if binding.bot_id != bot || binding.connection_id != id || binding.revision != revision {
            return Err(ClientError::InvalidResponse);
        }
        Ok(binding)
    }
    async fn connector_lifecycle(&self, request: ConnectorLifecycle) -> Result<(), ClientError> {
        self.json(
            "/api/connectors/lifecycle",
            serde_json::json!({"request":request}),
        )
        .await
    }
    async fn check_connector(
        &self,
        request: ConnectorRevision,
    ) -> Result<CredentialCheck, ClientError> {
        let id = request.id.clone();
        let revision = request.expected_revision;
        let check: CredentialCheck = self
            .json_with(
                "/api/connectors/check",
                serde_json::json!({"request":request}),
                crate::service::Deadline::Unary(CONNECTOR_CHECK_DEADLINE),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if check.connection_id != id || check.revision != revision {
            return Err(ClientError::InvalidResponse);
        }
        Ok(check)
    }
    async fn issue_connector_pair_code(
        &self,
        request: ConnectorRevision,
    ) -> Result<ConnectorPairCode, ClientError> {
        let challenge: ConnectorPairCode = self
            .json(
                "/api/connectors/pair/code",
                serde_json::json!({"request":request}),
            )
            .await?;
        if challenge.expires_at <= 0
            || challenge.code.len() != 16
            || !challenge.code.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(challenge)
    }

    async fn connector_pair_candidates(
        &self,
        request: ConnectorRevision,
    ) -> Result<Vec<ConnectorPairCandidate>, ClientError> {
        let rows: Vec<ConnectorPairCandidate> = self
            .json(
                "/api/connectors/pair/candidates",
                serde_json::json!({"request":request}),
            )
            .await?;
        if rows.len() > 32
            || rows
                .iter()
                .any(|row| row.sender_id.is_empty() || row.sender_id.len() > 128)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(rows)
    }

    async fn test_connector_message(
        &self,
        request: TestConnectorMessage,
    ) -> Result<DeliveryView, ClientError> {
        // Stable operation ID is retained by the feature after a lost ACK; no
        // automatic new message or network retry on an uncertain response.
        self.json(
            "/api/connectors/test",
            serde_json::json!({"request":request}),
        )
        .await
    }
    async fn connector_delivery(
        &self,
        request: ConnectorDeliveryRequest,
    ) -> Result<Option<DeliveryView>, ClientError> {
        let result: Option<DeliveryView> = self
            .json(
                "/api/connectors/delivery",
                serde_json::json!({"request":request}),
            )
            .await?;
        if result.as_ref().is_some_and(|view| {
            !view.id.starts_with("send_")
                || view.id.len() != 69
                || !view.id[5..].bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }
    async fn connector_activity(
        &self,
        request: ConnectorActivityRequest,
    ) -> Result<ConnectorActivityPage, ClientError> {
        let id = request.id.clone();
        let after = request.after;
        let limit = request.limit;
        let page: ConnectorActivityPage = self
            .json(
                "/api/connectors/activity",
                serde_json::json!({"request":request}),
            )
            .await?;
        if page.items.len() > usize::from(limit)
            || page
                .items
                .iter()
                .any(|item| item.connection_id != id || item.sequence <= after)
            || page
                .items
                .windows(2)
                .any(|items| items[0].sequence >= items[1].sequence)
            || page.next != page.items.last().map_or(after, |item| item.sequence)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
}
impl<C: ConnectorConnection> ClientSession<C> {
    pub async fn sender_grants(&self, request: SenderGrantRequest) -> Reply<SenderGrantPage> {
        self.reply(self.connection().sender_grants(request).await)
    }
    pub async fn save_sender_grant(&self, request: SaveSenderGrant) -> Reply<SenderGrantReceipt> {
        self.reply(self.connection().save_sender_grant(request).await)
    }
    pub async fn revoke_sender_grant(&self, request: RevokeSenderGrant) -> Reply<()> {
        self.reply(self.connection().revoke_sender_grant(request).await)
    }
    pub async fn connectors(&self) -> Reply<Vec<ConnectorView>> {
        self.reply(self.connection().connectors().await)
    }
    pub async fn save_connector(&self, request: SaveConnector) -> Reply<ConnectorView> {
        self.reply(self.connection().save_connector(request).await)
    }
    pub async fn switch_connector(&self, request: SwitchConnector) -> Reply<BotConnectorBinding> {
        self.reply(self.connection().switch_connector(request).await)
    }
    pub async fn connector_lifecycle(&self, request: ConnectorLifecycle) -> Reply<()> {
        self.reply(self.connection().connector_lifecycle(request).await)
    }
    pub async fn check_connector(&self, request: ConnectorRevision) -> Reply<CredentialCheck> {
        self.reply(self.connection().check_connector(request).await)
    }
    pub async fn test_connector_message(
        &self,
        request: TestConnectorMessage,
    ) -> Reply<DeliveryView> {
        self.reply(self.connection().test_connector_message(request).await)
    }
    pub async fn connector_delivery(
        &self,
        request: ConnectorDeliveryRequest,
    ) -> Reply<Option<DeliveryView>> {
        self.reply(self.connection().connector_delivery(request).await)
    }
    pub async fn issue_connector_pair_code(
        &self,
        request: ConnectorRevision,
    ) -> Reply<ConnectorPairCode> {
        self.reply(self.connection().issue_connector_pair_code(request).await)
    }

    pub async fn connector_pair_candidates(
        &self,
        request: ConnectorRevision,
    ) -> Reply<Vec<ConnectorPairCandidate>> {
        self.reply(self.connection().connector_pair_candidates(request).await)
    }
    pub async fn connector_activity(
        &self,
        request: ConnectorActivityRequest,
    ) -> Reply<ConnectorActivityPage> {
        self.reply(self.connection().connector_activity(request).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::ResourceContext;
    #[test]
    fn late_connector_ack_rejects_a_b_a_session() {
        let context = ResourceContext {
            runtime_id: "machine-a".into(),
            principal_id: "user".into(),
            project_directory_id: None,
        };
        let a = ClientSession::new((), context.clone());
        let old = a.reply(Ok(7));
        let _b = ClientSession::new(
            (),
            ResourceContext {
                runtime_id: "machine-b".into(),
                ..context.clone()
            },
        );
        let new_a = ClientSession::new((), context);
        assert_eq!(old.into_current(&new_a), Err(ClientError::StaleContext));
    }
}

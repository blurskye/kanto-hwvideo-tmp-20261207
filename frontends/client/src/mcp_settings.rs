use crate::connection::ClientError;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{Deadline, MAX_RESPONSE};
use kanto_contracts::mcp_settings::*;
use std::future::Future;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use std::time::Duration;

/// Backend discovery stops after 30 seconds; leave room for its reply.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
const DISCOVERY_DEADLINE: Duration = Duration::from_secs(45);

pub trait McpSettingsConnection {
    fn list_mcp_settings(
        &self,
        after: Option<String>,
    ) -> impl Future<Output = Result<McpPage, ClientError>>;
    fn save_mcp_settings(
        &self,
        request: SaveMcpServer,
    ) -> impl Future<Output = Result<McpServerView, ClientError>>;
    fn import_mcp_settings(
        &self,
        request: ImportMcpServers,
    ) -> impl Future<Output = Result<Vec<McpServerView>, ClientError>>;
    fn configure_mcp_settings(
        &self,
        request: ConfigureMcpServer,
    ) -> impl Future<Output = Result<McpServerView, ClientError>>;
    fn discover_mcp_settings(
        &self,
        request: DiscoverMcpTools,
    ) -> impl Future<Output = Result<McpServerView, ClientError>>;
    fn remove_mcp_settings(
        &self,
        reference: McpRef,
    ) -> impl Future<Output = Result<(), ClientError>>;
    /// Read the discovery operation, or return `None` if the daemon has no record of it.
    fn inspect_mcp_discovery(
        &self,
        operation_id: String,
    ) -> impl Future<Output = Result<Option<McpDiscoveryView>, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> McpSettingsConnection for crate::service::ServiceConnection<T> {
    async fn list_mcp_settings(&self, after: Option<String>) -> Result<McpPage, ClientError> {
        let page: McpPage = self
            .json("/api/settings/mcp/list", serde_json::json!({"after":after}))
            .await?;
        if page.items.len() > 100 {
            return Err(ClientError::InvalidResponse);
        }
        let mut last = after.as_deref().unwrap_or("");
        for v in &page.items {
            validate(v)?;
            if v.reference.id.as_str() <= last {
                return Err(ClientError::InvalidResponse);
            }
            last = &v.reference.id;
        }
        if page
            .next_after
            .as_deref()
            .is_some_and(|n| n != last || page.items.is_empty())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn save_mcp_settings(
        &self,
        request: SaveMcpServer,
    ) -> Result<McpServerView, ClientError> {
        let v: McpServerView = self
            .json(
                "/api/settings/mcp/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        validate(&v)?;
        if v.definition != request.definition
            || request
                .expected_revision
                .map(|r| r.checked_add(1).ok_or(ClientError::InvalidRequest))
                .transpose()?
                .is_some_and(|r| {
                    v.reference.revision != r
                        && Some(v.reference.revision) != request.expected_revision
                })
            || (request.expected_revision.is_none() && (v.enabled || !v.allowed_tools.is_empty()))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(v)
    }
    async fn import_mcp_settings(
        &self,
        request: ImportMcpServers,
    ) -> Result<Vec<McpServerView>, ClientError> {
        if request.json.expose_for_write().len() > MAX_MCP_IMPORT_BYTES {
            return Err(ClientError::InvalidRequest);
        }
        let views: Vec<McpServerView> = self
            .json(
                "/api/settings/mcp/import",
                serde_json::json!({"request":request}),
            )
            .await?;
        if !(1..=100).contains(&views.len()) {
            return Err(ClientError::InvalidResponse);
        }
        let mut ids = std::collections::BTreeSet::new();
        for view in &views {
            validate(view)?;
            if !ids.insert(&view.reference.id)
                || view.enabled
                || !view.tools.is_empty()
                || view.discovery != DiscoveryState::Never
            {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(views)
    }
    async fn configure_mcp_settings(
        &self,
        request: ConfigureMcpServer,
    ) -> Result<McpServerView, ClientError> {
        let v: McpServerView = self
            .json(
                "/api/settings/mcp/configure",
                serde_json::json!({"request":request}),
            )
            .await?;
        validate(&v)?;
        if v.reference.id != request.reference.id
            || v.reference.revision
                != request
                    .reference
                    .revision
                    .checked_add(1)
                    .ok_or(ClientError::InvalidRequest)?
            || v.enabled != request.enabled
            || !same_tools(&v.allowed_tools, &request.allowed_tools)
            || !policy_ack(v.policy_revision, request.policy_revision)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(v)
    }
    async fn discover_mcp_settings(
        &self,
        request: DiscoverMcpTools,
    ) -> Result<McpServerView, ClientError> {
        let v: McpServerView = self
            .json_with(
                "/api/settings/mcp/discover",
                serde_json::json!({"request":request}),
                Deadline::Unary(DISCOVERY_DEADLINE),
                MAX_RESPONSE,
            )
            .await?;
        validate(&v)?;
        // Discovery can advance the server revision when tool metadata changes.
        let revision = request.reference.revision;
        if v.reference.id != request.reference.id
            || v.discovery != DiscoveryState::Confirmed
            || (v.reference.revision != revision
                && revision.checked_add(1) != Some(v.reference.revision))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(v)
    }
    async fn remove_mcp_settings(&self, reference: McpRef) -> Result<(), ClientError> {
        self.json(
            "/api/settings/mcp/remove",
            serde_json::json!({"reference":reference}),
        )
        .await
    }
    async fn inspect_mcp_discovery(
        &self,
        operation_id: String,
    ) -> Result<Option<McpDiscoveryView>, ClientError> {
        let view: Option<McpDiscoveryView> = self
            .json(
                "/api/settings/mcp/discovery",
                serde_json::json!({"operation_id":operation_id}),
            )
            .await?;
        if view.as_ref().is_some_and(|view| {
            view.operation_id != operation_id
                || view.reference.revision <= 0
                || view.state == DiscoveryState::Never
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}
pub(crate) fn same_tools(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().all(|item| right.contains(item))
}

pub(crate) fn policy_ack(got: i64, expected: i64) -> bool {
    got == expected || expected.checked_add(1) == Some(got)
}

fn validate(v: &McpServerView) -> Result<(), ClientError> {
    if v.reference.id != v.definition.id
        || v.reference.id.is_empty()
        || v.reference.revision <= 0
        || v.policy_revision < 0
        || v.tools.len() > 256
        || v.tools.iter().any(|t| t.server_id != v.reference.id)
        || v.allowed_tools
            .iter()
            .any(|t| !v.tools.iter().any(|known| known.name == *t))
    {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_cannot_forge_grant_of_unknown_tool() {
        let v = McpServerView {
            reference: McpRef {
                id: "m".into(),
                revision: 1,
            },
            definition: McpDefinition {
                id: "m".into(),
                label: "M".into(),
                transport: McpTransport::StreamableHttp {
                    endpoint: "https://example.test/mcp".into(),
                    bearer: None,
                },
            },
            enabled: true,
            policy_revision: 0,
            allowed_tools: vec!["hidden".into()],
            tools: vec![],
            discovery: DiscoveryState::Confirmed,
        };
        assert_eq!(validate(&v), Err(ClientError::InvalidResponse));
    }
}

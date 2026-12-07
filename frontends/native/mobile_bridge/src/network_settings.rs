//! Revisioned proxy configuration for the selected machine.
use crate::machines::{self, describe};
use kanto_client::{
    connection::ClientError, connectors::ConnectorConnection, mcp_settings::McpSettingsConnection,
    network_settings::NetworkSettingsConnection, providers::ProviderAccountsConnection,
};
use kanto_contracts::{
    connectors::ConnectorStatus,
    network_settings::{NetworkScope, SaveNetworkSettingsRequest},
};

pub(crate) async fn load(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection.load_network_settings().await.map_err(describe)?;
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

pub(crate) async fn targets(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let mut targets = Vec::new();
    for provider in kanto_contracts::providers::inventory::all_providers() {
        let accounts = connection
            .list_provider_accounts(provider.id.into())
            .await
            .map_err(describe)?;
        if accounts.is_empty() {
            continue;
        }
        targets.push(serde_json::json!({
            "scope": {"kind": "provider", "id": provider.id},
            "label": format!("Provider {}", provider.label),
            "unavailable": serde_json::Value::Null,
        }));
        for account in accounts {
            targets.push(serde_json::json!({
                "scope": {"kind": "account", "id": account.id},
                "label": format!("{} · {}", provider.label, account.label),
                "unavailable": account_unavailable(&account.method),
            }));
        }
    }
    let mut after = None;
    loop {
        let page = connection
            .list_mcp_settings(after)
            .await
            .map_err(describe)?;
        for server in page.items {
            let local = matches!(
                server.definition.transport,
                kanto_contracts::mcp_settings::McpTransport::Stdio { .. }
            );
            targets.push(serde_json::json!({
                "scope": {"kind": "mcp", "id": server.reference.id},
                "label": format!("MCP · {}", server.definition.label),
                "unavailable": local.then_some("Local servers don't use a proxy."),
            }));
        }
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    for connector in connection.connectors().await.map_err(describe)? {
        if connector.status != ConnectorStatus::Retired {
            let draft = connector.definition.draft;
            targets.push(serde_json::json!({
                "scope": NetworkScope::Connector(connector.definition.id),
                "label": format!("{} · {}", draft.service.label(), draft.label),
                "unavailable": serde_json::Value::Null,
            }));
        }
    }
    serde_json::to_string(&targets).map_err(|e| e.to_string())
}

pub(crate) async fn check(machine_id: String, revision: i64) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection
        .check_network_settings(revision)
        .await
        .map_err(describe)?;
    serde_json::to_string(&view).map_err(describe)
}

pub(crate) async fn save(machine_id: String, request: String) -> Result<String, String> {
    let request: SaveNetworkSettingsRequest =
        serde_json::from_str(&request).map_err(|e| e.to_string())?;
    let connection = machines::connection(&machine_id)?;
    let view = connection
        .save_network_settings(request)
        .await
        .map_err(|error| match error {
            ClientError::Conflict => "network_settings_conflict".into(),
            other => describe(other),
        })?;
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

/// Claude Code and the Agent SDK own their transport, so Kanto's proxy cannot reach them.
fn account_unavailable(method: &str) -> Option<&'static str> {
    matches!(method, "claude_code" | "agent_sdk").then_some(
        "Claude runs its own transport for this connection method; Kanto proxy settings cannot be applied.",
    )
}

//! Revisioned MCP definitions and discovery on the selected paired machine.

use crate::api::{
    PhoneMcpDiscovery, PhoneMcpDiscoveryState, PhoneMcpPage, PhoneMcpRef, PhoneMcpServer,
    PhoneMcpTool,
};
use crate::machines::{self, describe};
use kanto_client::{connection::ClientError, mcp_settings::McpSettingsConnection};
use kanto_contracts::mcp_settings::{
    ConfigureMcpServer, DiscoverMcpTools, DiscoveryState, ImportMcpServers, McpRef, McpServerView,
    SaveMcpServer,
};
use kanto_contracts::secrets::SecretInput;
use kanto_frontend_shared::presentation::mcp::discovery_label;

impl From<PhoneMcpRef> for McpRef {
    fn from(reference: PhoneMcpRef) -> Self {
        Self {
            id: reference.id,
            revision: reference.revision,
        }
    }
}

impl From<McpRef> for PhoneMcpRef {
    fn from(reference: McpRef) -> Self {
        Self {
            id: reference.id,
            revision: reference.revision,
        }
    }
}

fn view(server: McpServerView) -> Result<PhoneMcpServer, String> {
    Ok(PhoneMcpServer {
        reference: server.reference.into(),
        definition: serde_json::to_string(&server.definition).map_err(describe)?,
        name: server.definition.label,
        enabled: server.enabled,
        tools: server
            .tools
            .into_iter()
            .map(|tool| PhoneMcpTool {
                name: tool.name,
                description: tool.description,
                input_schema: tool.input_schema.to_string(),
            })
            .collect(),
        granted_tools: server.allowed_tools,
        discovery: discovery_label(server.discovery).to_owned(),
    })
}

pub(crate) async fn list(
    machine_id: String,
    after: Option<String>,
) -> Result<PhoneMcpPage, String> {
    let connection = machines::connection(&machine_id)?;
    let page = connection
        .list_mcp_settings(after)
        .await
        .map_err(describe)?;
    Ok(PhoneMcpPage {
        items: page.items.into_iter().map(view).collect::<Result<_, _>>()?,
        next_after: page.next_after,
    })
}

pub(crate) async fn save(machine_id: String, request: String) -> Result<PhoneMcpServer, String> {
    let request: SaveMcpServer = serde_json::from_str(&request).map_err(describe)?;
    let connection = machines::connection(&machine_id)?;
    view(
        connection
            .save_mcp_settings(request)
            .await
            .map_err(describe)?,
    )
}

/// Hands a standard MCP config to the machine as pasted. The machine moves each `env` value into a
/// named secret, and the servers keep only that secret's name.
pub(crate) async fn import(
    machine_id: String,
    json: String,
) -> Result<Vec<PhoneMcpServer>, String> {
    let connection = machines::connection(&machine_id)?;
    let request = ImportMcpServers {
        json: SecretInput::new(json),
        project_id: None,
    };
    let servers = connection
        .import_mcp_settings(request)
        .await
        .map_err(describe)?;
    servers.into_iter().map(view).collect()
}

pub(crate) async fn configure(
    machine_id: String,
    reference: PhoneMcpRef,
    enabled: bool,
    mut granted_tools: Vec<String>,
) -> Result<PhoneMcpServer, String> {
    let connection = machines::connection(&machine_id)?;
    let reference = McpRef::from(reference);
    let current = current_server(&connection, &reference.id)
        .await
        .map_err(configure_error)?;
    if current.reference != reference {
        return Err(configure_error(ClientError::Conflict));
    }
    if !enabled && current.discovery != DiscoveryState::Confirmed {
        granted_tools.clone_from(&current.allowed_tools);
    }
    let expected_discovery = Some(current.discovery);
    view(
        connection
            .configure_mcp_settings(ConfigureMcpServer {
                reference,
                expected_discovery,
                enabled,
                policy_revision: current.policy_revision,
                allowed_tools: granted_tools,
            })
            .await
            .map_err(configure_error)?,
    )
}

async fn current_server(
    connection: &impl McpSettingsConnection,
    id: &str,
) -> Result<McpServerView, ClientError> {
    let mut after = None;
    loop {
        let page = connection.list_mcp_settings(after).await?;
        if let Some(server) = page
            .items
            .into_iter()
            .find(|server| server.reference.id == id)
        {
            return Ok(server);
        }
        after = page.next_after;
        if after.is_none() {
            return Err(ClientError::Conflict);
        }
    }
}

fn configure_error(error: ClientError) -> String {
    match error {
        ClientError::Conflict => "mcp_conflict".into(),
        other => describe(other),
    }
}

pub(crate) async fn discover(
    machine_id: String,
    reference: PhoneMcpRef,
    operation_id: String,
) -> Result<PhoneMcpServer, String> {
    let connection = machines::connection(&machine_id)?;
    // The paired machine owns discovery, including running any local server process.
    view(
        connection
            .discover_mcp_settings(DiscoverMcpTools {
                reference: reference.into(),
                operation_id,
            })
            .await
            .map_err(describe)?,
    )
}

pub(crate) async fn inspect(
    machine_id: String,
    reference: PhoneMcpRef,
    operation_id: String,
) -> Result<PhoneMcpDiscovery, String> {
    let connection = machines::connection(&machine_id)?;
    let discovered = connection
        .inspect_mcp_discovery(operation_id)
        .await
        .map_err(describe)?
        .ok_or_else(|| "No discovery found.".to_owned())?;
    let state = match discovered.state {
        DiscoveryState::Pending => PhoneMcpDiscoveryState::Pending,
        DiscoveryState::Confirmed => PhoneMcpDiscoveryState::Confirmed,
        DiscoveryState::Unknown => PhoneMcpDiscoveryState::Unknown,
        DiscoveryState::Never => {
            return Err(describe(
                kanto_client::connection::ClientError::InvalidResponse,
            ))
        }
    };
    if discovered.reference != reference.into() {
        return Err(describe(
            kanto_client::connection::ClientError::InvalidResponse,
        ));
    }
    Ok(PhoneMcpDiscovery {
        reference: discovered.reference.into(),
        operation_id: discovered.operation_id,
        state,
    })
}

pub(crate) async fn remove(machine_id: String, reference: PhoneMcpRef) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .remove_mcp_settings(reference.into())
        .await
        .map_err(describe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_view_keeps_exact_edit_identity_and_only_stored_secret_references() {
        let server = serde_json::from_value(serde_json::json!({
            "reference": {"id": "server", "revision": 9},
            "definition": {"id": "server", "label": "Example", "transport": {
                "kind": "stdio", "executable": "server", "arguments": ["--check"],
                "project_id": "dir", "environment": [{"name": "KEY", "secret": {"id": "key", "revision": 3}}]
            }},
            "enabled": true, "discovery": "confirmed", "policy_revision": 0, "allowed_tools": [],
            "tools": [{"server_id": "server", "name": "read", "description": "Read"}]
        })).unwrap();
        let phone = view(server).unwrap();
        let definition: serde_json::Value = serde_json::from_str(&phone.definition).unwrap();
        assert_eq!(
            McpRef::from(phone.reference),
            McpRef {
                id: "server".into(),
                revision: 9
            }
        );
        assert_eq!(
            definition["transport"]["arguments"],
            serde_json::json!(["--check"])
        );
        assert_eq!(
            definition["transport"]["environment"],
            serde_json::json!([
                {"name": "KEY", "secret": {"id": "key", "revision": 3}}
            ])
        );
        assert_eq!(phone.tools[0].name, "read");
        assert!(phone.granted_tools.is_empty());
    }
}

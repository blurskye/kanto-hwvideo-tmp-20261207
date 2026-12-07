//! Safe secret metadata and protected write-only values on the selected machine.
use crate::api::SecretRow;
use crate::machines::{self, describe};
use kanto_client::{
    mcp_settings::McpSettingsConnection, network_settings::NetworkSettingsConnection,
    secrets::SecretsConnection,
};
use kanto_contracts::{
    mcp_settings::McpTransport,
    secrets::{
        ChangeSecretRequest, SaveSecretRequest, SecretConsumer, SecretConsumerKind, SecretRef,
        SecretView, SetProjectSecretGrant,
    },
};
use kanto_frontend_shared::presentation::secrets::state_label;
use serde_json::json;

pub(crate) async fn list(machine_id: String) -> Result<Vec<SecretRow>, String> {
    list_project(machine_id, None).await
}

pub(crate) async fn list_project(
    machine_id: String,
    project_directory_id: Option<String>,
) -> Result<Vec<SecretRow>, String> {
    let connection = machines::connection(&machine_id)?;
    let mut after = None;
    let mut rows = Vec::new();
    loop {
        let page = connection
            .list_secrets(project_directory_id.clone(), after)
            .await
            .map_err(describe)?;
        for secret in page.items {
            rows.push(row(secret)?);
        }
        after = page.next_after;
        if after.is_none() {
            return Ok(rows);
        }
    }
}

pub(crate) async fn set_project_grant(
    machine_id: String,
    secret_id: String,
    revision: i64,
    project_id: i64,
    directory_id: String,
    granted: bool,
) -> Result<(), String> {
    machines::connection(&machine_id)?
        .set_project_secret_grant(SetProjectSecretGrant {
            reference: SecretRef {
                id: secret_id,
                revision,
            },
            project: kanto_contracts::projects::SavedProjectIdentity {
                project_id,
                directory_id,
            },
            granted,
        })
        .await
        .map_err(describe)?;
    Ok(())
}

pub(crate) async fn list_bot(machine_id: String, bot_id: String) -> Result<Vec<SecretRow>, String> {
    let connection = machines::connection(&machine_id)?;
    let mut after = None;
    let mut rows = Vec::new();
    loop {
        let page = connection
            .list_bot_secrets(bot_id.clone(), after)
            .await
            .map_err(describe)?;
        for secret in page.items {
            rows.push(row(secret)?);
        }
        after = page.next_after;
        if after.is_none() {
            return Ok(rows);
        }
    }
}

fn row(secret: SecretView) -> Result<SecretRow, String> {
    Ok(SecretRow {
        name: secret.definition.name.clone(),
        state: state_label(secret.state).to_owned(),
        id: secret.reference.id,
        revision: secret.reference.revision,
        definition: serde_json::to_string(&secret.definition).map_err(describe)?,
    })
}

async fn audit_page(
    connection: &impl SecretsConnection,
    id: String,
    before: Option<i64>,
) -> Result<String, String> {
    let page = connection
        .secret_audit(id, before)
        .await
        .map_err(describe)?;
    serde_json::to_string(&page).map_err(describe)
}

pub(crate) async fn audit(
    machine_id: String,
    id: String,
    before: Option<i64>,
) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    audit_page(&connection, id, before).await
}

pub(crate) async fn candidates(
    machine_id: String,
    project_directory_id: Option<String>,
    after: Option<String>,
) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let mut items = Vec::new();
    if after.is_none() {
        items.push(json!({
            "consumer": SecretConsumer::shell(),
            "label": "Shell commands",
            "project_directory_id": project_directory_id,
            "machine_only": false,
        }));
    }
    // Proxies are machine-wide and cannot use a project secret. Their inventory
    // is bounded by NetworkSettings and appears only on the first page.
    if after.is_none() && project_directory_id.is_none() {
        let network = connection.load_network_settings().await.map_err(describe)?;
        for proxy in network.configuration.proxies {
            items.push(json!({
                "consumer": SecretConsumer { kind: SecretConsumerKind::ProxyPassword, id: proxy.id, slot: "password".into() },
                "label": proxy.label,
                "project_directory_id": null,
                "machine_only": true,
            }));
        }
    }
    let page = connection
        .list_mcp_settings(after)
        .await
        .map_err(describe)?;
    for server in page.items {
        // An HTTP bearer is machine-wide: a project's or a bot's secret can't fill it.
        let (directory, slots, machine_only) = match server.definition.transport {
            McpTransport::StreamableHttp { .. } => (None, vec!["BEARER_TOKEN".to_owned()], true),
            McpTransport::Stdio {
                project_id,
                environment,
                ..
            } => (
                Some(project_id),
                environment
                    .into_iter()
                    .map(|binding| binding.name)
                    .collect(),
                false,
            ),
        };
        if project_directory_id.is_some() && directory != project_directory_id {
            continue;
        }
        for slot in slots {
            items.push(json!({
                "consumer": SecretConsumer { kind: SecretConsumerKind::McpEnvironment, id: server.reference.id.clone(), slot },
                "label": server.definition.label,
                "project_directory_id": directory,
                "machine_only": machine_only,
            }));
        }
    }
    Ok(json!({"items": items, "next_after": page.next_after}).to_string())
}

pub(crate) async fn save(machine_id: String, request: String) -> Result<SecretRow, String> {
    let request: SaveSecretRequest =
        serde_json::from_str(&request).map_err(|_| "Invalid secret details.".to_owned())?;
    let connection = machines::connection(&machine_id)?;
    row(connection.save_secret(request).await.map_err(describe)?)
}

pub(crate) async fn revoke(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .revoke_secret(ChangeSecretRequest {
            reference: SecretRef { id, revision },
        })
        .await
        .map_err(describe)?;
    Ok(())
}

pub(crate) async fn delete(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .delete_secret(ChangeSecretRequest {
            reference: SecretRef { id, revision },
        })
        .await
        .map_err(describe)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::{
        connection::ClientError,
        in_process::{InProcessBody, InProcessConnection},
    };

    #[tokio::test]
    async fn audit_keeps_selected_id_cursor_and_distinguishes_refusal_from_empty() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/settings/secrets/audit");
            assert_eq!(body["before"], 17);
            let owned = body["id"] == "owned";
            Box::pin(async move {
                if owned {
                    Ok(InProcessBody::from_bytes(
                        br#"{"entries":[],"next_before":null}"#.to_vec(),
                    ))
                } else {
                    Err(ClientError::Unauthorized)
                }
            })
        });
        let page = audit_page(&connection, "owned".into(), Some(17))
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&page).unwrap(),
            json!({"entries": [], "next_before": null})
        );
        assert!(audit_page(&connection, "other".into(), Some(17))
            .await
            .is_err());
    }
}

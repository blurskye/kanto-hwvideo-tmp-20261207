//! Standard MCP JSON import; plaintext ends at the named-secret write boundary.
use super::{authorize_settings, now, q, validate, Failure, McpSettings};
use crate::{credentials::named::NamedSecrets, identity::caller::AuthenticatedCaller};
use kanto_contracts::{
    mcp_settings::{
        ImportMcpServers, McpDefinition, McpEnvironmentRef, McpServerView, McpTransport,
        SaveMcpServer, MAX_MCP_IMPORT_BYTES,
    },
    secrets::{SecretConsumer, SecretConsumerKind, SecretInput},
};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    mcp_servers: BTreeMap<String, ImportedServer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedServer {
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, SecretInput>,
    url: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl McpSettings {
    /// Import new servers and their named secrets in one authenticated transaction.
    pub async fn import(
        &self,
        caller: &AuthenticatedCaller,
        request: ImportMcpServers,
    ) -> anyhow::Result<Vec<McpServerView>> {
        let json = request.json.expose_for_write();
        anyhow::ensure!(json.len() <= MAX_MCP_IMPORT_BYTES, Failure::Invalid);
        let config: Config = serde_json::from_str(json).map_err(|_| Failure::Invalid)?;
        anyhow::ensure!(
            (1..=100).contains(&config.mcp_servers.len()),
            Failure::Invalid
        );
        let p = caller.principal();
        caller.require_resources(&self.database, p.user_id(), &self.custody)?;
        let _custody = self.custody.operations().lock().await;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let project = request.project_id.as_deref();
        authorize_settings(&mut tx, p.user_id(), project).await?;
        let mut views = Vec::new();
        for (id, server) in config.mcp_servers {
            anyhow::ensure!(super::valid_server_id(&id), Failure::Invalid);
            let transport = match (server.command, server.url) {
                (Some(executable), None) if server.kind.as_deref().is_none_or(|t| t == "stdio") => {
                    anyhow::ensure!(server.env.len() <= 32, Failure::Invalid);
                    let mut environment = Vec::new();
                    for (name, input) in server.env {
                        let base = secret_name(&id, &name);
                        let secret = NamedSecrets::import_value(
                            &mut tx,
                            p.user_id(),
                            &base,
                            SecretConsumer {
                                kind: SecretConsumerKind::McpEnvironment,
                                id: id.clone(),
                                slot: name.clone(),
                            },
                            input,
                            now()?,
                        )
                        .await
                        .map_err(|e| match e {
                            crate::credentials::named::Failure::Invalid => {
                                anyhow::Error::new(Failure::Invalid)
                            }
                            other => anyhow::Error::new(other),
                        })?;
                        environment.push(McpEnvironmentRef { name, secret });
                    }
                    McpTransport::Stdio {
                        executable,
                        arguments: server.args,
                        project_id: project.unwrap_or_default().into(),
                        environment,
                    }
                }
                (None, Some(endpoint))
                    if server.args.is_empty()
                        && server.env.is_empty()
                        && server
                            .kind
                            .as_deref()
                            .is_none_or(|t| matches!(t, "http" | "streamable-http")) =>
                {
                    McpTransport::StreamableHttp {
                        endpoint,
                        bearer: None,
                    }
                }
                _ => anyhow::bail!(Failure::Invalid),
            };
            let definition = McpDefinition {
                label: id.clone(),
                id,
                transport,
            };
            validate(&definition).map_err(|_| Failure::Invalid)?;
            anyhow::ensure!(q::definition_fits_page(&definition)?, Failure::Invalid);
            views.push(
                q::save(
                    &mut tx,
                    p.user_id(),
                    &SaveMcpServer {
                        definition,
                        expected_revision: None,
                    },
                )
                .await?,
            );
        }
        anyhow::ensure!(
            serde_json::to_vec(&views)?.len() <= kanto_contracts::MAX_JSON_RESPONSE_BYTES,
            Failure::Invalid
        );
        Self::changed(&mut tx, p);
        tx.commit().await?;
        Ok(views)
    }
}

fn secret_name(server: &str, key: &str) -> String {
    format!("{server}_{key}")
        .bytes()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase() as char
            } else {
                '_'
            }
        })
        .collect()
}

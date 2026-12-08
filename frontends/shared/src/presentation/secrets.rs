//! How a stored secret's state reads in the settings lists.

use kanto_contracts::{
    hooks::{HookAction, HookCheck, HookDefinition, HookScope},
    mcp_settings::{McpServerView, McpTransport},
    network_settings::ProxyEndpoint,
    secrets::{SecretConsumer, SecretConsumerKind, SecretState},
};

const BEARER_SLOT: &str = "BEARER_TOKEN";

/// An exact configured binding and its display name.
#[derive(Clone, PartialEq)]
pub struct ConfiguredUse {
    pub consumer: SecretConsumer,
    pub label: String,
    project: Option<String>,
}

impl ConfiguredUse {
    /// Machine secrets can serve any configured use; project secrets must match its scope.
    pub fn permits(&self, project: Option<&str>) -> bool {
        self.consumer == SecretConsumer::shell()
            || project.is_none_or(|id| self.project.as_deref() == Some(id))
    }
}

/// The explicit grant for shell commands.
pub fn shell_use() -> ConfiguredUse {
    ConfiguredUse {
        consumer: SecretConsumer::shell(),
        label: "Shell commands".into(),
        project: None,
    }
}

/// The credential slot of a configured proxy.
pub fn proxy_use(proxy: &ProxyEndpoint) -> ConfiguredUse {
    ConfiguredUse {
        consumer: SecretConsumer {
            kind: SecretConsumerKind::ProxyPassword,
            id: proxy.id.clone(),
            slot: "password".into(),
        },
        label: format!("Proxy {} · password (this machine)", proxy.label),
        project: None,
    }
}

/// The environment bindings of a configured command hook.
pub fn hook_uses(hook: &HookDefinition) -> impl Iterator<Item = ConfiguredUse> + '_ {
    let command = match &hook.draft.action {
        HookAction::Command { command }
        | HookAction::ManagedFormatter { command }
        | HookAction::Check {
            check: HookCheck::Command { command },
        } => Some(command),
        _ => None,
    };
    command.into_iter().flat_map(move |command| {
        command.secrets.iter().map(move |binding| ConfiguredUse {
            consumer: SecretConsumer {
                kind: SecretConsumerKind::HookEnvironment,
                id: hook.id.clone(),
                slot: binding.environment_name.clone(),
            },
            label: format!("Hook {} · {}", hook.draft.name, binding.environment_name),
            // Secrets are only for a hook made for one project; it runs there.
            project: match &hook.draft.scope {
                HookScope::Project { directory_id } => Some(directory_id.clone()),
                HookScope::Machine | HookScope::Bot { .. } => None,
            },
        })
    })
}

/// The bearer credential or environment bindings of a configured MCP server.
pub fn mcp_uses(row: &McpServerView) -> Vec<ConfiguredUse> {
    let choice = |slot: &str, label: String, project: Option<String>| ConfiguredUse {
        consumer: SecretConsumer {
            kind: SecretConsumerKind::McpEnvironment,
            id: row.reference.id.clone(),
            slot: slot.into(),
        },
        label,
        project,
    };
    let label = &row.definition.label;
    match &row.definition.transport {
        McpTransport::StreamableHttp { .. } => vec![choice(
            BEARER_SLOT,
            format!("MCP {label} · bearer token (this machine)"),
            None,
        )],
        McpTransport::Stdio {
            environment,
            project_id,
            ..
        } => environment
            .iter()
            .map(|binding| {
                choice(
                    &binding.name,
                    format!("MCP {label} · {}", binding.name),
                    Some(project_id.clone()),
                )
            })
            .collect(),
    }
}

/// The words for a secret's state. A secret's value is never part of this.
pub fn state_label(state: SecretState) -> &'static str {
    match state {
        SecretState::Configured => "Configured",
        SecretState::Expired => "Expired",
        SecretState::Revoked => "Revoked",
        SecretState::Unavailable => "Unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_proxy_and_connector_choices_cannot_be_project_secrets() {
        let proxy = proxy_use(&ProxyEndpoint {
            id: "proxy-id".into(),
            label: "Proxy".into(),
            url: "https://proxy.example.test".into(),
            username: None,
            password: None,
            bypass_hosts: vec![],
        });
        let connector = ConfiguredUse {
            consumer: SecretConsumer {
                kind: SecretConsumerKind::ConnectorCredential,
                id: "connector-id".into(),
                slot: "bot_token".into(),
            },
            label: String::new(),
            project: None,
        };
        for choice in [proxy, connector] {
            assert!(choice.permits(None));
            assert!(!choice.permits(Some("project")));
        }
    }
}

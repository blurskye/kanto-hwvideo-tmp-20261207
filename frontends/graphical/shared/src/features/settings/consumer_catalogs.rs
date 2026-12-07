//! Read-only Settings catalog composition. Stable configured IDs are choices,
//! never execution grants. No credential values, discovery or provider effects.
use crate::{
    features::{
        draft::Edit,
        network_settings::{NetworkScopeOption, NetworkTargetCatalog, NetworkTargetInventory},
        permissions_settings::{PermissionToolCatalog, PermissionToolInventory},
        run_view,
        secrets::{SecretConsumerCatalog, SecretConsumerInventory, SecretConsumerOption},
    },
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{
    connection::ClientError, extension_settings::ExtensionSettingsConnection,
    hooks::HooksConnection, mcp_settings::McpSettingsConnection,
    network_settings::NetworkSettingsConnection, providers::ProviderAccountsConnection,
};
use kanto_contracts::{
    extension_settings::{tool_key, ExtensionKind, ExtensionView},
    mcp_settings::{McpServerView, McpTransport},
    network_settings::{NetworkScope, NetworkSettingsView},
};

use kanto_frontend_shared::presentation::secrets::{hook_uses, mcp_uses, proxy_use, ConfiguredUse};

const MAX_PAGES: usize = 20;

pub(super) struct Catalogs {
    pub(super) secrets: Vec<SecretConsumerOption>,
    pub(super) network: Vec<NetworkScopeOption>,
    pub(super) tools: Vec<(String, String)>,
    complete: bool,
}
#[derive(Debug, PartialEq)]
pub(super) enum CatalogFailure {
    Stale,
    Denied,
    Unavailable,
}
impl From<ClientError> for CatalogFailure {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Unauthorized
            | ClientError::Forbidden
            | ClientError::StaleContext
            | ClientError::Rejected(401 | 403) => Self::Denied,
            _ => Self::Unavailable,
        }
    }
}

pub(super) struct CatalogCapture {
    source: run_view::Source,
    project: Edit,
}
impl CatalogCapture {
    pub(super) fn capture(app: Signal<AppState>) -> Self {
        Self {
            source: run_view::capture(app),
            project: app.peek().ui.project_selection_view.clone(),
        }
    }
    fn current(&self) -> bool {
        self.source.current()
            && self
                .source
                .app
                .try_peek()
                .is_ok_and(|state| state.ui.project_selection_view == self.project)
    }
}
async fn validate(
    captured: &CatalogCapture,
    current: &impl Fn() -> bool,
) -> Result<(), CatalogFailure> {
    if !current() || !captured.current() {
        return Err(CatalogFailure::Stale);
    }
    let verified = captured.source.revalidate().await;
    if !current() || !captured.current() {
        return Err(CatalogFailure::Stale);
    }
    verified.map_err(Into::into)
}

pub(super) async fn load(
    captured: &CatalogCapture,
    current: impl Fn() -> bool,
) -> Result<Catalogs, CatalogFailure> {
    validate(captured, &current).await?;
    let source = &captured.source;
    let endpoint = source.endpoint()?;
    let mut secrets = vec![SecretConsumerOption {
        choice: kanto_frontend_shared::presentation::secrets::shell_use(),
        unavailable_reason: None,
    }];
    let (mut network, mut tools) = (Vec::new(), Vec::new());
    let mut complete = true;
    let result = endpoint.load_network_settings().await;
    validate(captured, &current).await?;
    project_proxies(&result?, &mut secrets);
    for provider in kanto_contracts::providers::inventory::all_providers() {
        let accounts = endpoint.list_provider_accounts(provider.id.into()).await;
        validate(captured, &current).await?;
        let accounts = accounts?;
        if accounts.is_empty() {
            continue;
        }
        project_provider(provider.id, provider.label, &accounts, &mut network);
    }
    let hooks = endpoint.hooks().await;
    validate(captured, &current).await?;
    for hook in hooks? {
        project_hook(&hook, &mut secrets);
    }
    let mut after = None;
    for _ in 0..MAX_PAGES {
        validate(captured, &current).await?;
        let result = endpoint.list_mcp_settings(after).await;
        validate(captured, &current).await?;
        let page = result?;
        for row in &page.items {
            project_mcp(row, &mut secrets, &mut network, &mut tools);
        }
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    complete &= after.is_none();
    let mut after = None;
    for _ in 0..MAX_PAGES {
        validate(captured, &current).await?;
        let result = endpoint.list_extensions(after).await;
        validate(captured, &current).await?;
        let page = result?;
        for row in &page.items {
            project_extension(row, &mut tools);
        }
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    complete &= after.is_none();
    tools.sort_by(|a, b| a.0.cmp(&b.0));
    tools.dedup_by(|a, b| a.0 == b.0);
    secrets.sort_by(|a, b| a.choice.consumer.cmp(&b.choice.consumer));
    secrets.dedup_by(|a, b| a.choice.consumer == b.choice.consumer);
    Ok(Catalogs {
        secrets,
        network,
        tools,
        complete,
    })
}

pub(super) async fn refresh(
    captured: &CatalogCapture,
    current: impl Fn() -> bool,
) -> Result<Catalogs, CatalogFailure> {
    let result = load(captured, &current).await;
    if matches!(result, Err(CatalogFailure::Unavailable))
        || result.as_ref().is_ok_and(|catalog| !catalog.complete)
    {
        // Retry this read once, not on a timer loop. Later view changes also re-read.
        futures_timer::Delay::new(std::time::Duration::from_millis(250)).await;
        return match load(captured, current).await {
            Err(CatalogFailure::Unavailable) => result,
            retry => retry,
        };
    }
    result
}

pub(super) fn provide(app: Signal<AppState>, active: bool, selected: super::SettingsTab) {
    let mut secrets = use_signal(|| None::<SecretConsumerInventory>);
    let mut network = use_signal(|| None::<NetworkTargetInventory>);
    let mut tools = use_signal(|| None::<PermissionToolInventory>);
    let mut accepted = use_signal(|| None::<CatalogCapture>);
    let mut flight = use_signal(Edit::default);
    use_context_provider(|| SecretConsumerCatalog(secrets));
    use_context_provider(|| NetworkTargetCatalog(network));
    use_context_provider(|| PermissionToolCatalog(tools));
    let identity = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.chat_sessions.authority.clone(),
            state.projects.selected_id.clone(),
            state.ui.project_selection_view.clone(),
            state.chat.selected_chat,
            state.chat.attachment_epoch,
        )
    });
    use_effect(use_reactive!(|active, selected| {
        let _ = identity.read().clone();
        let generation = Edit::default();
        flight.set(generation.clone());
        if accepted.peek().as_ref().is_some_and(|last| !last.current()) {
            accepted.set(None);
            secrets.set(None);
            network.set(None);
            tools.set(None);
        }
        if !active {
            return;
        }
        let _ = selected;
        let captured = CatalogCapture::capture(app);
        spawn(async move {
            let current = || flight.try_peek().is_ok_and(|ticket| *ticket == generation);
            let result = refresh(&captured, &current).await;
            if !current() || !captured.current() {
                return;
            }
            let source = captured.source.clone();
            match result {
                Ok(catalog) if catalog.complete || accepted.peek().is_none() => {
                    secrets.set(Some(SecretConsumerInventory {
                        source: source.clone(),
                        options: catalog.secrets,
                    }));
                    network.set(Some(NetworkTargetInventory {
                        source: source.clone(),
                        options: catalog.network,
                    }));
                    tools.set(Some(PermissionToolInventory {
                        source,
                        tools: catalog.tools,
                    }));
                    accepted.set(Some(captured));
                }
                Err(CatalogFailure::Denied) => {
                    accepted.set(None);
                    secrets.set(None);
                    network.set(None);
                    tools.set(None);
                }
                _ => {}
            }
        });
    }));
}

fn project_provider(
    id: &str,
    label: &str,
    accounts: &[kanto_contracts::providers::accounts::ProviderAccountView],
    network: &mut Vec<NetworkScopeOption>,
) {
    network.push(NetworkScopeOption {
        scope: NetworkScope::Provider(id.into()),
        label: format!("Provider {label}"),
        unavailable_reason: None,
    });
    for account in accounts {
        network.push(NetworkScopeOption {
            scope: NetworkScope::Account(account.id.clone()),
            label: format!("{label}, {}", account.label),
            unavailable_reason: account_unavailable(&account.method),
        });
    }
}

/// Claude Code and the Agent SDK own their transport, so Kanto's proxy cannot reach them.
fn account_unavailable(method: &str) -> Option<String> {
    matches!(method, "claude_code" | "agent_sdk").then(|| {
        "Claude runs its own transport for this connection method; Kanto proxy settings cannot be applied.".to_owned()
    })
}

fn secret_option(choice: ConfiguredUse) -> SecretConsumerOption {
    SecretConsumerOption {
        choice,
        unavailable_reason: None,
    }
}

fn project_hook(
    hook: &kanto_contracts::hooks::HookDefinition,
    secrets: &mut Vec<SecretConsumerOption>,
) {
    secrets.extend(hook_uses(hook).map(secret_option));
}

fn project_proxies(view: &NetworkSettingsView, secrets: &mut Vec<SecretConsumerOption>) {
    secrets.extend(
        view.configuration
            .proxies
            .iter()
            .map(proxy_use)
            .map(secret_option),
    );
}

fn project_mcp(
    row: &McpServerView,
    secrets: &mut Vec<SecretConsumerOption>,
    network: &mut Vec<NetworkScopeOption>,
    tools: &mut Vec<(String, String)>,
) {
    secrets.extend(mcp_uses(row).into_iter().map(secret_option));
    if matches!(
        &row.definition.transport,
        McpTransport::StreamableHttp { .. }
    ) {
        network.push(NetworkScopeOption {
            scope: NetworkScope::Mcp(row.reference.id.clone()),
            label: format!("MCP {}, HTTPS", row.definition.label),
            unavailable_reason: None,
        });
    }
    for tool in &row.tools {
        tools.push((
            row.reference.tool_policy_key(&tool.name),
            format!("MCP {}, {}", row.definition.label, tool.name),
        ));
    }
}
fn project_extension(row: &ExtensionView, tools: &mut Vec<(String, String)>) {
    if row.kind == ExtensionKind::Wasm {
        for tool in &row.available_tools {
            tools.push((
                tool_key(&row.reference.id, tool),
                format!("{}, {tool}", row.name),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::secrets::{SecretConsumer, SecretConsumerKind};
    #[test]
    fn provider_and_account_targets_do_not_require_an_mcp_server() {
        let accounts =
            ["one", "two"].map(
                |id| kanto_contracts::providers::accounts::ProviderAccountView {
                    region: String::new(),
                    connection_message: None,
                    method: String::new(),
                    revision: Some(1),
                    operation_id: None,
                    claim_required: false,
                    id: id.into(),
                    provider_id: "claude".into(),
                    label: id.into(),
                    enabled: true,
                    credential_present: true,
                    signed_in_as: None,
                    plan: None,
                },
            );
        let mut network = Vec::new();
        project_provider("claude", "Claude", &accounts, &mut network);
        assert_eq!(
            network
                .iter()
                .map(|option| option.scope.clone())
                .collect::<Vec<_>>(),
            vec![
                NetworkScope::Provider("claude".into()),
                NetworkScope::Account("one".into()),
                NetworkScope::Account("two".into())
            ]
        );
        assert!(network
            .iter()
            .all(|option| option.unavailable_reason.is_none()));
        // Accounts that run Claude Code or the Agent SDK own their transport; the provider row does not.
        network.clear();
        let sdk =
            accounts.map(
                |account| kanto_contracts::providers::accounts::ProviderAccountView {
                    region: String::new(),
                    method: "agent_sdk".into(),
                    ..account
                },
            );
        project_provider("claude", "Claude", &sdk, &mut network);
        assert!(network.iter().all(|option| match option.scope {
            NetworkScope::Provider(_) => option.unavailable_reason.is_none(),
            _ => option.unavailable_reason.is_some(),
        }));
    }

    #[test]
    fn hook_environment_slots_are_exact_secret_choices_without_mcp_or_proxy() {
        use kanto_contracts::hooks::*;
        let hook = HookDefinition {
            id: "hook-id".into(),
            revision: 1,
            enabled: false,
            draft: HookDraft {
                schema_version: HOOK_SCHEMA_VERSION,
                name: "Build".into(),
                event: HookEventKind::BeforeRun,
                // Secrets are for a hook made for one project.
                scope: HookScope::Project {
                    directory_id: "project".into(),
                },
                filter: HookFilter::default(),
                timeout_seconds: 30,
                failure_policy: HookFailurePolicy::Required,
                order: 0,
                action: HookAction::Command {
                    command: HookCommand {
                        executable: "/bin/build".into(),
                        arguments: vec![],
                        cwd: ".".into(),
                        secrets: vec![HookSecretBinding {
                            secret_id: "token".into(),
                            expected_revision: 1,
                            environment_name: "APP_TOKEN".into(),
                        }],
                    },
                },
            },
        };
        let mut options = vec![];
        project_hook(&hook, &mut options);
        assert_eq!(options.len(), 1);
        assert_eq!(
            options[0].choice.consumer,
            SecretConsumer {
                kind: SecretConsumerKind::HookEnvironment,
                id: "hook-id".into(),
                slot: "APP_TOKEN".into()
            }
        );
        assert!(options[0].unavailable_reason.is_none());
        assert!(options[0].choice.permits(None));
        assert!(options[0].choice.permits(Some("project")));
        assert!(!options[0].choice.permits(Some("other")));
    }
    #[test]
    fn configured_mcp_ids_not_labels_define_exact_secret_and_tool_choices() {
        use kanto_contracts::{mcp_settings::McpEnvironmentRef, secrets::SecretRef};

        let mut row = McpServerView {
            reference: kanto_contracts::mcp_settings::McpRef {
                id: "saved-id".into(),
                revision: 7,
            },
            definition: kanto_contracts::mcp_settings::McpDefinition {
                id: "saved-id".into(),
                label: "display-only".into(),
                transport: McpTransport::StreamableHttp {
                    endpoint: "https://example.test/mcp".into(),
                    bearer: None,
                },
            },
            enabled: false,
            policy_revision: 0,
            allowed_tools: vec![],
            tools: vec![kanto_contracts::mcp::McpToolSummary {
                server_id: "saved-id".into(),
                name: "read".into(),
                description: String::new(),
                input_schema: serde_json::json!({}),
            }],
            discovery: kanto_contracts::mcp_settings::DiscoveryState::Confirmed,
        };
        let (mut secrets, mut network, mut tools) = (Vec::new(), Vec::new(), Vec::new());
        project_mcp(&row, &mut secrets, &mut network, &mut tools);
        assert_eq!(
            secrets[0].choice.consumer,
            SecretConsumer {
                kind: SecretConsumerKind::McpEnvironment,
                id: "saved-id".into(),
                slot: "BEARER_TOKEN".into()
            }
        );
        assert!(secrets[0].choice.permits(None));
        assert!(!secrets[0].choice.permits(Some("project")));
        assert_eq!(network[0].scope, NetworkScope::Mcp("saved-id".into()));
        assert_eq!(tools[0].0, "mcp:saved-id:read");
        assert!(
            row.allowed_tools.is_empty(),
            "catalog projection does not grant or enable anything"
        );

        row.definition.transport = McpTransport::Stdio {
            executable: "program".into(),
            arguments: vec![],
            project_id: "project".into(),
            environment: vec![McpEnvironmentRef {
                name: "BEARER_TOKEN".into(),
                secret: SecretRef {
                    id: "secret".into(),
                    revision: 1,
                },
            }],
        };
        let choices = mcp_uses(&row);
        assert_eq!(choices[0].consumer, secrets[0].choice.consumer);
        assert!(choices[0].permits(None));
        assert!(choices[0].permits(Some("project")));
        assert!(!choices[0].permits(Some("other")));
    }
}

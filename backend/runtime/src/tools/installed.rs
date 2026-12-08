//! Admitted MCP and Wasm tool definitions and dispatch. Effect owners recheck grants.
use crate::storage::db::{
    queries::{
        credentials::named as authority, extension_settings as extensions, mcp_settings as mcp,
        tool_policy_settings as rules,
    },
    Database, Transaction,
};
use kanto_contracts::{
    extension_settings::{tool_key, ExtensionRef},
    mcp_settings::McpRef,
    providers::wire::ToolDefinition,
    runs::access::AccessScope,
    tools::{
        policy::{SaveToolPolicy, ToolPolicyView},
        ProjectToolResult,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundInstalledTool {
    definition: ToolDefinition,
    policy_key: String,
    target: Target,
    /// The MCP server or extension and the tool's own name, for `tool_search`.
    #[serde(default)]
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_description: Option<String>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum Target {
    Extension {
        reference: ExtensionRef,
        tool: String,
    },
    Mcp {
        reference: McpRef,
        tool: String,
    },
}
impl BoundInstalledTool {
    pub fn definition(&self) -> &ToolDefinition {
        &self.definition
    }
    pub fn policy_key(&self) -> &str {
        &self.policy_key
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub(crate) fn discovery_source(&self) -> ((&str, &str), &str, Option<&str>) {
        let (kind, id, tool) = match &self.target {
            Target::Mcp { reference, tool } => ("MCP server", reference.id.as_str(), tool.as_str()),
            Target::Extension { reference, tool } => {
                ("Extension", reference.id.as_str(), tool.as_str())
            }
        };
        let name = self
            .source
            .strip_suffix(tool)
            .and_then(|name| name.strip_suffix(": "))
            .unwrap_or(&self.source);
        ((kind, id), name, self.source_description.as_deref())
    }
    pub(crate) fn is_external(&self) -> bool {
        matches!(&self.target, Target::Mcp { .. })
    }
}
/// Apply a revision-checked set of on/off switches without replacing other rules.
pub(crate) async fn set_selection(
    tx: &mut Transaction<'_>,
    principal: &str,
    current: ToolPolicyView,
    keys: impl IntoIterator<Item = (String, bool)>,
) -> anyhow::Result<()> {
    let ToolPolicyView {
        revision,
        mut policy,
        ..
    } = current;
    let previous = policy.clone();
    for (key, on) in keys {
        policy.set_tool_on(&key, on);
    }
    if previous != policy {
        crate::policy::settings::validate(&policy)?;
        rules::save(
            tx,
            principal,
            &SaveToolPolicy {
                expected_revision: revision,
                policy,
            },
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn enabled_count(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<usize> {
    let policy = rules::load(tx, principal).await?;
    rules::installed_count(
        tx,
        principal,
        &rules::active_installed(&policy.policy),
        true,
    )
    .await
}

pub(crate) async fn check_limits(
    tx: &mut Transaction<'_>,
    principal: &str,
    before: usize,
) -> anyhow::Result<()> {
    let after = enabled_count(tx, principal).await?;
    anyhow::ensure!(
        after <= 256 || after <= before,
        "Installed tools exceed the total limit of 256; reduce grants before enabling."
    );
    extensions::check_tool_bytes(tx, principal).await?;
    Ok(())
}

/// Common admission calls in its existing writer. Discovery/installation alone NEVER creates definitions.
pub async fn capture(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    scope: AccessScope,
    isolated: bool,
) -> anyhow::Result<Vec<BoundInstalledTool>> {
    authority::authorize(tx, principal, project, false).await?;
    if !scope.permits_unconfined_tools() {
        return Ok(vec![]);
    }
    let policy = rules::load(tx, principal).await?;
    let active = rules::active_installed(&policy.policy);

    let mut catalog = vec![];
    for extension in extensions::allowed_tools(tx, principal, &active).await? {
        let source_description = extension
            .description
            .as_deref()
            .and_then(super::search::source_description_preview);
        for tool in extension.tools {
            let key = tool_key(&extension.reference.id, &tool.id);
            let source = format!("{}: {}", extension.name, tool.id);
            catalog.push(BoundInstalledTool {
                definition: ToolDefinition {
                    name: wire_name("wasm", &key),
                    description: tool.description,
                    parameters: tool.parameters,
                },
                policy_key: key,
                target: Target::Extension {
                    reference: extension.reference.clone(),
                    tool: tool.id,
                },
                source,
                source_description: source_description.clone(),
            });
        }
    }
    let host_commands =
        crate::policy::access::permits(scope, crate::policy::access::Effect::HostCommand);
    let mcp_project = if isolated { None } else { project };
    for (reference, label, tool) in
        mcp::allowed_tools(tx, principal, mcp_project, host_commands, &active).await?
    {
        let key = reference.tool_policy_key(&tool.name);
        // The wire name is a digest, so the tool's own name goes in the
        // source text that `tool_search` shows and matches.
        let source = format!("{label}: {}", tool.name);
        catalog.push(BoundInstalledTool {
            definition: ToolDefinition {
                name: wire_name("mcp", &key),
                description: tool.description,
                parameters: tool.input_schema,
            },
            policy_key: key,
            target: Target::Mcp {
                reference,
                tool: tool.name,
            },
            source,
            source_description: None,
        });
    }
    anyhow::ensure!(
        catalog.len() <= 256,
        "Installed tool admission exceeds 256 definitions."
    );
    let mut names = std::collections::BTreeSet::new();
    for tool in &catalog {
        crate::providers::validate_tool_name(&tool.definition.name)?;
        anyhow::ensure!(
            names.insert(tool.definition.name.clone()),
            "Installed tool wire identity collision."
        );
    }
    Ok(catalog)
}
/// Parent calls only with binding found by EXACT name in the durable admitted catalog, after normal tool-start intent.
pub async fn execute(
    database: &Database,
    custody: crate::credentials::CredentialCustody,
    stdio: std::sync::Arc<crate::integrations::mcp::stdio::Pool>,
    data_dir: &std::path::Path,
    run_id: &str,
    chat_id: i64,
    call_id: &str,
    binding: &BoundInstalledTool,
    arguments: serde_json::Value,
    policy_revision: i64,
) -> anyhow::Result<ProjectToolResult> {
    let (_, accepted, _, _, _) = crate::runs::service::load_execution(database, run_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Installed tool attempt unavailable."))?;
    anyhow::ensure!(
        accepted.mode != kanto_contracts::runs::AgentRunMode::Plan
            && accepted.connector_delegation.is_none()
            && accepted.chat_id == chat_id
            && accepted.tool_policy_revision.unwrap_or(0) == policy_revision
            && accepted
                .installed_tools
                .iter()
                .any(|captured| captured == binding),
        "Installed tool does not match the exact accepted binding/policy; no effect."
    );
    anyhow::ensure!(
        crate::storage::db::queries::hooks::installed_tool_started(
            database,
            run_id,
            call_id,
            &binding.definition.name
        )
        .await?,
        "Installed effect lacks an open ordinary durable tool-start intent; no invocation."
    );
    if let Some(authority) = crate::tools::dispatch::current_effect_authority() {
        authority().await?;
    }
    match &binding.target {
        Target::Extension { reference, tool } => {
            let result = crate::extensions::settings::ExtensionSettings::new(database.clone())
                .invoke_tool(run_id, chat_id, reference, tool, arguments, policy_revision)
                .await?;
            Ok(ProjectToolResult {
                ok: true,
                output: serde_json::to_string(&result.output)?,
                sources: None,
                project_details: None,
            })
        }
        Target::Mcp { reference, tool } => {
            let result = crate::integrations::mcp::settings::McpSettings::new(
                database.clone(),
                custody,
                stdio,
                data_dir.into(),
            )
            .invoke(run_id, chat_id, reference, tool, arguments, policy_revision)
            .await?;
            Ok(ProjectToolResult {
                ok: result.ok,
                output: result.output,
                sources: None,
                project_details: None,
            })
        }
    }
}
fn wire_name(prefix: &str, key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{prefix}_{}", &digest[..56])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn installation_and_enablement_do_not_advertise_unallowed_tools() {
        let root = crate::storage::db::test_support::TestDirectory::new();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        crate::storage::db::test_support::execute(
            &store.database,
            "insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',1,2,2)",
        )
        .await
        .unwrap();
        let resources =
            crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
        let caller = crate::identity::caller::test_support::caller(&resources, "owner")
            .await
            .unwrap();
        let db = &store.database;
        let p = caller.principal();
        let bytes=wat::parse_str(r#"(module (memory (export "memory") 1)
            (func (export "kanto_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "kanto_free") (param i32 i32))
            (func (export "echo") (param i32 i32) (result i64) local.get 0 i64.extend_i32_u i64.const 32 i64.shl local.get 1 i64.extend_i32_u i64.or))"#).unwrap();
        const TOOL_COUNT: usize = 100;
        let allowed_tools: Vec<_> = (0..TOOL_COUNT).map(|i| format!("echo-{i}")).collect();
        let manifest = kanto_contracts::extensions::ExtensionManifest {
            id: "one-extra".into(),
            name: "One".into(),
            version: "1".into(),
            description: Some(format!("  Echo\n\t{}", "雪".repeat(120))),
            author: None,
            capabilities: Default::default(),
            wasm: vec![kanto_contracts::extensions::WasmModule {
                id: "main".into(),
                path: "main.wasm".into(),
                abi: "kanto:json-v0".into(),
                permissions: Default::default(),
            }],
            contributes: kanto_contracts::extensions::ExtensionContributions {
                tools: allowed_tools
                    .iter()
                    .map(|id| kanto_contracts::extensions::ToolContribution {
                        id: id.clone(),
                        title: "Echo".into(),
                        description: "Echo JSON".into(),
                        parameters: serde_json::json!({"type":"object"}),
                        module: "main".into(),
                        function: "echo".into(),
                    })
                    .collect(),
                ..Default::default()
            },
        };
        let owner = crate::extensions::settings::ExtensionSettings::new(db.clone());
        let installed = owner
            .install(
                &caller,
                kanto_contracts::extension_settings::InstallExtension {
                    expected_revision: None,
                    bundle: kanto_contracts::extension_settings::ExtensionBundle::Wasm {
                        manifest: manifest.clone(),
                        modules: vec![kanto_contracts::extension_settings::ModuleBytes {
                            id: "main".into(),
                            bytes: bytes.clone(),
                        }],
                    },
                },
            )
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(
            capture(&mut tx, p.user_id(), None, AccessScope::FullAccess, false)
                .await
                .unwrap()
                .is_empty()
        );
        tx.commit().await.unwrap();
        let enabled = owner
            .configure(
                &caller,
                kanto_contracts::extension_settings::ConfigureExtension {
                    reference: installed.reference,
                    policy_revision: installed.policy_revision,
                    enabled: true,
                    allowed_tools: vec![],
                    instructions_granted: false,
                },
            )
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(
            capture(&mut tx, p.user_id(), None, AccessScope::FullAccess, false)
                .await
                .unwrap()
                .is_empty()
        );
        tx.commit().await.unwrap();
        let configured = owner
            .configure(
                &caller,
                kanto_contracts::extension_settings::ConfigureExtension {
                    reference: enabled.reference,
                    policy_revision: enabled.policy_revision,
                    enabled: true,
                    allowed_tools,
                    instructions_granted: false,
                },
            )
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(capture(
            &mut tx,
            p.user_id(),
            None,
            AccessScope::WorkspaceWrite,
            false
        )
        .await
        .unwrap()
        .is_empty());
        let mut request: crate::runs::context::AdmittedRunRequest =
            serde_json::from_value(serde_json::json!({
                "prompt": "Echo JSON",
                "execution_principal": p.user_id(),
            }))
            .unwrap();
        request.installed_tools =
            capture(&mut tx, p.user_id(), None, AccessScope::FullAccess, false)
                .await
                .unwrap();
        assert_eq!(request.installed_tools.len(), TOOL_COUNT);

        // Snapshots retain the normalized source description for discovery.
        let encoded = request.encode_snapshot().unwrap();
        let restored =
            crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&encoded).unwrap();
        let preview = format!("Echo {}", "雪".repeat(120));
        assert!(restored
            .installed_tools
            .iter()
            .all(|tool| tool.source_description.as_deref() == Some(preview.as_str())));
        assert!(
            capture(&mut tx, "other", None, AccessScope::FullAccess, false)
                .await
                .unwrap()
                .is_empty()
        );
        let saved_key = configured.reference.tool_policy_key("echo-0");
        assert!(request
            .installed_tools
            .iter()
            .any(|tool| tool.policy_key() == saved_key));
        tx.commit().await.unwrap();

        use kanto_contracts::tools::policy::{SaveToolPolicy, ToolApproval, ToolPolicy, ToolRule};
        crate::policy::settings::ToolPolicies::new(db.clone())
            .save(
                &caller,
                SaveToolPolicy {
                    expected_revision: configured.policy_revision,
                    policy: ToolPolicy {
                        rules: (0..TOOL_COUNT)
                            .map(|i| {
                                let mut rule = ToolRule::unrestricted(
                                    configured.reference.tool_policy_key(&format!("echo-{i}")),
                                );
                                rule.set_approval(if i == 0 {
                                    ToolApproval::Off
                                } else {
                                    ToolApproval::Default
                                });
                                rule
                            })
                            .collect(),
                        ..ToolPolicy::default()
                    },
                },
            )
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        let admitted = capture(&mut tx, p.user_id(), None, AccessScope::FullAccess, false)
            .await
            .unwrap();
        assert_eq!(admitted.len(), TOOL_COUNT - 1);
        assert!(admitted.iter().all(|tool| tool.policy_key() != saved_key));
        tx.commit().await.unwrap();
        let mut updated_manifest = manifest;
        let mut added = updated_manifest.contributes.tools.remove(0);
        added.id = "fresh-tool".into();
        updated_manifest.contributes.tools.push(added);
        updated_manifest.version = "2".into();
        let updated = owner
            .install(
                &caller,
                kanto_contracts::extension_settings::InstallExtension {
                    expected_revision: Some(configured.reference.revision),
                    bundle: kanto_contracts::extension_settings::ExtensionBundle::Wasm {
                        manifest: updated_manifest,
                        modules: vec![kanto_contracts::extension_settings::ModuleBytes {
                            id: "main".into(),
                            bytes,
                        }],
                    },
                },
            )
            .await
            .unwrap();
        assert!(updated.enabled);
        assert_eq!(updated.allowed_tools.len(), TOOL_COUNT - 1);
        assert!(!updated
            .allowed_tools
            .iter()
            .any(|tool| tool == "fresh-tool"));
        let settings = crate::policy::settings::ToolPolicies::new(db.clone());
        let policy = settings.load(p).await.unwrap();
        assert!(policy
            .policy
            .rules
            .iter()
            .all(|rule| rule.tool != saved_key));
        owner.uninstall(&caller, updated.reference).await.unwrap();
        assert!(settings.load(p).await.unwrap().policy.rules.is_empty());
    }
    #[tokio::test]
    async fn installed_activity_keeps_source_and_operation_through_serialization() {
        for (prefix, source, target) in [
            (
                "mcp",
                "Project server: search",
                Target::Mcp {
                    reference: McpRef {
                        id: "server".into(),
                        revision: 1,
                    },
                    tool: "search".into(),
                },
            ),
            (
                "wasm",
                "Formatter: format",
                Target::Extension {
                    reference: ExtensionRef {
                        id: "formatter".into(),
                        revision: 1,
                    },
                    tool: "format".into(),
                },
            ),
        ] {
            let name = wire_name(prefix, source);
            let binding = BoundInstalledTool {
                definition: ToolDefinition {
                    name: name.clone(),
                    description: "Tool".into(),
                    parameters: serde_json::json!({}),
                },
                policy_key: source.into(),
                target,
                source: source.into(),
                source_description: None,
            };
            let call = kanto_contracts::providers::wire::ToolCall {
                id: "call".into(),
                name,
                arguments: serde_json::json!({}),
            };
            let live = crate::tools::presentation::for_installed(&call, &[binding]).await;
            assert_eq!(live.title, source);
            let reloaded: kanto_contracts::tools::ToolPresentation =
                serde_json::from_str(&serde_json::to_string(&live).unwrap()).unwrap();
            assert_eq!(reloaded.title, source);
        }
    }

    #[test]
    fn wire_names_are_provider_valid_deterministic_and_do_not_use_labels() {
        let a = wire_name("wasm", &tool_key("one:two", "read"));
        assert_eq!(a, wire_name("wasm", &tool_key("one:two", "read")));
        assert_ne!(a, wire_name("wasm", &tool_key("one", "two:read")));
        crate::providers::validate_tool_name(&a).unwrap();
        assert!(serde_json::from_str::<BoundInstalledTool>("{}").is_err());
    }
}

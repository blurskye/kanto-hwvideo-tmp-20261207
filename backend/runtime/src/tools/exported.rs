//! Provider-owned exported tools: the static catalog and its display/policy
//! lookups, plus authenticated discovery and execution. Authenticated paths take
//! the installed runtime's credential store and credential-operation guard.
use crate::credentials::scrub::Scrubber;
use crate::credentials::service::RotationPersistenceFailure;
use crate::providers::adapter::ProviderAdapter;
use crate::storage::db::Database;
use kanto_contracts::providers::metadata::ProviderExportedTool;
use kanto_contracts::providers::wire::ToolDefinition;
use kanto_contracts::tools::{ToolCancellation, ToolPresentationKind};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static DYNAMIC_CATALOGS: OnceLock<Mutex<HashMap<String, (Instant, Vec<ProviderExportedTool>)>>> =
    OnceLock::new();

pub async fn catalog() -> anyhow::Result<Vec<(&'static dyn ProviderAdapter, ProviderExportedTool)>>
{
    // Paint and cancellation-policy lookup must never discover with ambient credentials.
    Ok(crate::providers::adapters::all_provider_adapters()
        .into_iter()
        .flat_map(|adapter| {
            adapter
                .exported_tools()
                .into_iter()
                .map(move |tool| (adapter, tool))
        })
        .collect())
}

pub async fn catalog_entry(
    tool_name: &str,
) -> anyhow::Result<Option<(&'static dyn ProviderAdapter, ProviderExportedTool)>> {
    Ok(catalog()
        .await?
        .into_iter()
        .find(|(_, tool)| tool.definition.name == tool_name))
}

pub async fn presentation(name: &str) -> Option<(String, ToolPresentationKind)> {
    catalog().await.ok()?.into_iter().find_map(|(_, tool)| {
        (tool.definition.name == name).then_some((tool.label, tool.presentation))
    })
}

/// Display metadata from this run's already discovered account, without I/O.
pub(crate) fn bound_presentation(
    request: &crate::runs::context::AdmittedRunRequest,
    name: &str,
) -> Option<ProviderExportedTool> {
    let (provider, account, revision) = request.tool_accounts.get(name)?;
    cached_tool(
        request.execution_principal.as_deref()?,
        provider,
        account,
        *revision,
        name,
    )
}

/// Resolve metadata for the exact pinned account. Only a selected search
/// backend can discover on a cache miss, with the same guard as execution.
pub(crate) async fn search_tool(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    adapter: &'static dyn ProviderAdapter,
    principal: &str,
    run: &str,
    chat: i64,
    name: &str,
    pin: &(String, String, i64),
) -> anyhow::Result<Option<ProviderExportedTool>> {
    let (provider, account, model_revision) = pin;
    let (revision, observation) = crate::providers::accounts::observation::account_observation(
        database, principal, provider, account,
    )
    .await?;
    anyhow::ensure!(
        observation.model_revision == *model_revision,
        "Provider tool account revision changed."
    );
    if let Some(tool) = cached_tool(principal, provider, account, revision, name) {
        return Ok(Some(tool));
    }

    let key =
        serde_json::to_string(&(catalog_namespace(), principal, provider, account, revision))?;
    let deadline = tokio::time::Instant::now() + EXPORTED_TOOL_DEADLINE;
    let tools = tokio::time::timeout_at(deadline, async {
        let (client, credential) = ExportedDispatch::new(database, run, chat, name, pin)
            .prepare(credentials, operation, principal, adapter)
            .await?;
        dynamic_tools(adapter, key, &credential, &client, deadline).await
    })
    .await??;
    Ok(tools.into_iter().find(|tool| tool.definition.name == name))
}

fn cached_tool(
    principal: &str,
    provider: &str,
    account: &str,
    revision: i64,
    name: &str,
) -> Option<ProviderExportedTool> {
    let key = serde_json::to_string(&(catalog_namespace(), principal, provider, account, revision))
        .ok()?;
    let cache = DYNAMIC_CATALOGS.get()?.lock().ok()?;
    cache
        .get(&key)?
        .1
        .iter()
        .find(|tool| tool.definition.name == name)
        .cloned()
}

pub async fn cancellation_policy(name: &str) -> ToolCancellation {
    catalog_entry(name)
        .await
        .ok()
        .flatten()
        .map(|(_, tool)| tool.cancellation)
        .unwrap_or(ToolCancellation::Settle)
}

#[cfg(test)]
mod credential_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bound_dynamic_presentation_uses_cached_account_metadata_without_discovery() {
        let principal = format!("display-{}", uuid::Uuid::new_v4());
        let request: crate::runs::context::AdmittedRunRequest =
            serde_json::from_value(serde_json::json!({
                "chat_id":1,"prompt":"display","execution_principal":principal,
                "tool_accounts":{"zai__web_search":["fixture","account",7]}
            }))
            .unwrap();
        let tool = ProviderExportedTool {
            definition: ToolDefinition {
                name: "zai__web_search".into(),
                description: String::new(),
                parameters: serde_json::json!({}),
            },
            label: "Z.AI web search".into(),
            presentation: ToolPresentationKind::Search,
            cancellation: ToolCancellation::Settle,
            experimental: false,
        };
        let key = serde_json::to_string(&(
            catalog_namespace(),
            principal.as_str(),
            "fixture",
            "account",
            7,
        ))
        .unwrap();
        DYNAMIC_CATALOGS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap()
            .insert(key.clone(), (Instant::now(), vec![tool]));
        let call = kanto_contracts::providers::wire::ToolCall {
            id: "call".into(),
            name: "zai__web_search".into(),
            arguments: serde_json::json!({"search_query":"日本語"}),
        };
        let view = crate::tools::presentation::for_request(&call, &request).await;
        assert_eq!(view.title, "Z.AI web search");
        assert_eq!(view.kind, ToolPresentationKind::Search);
        assert_eq!(view.search_query.as_deref(), Some("日本語"));
        DYNAMIC_CATALOGS.get().unwrap().lock().unwrap().remove(&key);
    }

    #[test]
    fn account_catalogs_merge_by_identity_and_prefer_the_bound_definition() {
        let adapter = crate::providers::adapters::find_adapter("google", "gemini_signin").unwrap();
        let mut a = adapter.exported_tools().remove(0);
        a.definition.description = "Old account description".into();
        let mut b = a.clone();
        b.definition.description = "Bound account description".into();
        b.definition.parameters =
            serde_json::json!({"type":"object","properties":{"new":{"type":"string"}}});
        for reverse in [false, true] {
            let mut catalog = Vec::new();
            let entries = if reverse {
                vec![("b", b.clone()), ("a", a.clone())]
            } else {
                vec![("a", a.clone()), ("b", b.clone())]
            };
            for (account, tool) in entries {
                merge_account_tool(&mut catalog, adapter, tool, account, 1, Some("b"));
            }
            assert_eq!(catalog.len(), 1);
            assert_eq!(catalog[0].1, b);
            assert_eq!(catalog[0].2.len(), 2);
            let mut unrelated = a.clone();
            unrelated.definition.name = "unrelated_tool".into();
            merge_account_tool(&mut catalog, adapter, unrelated, "a", 1, None);
            assert_eq!(catalog.len(), 2);
        }
    }

    #[tokio::test]
    async fn failed_catalog_refresh_backs_off_with_the_applicable_cached_tools() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let adapter = crate::providers::adapters::find_adapter("zai", "").unwrap();
        let client =
            crate::providers::data::AdapterClient::for_provider(fixture.database.clone(), "zai");
        let tools = crate::providers::adapters::find_adapter("google", "")
            .unwrap()
            .exported_tools();
        let key = uuid::Uuid::new_v4().to_string();
        let cache = DYNAMIC_CATALOGS.get_or_init(|| Mutex::new(HashMap::new()));
        cache.lock().unwrap().insert(
            key.clone(),
            (Instant::now() - Duration::from_secs(600), tools.clone()),
        );
        let deadline = tokio::time::Instant::now() + CATALOG_DEADLINE;
        // No captured transport: real discovery fails without sending a request.
        assert_eq!(
            dynamic_tools(adapter, key.clone(), "fixture", &client, deadline)
                .await
                .unwrap(),
            tools
        );
        let attempted = cache.lock().unwrap()[&key].0;
        assert!(attempted.elapsed() < Duration::from_secs(1));
        assert_eq!(
            dynamic_tools(adapter, key.clone(), "fixture", &client, deadline)
                .await
                .unwrap(),
            tools
        );
        assert_eq!(cache.lock().unwrap().remove(&key).unwrap().0, attempted);
        std::fs::remove_dir_all(&fixture.root).unwrap();
    }

    #[test]
    fn authenticated_response_masks_the_credential_in_text_and_sources() {
        use crate::providers::adapter::ExportedToolResult;
        use kanto_contracts::tools::{ToolSource, ToolSources};

        let token = "rotated-fixture-credential";
        let result = ExportedToolResult {
            ok: true,
            output: format!("result: {token}"),
            sources: Some(ToolSources {
                links: vec![ToolSource {
                    title: token.into(),
                    url: format!("https://example.invalid/?token={token}"),
                    excerpt: Some(format!("excerpt: {token}")),
                }],
                more: false,
            }),
            updated_credential: Some(token.into()),
        }
        .redact_credential(token);
        assert_eq!(result.output, "result: [REDACTED]");
        let sources = result.sources.unwrap();
        assert_eq!(sources.links[0].title, "[REDACTED]");
        assert_eq!(
            sources.links[0].url,
            "https://example.invalid/?token=[REDACTED]"
        );
        assert_eq!(
            sources.links[0].excerpt.as_deref(),
            Some("excerpt: [REDACTED]")
        );
        assert_eq!(result.updated_credential.as_deref(), Some(token));
    }

    #[tokio::test]
    async fn static_catalog_never_discovers_with_ambient_credentials() {
        let catalog = catalog().await.unwrap();
        assert!(catalog.len() > 5, "built-in exported tools must be present");
        let policy = cancellation_policy("missing-provider-tool").await;
        assert_eq!(policy, ToolCancellation::Settle);
        assert!(presentation("missing-provider-tool").await.is_none());
    }
}

/// Per-process namespace for the dynamic-tool cache key: entries never leak
/// across restarts or processes.
pub fn catalog_namespace() -> u128 {
    static NAMESPACE: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *NAMESPACE.get_or_init(rand::random)
}

pub async fn capture_accounts(
    database: &Database,
    principal: &str,
) -> anyhow::Result<std::collections::BTreeMap<String, (String, String, i64)>> {
    crate::storage::db::queries::providers::frozen_tool_accounts(database, principal).await
}

/// The exported tools offered for these pinned accounts, with their owning provider.
pub async fn offered(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    principal: &str,
    pins: &std::collections::BTreeMap<String, (String, String, i64)>,
) -> anyhow::Result<Vec<(&'static dyn ProviderAdapter, ProviderExportedTool)>> {
    if pins.is_empty() {
        return Ok(Vec::new());
    }
    let current = capture_accounts(database, principal).await?;
    anyhow::ensure!(
        pins.iter()
            .all(|(name, pin)| current.get(name) == Some(pin)),
        "Provider tool authorization changed after submission."
    );
    Ok(
        catalog_accounts_for(database, credentials, operation, principal, Some(pins))
            .await?
            .into_iter()
            .filter(|(_, tool, accounts)| {
                pins.get(&tool.definition.name).is_some_and(|pin| {
                    current.get(&tool.definition.name) == Some(pin)
                        && accounts.iter().any(|(id, _)| id == &pin.1)
                })
            })
            .map(|(adapter, tool, _)| (adapter, tool))
            .collect(),
    )
}

pub async fn definitions(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    principal: &str,
    pins: &std::collections::BTreeMap<String, (String, String, i64)>,
) -> anyhow::Result<Vec<ToolDefinition>> {
    Ok(offered(database, credentials, operation, principal, pins)
        .await?
        .into_iter()
        .map(|(_, tool)| tool.definition)
        .collect())
}

pub async fn catalog_for(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    principal: &str,
) -> anyhow::Result<Vec<(&'static dyn ProviderAdapter, ProviderExportedTool)>> {
    Ok(
        catalog_accounts(database, credentials, operation, principal)
            .await?
            .into_iter()
            .map(|(adapter, tool, _)| (adapter, tool))
            .collect(),
    )
}

/// The principal's saved tool bindings on accounts they can still use.
pub async fn owned_bindings(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Vec<crate::providers::accounts::ProviderToolBinding>> {
    crate::storage::db::queries::providers::owned_tool_bindings(database, principal).await
}

/// Current discovery eligibility is account-specific, not provider-wide.
/// Tool definition with the accounts that offer it and their discovery revisions
/// (none for tools declared statically by an adapter).
pub type CatalogTool = (
    &'static dyn ProviderAdapter,
    ProviderExportedTool,
    Vec<(String, Option<i64>)>,
);

pub async fn catalog_accounts(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    principal: &str,
) -> anyhow::Result<Vec<CatalogTool>> {
    catalog_accounts_for(database, credentials, operation, principal, None).await
}

async fn catalog_accounts_for(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    principal: &str,
    pins: Option<&std::collections::BTreeMap<String, (String, String, i64)>>,
) -> anyhow::Result<Vec<CatalogTool>> {
    anyhow::ensure!(
        std::ptr::eq(credentials.operations().as_ref(), operation),
        "This provider sign-in belongs to a different account."
    );
    crate::providers::accounts::observation::provider_principal(database, principal).await?;
    let mut catalog = Vec::new();
    let deadline = tokio::time::Instant::now() + CATALOG_DEADLINE;
    let bindings = owned_bindings(database, principal).await?;
    for adapter in crate::providers::adapters::all_provider_adapters() {
        if pins.is_some_and(|pins| !pins.values().any(|pin| pin.0 == adapter.spec().id)) {
            continue;
        }
        let accounts = crate::providers::accounts::observation::owned_accounts(
            database,
            principal,
            adapter.spec().id,
        )
        .await?
        .into_iter()
        .filter(|a| a.enabled && (a.credential_present || !adapter.requires_credential()))
        // An account belongs to the adapter of its own connection method only.
        .filter(|a| {
            adapter.spec().method(&a.method).map(|m| m.id) == adapter.method_spec().map(|m| m.id)
        })
        .filter(|a| {
            pins.is_none_or(|pins| {
                pins.values()
                    .any(|pin| pin.0 == adapter.spec().id && pin.1 == a.id)
            })
        })
        .collect::<Vec<_>>();
        catalog.extend(adapter.exported_tools().into_iter().map(|tool| {
            (
                adapter,
                tool,
                accounts.iter().map(|a| (a.id.clone(), None)).collect(),
            )
        }));
        if !adapter.has_dynamic_exported_tools() {
            continue;
        }
        for account in accounts {
            let Ok((revision, _)) = crate::providers::accounts::observation::account_observation(
                database,
                principal,
                adapter.spec().id,
                &account.id,
            )
            .await
            else {
                continue;
            };
            let key = serde_json::to_string(&(
                catalog_namespace(),
                principal,
                adapter.spec().id,
                &account.id,
                revision,
            ))?;
            // A cached catalog needs no client, credential or refresh lock.
            let discovered = if let Some(tools) = cached_dynamic_tools(&key)? {
                tools
            } else {
                // An account whose client or credential cannot be prepared is skipped the same way
                // as one whose discovery fails: the other accounts' tools are still offered.
                let client = match crate::providers::data::AdapterClient::capture_account(
                    database,
                    credentials,
                    operation,
                    principal,
                    adapter,
                    &account.id,
                )
                .await
                {
                    Ok(client) => client,
                    Err(_) => {
                        tracing::warn!(
                            provider = adapter.spec().id,
                            account = %account.id,
                            "Provider account skipped; its tools are not offered"
                        );
                        continue;
                    }
                };
                // Only this account's refresh is exclusive; other accounts' calls proceed.
                let Ok(refresh) =
                    tokio::time::timeout_at(deadline, credentials.lock_account(&account.id)).await
                else {
                    continue;
                };
                let credential = if adapter.requires_credential() {
                    match crate::credentials::service::credential(
                        database,
                        credentials,
                        &account.id,
                    )
                    .await
                    {
                        Ok(Some(credential)) => credential,
                        Ok(None) => continue,
                        Err(_) => {
                            tracing::warn!(
                                provider = adapter.spec().id,
                                account = %account.id,
                                "Provider account skipped; its tools are not offered"
                            );
                            continue;
                        }
                    }
                } else {
                    String::new()
                };
                drop(refresh);
                // Read-only discovery uses the captured credential, not the refresh lock.
                // A broken account must not hide the tools of every other account.
                match dynamic_tools(adapter, key, &credential, &client, deadline).await {
                    Ok(discovered) => discovered,
                    Err(_) => {
                        tracing::warn!(
                            provider = adapter.spec().id,
                            account = %account.id,
                            "Provider tool discovery failed; its tools are not offered"
                        );
                        continue;
                    }
                }
            };
            for tool in discovered {
                // A run must use its bound account's exact schema, not a sibling
                // account's cached definition of the same operation.
                if pins.is_some_and(|pins| {
                    pins.get(&tool.definition.name)
                        .is_none_or(|pin| pin.1 != account.id)
                }) {
                    continue;
                }
                let preferred = bindings
                    .iter()
                    .find(|binding| {
                        binding.provider_id == adapter.spec().id
                            && binding.tool_name == tool.definition.name
                    })
                    .map(|binding| binding.account_id.as_str());
                merge_account_tool(
                    &mut catalog,
                    adapter,
                    tool,
                    &account.id,
                    revision,
                    preferred,
                );
            }
        }
    }
    let mut owners = HashMap::new();
    for (adapter, tool, _) in &catalog {
        crate::providers::protocols::validate_tool_name(&tool.definition.name)?;
        if let Some(previous) = owners.insert(tool.definition.name.clone(), adapter.spec().id) {
            anyhow::ensure!(
                previous == adapter.spec().id,
                "Exported tool name `{}` is declared by both `{previous}` and `{}`.",
                tool.definition.name,
                adapter.spec().id
            );
        }
    }
    Ok(catalog)
}

fn merge_account_tool(
    catalog: &mut Vec<CatalogTool>,
    adapter: &'static dyn ProviderAdapter,
    tool: ProviderExportedTool,
    account: &str,
    revision: i64,
    preferred: Option<&str>,
) {
    if let Some((_, definition, eligible)) = catalog.iter_mut().find(|(owner, existing, _)| {
        owner.spec().id == adapter.spec().id && existing.definition.name == tool.definition.name
    }) {
        if preferred == Some(account) {
            *definition = tool;
        }
        if !eligible.iter().any(|(id, _)| id == account) {
            eligible.push((account.to_owned(), Some(revision)));
        }
    } else {
        catalog.push((adapter, tool, vec![(account.to_owned(), Some(revision))]));
    }
}

const CATALOG_TTL: Duration = Duration::from_secs(5 * 60);
const CATALOG_DEADLINE: Duration = Duration::from_secs(30);

fn cached_dynamic_tools(key: &str) -> anyhow::Result<Option<Vec<ProviderExportedTool>>> {
    Ok(DYNAMIC_CATALOGS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| anyhow::anyhow!("Tool catalog cache unavailable."))?
        .get(key)
        .filter(|(cached_at, _)| cached_at.elapsed() < CATALOG_TTL)
        .map(|(_, tools)| tools.clone()))
}

pub async fn dynamic_tools(
    adapter: &'static dyn ProviderAdapter,
    key: String,
    credential: &str,
    client: &crate::providers::data::AdapterClient,
    deadline: tokio::time::Instant,
) -> anyhow::Result<Vec<ProviderExportedTool>> {
    let cache = DYNAMIC_CATALOGS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(tools) = cached_dynamic_tools(&key)? {
        return Ok(tools);
    }
    let database = client.credential_database();
    let _pins = database.pinned_secrets.pin_provider(credential);
    let scrub = Scrubber::load(database).await?;
    let discovery = adapter
        .discover_exported_tools(client, credential, deadline)
        .await;
    let mut cache = cache
        .lock()
        .map_err(|_| anyhow::anyhow!("Tool catalog cache unavailable."))?;
    if !discovery.as_ref().is_ok_and(|result| !result.timed_out) {
        if let Some((attempted_at, tools)) = cache.get_mut(&key) {
            // A failed or timed-out refresh must not evict the applicable catalog.
            *attempted_at = Instant::now();
            return Ok(tools.clone());
        }
    }
    let mut tools = discovery
        .map_err(|_| anyhow::anyhow!("Owned tool discovery failed; no new catalog was published."))?
        .tools;
    tools.retain_mut(|tool| {
        if scrub.contains(&tool.definition.name) || scrub.contains_json(&tool.definition.parameters)
        {
            return false;
        }
        tool.label = scrub.redact_output(&tool.label);
        tool.definition.description = scrub.redact_output(&tool.definition.description);
        serde_json::to_value(&*tool).is_ok_and(|value| !scrub.contains_json(&value))
    });
    anyhow::ensure!(
        tools.len() <= 256 && serde_json::to_vec(&tools)?.len() <= 1024 * 1024,
        "Tool catalog exceeds limits."
    );
    for tool in &tools {
        crate::providers::validate_tool_name(&tool.definition.name)?;
    }
    if cache.len() >= 64 {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (time, _))| *time)
            .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(key, (Instant::now(), tools.clone()));
    Ok(tools)
}

pub async fn execute(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    run_id: &str,
    chat_id: i64,
    call: &kanto_contracts::providers::wire::ToolCall,
) -> Option<anyhow::Result<kanto_contracts::tools::ProjectToolResult>> {
    let binding =
        match crate::storage::db::queries::providers::tool_binding(database, &call.name).await {
            Ok(Some(binding)) => binding,
            Ok(None) => return None,
            Err(error) => return Some(Err(error)),
        };
    let adapter = match crate::providers::adapters::account_adapter(
        database,
        &binding.provider_id,
        Some(&binding.account_id),
    )
    .await
    {
        Ok(adapter) => adapter,
        Err(error) => return Some(Err(error)),
    };
    Some(
        execute_inner(
            database,
            credentials,
            operation,
            adapter,
            run_id,
            chat_id,
            call,
        )
        .await
        .map_err(|error| {
            if error.is::<RotationPersistenceFailure>() {
                // The tool result must not expose a backend credential write error.
                anyhow::anyhow!("Couldn't run the provider tool.")
            } else {
                error
            }
        }),
    )
}

struct ExportedDispatch {
    database: Database,
    run: String,
    chat: i64,
    tool: String,
    pin: (String, String, i64),
    authority: Option<crate::projects::effect::LiveAuthority>,
}
impl ExportedDispatch {
    fn new(
        database: &Database,
        run: &str,
        chat: i64,
        tool: &str,
        pin: &(String, String, i64),
    ) -> Self {
        Self {
            database: database.clone(),
            run: run.into(),
            chat,
            tool: tool.into(),
            pin: pin.clone(),
            authority: crate::tools::dispatch::current_effect_authority(),
        }
    }

    async fn prepare(
        self,
        credentials: &crate::credentials::CredentialCustody,
        operation: &tokio::sync::Mutex<()>,
        principal: &str,
        adapter: &'static dyn ProviderAdapter,
    ) -> anyhow::Result<(crate::providers::data::AdapterClient, String)> {
        use crate::configuration::network::HttpDispatchGuard;

        self.authorize().await?;
        let database = self.database.clone();
        let account = self.pin.1.clone();
        let client = crate::providers::data::AdapterClient::capture_account(
            &database,
            credentials,
            operation,
            principal,
            adapter,
            &account,
        )
        .await?
        .with_dispatch_guard(std::sync::Arc::new(self))
        .with_token_received(crate::credentials::service::rotation_callback(
            &database,
            credentials,
            Some(&account),
        ));
        // Only this account's credential refresh is exclusive.
        let refresh = credentials.lock_account(&account);
        tokio::pin!(refresh);
        let refresh = loop {
            client.authorize_dispatch().await?;
            tokio::select! {
                guard = &mut refresh => break guard,
                _ = tokio::time::sleep(Duration::from_millis(75)) => {},
            }
        };
        let client = client.with_refresh_lock(refresh);
        client.authorize_dispatch().await?;
        let credential = if adapter.requires_credential() {
            crate::credentials::service::credential(&database, credentials, &account)
                .await?
                .ok_or_else(|| anyhow::anyhow!("The bound provider credential is unavailable."))?
        } else {
            String::new()
        };
        Ok((client, credential))
    }
}

impl crate::configuration::network::HttpDispatchGuard for ExportedDispatch {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            let (_, request, _, _, _) =
                crate::runs::service::load_execution(&self.database, &self.run)
                    .await?
                    .ok_or_else(|| {
                        anyhow::anyhow!("Provider tool run authority is unavailable.")
                    })?;
            crate::policy::access::require_bound(&self.database, &request, &self.run, self.chat)
                .await?;
            crate::policy::access::require_run_effect(
                &request,
                crate::policy::access::tool_effect(&self.tool),
            )?;
            anyhow::ensure!(
                request.tool_accounts.get(&self.tool) == Some(&self.pin),
                "Provider tool frozen account changed."
            );
            let binding =
                crate::storage::db::queries::providers::tool_binding(&self.database, &self.tool)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("Provider tool binding was revoked."))?;
            anyhow::ensure!(
                binding.enabled
                    && binding.authorization_policy == "account_enabled"
                    && binding.provider_id == self.pin.0
                    && binding.account_id == self.pin.1,
                "Provider tool binding changed; no new request was sent."
            );
            let (_, observation) = crate::providers::accounts::observation::account_observation(
                &self.database,
                request
                    .execution_principal
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("Provider tool principal is unavailable."))?,
                &self.pin.0,
                &self.pin.1,
            )
            .await?;
            anyhow::ensure!(
                observation.model_revision == self.pin.2,
                "Provider tool account revision changed; no new request was sent."
            );
            if let Some(authority) = &self.authority {
                authority().await?;
            }
            Ok(())
        })
    }
    fn authorize_after_transport(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.authorize()
    }
    fn authorize_effect(
        &self,
        effect: crate::configuration::network::HttpDispatchEffect,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        // Provider tool requests only check current authority; they never claim a generation.
        Box::pin(async move {
            anyhow::ensure!(
                effect == crate::configuration::network::HttpDispatchEffect::Current,
                "This effect owner cannot authorize typed provider dispatch; no request was sent."
            );
            self.authorize().await
        })
    }
}

/// Upper bound for one exported provider call, including its response body.
const EXPORTED_TOOL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

pub(crate) async fn execute_inner(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    adapter: &'static dyn ProviderAdapter,
    run_id: &str,
    chat_id: i64,
    call: &kanto_contracts::providers::wire::ToolCall,
) -> anyhow::Result<kanto_contracts::tools::ProjectToolResult> {
    let (_, request, _, _, _) = crate::runs::service::load_execution(database, run_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Run authority is unavailable."))?;
    // Known web tools need network access; all other exported tools still need
    // unrestricted access. Reject before account/credential/network work.
    crate::policy::access::require_run_effect(
        &request,
        crate::policy::access::tool_effect(&call.name),
    )?;
    crate::policy::access::require_bound(database, &request, run_id, chat_id).await?;
    let binding = crate::storage::db::queries::providers::tool_binding(database, &call.name)
        .await?
        .filter(|binding| {
            binding.enabled
                && binding.provider_id == adapter.spec().id
                && binding.authorization_policy == "account_enabled"
        })
        .ok_or_else(|| anyhow::anyhow!("Provider tool `{}` is not authorized.", call.name))?;
    let principal = request
        .execution_principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Run has no provider authority."))?;
    let pin = request.tool_accounts.get(&call.name).ok_or_else(|| {
        anyhow::anyhow!("Provider tool account was not authorized at submission.")
    })?;
    let (_, observation) = crate::providers::accounts::observation::account_observation(
        database,
        principal,
        &binding.provider_id,
        &binding.account_id,
    )
    .await?;
    anyhow::ensure!(
        pin == &(
            binding.provider_id.clone(),
            binding.account_id.clone(),
            observation.model_revision
        ),
        "Provider tool binding changed after submission."
    );
    let owned = crate::providers::accounts::observation::owned_account(
        database,
        principal,
        adapter.spec().id,
        &binding.account_id,
    )
    .await?;
    let account = Some(owned)
        .filter(|account| {
            account.enabled && (account.credential_present || !adapter.requires_credential())
        })
        .ok_or_else(|| anyhow::anyhow!("The bound provider account is not enabled."))?;
    let deadline = tokio::time::Instant::now() + EXPORTED_TOOL_DEADLINE;
    let (client, credential) = tokio::time::timeout_at(
        deadline,
        ExportedDispatch::new(database, run_id, chat_id, &call.name, pin).prepare(
            credentials,
            operation,
            principal,
            adapter,
        ),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Provider credential preparation timed out."))?
    .map_err(|_| anyhow::anyhow!("Couldn't run the provider tool."))?;
    let _pins = database.pinned_secrets.pin_provider(&credential);
    let initial = Scrubber::load(database).await?;
    // All auxiliary requests share this exact captured transport and current
    // run/tool/account gate. A metadata cache cannot authorize an external call.
    crate::policy::access::require_bound(database, &request, run_id, chat_id).await?;
    // A stalled upstream must not hold this account's refresh lock or the run forever.
    let result = tokio::time::timeout_at(
        deadline,
        adapter.execute_exported_tool(
            &client,
            &call.name,
            &call.arguments,
            crate::providers::adapter::ExportedToolContext {
                models: observation.models,
                chat_id,
                account_id: account.id.clone(),
                tool_call_id: call.id.clone(),
            },
            &credential,
        ),
    )
    .await;
    let result = match result {
        Ok(Ok(result)) => result,
        Ok(Err(error))
            if !error.chain().any(|cause| {
                cause
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(reqwest::Error::is_timeout)
                    || cause.is::<tokio::time::error::Elapsed>()
                    || cause.is::<crate::configuration::network::http::RequestTimedOut>()
            }) =>
        {
            anyhow::bail!("Couldn't run the provider tool.");
        }
        _ if !client.tool_request_started() => {
            anyhow::bail!("Provider tool setup timed out; no tool request was sent.");
        }
        Ok(Err(_)) | Err(_) => {
            return Ok(crate::tools::presentation::unknown(
                "The provider tool did not answer in time; its outcome is unknown.",
            ));
        }
    };
    let mut result = result;
    if !result.ok {
        result.output = "Couldn't run the provider tool.".into();
        result.sources = None;
    }
    if let Some(rotated) = result.updated_credential.take() {
        // Only the credential reference changes; `account` is the snapshot taken
        // before the tool ran and is not written back.
        crate::credentials::service::rotate_credential(
            database,
            credentials,
            &account.id,
            &rotated,
        )
        .await?;
        let scrub = initial.combined(&Scrubber::load(database).await?);
        result = result.scrub_output(&scrub);
    } else {
        result = result.scrub_output(&initial);
    }
    Ok(kanto_contracts::tools::ProjectToolResult {
        ok: result.ok,
        output: result.output,
        sources: result.sources,
        project_details: None,
    })
}

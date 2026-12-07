//! Principal-scoped provider account operations. Every function rechecks the
//! current role and row ownership; an account id in a request never grants
//! access by itself. `principal` is the verified principal's user id from the
//! ingress `Principal`, never model- or frontend-supplied scope.

use crate::identity::caller::AuthenticatedCaller;
use crate::providers::accounts::observation::{
    remote_quota_snapshot, Observation, MAX_OBSERVATION_BYTES,
};
use crate::providers::accounts::{ProviderAccount, ProviderToolBinding};
use crate::providers::adapter::CodexUsage;
use crate::providers::usage_reporting::UsageReporting;
use crate::storage::db::{queries, Database};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct ScopeDenied;
impl std::fmt::Display for ScopeDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Provider resource is not authorized.")
    }
}
impl std::error::Error for ScopeDenied {}

#[derive(Debug)]
pub(crate) struct AccountUnavailable(&'static str);

impl std::fmt::Display for AccountUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for AccountUnavailable {}

pub async fn provider_principal(
    database: &crate::storage::db::Database,
    principal: &str,
) -> anyhow::Result<()> {
    if !(crate::identity::IdentityService::new(database.clone())
        .user_role(principal)
        .await?
        .as_deref()
        == Some("admin"))
    {
        return Err(ScopeDenied.into());
    }
    Ok(())
}

pub async fn frozen_tool_accounts(
    database: &Database,
    principal: &str,
) -> anyhow::Result<BTreeMap<String, (String, String, i64)>> {
    provider_principal(database, principal).await?;
    queries::providers::frozen_tool_accounts(database, principal).await
}

pub async fn own_oauth(database: &Database, principal: &str, id: &str) -> anyhow::Result<()> {
    provider_principal(database, principal).await?;
    let owner = queries::providers::oauth_owner(database, id).await?;
    if owner.as_deref() != Some(principal) {
        return Err(ScopeDenied.into());
    }
    Ok(())
}

pub async fn own_account(
    database: &Database,
    principal: &str,
    provider: &str,
    id: &str,
) -> anyhow::Result<ProviderAccount> {
    provider_principal(database, principal).await?;
    let account = queries::providers::account(database, provider, id)
        .await?
        .ok_or(AccountUnavailable("Provider account was not found."))?;
    if queries::providers::account_owner(database, id)
        .await?
        .as_deref()
        != Some(principal)
    {
        return Err(ScopeDenied.into());
    }
    Ok(account)
}

pub async fn owned_accounts(
    database: &crate::storage::db::Database,
    principal: &str,
    provider: &str,
) -> anyhow::Result<Vec<crate::providers::accounts::ProviderAccount>> {
    provider_principal(database, principal).await?;
    let mut accounts = Vec::new();
    for account in crate::storage::db::queries::providers::list_accounts(database, provider).await?
    {
        if crate::storage::db::queries::providers::account_owner(database, &account.id)
            .await?
            .as_deref()
            == Some(principal)
        {
            accounts.push(account);
        }
    }
    Ok(accounts)
}

pub async fn account_observation(
    database: &Database,
    principal: &str,
    provider: &str,
    id: &str,
) -> anyhow::Result<(i64, Observation)> {
    optional_account_observation(database, principal, provider, id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Refresh this account to discover its authorized models."))
}

pub(crate) async fn optional_account_observation(
    database: &crate::storage::db::Database,
    principal: &str,
    provider: &str,
    id: &str,
) -> anyhow::Result<Option<(i64, Observation)>> {
    let account = own_account(database, principal, provider, id).await?;
    anyhow::ensure!(
        account.enabled,
        AccountUnavailable("Selected account is disabled.")
    );
    stored_account_observation(database, principal, id).await
}

/// Checks the owned catalog without using the picker or requiring an enabled account.
pub(crate) async fn known_non_conversation_model(
    database: &Database,
    principal: &str,
    provider: &str,
    id: &str,
    model_id: &str,
) -> anyhow::Result<bool> {
    use kanto_contracts::providers::operations::ProviderOperation;

    own_account(database, principal, provider, id).await?;
    let Some((_, observation)) = stored_account_observation(database, principal, id).await? else {
        return Ok(false);
    };
    Ok(observation
        .models
        .iter()
        .any(|model| model.id == model_id && !model.supports(ProviderOperation::Conversation)))
}

async fn stored_account_observation(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<(i64, Observation)>> {
    let row = queries::providers::account_observation_payload(database, principal, id).await?;
    let (revision, model_revision, payload) = row.ok_or(AccountUnavailable(
        "Refresh this account after the credential change.",
    ))?;
    let payload = payload.ok_or(AccountUnavailable(
        "Refresh this account to discover its authorized models.",
    ))?;
    let mut observation = Observation::from_persisted(&payload)?;
    observation.model_revision = model_revision;
    Ok(Some((revision, observation)))
}

/// Account-independent public model names for compatibility inference. An
/// explicitly selected account still limits what can resolve.
pub async fn conversation_models(
    database: &Database,
    principal: &str,
    account: Option<&str>,
    raw_model: Option<&str>,
    qualified: Option<(&str, &str)>,
) -> anyhow::Result<Vec<(String, crate::providers::Model)>> {
    use kanto_contracts::providers::operations::ProviderOperation;
    let rows =
        queries::providers::observed_models(database, principal, account, raw_model, qualified)
            .await?;
    let mut seen = std::collections::BTreeSet::new();
    let mut models = Vec::new();
    for (provider, method, payload) in rows {
        let Some(adapter) = crate::providers::adapters::find_adapter(&provider, &method) else {
            continue;
        };
        let Ok(model) = serde_json::from_str::<crate::providers::Model>(&payload) else {
            continue;
        };
        if model.is_selectable()
            && model.supports(ProviderOperation::Conversation)
            && crate::providers::session::require_http(adapter, &model).is_ok()
            && seen.insert((provider.clone(), model.id.clone()))
        {
            models.push((provider, model));
        }
    }
    Ok(models)
}

pub async fn publish_account_observation(
    database: &Database,
    principal: &str,
    provider: &str,
    id: &str,
    observation: &Observation,
) -> anyhow::Result<()> {
    own_account(database, principal, provider, id).await?;
    let mut tx = database.write_transaction().await?;
    publish_observation_in(&mut tx, principal, id, observation, false, None).await?;
    tx.commit().await
}

pub async fn advance_account_epoch(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<()> {
    queries::providers::advance_account_epoch(database, principal, id).await
}

/// Read one exported-tool binding. Visibility only; callers that act on it must
/// still prove account ownership through [`own_account`].
pub async fn tool_binding(
    database: &Database,
    tool_name: &str,
) -> anyhow::Result<Option<ProviderToolBinding>> {
    queries::providers::tool_binding(database, tool_name).await
}

/// Publish an exported-tool binding without changing the account's model catalog.
/// Tool dispatch rechecks the captured binding before sending a request.
pub async fn set_tool_binding(
    caller: &AuthenticatedCaller,
    binding: &ProviderToolBinding,
    discovery_revision: Option<i64>,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        queries::providers::binding_account_current(
            &mut tx,
            caller.principal().user_id(),
            binding,
            discovery_revision,
        )
        .await?,
        "Provider account or tool eligibility changed. Refresh before saving."
    );
    queries::providers::upsert_tool_binding_in(&mut tx, binding, now).await?;
    tx.commit().await
}

pub(super) async fn publish_observation_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    id: &str,
    observation: &Observation,
    credential_replaced: bool,
    codex_usage: Option<(&str, &CodexUsage)>,
) -> anyhow::Result<()> {
    let payload = serde_json::to_string(observation)?;
    anyhow::ensure!(
        payload.len() <= MAX_OBSERVATION_BYTES,
        "Account catalog exceeds 4 MiB."
    );
    let (revision, _model_revision, previous) =
        queries::providers::publication_payload_in(tx, principal, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Account changed before catalog publication."))?;
    let previous = previous
        .as_deref()
        .and_then(|payload| Observation::from_persisted(payload).ok());
    // A replacement sign-in can change the upstream identity without changing the catalog.
    let invalidate_models = credential_replaced
        || previous
            .as_ref()
            .is_none_or(|p| p.models != observation.models);
    queries::providers::publish_account_observation_in(
        tx,
        principal,
        id,
        &payload,
        revision,
        invalidate_models,
    )
    .await?;
    if let Some((provider, usage)) = codex_usage {
        let sample = remote_quota_snapshot(
            provider,
            id,
            u64::try_from(revision + 1)?,
            observation,
            Some(usage),
        );
        UsageReporting::record_quota_in(tx, principal, &sample).await?;
    }
    bind_unbound_tools_in(tx, id).await
}

pub(super) async fn rebind_tools_after_delete_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    provider: &str,
    mut lost_tools: Vec<ProviderToolBinding>,
) -> anyhow::Result<()> {
    let candidates =
        queries::providers::tool_binding_candidates_in(tx, principal, provider).await?;
    let now = crate::storage::unix_timestamp()? as i64;
    for (id, method, credential_present) in candidates {
        let Some(adapter) = crate::providers::adapters::find_adapter(provider, &method) else {
            continue;
        };
        if adapter.requires_credential() && !credential_present {
            continue;
        }
        for tool in adapter.exported_tools() {
            if let Some(index) = lost_tools
                .iter()
                .position(|binding| binding.tool_name == tool.definition.name)
            {
                let mut binding = lost_tools.swap_remove(index);
                binding.account_id.clone_from(&id);
                queries::providers::upsert_tool_binding_in(tx, &binding, now).await?;
            }
        }
    }
    Ok(())
}

/// A provider tool nobody has bound yet goes to this account, so signing in
/// brings the provider's web search along. A binding the person set stays.
async fn bind_unbound_tools_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    id: &str,
) -> anyhow::Result<()> {
    let Some(provider) = queries::providers::account_provider_in(tx, id).await? else {
        return Ok(());
    };
    let method = queries::providers::account_method_in(tx, id)
        .await?
        .unwrap_or_default();
    if let Some(adapter) = crate::providers::adapters::find_adapter(&provider, &method) {
        let names: Vec<String> = adapter
            .exported_tools()
            .into_iter()
            .map(|tool| tool.definition.name)
            .collect();
        let now = crate::storage::unix_timestamp()? as i64;
        queries::providers::bind_unbound_tools_in(tx, &provider, id, &names, now).await?;
    }
    Ok(())
}

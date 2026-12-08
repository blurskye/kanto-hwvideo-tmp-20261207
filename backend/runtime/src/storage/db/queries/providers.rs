//! Provider account, credential, catalog, usage and binding storage.
//! Account authorization and credential handling stay with the provider account
//! domain owner; these functions perform scoped reads and writes.
pub(crate) mod account_effects;
pub(crate) mod inference;
pub(crate) mod pools;
pub(crate) mod reset_operations;
pub(crate) mod usage_reporting;

use crate::providers::accounts::{ConnectionAttempt, ProviderAccount, ProviderToolBinding};
use crate::storage::db::{Database, Transaction};
use anyhow::ensure;
use kanto_contracts::events::{AppEvent, ChangeDomain};
use std::collections::BTreeMap;

#[derive(sqlx::FromRow)]
struct ConnectionAttemptRow {
    method: String,
    id: String,
    provider_id: String,
    account_id: Option<String>,
    auth_kind: String,
    status: String,
    verification_uri: Option<String>,
    user_code: Option<String>,
    expires_at: Option<i64>,
    error: Option<String>,
}

impl From<ConnectionAttemptRow> for ConnectionAttempt {
    fn from(row: ConnectionAttemptRow) -> Self {
        Self {
            method: row.method,
            id: row.id,
            provider_id: row.provider_id,
            account_id: row.account_id,
            auth_kind: row.auth_kind,
            status: row.status,
            verification_uri: row.verification_uri,
            user_code: row.user_code,
            expires_at: row.expires_at,
            error: row.error,
        }
    }
}

#[derive(sqlx::FromRow)]
struct ProviderToolBindingRow {
    tool_name: String,
    provider_id: String,
    account_id: String,
    enabled: bool,
    authorization_policy: String,
}

impl From<ProviderToolBindingRow> for ProviderToolBinding {
    fn from(row: ProviderToolBindingRow) -> Self {
        Self {
            tool_name: row.tool_name,
            provider_id: row.provider_id,
            account_id: row.account_id,
            enabled: row.enabled,
            authorization_policy: row.authorization_policy,
        }
    }
}

#[derive(sqlx::FromRow)]
struct AccountRow {
    method: String,
    region: String,
    id: String,
    provider_id: String,
    label: String,
    enabled: bool,
    credential_present: bool,
}

/// Upsert account metadata and its backend-owned credential in one transaction.
/// The credential is sealed before it is bound to the SQLite statement.
pub async fn upsert_account(
    database: &Database,
    account: &ProviderAccount,
    protected_blob: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    upsert_account_in(&mut tx, account, protected_blob, now).await?;
    tx.commit().await
}

/// [`upsert_account`] inside the caller's transaction, for a domain that commits
/// the account with the other facts of one outcome.
pub async fn upsert_account_in(
    tx: &mut Transaction<'_>,
    account: &ProviderAccount,
    protected_blob: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let account_sql = "insert into provider_accounts (id,provider_id,label,enabled,created_at,updated_at,method,region) values ($1,$2,$3,$4,$5,$5,$6,$7) on conflict(id) do update set provider_id=excluded.provider_id,label=excluded.label,enabled=excluded.enabled,method=excluded.method,region=excluded.region,updated_at=excluded.updated_at";
    let credential_sql = "insert into provider_credentials (account_id,protected_blob,updated_at) values ($1,$2,$3) on conflict(account_id) do update set protected_blob=excluded.protected_blob,updated_at=excluded.updated_at";
    sqlx::query(account_sql)
        .bind(&account.id)
        .bind(&account.provider_id)
        .bind(&account.label)
        .bind(account.enabled)
        .bind(now)
        .bind(normalized_method(&account.provider_id, &account.method))
        .bind(&account.region)
        .execute(&mut **tx.transaction_mut())
        .await?;
    if let Some(blob) = protected_blob {
        let blob = seal_provider_credential(tx, &account.id, blob)?;
        sqlx::query(credential_sql)
            .bind(&account.id)
            .bind(blob)
            .bind(now)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

/// The account's stored credential, for backend use only.
pub async fn credential_blob(
    database: &Database,
    account_id: &str,
) -> anyhow::Result<Option<String>> {
    let stored: Option<String> =
        sqlx::query_scalar("select protected_blob from provider_credentials where account_id=$1")
            .bind(account_id)
            .fetch_optional(database.pool())
            .await?;
    stored
        .map(|value| open_provider_credential(database, account_id, &value))
        .transpose()
}

fn open_provider_credential(database: &Database, id: &str, stored: &str) -> anyhow::Result<String> {
    if crate::credentials::vault::is_placeholder(stored) {
        Ok(stored.to_owned())
    } else {
        database.vault()?.unseal("provider", id, stored)
    }
}

fn seal_provider_credential(tx: &Transaction<'_>, id: &str, value: &str) -> anyhow::Result<String> {
    if crate::credentials::vault::is_placeholder(value) {
        Ok(value.to_owned())
    } else {
        tx.database().vault()?.seal("provider", id, value)
    }
}

/// Replace the credential only while its decoded value matches.
pub async fn replace_credential_blob(
    database: &Database,
    account_id: &str,
    expected: &str,
    new: &str,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let stored: Option<String> =
        sqlx::query_scalar("select protected_blob from provider_credentials where account_id=$1")
            .bind(account_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let Some(stored) = stored else {
        return Ok(false);
    };
    if open_provider_credential(database, account_id, &stored)? != expected {
        return Ok(false);
    }
    let new = seal_provider_credential(&tx, account_id, new)?;
    sqlx::query("update provider_credentials set protected_blob=$2 where account_id=$1")
        .bind(account_id)
        .bind(new)
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Write an existing account's credential in the caller's transaction and
/// return the previous value. Nothing else about the account is written, and an
/// account that no longer exists is refused instead of being recreated, so a late
/// rotation can neither resurrect a deleted account nor overwrite its newer
/// metadata.
pub async fn set_credential_in(
    tx: &mut Transaction<'_>,
    account_id: &str,
    credential: &str,
    now: i64,
) -> anyhow::Result<Option<String>> {
    let previous: Option<String> =
        sqlx::query_scalar("select protected_blob from provider_credentials where account_id=$1")
            .bind(account_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let previous = previous
        .map(|value| open_provider_credential(tx.database(), account_id, &value))
        .transpose()?;
    let credential = seal_provider_credential(tx, account_id, credential)?;
    let stored = sqlx::query("insert into provider_credentials(account_id,protected_blob,updated_at) select $1,$2,$3 where exists(select 1 from provider_accounts where id=$1) on conflict(account_id) do update set protected_blob=excluded.protected_blob,updated_at=excluded.updated_at")
        .bind(account_id)
        .bind(credential)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    ensure!(stored == 1, "Provider account was not found.");
    Ok(previous)
}

/// Every credential value any account row stores, for the startup sweep to mark
/// the custody keys still in use.
pub async fn credential_references(database: &Database) -> anyhow::Result<Vec<String>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("select account_id,protected_blob from provider_credentials")
            .fetch_all(database.pool())
            .await?;
    rows.into_iter()
        .map(|(id, value)| open_provider_credential(database, &id, &value))
        .collect()
}

pub async fn credential_referenced(database: &Database, reference: &str) -> anyhow::Result<bool> {
    Ok(credential_references(database)
        .await?
        .iter()
        .any(|value| value == reference))
}

/// Delete an account and its dependent rows in one transaction, so a failed
/// deletion leaves the account exactly as it was. The account's observation is
/// invalidated in that same transaction. Returns whether the account row was
/// removed; the caller owns removing the custody key its credential named.
pub async fn delete_account(
    database: &Database,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let removed = delete_account_in(&mut tx, provider_id, account_id, 0).await?;
    tx.commit().await?;
    Ok(removed)
}

pub(crate) async fn delete_account_in(
    tx: &mut Transaction<'_>,
    provider_id: &str,
    account_id: &str,
    pool_routes: u64,
) -> anyhow::Result<bool> {
    let found: bool = sqlx::query_scalar(
        "select exists(select 1 from provider_accounts where provider_id=$1 and id=$2)",
    )
    .bind(provider_id)
    .bind(account_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !found {
        return Ok(false);
    }
    // Capture ownership before the cascading delete removes it.
    let owner: Option<String> =
        sqlx::query_scalar("select principal_id from provider_account_scopes where account_id=$1")
            .bind(account_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    sqlx::query(
        "insert into provider_account_tombstones(id,provider_id,principal_id,cleanup_pending,pool_routes_removed)
         values($1,$2,$3,$4,$5) on conflict(id) do nothing",
    )
    .bind(account_id)
    .bind(provider_id)
    .bind(owner.as_deref())
    .bind(owner.is_some())
    .bind(i64::try_from(pool_routes)?)
    .execute(&mut **tx.transaction_mut())
    .await?;
    let statements = [
        "update provider_account_scopes set valid=false,revision=revision+1,model_revision=model_revision+1 where account_id=$2",
        "delete from provider_remote_usage where provider_id=$1 and account_id=$2",
        // Keep only the spent IDs, with no user, account or sign-in metadata.
        "insert into provider_retired_attempt_ids(id) select id from provider_connection_attempts where provider_id=$1 and account_id=$2 and auth_kind<>'credential_replacement' on conflict(id) do nothing",
        "delete from provider_oauth_scopes where attempt_id in (select id from provider_connection_attempts where provider_id=$1 and account_id=$2 and auth_kind<>'credential_replacement')",
        // Keep credential operation IDs spent, even when a retry has no account ID yet.
        "update provider_connection_attempts set status='failed',error='This account was removed.' where provider_id=$1 and account_id=$2 and auth_kind='credential_replacement'",
        "delete from provider_connection_attempts where provider_id=$1 and account_id=$2 and auth_kind<>'credential_replacement'",
        "delete from provider_credentials where account_id=$2",
        "delete from provider_quota_samples where account_id=$2",
        "delete from provider_reset_policies where account_id=$2",
        "delete from provider_accounts where provider_id=$1 and id=$2",
    ];
    for sql in statements {
        sqlx::query(sql)
            .bind(provider_id)
            .bind(account_id)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    if let Some(owner) = owner {
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Accounts,
            },
        );
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Catalog,
            },
        );
    }
    Ok(true)
}

pub(crate) async fn owns_account_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from provider_accounts a
         join provider_account_scopes s on s.account_id=a.id
         where s.principal_id=$1 and a.provider_id=$2 and a.id=$3)",
    )
    .bind(principal)
    .bind(provider)
    .bind(account)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

#[cfg(test)]
pub(crate) async fn deleted_account_cleanup(
    database: &Database,
    principal: &str,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<Option<bool>> {
    Ok(sqlx::query_scalar(
        "select cleanup_pending from provider_account_tombstones
         where id=$1 and provider_id=$2 and principal_id=$3",
    )
    .bind(account_id)
    .bind(provider_id)
    .bind(principal)
    .fetch_optional(database.pool())
    .await?)
}

pub(crate) async fn account_removal_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
) -> anyhow::Result<Option<(bool, u64)>> {
    let row: Option<(bool, i64)> = sqlx::query_as(
        "select cleanup_pending,pool_routes_removed from provider_account_tombstones
         where id=$1 and provider_id=$2 and principal_id=$3",
    )
    .bind(account)
    .bind(provider)
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    row.map(|(pending, count)| Ok((pending, u64::try_from(count)?)))
        .transpose()
}

pub(crate) async fn pending_deleted_account_cleanup(
    database: &Database,
) -> anyhow::Result<Vec<(String, String, String)>> {
    Ok(sqlx::query_as(
        "select principal_id,provider_id,id from provider_account_tombstones
         where cleanup_pending=true and principal_id is not null and provider_id is not null",
    )
    .fetch_all(database.pool())
    .await?)
}

pub(crate) async fn finish_deleted_account_cleanup(
    database: &Database,
    principal: &str,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "update provider_account_tombstones set cleanup_pending=false
         where id=$1 and provider_id=$2 and principal_id=$3",
    )
    .bind(account_id)
    .bind(provider_id)
    .bind(principal)
    .execute(database.pool())
    .await?;
    Ok(())
}

/// Accounts this principal may use for exported tools, with their model
/// revision pin.
pub async fn frozen_tool_accounts(
    database: &Database,
    principal: &str,
) -> anyhow::Result<BTreeMap<String, (String, String, i64)>> {
    let sql = "select b.tool_name,b.provider_id,b.account_id,s.model_revision from provider_tool_bindings b join provider_account_scopes s on s.account_id=b.account_id join provider_accounts a on a.id=b.account_id where s.principal_id=$1 and s.valid=true and a.enabled=true and b.enabled=true and b.authorization_policy='account_enabled'";
    let rows: Vec<(String, String, String, i64)> = {
        let p = database.pool();
        sqlx::query_as(sql).bind(principal).fetch_all(p).await?
    };
    Ok(rows
        .into_iter()
        .map(|(name, provider, account, revision)| (name, (provider, account, revision)))
        .collect())
}

pub async fn oauth_owner(database: &Database, id: &str) -> anyhow::Result<Option<String>> {
    let sql = "select principal_id from provider_oauth_scopes where attempt_id=$1";
    {
        let p = database.pool();
        Ok(sqlx::query_scalar(sql).bind(id).fetch_optional(p).await?)
    }
}

pub(crate) async fn enabled_account_credentials(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Vec<(String, String, bool)>> {
    let sql = "select distinct a.provider_id,a.method,(c.account_id is not null and substr(c.protected_blob,1,12) != 'bootstrap://' and substr(c.protected_blob,1,10) != 'keyring://') as credential_present from provider_accounts a join provider_account_scopes s on s.account_id=a.id left join provider_credentials c on c.account_id=a.id where s.principal_id=$1 and a.enabled=true";
    Ok(sqlx::query_as(sql)
        .bind(principal)
        .fetch_all(database.pool())
        .await?)
}

pub async fn account_owner(database: &Database, account: &str) -> anyhow::Result<Option<String>> {
    let sql = "select principal_id from provider_account_scopes where account_id=$1";
    {
        let p = database.pool();
        Ok(sqlx::query_scalar(sql)
            .bind(account)
            .fetch_optional(p)
            .await?)
    }
}

/// Reserve account metadata and its owner in one transaction, before any
/// credential write. Callers own existence/retirement checks.
pub async fn reserve_account(
    database: &Database,
    principal: &str,
    account: &ProviderAccount,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    reserve_account_in(&mut tx, principal, account, now).await?;
    tx.commit().await
}

/// [`reserve_account`] inside the caller's transaction, for a domain that commits
/// the new account with the other facts of one outcome. A retired identity is
/// refused here, in the same writer that would recreate it.
pub async fn reserve_account_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    account: &ProviderAccount,
    now: i64,
) -> anyhow::Result<()> {
    let metadata = "insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at,method,region) select $1,$2,$3,$4,$5,$5,$6,$7 where not exists(select 1 from provider_account_tombstones where id=$1)";
    let owner = "insert into provider_account_scopes(account_id,principal_id) values($1,$2)";
    let reserved = sqlx::query(metadata)
        .bind(&account.id)
        .bind(&account.provider_id)
        .bind(&account.label)
        .bind(account.enabled)
        .bind(now)
        .bind(normalized_method(&account.provider_id, &account.method))
        .bind(&account.region)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    ensure!(
        reserved == 1,
        "Account identity was retired; create a new account ID."
    );
    sqlx::query(owner)
        .bind(&account.id)
        .bind(principal)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// One-winner ownership claim for an existing account. The caller verifies the
/// account exists and re-reads ownership afterwards. The insert itself requires
/// the principal to still be an enabled administrator, so a revoked principal
/// that waited for this write cannot take ownership.
pub async fn claim_account_scope(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<()> {
    let sql = "insert into provider_account_scopes(account_id,principal_id,revision) select $1,$2,0 where exists(select 1 from users where id=$2 and enabled=true and role='admin') on conflict(account_id) do nothing";
    {
        let p = database.pool();
        sqlx::query(sql).bind(id).bind(principal).execute(p).await?;
    }
    Ok(())
}

/// Raw observation row: (revision, model_revision, payload). The payload is
/// opaque; the provider behaviour layer owns its type and validation.
pub async fn account_observation_payload(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<(i64, i64, Option<String>)>> {
    let sql = "select revision,model_revision,observation from provider_account_scopes where account_id=$1 and principal_id=$2 and valid=true";
    {
        let p = database.pool();
        Ok(sqlx::query_as(sql)
            .bind(id)
            .bind(principal)
            .fetch_optional(p)
            .await?)
    }
}

/// Largest known conversation window in the requested machine rule scope.
pub(crate) async fn model_rule_window_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "select max(json_extract(m.value,'$.capabilities.context_window.value'))
         from provider_account_scopes s join provider_accounts a on a.id=s.account_id
         join json_each(case when json_valid(s.observation) then s.observation end,'$.models') m
         where s.principal_id=$1 and s.valid=true and a.enabled=true
           and ($2 is null or a.provider_id=$2)
           and case when m.type='object' then
              ($3 is null or json_extract(m.value,'$.id')=$3)
              and (json_type(m.value,'$.operations') is null or exists(
                  select 1 from json_each(m.value,'$.operations') op where op.value='conversation'))
              and json_extract(m.value,'$.capabilities.context_window.status')='available'
              and json_type(m.value,'$.capabilities.context_window.value')='integer'
              and json_extract(m.value,'$.capabilities.context_window.value')>0
           else false end",
    )
    .bind(principal)
    .bind(provider)
    .bind(model)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Project model rows from current observations of enabled, owned accounts.
pub(crate) async fn observed_models(
    database: &Database,
    principal: &str,
    account: Option<&str>,
    raw_model: Option<&str>,
    qualified: Option<(&str, &str)>,
) -> anyhow::Result<Vec<(String, String, String)>> {
    let (provider, model) = qualified.unzip();
    let sql = "select a.provider_id,a.method,m.value
        from provider_account_scopes s
        join provider_accounts a on a.id=s.account_id
        join users u on u.id=s.principal_id
        join json_each(case
            when length(cast(s.observation as blob))<=4194304 and json_valid(s.observation)
            then s.observation else '{}' end, '$.models') m
        where s.principal_id=$1 and s.valid=true and a.enabled=true
            and u.enabled=true and u.role='admin'
            and ($2 is null or a.id=$2)
            and m.type='object'
            and ($3 is null or case when m.type='object' then json_extract(m.value, '$.id') end=$3
                or (a.provider_id=$4 and case when m.type='object' then json_extract(m.value, '$.id') end=$5))
        order by a.provider_id,a.label,a.id,m.key";
    Ok(sqlx::query_as(sql)
        .bind(principal)
        .bind(account)
        .bind(raw_model)
        .bind(provider)
        .bind(model)
        .fetch_all(database.pool())
        .await?)
}

/// The scope payload for a publication: readable even while the scope is marked
/// invalid, because publication is what revalidates it. Execution paths use
/// `account_observation_payload`, which requires `valid=true`.
pub async fn publication_payload(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<(i64, i64, Option<String>)>> {
    let sql = "select revision,model_revision,observation from provider_account_scopes where account_id=$1 and principal_id=$2";
    {
        let p = database.pool();
        Ok(sqlx::query_as(sql)
            .bind(id)
            .bind(principal)
            .fetch_optional(p)
            .await?)
    }
}

/// [`publication_payload`] inside the writer that publishes against it.
pub async fn publication_payload_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<(i64, i64, Option<String>)>> {
    let sql = "select revision,model_revision,observation from provider_account_scopes where account_id=$1 and principal_id=$2";
    Ok(sqlx::query_as(sql)
        .bind(id)
        .bind(principal)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?)
}

/// Publish an observation payload with a revision CAS. `model_changed` advances
/// the model revision so execution intent is invalidated only on real changes.
pub async fn publish_account_observation(
    database: &Database,
    principal: &str,
    id: &str,
    payload: &str,
    expected_revision: i64,
    model_changed: bool,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    publish_account_observation_in(
        &mut tx,
        principal,
        id,
        payload,
        expected_revision,
        model_changed,
    )
    .await?;
    tx.commit().await
}

/// [`publish_account_observation`] inside the caller's transaction.
pub async fn publish_account_observation_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    payload: &str,
    expected_revision: i64,
    model_changed: bool,
) -> anyhow::Result<()> {
    let sql = "update provider_account_scopes set observation=$3,valid=true,revision=revision+1,model_revision=model_revision+$4 where account_id=$1 and principal_id=$2 and revision=$5 and revision<9223372036854775807 and model_revision<9223372036854775807 returning principal_id";
    let owner: Option<String> = sqlx::query_scalar(sql)
        .bind(id)
        .bind(principal)
        .bind(payload)
        .bind(i64::from(model_changed))
        .bind(expected_revision)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    ensure!(
        owner.is_some(),
        "Account changed before catalog publication."
    );
    if let Some(owner) = owner {
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Accounts,
            },
        );
        if model_changed {
            tx.publish(
                &owner,
                AppEvent::DataChanged {
                    domain: ChangeDomain::Catalog,
                },
            );
        }
    }
    Ok(())
}

pub async fn advance_account_epoch(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    advance_account_epoch_in(&mut tx, principal, id).await?;
    tx.commit().await
}

/// [`advance_account_epoch`] inside the caller's transaction.
pub async fn advance_account_epoch_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<()> {
    let sql = "update provider_account_scopes set revision=revision+1,model_revision=model_revision+1 where account_id=$1 and principal_id=$2 and revision<9223372036854775807 and model_revision<9223372036854775807 returning principal_id";
    let owner: Option<String> = sqlx::query_scalar(sql)
        .bind(id)
        .bind(principal)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    ensure!(owner.is_some(), "Account revision changed.");
    if let Some(owner) = owner {
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Accounts,
            },
        );
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Catalog,
            },
        );
    }
    Ok(())
}

pub async fn invalidate_account_observation(
    database: &Database,
    principal: &str,
    id: &str,
    identity_changed: bool,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    invalidate_account_observation_in(&mut tx, principal, id, identity_changed).await?;
    tx.commit().await
}

/// [`invalidate_account_observation`] inside the caller's transaction.
pub async fn invalidate_account_observation_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    identity_changed: bool,
) -> anyhow::Result<()> {
    let sql = "update provider_account_scopes set valid=false,revision=revision+1,model_revision=model_revision+$3 where account_id=$1 and principal_id=$2 returning principal_id";
    let owner: Option<String> = sqlx::query_scalar(sql)
        .bind(id)
        .bind(principal)
        .bind(i64::from(identity_changed))
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    if let Some(owner) = owner {
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Accounts,
            },
        );
        if identity_changed {
            tx.publish(
                &owner,
                AppEvent::DataChanged {
                    domain: ChangeDomain::Catalog,
                },
            );
        }
    }
    Ok(())
}

// Claude config directory names accept only ASCII letters, digits, '-' and '_'.
pub(crate) async fn deleted_account_ids_without_live_claude_path(
    database: &Database,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "select t.id from provider_account_tombstones t where not exists(
            select 1 from provider_accounts a where a.provider_id='claude'
                and a.id=t.id collate nocase
        )",
    )
    .fetch_all(database.pool())
    .await?)
}

pub(crate) async fn claude_account_path_in_use(
    tx: &mut Transaction<'_>,
    id: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from provider_accounts where provider_id='claude'
            and id=$1 collate nocase)",
    )
    .bind(id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub async fn ensure_account_id_available(database: &Database, id: &str) -> anyhow::Result<()> {
    let sql = "select exists(select 1 from provider_account_tombstones where id=$1)";
    let retired: bool = {
        let p = database.pool();
        sqlx::query_scalar(sql).bind(id).fetch_one(p).await?
    };
    anyhow::ensure!(
        !retired,
        "Account identity was retired; create a new account ID."
    );
    Ok(())
}

pub async fn connection_attempt(
    database: &Database,
    id: &str,
) -> anyhow::Result<Option<ConnectionAttempt>> {
    let sql = "select id,provider_id,account_id,auth_kind,status,verification_uri,user_code,expires_at,error,method from provider_connection_attempts where id=$1";
    let row: Option<ConnectionAttemptRow> = {
        let p = database.pool();
        sqlx::query_as(sql).bind(id).fetch_optional(p).await?
    };
    Ok(row.map(Into::into))
}

pub async fn owned_tool_bindings(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Vec<ProviderToolBinding>> {
    let rows: Vec<ProviderToolBindingRow> = sqlx::query_as("select b.tool_name,b.provider_id,b.account_id,b.enabled,b.authorization_policy from provider_tool_bindings b join provider_account_scopes s on s.account_id=b.account_id where s.principal_id=$1 and s.valid=true")
        .bind(principal).fetch_all(database.pool()).await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn tool_binding(
    database: &Database,
    tool_name: &str,
) -> anyhow::Result<Option<ProviderToolBinding>> {
    let sql = "select tool_name,provider_id,account_id,enabled,authorization_policy from provider_tool_bindings where tool_name=$1";
    let row: Option<ProviderToolBindingRow> = {
        let pool = database.pool();
        sqlx::query_as(sql)
            .bind(tool_name)
            .fetch_optional(pool)
            .await?
    };
    Ok(row.map(Into::into))
}

pub async fn upsert_tool_binding(
    database: &Database,
    binding: &ProviderToolBinding,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    upsert_tool_binding_in(&mut tx, binding, now).await?;
    tx.commit().await
}

pub async fn account_provider_in(
    tx: &mut Transaction<'_>,
    account_id: &str,
) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("select provider_id from provider_accounts where id=$1")
            .bind(account_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) async fn account_bound_tools_in(
    tx: &mut Transaction<'_>,
    account_id: &str,
) -> anyhow::Result<Vec<ProviderToolBinding>> {
    let rows: Vec<ProviderToolBindingRow> = sqlx::query_as(
        "select tool_name,provider_id,account_id,enabled,authorization_policy from provider_tool_bindings where account_id=$1",
    )
    .bind(account_id)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub(crate) async fn tool_binding_candidates_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider_id: &str,
) -> anyhow::Result<Vec<(String, String, bool)>> {
    Ok(sqlx::query_as(
        "select a.id,a.method,
            (c.account_id is not null and substr(c.protected_blob,1,12) != 'bootstrap://'
                and substr(c.protected_blob,1,10) != 'keyring://') as credential_present
         from provider_accounts a
         join provider_account_scopes s on s.account_id=a.id
         left join provider_credentials c on c.account_id=a.id
         where s.principal_id=$1 and a.provider_id=$2 and s.valid=true and a.enabled=true
         order by a.created_at,a.id",
    )
    .bind(principal)
    .bind(provider_id)
    .fetch_all(&mut **tx.transaction_mut())
    .await?)
}

/// Binds each named tool that has no binding yet to this account, enabled.
pub async fn bind_unbound_tools_in(
    tx: &mut Transaction<'_>,
    provider_id: &str,
    account_id: &str,
    tool_names: &[String],
    now: i64,
) -> anyhow::Result<()> {
    let sql = "insert into provider_tool_bindings (tool_name,provider_id,account_id,enabled,authorization_policy,updated_at) values ($1,$2,$3,true,'account_enabled',$4) on conflict(tool_name) do nothing";
    for name in tool_names {
        sqlx::query(sql)
            .bind(name)
            .bind(provider_id)
            .bind(account_id)
            .bind(now)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

/// [`upsert_tool_binding`] inside the caller's transaction.
pub(crate) async fn binding_account_current(
    tx: &mut Transaction<'_>,
    principal: &str,
    binding: &ProviderToolBinding,
    discovery_revision: Option<i64>,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from provider_accounts a
         join provider_account_scopes s on s.account_id=a.id
         where a.id=$1 and a.provider_id=$2 and s.principal_id=$3
         and ($4 is null or (s.valid=true and s.revision=$4)))
         and not exists(select 1 from provider_tool_bindings b
         where b.tool_name=$5 and not exists(select 1 from provider_account_scopes s
         where s.account_id=b.account_id and s.principal_id=$3))",
    )
    .bind(&binding.account_id)
    .bind(&binding.provider_id)
    .bind(principal)
    .bind(discovery_revision)
    .bind(&binding.tool_name)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub async fn upsert_tool_binding_in(
    tx: &mut Transaction<'_>,
    binding: &ProviderToolBinding,
    now: i64,
) -> anyhow::Result<()> {
    let sql = "insert into provider_tool_bindings (tool_name,provider_id,account_id,enabled,authorization_policy,updated_at) values ($1,$2,$3,$4,$5,$6) on conflict(tool_name) do update set provider_id=excluded.provider_id,account_id=excluded.account_id,enabled=excluded.enabled,authorization_policy=excluded.authorization_policy,updated_at=excluded.updated_at";
    sqlx::query(sql)
        .bind(&binding.tool_name)
        .bind(&binding.provider_id)
        .bind(&binding.account_id)
        .bind(binding.enabled)
        .bind(&binding.authorization_policy)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

const ACCOUNT_COLUMNS: &str = "select a.id,a.provider_id,a.label,a.enabled,a.method,a.region, (c.account_id is not null and substr(c.protected_blob,1,12) != 'bootstrap://' and substr(c.protected_blob,1,10) != 'keyring://') as credential_present from provider_accounts a left join provider_credentials c on c.account_id=a.id";

impl From<AccountRow> for ProviderAccount {
    fn from(row: AccountRow) -> Self {
        Self {
            method: normalized_method(&row.provider_id, &row.method),
            region: row.region,
            id: row.id,
            provider_id: row.provider_id,
            label: row.label,
            enabled: row.enabled,
            credential_present: row.credential_present,
        }
    }
}

pub async fn account_by_id(
    database: &Database,
    account_id: &str,
) -> anyhow::Result<Option<ProviderAccount>> {
    let mut sql = sqlx::QueryBuilder::new(format!("{ACCOUNT_COLUMNS} where a.id=$1"));
    let row: Option<AccountRow> = {
        let pool = database.pool();
        sql.build_query_as()
            .bind(account_id)
            .fetch_optional(pool)
            .await?
    };
    Ok(row.map(ProviderAccount::from))
}

pub async fn account(
    database: &Database,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<Option<ProviderAccount>> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "{ACCOUNT_COLUMNS} where a.provider_id=$1 and a.id=$2"
    ));
    let row: Option<AccountRow> = {
        let pool = database.pool();
        sql.build_query_as()
            .bind(provider_id)
            .bind(account_id)
            .fetch_optional(pool)
            .await?
    };
    Ok(row.map(ProviderAccount::from))
}

/// Only registered, claimed accounts with stored credentials count in setup.
pub(crate) async fn setup_account_candidates(
    database: &Database,
    principal: &str,
) -> anyhow::Result<(bool, bool)> {
    use kanto_contracts::providers::inventory::{all_providers, CLAUDE};

    let providers: Vec<_> = all_providers()
        .into_iter()
        .map(|provider| provider.id)
        .collect();
    let ids = serde_json::to_string(&providers)?;
    Ok(sqlx::query_as(
        "with ready as (
            select a.provider_id = 'claude'
                and coalesce(nullif(a.method, ''), $3) = 'claude_code' as needs_cli
            from provider_accounts a
            join provider_account_scopes s on s.account_id = a.id
            join provider_credentials c on c.account_id = a.id
            where s.principal_id = $1 and a.enabled
                and a.provider_id in (select value from json_each($2))
                and substr(c.protected_blob, 1, 12) != 'bootstrap://'
                and substr(c.protected_blob, 1, 10) != 'keyring://'
        )
        select exists(select 1 from ready where not needs_cli),
            exists(select 1 from ready where needs_cli)",
    )
    .bind(principal)
    .bind(ids)
    .bind(CLAUDE.default_method().id)
    .fetch_one(database.pool())
    .await?)
}

pub async fn list_accounts(
    database: &Database,
    provider_id: &str,
) -> anyhow::Result<Vec<ProviderAccount>> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "{ACCOUNT_COLUMNS} where a.provider_id=$1 order by a.label"
    ));
    let rows: Vec<AccountRow> = {
        let p = database.pool();
        sql.build_query_as().bind(provider_id).fetch_all(p).await?
    };
    Ok(rows.into_iter().map(ProviderAccount::from).collect())
}

#[derive(sqlx::FromRow)]
pub(crate) struct AccountListing {
    #[sqlx(flatten)]
    account: AccountRow,
    revision: Option<i64>,
    signed_in_as: Option<String>,
    plan: Option<String>,
}

impl AccountListing {
    pub fn into_parts(self) -> (ProviderAccount, Option<i64>, Option<String>, Option<String>) {
        let row = self.account;
        let account = ProviderAccount {
            method: normalized_method(&row.provider_id, &row.method),
            region: row.region,
            id: row.id,
            provider_id: row.provider_id,
            label: row.label,
            enabled: row.enabled,
            credential_present: row.credential_present,
        };
        (account, self.revision, self.signed_in_as, self.plan)
    }
}

/// Account settings, revision and display fields read from one SQLite snapshot.
pub(crate) async fn list_account_settings(
    database: &Database,
    principal: &str,
    provider: &str,
) -> anyhow::Result<Vec<AccountListing>> {
    Ok(sqlx::query_as(
        "with settings as (
            select a.id,a.provider_id,a.label,a.enabled,a.method,a.region,s.revision,
              (c.account_id is not null and substr(c.protected_blob,1,12) != 'bootstrap://'
               and substr(c.protected_blob,1,10) != 'keyring://') as credential_present,
              case when length(cast(s.observation as blob)) <= $3 and json_valid(s.observation)
                   then s.observation end as observation
            from provider_accounts a
            left join provider_account_scopes s on s.account_id=a.id
            left join provider_credentials c on c.account_id=a.id
            where a.provider_id=$1 and (s.principal_id is null or s.principal_id=$2)
         )
         select id,provider_id,label,enabled,method,region,credential_present,revision,
            case when json_type(observation,'$.account_label')='text'
                   and length(cast(json_extract(observation,'$.account_label') as blob))<=512
                 then json_extract(observation,'$.account_label') end as signed_in_as,
            case when json_extract(observation,'$.usage.subscription_quota.status')='available'
                   and json_type(observation,'$.usage.subscription_quota.data.plan')='text'
                   and length(cast(json_extract(observation,'$.usage.subscription_quota.data.plan') as blob))<=512
                 then json_extract(observation,'$.usage.subscription_quota.data.plan') end as plan
         from settings order by label,id",
    )
    .bind(provider)
    .bind(principal)
    .bind(crate::providers::accounts::observation::MAX_OBSERVATION_BYTES as i64)
    .fetch_all(database.pool())
    .await?)
}

/// Adapter-scoped non-secret JSON. Keys are validated by the caller.
pub async fn migrate_adapter_data(database: &Database) -> anyhow::Result<()> {
    let sql = "create table if not exists provider_adapter_data (provider_id text not null, data_key text not null, payload_json text not null, revision bigint not null, primary key(provider_id,data_key))";
    {
        let pool = database.pool();
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}

pub async fn load_adapter_data(
    database: &Database,
    provider_id: &str,
    key: &str,
) -> anyhow::Result<Option<(i64, String)>> {
    let sql = "select revision,payload_json from provider_adapter_data where provider_id=$1 and data_key=$2";
    {
        let pool = database.pool();
        Ok(sqlx::query_as(sql)
            .bind(provider_id)
            .bind(key)
            .fetch_optional(pool)
            .await?)
    }
}

/// Publish only if the caller still owns the observed revision. `expected` of
/// None means create-if-absent.
pub async fn compare_exchange_adapter_data(
    database: &Database,
    provider_id: &str,
    key: &str,
    expected: Option<i64>,
    payload: &str,
) -> anyhow::Result<bool> {
    let sql = if expected.is_some() {
        "update provider_adapter_data set payload_json=$3,revision=revision+1 where provider_id=$1 and data_key=$2 and revision=$4"
    } else {
        "insert into provider_adapter_data(provider_id,data_key,payload_json,revision) select $1,$2,$3,1 where $4=0 on conflict(provider_id,data_key) do nothing"
    };
    let affected = {
        let pool = database.pool();
        sqlx::query(sql)
            .bind(provider_id)
            .bind(key)
            .bind(payload)
            .bind(expected.unwrap_or(0))
            .execute(pool)
            .await?
            .rows_affected()
    };
    Ok(affected == 1)
}

/// Provider account, credential-reference, usage and binding tables.
/// Created unconditionally at startup; the statements are dialect-neutral.
pub async fn create_provider_tables(database: &Database) -> anyhow::Result<()> {
    let statements = [
        "create table if not exists provider_accounts (id text primary key, provider_id text not null, label text not null, enabled boolean not null default true, created_at bigint not null, updated_at bigint not null)",
        "create table if not exists provider_credentials (account_id text primary key, protected_blob text not null, updated_at bigint not null)",
        "create table if not exists provider_account_scopes (account_id text primary key references provider_accounts(id) on delete cascade, principal_id text not null, revision bigint not null default 0, model_revision bigint not null default 0, observation text, valid boolean not null default false)",
        "create table if not exists provider_account_tombstones (id text primary key, provider_id text, principal_id text, cleanup_pending boolean not null default false)",
        "create table if not exists provider_oauth_scopes (attempt_id text primary key, principal_id text not null)",
        "create table if not exists provider_retired_attempt_ids (id text primary key)",
        "drop table if exists provider_model_catalog",
        "drop table if exists provider_catalog_order",
        "create table if not exists provider_connection_attempts (id text primary key, provider_id text not null, account_id text, auth_kind text not null, status text not null, verification_uri text, user_code text, expires_at bigint, error text, updated_at bigint not null)",
        "create table if not exists provider_tool_bindings (tool_name text primary key, provider_id text not null, account_id text not null references provider_accounts(id) on delete cascade, enabled boolean not null default true, authorization_policy text not null default 'account_enabled', updated_at bigint not null)",
        "drop table if exists provider_native_tools",
        "create table if not exists provider_remote_usage (provider_id text not null, account_id text not null, usage_json text not null, cached_at bigint not null, primary key(provider_id, account_id))",
    ];
    for statement in statements {
        {
            let pool = database.pool();
            sqlx::query(statement).execute(pool).await?;
        }
    }
    let mut tx = database.write_transaction().await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "provider_accounts",
        "method",
        "alter table provider_accounts add column method text not null default ''",
    )
    .await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "provider_accounts",
        "region",
        "alter table provider_accounts add column region text not null default ''",
    )
    .await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "provider_connection_attempts",
        "method",
        "alter table provider_connection_attempts add column method text not null default ''",
    )
    .await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "provider_oauth_scopes",
        "expected_revision",
        "alter table provider_oauth_scopes add column expected_revision bigint",
    )
    .await?;
    for (column, sql) in [
        (
            "provider_id",
            "alter table provider_account_tombstones add column provider_id text",
        ),
        (
            "principal_id",
            "alter table provider_account_tombstones add column principal_id text",
        ),
        (
            "pool_routes_removed",
            "alter table provider_account_tombstones add column pool_routes_removed integer not null default 0",
        ),
        (
            "cleanup_pending",
            "alter table provider_account_tombstones add column cleanup_pending boolean not null default false",
        ),
    ] {
        crate::storage::db::migrations::bookkeeping::add_column(
            &mut tx,
            "provider_account_tombstones",
            column,
            sql,
        )
        .await?;
    }
    // Older deletions could leave an owner without an attempt. Preserve its
    // replay protection while removing the now-unusable ownership record.
    for statement in [
        "insert into provider_retired_attempt_ids(id) select s.attempt_id from provider_oauth_scopes s where not exists(select 1 from provider_connection_attempts a where a.id=s.attempt_id) on conflict(id) do nothing",
        "delete from provider_oauth_scopes as s where not exists(select 1 from provider_connection_attempts a where a.id=s.attempt_id)",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await?;
    Ok(())
}

fn normalized_method(provider: &str, method: &str) -> String {
    kanto_contracts::providers::inventory::find_provider(provider)
        .and_then(|spec| spec.method(method))
        .map_or_else(|| method.to_owned(), |method| method.id.to_owned())
}

pub(crate) async fn clear_method_credential_in(
    tx: &mut Transaction<'_>,
    account: &str,
) -> anyhow::Result<()> {
    sqlx::query("delete from provider_credentials where account_id=$1")
        .bind(account)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn account_method_in(
    tx: &mut Transaction<'_>,
    id: &str,
) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("select method from provider_accounts where id=$1")
            .bind(id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?,
    )
}

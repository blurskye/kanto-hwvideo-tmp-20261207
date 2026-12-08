//! Scoped non-secret HTTP identity conditional persistence.
use super::Denied;
use crate::{configuration::network::user_agent::UserAgentSettings, storage::db::Transaction};

/// Reuse the canonical monotonic resource epochs, not another revision registry.
/// No credential, session token or plaintext is read. Session retirement and
/// resource stop still belong to the actual dispatch-owner callback.
#[derive(Clone, PartialEq, Eq)]
pub struct NetworkAuthorityEpochs {
    owner: i64,
    project: Option<i64>,
    account: Option<i64>,
    account_scope: Option<i64>,
}
pub async fn authority_epochs(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    account: Option<&str>,
) -> anyhow::Result<NetworkAuthorityEpochs> {
    let row: Option<(i64, Option<i64>, Option<i64>, Option<i64>)> = sqlx::query_as("select eu.epoch,ep.epoch,ea.epoch,es.epoch from users u join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id left join workspaces w on w.id=$2 and w.principal_id=u.id left join connector_authority_epochs ep on ep.kind='project' and ep.id=w.id left join provider_account_scopes s on s.account_id=$3 and s.principal_id=u.id left join provider_accounts a on a.id=s.account_id left join connector_authority_epochs ea on ea.kind='account' and ea.id=a.id left join connector_authority_epochs es on es.kind='account_scope' and es.id=s.account_id where u.id=$1 and u.enabled=1 and ($2 is null or ep.epoch is not null) and ($3 is null or (ea.epoch is not null and es.epoch is not null))")
        .bind(principal).bind(project).bind(account).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|v| NetworkAuthorityEpochs {
        owner: v.0,
        project: v.1,
        account: v.2,
        account_scope: v.3,
    })
    .ok_or_else(|| Denied::Authority.into())
}

/// Current administrator and both captured epochs from one live session row.
pub(crate) async fn caller_session(
    tx: &mut Transaction<'_>,
    hash: &str,
    now: i64,
) -> anyhow::Result<Option<(String, i64, i64)>> {
    Ok(sqlx::query_as("select u.id, eu.epoch, es.epoch from auth_sessions s join users u on u.id=s.user_id join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id join connector_authority_epochs es on es.kind='session' and es.id=s.token_hash where s.token_hash=$1 and s.expires_at>$2 and u.enabled=1 and u.role='admin'")
        .bind(hash).bind(now).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub async fn session_epoch(
    tx: &mut Transaction<'_>,
    principal: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<i64> {
    sqlx::query_scalar::<_, i64>("select e.epoch from auth_sessions s join connector_authority_epochs e on e.kind='session' and e.id=s.token_hash where s.token_hash=$1 and s.user_id=$2 and s.expires_at>$3")
        .bind(hash).bind(principal).bind(now).fetch_optional(&mut **tx.transaction_mut()).await?.ok_or_else(|| Denied::Authority.into())
}
#[cfg(test)]
pub async fn fixture_admin_enabled(
    database: &crate::storage::db::Database,
    principal: &str,
    enabled: bool,
) {
    sqlx::query("update users set enabled=$1 where id=$2")
        .bind(enabled)
        .bind(principal)
        .execute(database.pool())
        .await
        .unwrap();
}

pub async fn load(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<(i64, UserAgentSettings)> {
    let row: Option<(i64, String)> = sqlx::query_as(
        "select revision,document from provider_http_identity where principal_id=$1",
    )
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    match row {
        Some((revision, document)) => Ok((revision, serde_json::from_str(&document)?)),
        None => Ok((0, UserAgentSettings::default())),
    }
}
pub async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    expected: i64,
    settings: &UserAgentSettings,
    now: i64,
) -> anyhow::Result<i64> {
    // Ownership is rechecked inside the same writer that accepts configuration.
    for (account, identity) in &settings.accounts {
        let owned: bool = sqlx::query_scalar("select exists(select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id where s.principal_id=$1 and a.id=$2 and a.provider_id=$3)")
            .bind(principal).bind(account).bind(&identity.provider_id).fetch_one(&mut **tx.transaction_mut()).await?;
        if !owned {
            return Err(Denied::Authority.into());
        }
    }
    let json = serde_json::to_string(settings)?;
    let changed = if expected == 0 {
        sqlx::query("insert into provider_http_identity(principal_id,revision,document,updated_at) values($1,1,$2,$3) on conflict(principal_id) do nothing")
            .bind(principal).bind(json).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected()
    } else {
        sqlx::query("update provider_http_identity set revision=revision+1,document=$1,updated_at=$2 where principal_id=$3 and revision=$4 and revision<9223372036854775807")
            .bind(json).bind(now).bind(principal).bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected()
    };
    if changed != 1 {
        return Err(Denied::Conflict.into());
    }
    Ok(expected.checked_add(1).ok_or(Denied::Conflict)?)
}

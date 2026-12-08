//! Private grant/capture queries. No external event supplies owner permissions.
use crate::{identity::connector_delegation::ConnectorRestrictions, storage::db::Transaction};
use serde::{Deserialize, Serialize};

/// Runtime generation metadata only; private proof comparison, never wire.
pub(crate) fn runtime_owner_token(database: &crate::storage::db::Database) -> &str {
    &database.git_owner_token
}
/// Authenticated ingress capture and the final grant writer use this SAME scope.
pub(crate) async fn origin_epochs(
    tx: &mut Transaction<'_>,
    owner: &str,
    origin: &str,
    now: i64,
) -> anyhow::Result<Option<(i64, i64)>> {
    Ok(sqlx::query_as("select eu.epoch,proof.epoch from users u join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id join (select s.token_hash origin,s.user_id,e.epoch from auth_sessions s join connector_authority_epochs e on e.kind='session' and e.id=s.token_hash where s.expires_at>$3 union all select o.origin_key,d.user_id,e.epoch from connector_grant_devices o join iroh_devices d on d.id=o.device_id and d.endpoint_id=o.endpoint_id and d.auth_secret_hash=o.secret_hash and d.enabled=1 and d.revoked_at is null join connector_authority_epochs e on e.kind='device' and e.id=d.id) proof on proof.origin=$2 and proof.user_id=u.id where u.id=$1 and u.enabled=1 and u.role='admin'")
        .bind(owner).bind(origin).bind(now).fetch_optional(&mut **tx.transaction_mut()).await?)
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct GrantEpochs {
    pub owner: i64,
    pub bot: i64,
    pub project: Option<i64>,
    pub account: i64,
    pub account_scope: i64,
    pub session: i64,
}
pub(crate) struct GrantRecord {
    pub id: String,
    pub principal_id: String,
    pub connection_id: String,
    pub connection_revision: i64,
    pub bot_id: String,
    pub revision: i64,
    pub enabled: bool,
    pub restrictions: ConnectorRestrictions,
    pub session_hash: String,
    pub epochs: GrantEpochs,
}
/// A live role, Bot ownership, exact account, optional directory and granting
/// session must ALL exist. Epochs do not replace current existence predicates.
pub(crate) async fn current_epochs(
    tx: &mut Transaction<'_>,
    owner: &str,
    bot: &str,
    session_hash: &str,
    restrictions: &ConnectorRestrictions,
    now: i64,
) -> anyhow::Result<Option<GrantEpochs>> {
    let row: Option<(i64,i64,Option<i64>,i64,i64,i64)> = sqlx::query_as(
        "select eu.epoch,eb.epoch,ep.epoch,ea.epoch,eas.epoch,es.epoch from users u join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id join bots b on b.id=$2 and b.principal_id=u.id join connector_authority_epochs eb on eb.kind='bot' and eb.id=b.id join (select s.token_hash origin_key,s.user_id,e.epoch from auth_sessions s join connector_authority_epochs e on e.kind='session' and e.id=s.token_hash where s.expires_at>$4 union all select o.origin_key,d.user_id,e.epoch from connector_grant_devices o join iroh_devices d on d.id=o.device_id and d.endpoint_id=o.endpoint_id and d.auth_secret_hash=o.secret_hash and d.enabled=1 and d.revoked_at is null join connector_authority_epochs e on e.kind='device' and e.id=d.id) es on es.origin_key=$3 and es.user_id=u.id join provider_accounts a on a.id=$5 and a.provider_id=$6 and a.enabled=1 join provider_credentials c on c.account_id=a.id join provider_account_scopes g on g.account_id=a.id and g.principal_id=u.id and g.valid=1 join connector_authority_epochs ea on ea.kind='account' and ea.id=a.id join connector_authority_epochs eas on eas.kind='account_scope' and eas.id=a.id left join workspaces w on w.id=$7 and w.principal_id=u.id left join connector_authority_epochs ep on ep.kind='project' and ep.id=w.id where u.id=$1 and u.enabled=1 and u.role='admin' and ($7 is null or (w.id is not null and ep.epoch is not null))")
        .bind(owner).bind(bot).bind(session_hash).bind(now).bind(&restrictions.inference.account_id).bind(&restrictions.inference.provider_id)
        .bind(&restrictions.project_directory_id).fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(row.map(|r| GrantEpochs {
        owner: r.0,
        bot: r.1,
        project: r.2,
        account: r.3,
        account_scope: r.4,
        session: r.5,
    }))
}
pub(crate) async fn session_current(
    tx: &mut Transaction<'_>,
    owner: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from users u where u.id=$2 and u.enabled=1 and u.role='admin' and (exists(select 1 from auth_sessions s where s.token_hash=$1 and s.user_id=u.id and s.expires_at>$3) or exists(select 1 from connector_grant_devices o join iroh_devices d on d.id=o.device_id and d.endpoint_id=o.endpoint_id and d.auth_secret_hash=o.secret_hash where o.origin_key=$1 and d.user_id=u.id and d.enabled=1 and d.revoked_at is null)))")
        .bind(hash).bind(owner).bind(now).fetch_one(&mut **tx.transaction_mut()).await?)
}
/// Origin is obtained ONLY from the actual opaque authenticated DeviceAuthority.
/// Keeping this private mapping avoids exposing token/hash/device epochs in DTOs.
pub(crate) async fn register_device_origin(
    tx: &mut Transaction<'_>,
    owner: &str,
    key: &str,
    device: &str,
    endpoint: &str,
    secret_hash: &str,
) -> anyhow::Result<()> {
    let valid: bool = sqlx::query_scalar("select exists(select 1 from iroh_devices d join users u on u.id=d.user_id join connector_authority_epochs e on e.kind='device' and e.id=d.id where d.id=$1 and d.endpoint_id=$2 and d.auth_secret_hash=$3 and d.user_id=$4 and d.enabled=1 and d.revoked_at is null and u.enabled=1 and u.role='admin')")
        .bind(device).bind(endpoint).bind(secret_hash).bind(owner).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(valid, "Connector granting device is unavailable.");
    sqlx::query("insert into connector_grant_devices(origin_key,device_id,endpoint_id,secret_hash) values($1,$2,$3,$4) on conflict(origin_key) do nothing")
        .bind(key).bind(device).bind(endpoint).bind(secret_hash).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

type GrantRow = (
    String,
    String,
    String,
    i64,
    String,
    i64,
    bool,
    String,
    String,
    i64,
    i64,
    Option<i64>,
    i64,
    i64,
    i64,
);
fn decode(r: GrantRow) -> anyhow::Result<GrantRecord> {
    Ok(GrantRecord {
        id: r.0,
        principal_id: r.1,
        connection_id: r.2,
        connection_revision: r.3,
        bot_id: r.4,
        revision: r.5,
        enabled: r.6,
        restrictions: serde_json::from_str(&r.7)?,
        session_hash: r.8,
        epochs: GrantEpochs {
            owner: r.9,
            bot: r.10,
            project: r.11,
            account: r.12,
            account_scope: r.13,
            session: r.14,
        },
    })
}
pub(crate) async fn grant(
    tx: &mut Transaction<'_>,
    id: &str,
) -> anyhow::Result<Option<GrantRecord>> {
    let row: Option<GrantRow> = sqlx::query_as("select id,principal_id,connection_id,connection_revision,bot_id,revision,enabled,restrictions,granting_session,owner_epoch,bot_epoch,project_epoch,account_epoch,account_scope_epoch,session_epoch from connector_sender_grants where id=$1")
        .bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(decode).transpose()
}
pub(crate) async fn page(
    tx: &mut Transaction<'_>,
    owner: &str,
    connection: &str,
    after: &str,
    limit: u16,
) -> anyhow::Result<Vec<GrantRecord>> {
    let rows: Vec<GrantRow> = sqlx::query_as("select id,principal_id,connection_id,connection_revision,bot_id,revision,enabled,restrictions,granting_session,owner_epoch,bot_epoch,project_epoch,account_epoch,account_scope_epoch,session_epoch from connector_sender_grants where principal_id=$1 and connection_id=$2 and id>$3 order by id limit $4")
        .bind(owner).bind(connection).bind(after).bind(i64::from(limit)+1).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter().map(decode).collect()
}
/// Batch current resource/session epochs for the exact bounded metadata page.
/// Missing matches stay absent (revoked/unknown), never fabricated zero epochs.
pub(crate) async fn page_epochs(
    tx: &mut Transaction<'_>,
    owner: &str,
    connection: &str,
    after: &str,
    limit: u16,
    now: i64,
) -> anyhow::Result<std::collections::BTreeMap<String, GrantEpochs>> {
    let rows: Vec<(String,i64,i64,Option<i64>,i64,i64,i64)> = sqlx::query_as("with page as (select id,bot_id,granting_session,restrictions from connector_sender_grants where principal_id=$1 and connection_id=$2 and id>$3 order by id limit $4) select p.id,eu.epoch,eb.epoch,ep.epoch,ea.epoch,eas.epoch,es.epoch from page p join users u on u.id=$1 and u.enabled=1 and u.role='admin' join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id join bots b on b.id=p.bot_id and b.principal_id=u.id join connector_authority_epochs eb on eb.kind='bot' and eb.id=b.id join (select s.token_hash origin_key,s.user_id,e.epoch from auth_sessions s join connector_authority_epochs e on e.kind='session' and e.id=s.token_hash where s.expires_at>$5 union all select o.origin_key,d.user_id,e.epoch from connector_grant_devices o join iroh_devices d on d.id=o.device_id and d.endpoint_id=o.endpoint_id and d.auth_secret_hash=o.secret_hash and d.enabled=1 and d.revoked_at is null join connector_authority_epochs e on e.kind='device' and e.id=d.id) es on es.origin_key=p.granting_session and es.user_id=u.id join provider_accounts a on a.id=json_extract(p.restrictions,'$.inference.account_id') and a.provider_id=json_extract(p.restrictions,'$.inference.provider_id') and a.enabled=1 join provider_credentials c on c.account_id=a.id join provider_account_scopes g on g.account_id=a.id and g.principal_id=u.id and g.valid=1 join connector_authority_epochs ea on ea.kind='account' and ea.id=a.id join connector_authority_epochs eas on eas.kind='account_scope' and eas.id=a.id left join workspaces w on w.id=json_extract(p.restrictions,'$.project_directory_id') and w.principal_id=u.id left join connector_authority_epochs ep on ep.kind='project' and ep.id=w.id where json_extract(p.restrictions,'$.project_directory_id') is null or (w.id is not null and ep.epoch is not null)")
        .bind(owner).bind(connection).bind(after).bind(i64::from(limit)).bind(now).fetch_all(&mut **tx.transaction_mut()).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.0,
                GrantEpochs {
                    owner: r.1,
                    bot: r.2,
                    project: r.3,
                    account: r.4,
                    account_scope: r.5,
                    session: r.6,
                },
            )
        })
        .collect())
}
pub(crate) async fn save_grant(
    tx: &mut Transaction<'_>,
    id: &str,
    owner: &str,
    connection: &str,
    connection_revision: i64,
    bot: &str,
    expected: Option<i64>,
    restrictions: &ConnectorRestrictions,
    session_hash: &str,
    epochs: &GrantEpochs,
) -> anyhow::Result<i64> {
    let payload = serde_json::to_string(restrictions)?;
    if let Some(existing) = grant(tx, id).await? {
        let acknowledged = expected.unwrap_or(0).checked_add(1);
        if Some(existing.revision) == acknowledged
            && existing.enabled
            && existing.principal_id == owner
            && existing.connection_id == connection
            && existing.connection_revision == connection_revision
            && existing.bot_id == bot
            && existing.restrictions == *restrictions
            && existing.session_hash == session_hash
            && existing.epochs == *epochs
        {
            return Ok(existing.revision);
        }
    }
    let revision = if let Some(expected) = expected {
        anyhow::ensure!(
            expected > 0 && expected < i64::MAX - 1,
            "Invalid connector grant revision."
        );
        let changed = sqlx::query("update connector_sender_grants set revision=revision+1,enabled=1,connection_revision=$4,bot_id=$5,restrictions=$6,granting_session=$7,owner_epoch=$8,bot_epoch=$9,project_epoch=$10,account_epoch=$11,account_scope_epoch=$12,session_epoch=$13 where id=$1 and principal_id=$2 and connection_id=$3 and revision=$14")
            .bind(id).bind(owner).bind(connection).bind(connection_revision).bind(bot).bind(payload).bind(session_hash)
            .bind(epochs.owner).bind(epochs.bot).bind(epochs.project).bind(epochs.account).bind(epochs.account_scope).bind(epochs.session).bind(expected)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected();
        anyhow::ensure!(
            changed == 1,
            "Connector sender grant changed; edits are retained."
        );
        expected + 1
    } else {
        let count: i64 = sqlx::query_scalar(
            "select count(*) from connector_sender_grants where connection_id=$1",
        )
        .bind(connection)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        anyhow::ensure!(count < 4096, "Connector sender grant ledger reached its bound; revoked records cannot be silently deleted.");
        sqlx::query("insert into connector_sender_grants(id,principal_id,connection_id,connection_revision,bot_id,revision,enabled,restrictions,granting_session,owner_epoch,bot_epoch,project_epoch,account_epoch,account_scope_epoch,session_epoch) values($1,$2,$3,$4,$5,1,1,$6,$7,$8,$9,$10,$11,$12,$13)")
            .bind(id).bind(owner).bind(connection).bind(connection_revision).bind(bot).bind(payload).bind(session_hash)
            .bind(epochs.owner).bind(epochs.bot).bind(epochs.project).bind(epochs.account).bind(epochs.account_scope).bind(epochs.session)
            .execute(&mut **tx.transaction_mut()).await?;
        1
    };
    Ok(revision)
}
/// The grant no longer matches the revision submitted for revocation.
#[derive(Debug)]
pub struct SenderGrantRevisionConflict;

impl std::fmt::Display for SenderGrantRevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connector sender grant changed; revoke was not applied.")
    }
}
impl std::error::Error for SenderGrantRevisionConflict {}

pub(crate) async fn revoke(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: &str,
    expected: i64,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        expected > 0 && expected < i64::MAX - 1,
        "Invalid connector grant revision."
    );
    if let Some(existing) = grant(tx, id).await? {
        if existing.principal_id == owner && !existing.enabled && existing.revision == expected + 1
        {
            return Ok(());
        }
    }
    let changed = sqlx::query("update connector_sender_grants set enabled=0,revision=revision+1 where id=$1 and principal_id=$2 and revision=$3 and revision<9223372036854775806")
        .bind(id).bind(owner).bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed != 1 {
        return Err(SenderGrantRevisionConflict.into());
    }
    Ok(())
}
pub(crate) struct VerifiedInbound {
    pub owner_id: String,
    pub connection_id: String,
    pub connection_revision: i64,
    pub binding_revision: i64,
    pub conversation_key: String,
    pub sender_id: String,
    pub payload: String,
}
pub(crate) async fn verified_event(
    tx: &mut Transaction<'_>,
    event: &str,
) -> anyhow::Result<Option<VerifiedInbound>> {
    let row: Option<(String,String,i64,i64,String,String,String)> = sqlx::query_as("select c.principal_id,i.connection_id,i.connection_revision,i.binding_revision,i.conversation_key,i.sender_id,i.payload from connector_inbound i join connector_connections c on c.id=i.connection_id where i.id=$1 and i.state in ('received','admitting','reconciling')")
        .bind(event).fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(row.map(|r| VerifiedInbound {
        owner_id: r.0,
        connection_id: r.1,
        connection_revision: r.2,
        binding_revision: r.3,
        conversation_key: r.4,
        sender_id: r.5,
        payload: r.6,
    }))
}

#[cfg(test)]
pub(crate) mod tests;

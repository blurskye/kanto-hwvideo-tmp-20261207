//! Connector persistence. Domain owns permissions/effects; these queries enforce
//! ownership, revisions, cardinality, durable dedupe and conditional claims.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    connectors::*,
    events::{AppEvent, ChangeDomain},
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, Row as _};
use std::collections::HashMap;
pub(crate) mod delegation;
pub(crate) mod transport;

/// A known connector refusal, not a storage or commit failure.
#[derive(Debug)]
pub struct ConnectorRefused(pub(crate) String);

impl std::fmt::Display for ConnectorRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConnectorRefused {}

const CHANGED: AppEvent = AppEvent::DataChanged {
    domain: ChangeDomain::All,
};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CredentialRefs {
    pub bot: String,
    pub app: Option<String>,
}
#[derive(Clone)]
pub(crate) struct ConnectionRecord {
    pub definition: ConnectorDefinition,
    pub principal_id: String,
    pub credentials: CredentialRefs,
    pub identity: Option<String>,
    pub check_revision: Option<i64>,
    pub scopes: Vec<String>,
    pub active: bool,
    pub status: ConnectorStatus,
    pub explanation: String,
    pub last_activity_at: Option<i64>,
    pub cursor: String,
}
type Row = (
    String,
    String,
    i64,
    String,
    String,
    Option<String>,
    Option<i64>,
    String,
    bool,
    String,
    String,
    Option<i64>,
    String,
);
fn decode(row: Row) -> anyhow::Result<ConnectionRecord> {
    Ok(ConnectionRecord {
        definition: ConnectorDefinition {
            id: row.0,
            revision: row.2,
            draft: serde_json::from_str(&row.3)?,
        },
        principal_id: row.1,
        credentials: serde_json::from_str(&row.4)?,
        identity: row.5,
        check_revision: row.6,
        scopes: serde_json::from_str(&row.7)?,
        active: row.8,
        status: serde_json::from_value(serde_json::Value::String(row.9))?,
        explanation: row.10,
        last_activity_at: row.11,
        cursor: row.12,
    })
}
fn status_key(status: ConnectorStatus) -> &'static str {
    match status {
        ConnectorStatus::Saved => "saved",
        ConnectorStatus::Starting => "starting",
        ConnectorStatus::Connected => "connected",
        ConnectorStatus::Paused => "paused",
        ConnectorStatus::Disconnected => "disconnected",
        ConnectorStatus::ReconnectRequired => "reconnect_required",
        ConnectorStatus::Retired => "retired",
    }
}
fn delivery_key(status: DeliveryState) -> &'static str {
    match status {
        DeliveryState::Pending => "pending",
        DeliveryState::Claimed => "claimed",
        DeliveryState::Sent => "sent",
        DeliveryState::Rejected => "rejected",
        DeliveryState::Unknown => "unknown",
        DeliveryState::Blocked => "blocked",
    }
}

pub(crate) async fn authority(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: Option<&str>,
) -> anyhow::Result<()> {
    let ok: bool = sqlx::query_scalar("select exists(select 1 from users where id=$1 and enabled=true) and ($2 is null or exists(select 1 from bots where id=$2 and principal_id=$1))")
        .bind(principal).bind(bot).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        ok,
        ConnectorRefused("Connector authority is unavailable.".into())
    );
    Ok(())
}
pub(crate) async fn list(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<Vec<ConnectionRecord>> {
    sqlx::query_as::<_, Row>("select id,principal_id,revision,definition,credential_refs,identity,check_revision,scopes,active,status,explanation,last_activity_at,cursor from connector_connections where principal_id=$1 and status!='retired' and exists(select 1 from users where id=$1 and enabled=true) order by id limit 128")
        .bind(principal).fetch_all(&mut **tx.transaction_mut()).await?.into_iter().map(decode).collect()
}
pub(crate) async fn list_bindings(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<HashMap<String, BotConnectorBinding>> {
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "select bot_id,revision,connection_id from connector_bot_bindings where principal_id=$1
         and bot_id in (select bot_id from connector_connections where principal_id=$1 and status!='retired' order by id limit 128)",
    )
    .bind(principal)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(bot_id, revision, connection_id)| {
            let binding = BotConnectorBinding {
                bot_id: bot_id.clone(),
                revision,
                connection_id,
            };
            (bot_id, binding)
        })
        .collect())
}

pub(crate) async fn get(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<ConnectionRecord>> {
    sqlx::query_as::<_, Row>("select id,principal_id,revision,definition,credential_refs,identity,check_revision,scopes,active,status,explanation,last_activity_at,cursor from connector_connections where principal_id=$1 and id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?.map(decode).transpose()
}
pub(crate) async fn credential_references_in(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as("select credential_refs from connector_connections")
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    let mut references = Vec::new();
    for (json,) in rows {
        let refs: CredentialRefs = serde_json::from_str(&json)?;
        references.push(refs.bot);
        references.extend(refs.app);
    }
    Ok(references)
}

pub(crate) async fn active(db: &Database) -> anyhow::Result<Vec<ConnectionRecord>> {
    let rows = sqlx::query("select id,principal_id,revision,definition,credential_refs,identity,check_revision,scopes,active,status,explanation,last_activity_at,cursor from connector_connections c where active=1 and exists(select 1 from users u where u.id=c.principal_id and u.enabled=true and u.role='admin') and exists(select 1 from bots b where b.id=c.bot_id and b.principal_id=c.principal_id) order by id limit 128")
        .fetch_all(db.pool()).await?;
    let mut records = Vec::new();
    for row in rows {
        match Row::from_row(&row)
            .map_err(anyhow::Error::from)
            .and_then(decode)
        {
            Ok(record) => records.push(record),
            Err(_) => {
                let (Ok(id), Ok(revision)) = (
                    row.try_get::<String, _>("id"),
                    row.try_get::<i64, _>("revision"),
                ) else {
                    tracing::warn!("Skipping invalid active connector without a readable key");
                    continue;
                };
                // Publish using the owner returned by the write, with no
                // second fallible lookup. A failed write is retried next scan.
                let owner = sqlx::query_scalar::<_, String>("update connector_connections set status='reconnect_required',explanation='Saved connection data is invalid.' where id=$1 and revision=$2 and active=1 and (status!='reconnect_required' or explanation!='Saved connection data is invalid.') returning principal_id")
                    .bind(&id).bind(revision).fetch_optional(db.pool()).await;
                match owner {
                    Ok(Some(owner)) => db.signals().touch(&owner),
                    Ok(None) => {}
                    Err(_) => {
                        tracing::warn!(connection_id = %id, "Could not update invalid connector status")
                    }
                }
            }
        }
    }
    Ok(records)
}
pub(crate) async fn binding(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
) -> anyhow::Result<BotConnectorBinding> {
    let row: Option<(i64, Option<String>)> = sqlx::query_as("select revision,connection_id from connector_bot_bindings where bot_id=$1 and principal_id=$2")
        .bind(bot).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?;
    let (revision, connection_id) = row.unwrap_or((0, None));
    Ok(BotConnectorBinding {
        bot_id: bot.into(),
        revision,
        connection_id,
    })
}
async fn detach(tx: &mut Transaction<'_>, principal: &str, id: &str) -> anyhow::Result<()> {
    sqlx::query("update connector_bot_bindings set connection_id=null,revision=revision+1 where principal_id=$1 and connection_id=$2")
        .bind(principal).bind(id).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("update connector_connections set active=0 where principal_id=$1 and id=$2")
        .bind(principal)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}
pub(crate) async fn mutation(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    hash: &str,
) -> anyhow::Result<Option<ConnectorView>> {
    let row: Option<(String,String)> = sqlx::query_as("select intent_hash,result from connector_mutations where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(operation).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|r| {
        anyhow::ensure!(
            r.0 == hash,
            "Operation ID belongs to different connector save intent."
        );
        Ok(serde_json::from_str(&r.1)?)
    })
    .transpose()
}
pub(crate) async fn record_mutation(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    hash: &str,
    view: &ConnectorView,
) -> anyhow::Result<()> {
    sqlx::query("insert into connector_mutations(principal_id,operation_id,intent_hash,result) values($1,$2,$3,$4)")
        .bind(principal).bind(operation).bind(hash).bind(serde_json::to_string(view)?).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    expected: Option<i64>,
    draft: &ConnectorDraft,
    refs: &CredentialRefs,
    now: i64,
) -> anyhow::Result<()> {
    authority(tx, principal, Some(&draft.bot_id)).await?;
    let payload = serde_json::to_string(draft)?;
    let refs = serde_json::to_string(refs)?;
    if let Some(expected) = expected {
        detach(tx, principal, id).await?;
        // Keep Telegram's offset tied to the last verified bot until recheck.
        let changed = sqlx::query("update connector_connections set revision=revision+1,bot_id=$4,definition=$5,credential_refs=$6,check_revision=null,identity=null,scopes='[]',status='saved',explanation='Configuration changed; check credentials and explicitly bind before receiving.',
            cursor=case when service!='telegram' then '{}' when identity is null then cursor else json_set(cursor,'$.bot_id',identity) end
            where id=$1 and principal_id=$2 and revision=$3 and status!='retired' and service=$7")
            .bind(id).bind(principal).bind(expected).bind(&draft.bot_id).bind(payload).bind(refs).bind(draft.service.key()).execute(&mut **tx.transaction_mut()).await?.rows_affected();
        anyhow::ensure!(
            changed == 1,
            "Connector revision conflict; retained edits were not applied."
        );
    } else {
        let count: i64 =
            sqlx::query_scalar("select count(*) from connector_connections where principal_id=$1 and status!='retired'")
                .bind(principal)
                .fetch_one(&mut **tx.transaction_mut())
                .await?;
        anyhow::ensure!(count < 128, "At most 128 saved connectors are supported.");
        sqlx::query("insert into connector_connections(id,principal_id,revision,bot_id,service,definition,credential_refs) values($1,$2,1,$3,$4,$5,$6)")
            .bind(id).bind(principal).bind(&draft.bot_id).bind(draft.service.key()).bind(payload).bind(refs).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.publish(principal, CHANGED);
    audit(
        tx,
        id,
        "configuration_saved",
        now,
        "Saved; no external message or work was started.",
        None,
    )
    .await
}
pub(crate) async fn switch(
    tx: &mut Transaction<'_>,
    principal: &str,
    intent: &SwitchConnector,
    now: i64,
) -> anyhow::Result<BotConnectorBinding> {
    authority(tx, principal, Some(&intent.bot_id)).await?;
    let enabled_admin: bool = sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and role='admin' and enabled=true)",
    )
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    anyhow::ensure!(enabled_admin,"Connector activation requires current Kanto administrator effect authority; external senders never receive it.");
    let old = binding(tx, principal, &intent.bot_id).await?;
    anyhow::ensure!(
        old.revision == intent.expected_binding_revision
            && old.connection_id == intent.expected_connection_id,
        "Bot binding changed; inspect it before switching."
    );
    if let Some(id) = &intent.connection_id {
        let next = get(tx, principal, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
        anyhow::ensure!(
            next.definition.draft.bot_id == intent.bot_id
                && Some(next.definition.revision) == intent.expected_connection_revision
                && next.check_revision == Some(next.definition.revision)
                && next.identity.is_some()
                && next.status != ConnectorStatus::Retired,
            "Check the current connector credentials and assigned bot before binding."
        );
    }
    if let Some(id) = &old.connection_id {
        sqlx::query("update connector_connections set active=0,status='disconnected',explanation='External binding switched; accepted Kanto work was not cancelled.' where id=$1 and principal_id=$2")
            .bind(id).bind(principal).execute(&mut **tx.transaction_mut()).await?;
    }
    // The row is retained when disconnected: disconnect/rebind A-B-A can never
    // reuse an epoch. Both unique constraints and the CAS run under one writer.
    sqlx::query("insert into connector_bot_bindings(bot_id,principal_id,revision,connection_id) values($1,$2,1,$3) on conflict(bot_id) do update set revision=connector_bot_bindings.revision+1,connection_id=excluded.connection_id where connector_bot_bindings.principal_id=excluded.principal_id")
        .bind(&intent.bot_id).bind(principal).bind(&intent.connection_id).execute(&mut **tx.transaction_mut()).await?;
    if let Some(id) = &intent.connection_id {
        sqlx::query("update connector_connections set active=1,status='starting',explanation='Binding saved; waiting for the daemon transport owner.' where id=$1 and principal_id=$2")
            .bind(id).bind(principal).execute(&mut **tx.transaction_mut()).await?;
        audit(
            tx,
            id,
            "binding_switched",
            now,
            "Exclusive bot binding committed.",
            None,
        )
        .await?;
    }
    tx.touch(principal);
    tx.publish(principal, CHANGED);
    binding(tx, principal, &intent.bot_id).await
}
/// Only the labels of the bot's currently bound channels, never credentials.
pub(crate) async fn bot_channel_names(
    database: &Database,
    principal: &str,
    bot: &str,
) -> anyhow::Result<Vec<String>> {
    let services: Vec<String> = sqlx::query_scalar(
        "select distinct c.service from connector_bot_bindings b
         join connector_connections c on c.id=b.connection_id
           and c.principal_id=b.principal_id and c.bot_id=b.bot_id
         where b.principal_id=$1 and b.bot_id=$2 and c.active=1 order by c.service",
    )
    .bind(principal)
    .bind(bot)
    .fetch_all(database.pool())
    .await?;
    services
        .into_iter()
        .map(|service| {
            let service: ConnectorService =
                serde_json::from_value(serde_json::Value::String(service))?;
            Ok(service.label().to_owned())
        })
        .collect()
}

pub(crate) async fn for_bot_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
) -> anyhow::Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as(
        "select id,revision from connector_connections where principal_id=$1 and bot_id=$2 and status!='retired' order by id",
    ).bind(principal).bind(bot).fetch_all(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn lifecycle(
    tx: &mut Transaction<'_>,
    principal: &str,
    intent: &ConnectorLifecycle,
    now: i64,
) -> anyhow::Result<()> {
    // Revoking a connection does not require reading its definition or credentials.
    let (revision, status): (i64, String) = sqlx::query_as(
        "select revision,status from connector_connections where id=$1 and principal_id=$2",
    )
    .bind(&intent.id)
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?
    .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
    let status: ConnectorStatus = serde_json::from_value(serde_json::Value::String(status))?;
    // Stopping/removing an owned connector must remain possible after its Bot
    // was retired. It cannot grant new work or external effects.
    authority(tx, principal, None).await?;
    anyhow::ensure!(
        revision == intent.expected_revision && status != ConnectorStatus::Retired,
        "Connector revision conflict."
    );
    anyhow::ensure!(
        intent.action != LifecycleAction::Reconnect,
        "Reconnect uses the explicit exclusive binding switch after credential check."
    );
    detach(tx, principal, &intent.id).await?;
    tx.touch(principal);
    tx.publish(principal, CHANGED);
    let status = match intent.action {
        LifecycleAction::Pause => ConnectorStatus::Paused,
        LifecycleAction::Remove => ConnectorStatus::Retired,
        _ => ConnectorStatus::Disconnected,
    };
    sqlx::query("update connector_connections set revision=revision+1,status=$3,check_revision=null,credential_refs=case when $3='retired' then '{\"bot\":\"\",\"app\":null}' else credential_refs end,explanation='External reception stopped. Accepted work is not cancelled; pending replies require their original binding.' where id=$1 and principal_id=$2")
        .bind(&intent.id).bind(principal).bind(status_key(status)).execute(&mut **tx.transaction_mut()).await?;
    audit(
        tx,
        &intent.id,
        "lifecycle_changed",
        now,
        "External reception stopped; accepted work was not cancelled.",
        None,
    )
    .await
}
pub(crate) async fn checked(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    revision: i64,
    check: &CredentialCheck,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update connector_connections set identity=$4,scopes=$5,check_revision=revision,explanation=$6,
        cursor=case when service='telegram' and coalesce(json_extract(cursor,'$.bot_id'),identity) is not $4 then '{}' else cursor end
        where principal_id=$1 and id=$2 and revision=$3 and status!='retired'")
        .bind(principal).bind(id).bind(revision).bind(&check.identity).bind(serde_json::to_string(&check.scopes)?).bind(&check.explanation).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Connector changed during credential check.");
    audit(
        tx,
        id,
        "credentials_checked",
        check.checked_at,
        "Platform metadata checked; no message posted.",
        None,
    )
    .await
}
pub(crate) async fn audit(
    tx: &mut Transaction<'_>,
    id: &str,
    kind: &str,
    now: i64,
    explanation: &str,
    work: Option<&str>,
) -> anyhow::Result<()> {
    sqlx::query("insert into connector_activity(connection_id,kind,at,explanation,work_id) values($1,$2,$3,$4,$5)")
        .bind(id).bind(kind).bind(now).bind(explanation).bind(work).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("update connector_connections set last_activity_at=$2 where id=$1")
        .bind(id)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    // Keep bounded redacted activity, never bodies/tokens. Inbound dedupe is NOT
    // pruned here: deleting it would authorize replay of old platform events.
    sqlx::query("delete from connector_activity where connection_id=$1 and sequence < coalesce((select sequence from connector_activity where connection_id=$1 order by sequence desc limit 1 offset 999),0)")
        .bind(id).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn activity(
    db: &Database,
    principal: &str,
    request: &ConnectorActivityRequest,
) -> anyhow::Result<ConnectorActivityPage> {
    let rows: Vec<(i64, String, String, i64, String, Option<String>)> = sqlx::query_as("select a.sequence,a.connection_id,a.kind,a.at,a.explanation,a.work_id from connector_activity a join connector_connections c on c.id=a.connection_id join users u on u.id=c.principal_id where c.id=$1 and c.principal_id=$2 and u.enabled=true and a.sequence>$3 order by a.sequence limit $4")
        .bind(&request.id).bind(principal).bind(request.after).bind(i64::from(request.limit) + 1).fetch_all(db.pool()).await?;
    let has_more = rows.len() > usize::from(request.limit);
    let items: Vec<_> = rows
        .into_iter()
        .take(request.limit.into())
        .map(|r| ConnectorActivity {
            sequence: r.0,
            connection_id: r.1,
            kind: r.2,
            at: r.3,
            explanation: r.4,
            work_id: r.5,
        })
        .collect();
    let next = items.last().map_or(request.after, |item| item.sequence);
    Ok(ConnectorActivityPage {
        items,
        next,
        has_more,
    })
}

pub(crate) async fn listener_status(
    db: &Database,
    id: &str,
    revision: i64,
    binding: i64,
    status: ConnectorStatus,
    reason: &'static str,
) -> anyhow::Result<()> {
    let mut tx = db.write_transaction().await?;
    let owner: Option<String> = sqlx::query_scalar("update connector_connections set status=$3,explanation=$4 where id=$1 and revision=$2 and active=1 and (status<>$3 or explanation<>$4) and exists(select 1 from connector_bot_bindings b where b.connection_id=connector_connections.id and b.bot_id=connector_connections.bot_id and b.revision=$5) returning principal_id")
        .bind(id).bind(revision).bind(status_key(status)).bind(reason).bind(binding).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some(owner) = owner {
        // A listener that went down or came back changes its owner's "connector down" row.
        tx.touch(&owner);
        tx.publish(&owner, CHANGED);
    }
    tx.commit().await
}
#[derive(Debug)]
pub(crate) struct BindingChanged(&'static str);

impl std::fmt::Display for BindingChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for BindingChanged {}

/// Current effect authorization including exact captured binding. No lookup of
/// a replacement destination/bot/credential can happen after this predicate.
pub(crate) async fn capture_current(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    revision: i64,
    binding_revision: i64,
) -> anyhow::Result<ConnectionRecord> {
    let c = get(tx, principal, id)
        .await?
        .ok_or(BindingChanged("Connector is unavailable."))?;
    let b = binding(tx, principal, &c.definition.draft.bot_id).await?;
    if !c.active
        || c.definition.revision != revision
        || c.check_revision != Some(revision)
        || b.revision != binding_revision
        || b.connection_id.as_deref() != Some(id)
    {
        return Err(BindingChanged("Original connector binding is no longer active.").into());
    }
    authority(tx, principal, Some(&c.definition.draft.bot_id)).await?;
    let enabled_admin: bool = sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and role='admin' and enabled=true)",
    )
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    anyhow::ensure!(
        enabled_admin,
        ConnectorRefused(
            "Connector effect authority is no longer available. External senders cannot grant Kanto authority.".into()
        )
    );
    Ok(c)
}
pub(crate) async fn cursor(
    tx: &mut Transaction<'_>,
    id: &str,
    revision: i64,
    value: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "update connector_connections set cursor=$3 where id=$1 and revision=$2 and active=1",
    )
    .bind(id)
    .bind(revision)
    .bind(value)
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(())
}
#[derive(Debug)]
pub(crate) struct InboundQueueFull;

impl std::fmt::Display for InboundQueueFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connector message queue is full.")
    }
}

impl std::error::Error for InboundQueueFull {}

pub(crate) async fn inbound_queue_has_space(
    db: &Database,
    connection: &str,
) -> anyhow::Result<bool> {
    Ok(!inbound_queue_full(db.pool(), connection).await?)
}

async fn inbound_queue_full<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    connection: &str,
) -> anyhow::Result<bool> {
    const MAX_PENDING_INBOUND: i64 = 128;
    Ok(sqlx::query_scalar(
        "select exists(select 1 from connector_inbound
         where connection_id=$1 and state in ('received','admitting','reconciling')
         limit 1 offset $2)",
    )
    .bind(connection)
    .bind(MAX_PENDING_INBOUND - 1)
    .fetch_one(executor)
    .await?)
}

pub(crate) async fn receive(
    tx: &mut Transaction<'_>,
    id: &str,
    connection: &str,
    revision: i64,
    binding: i64,
    event: &str,
    conversation: &str,
    sender: &str,
    payload: &str,
    accepted: bool,
    now: i64,
) -> anyhow::Result<bool> {
    // Accepted deliveries keep their dedupe identities after the text is cleared.
    // Check for a replay before capacity, so a full queue can still ACK duplicates.
    let seen: bool = sqlx::query_scalar(
        "select exists(select 1 from connector_inbound where connection_id=$1 and event_id=$2)",
    )
    .bind(connection)
    .bind(event)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if seen {
        return Ok(false);
    }
    if accepted && inbound_queue_full(&mut **tx.transaction_mut(), connection).await? {
        return Err(InboundQueueFull.into());
    }
    let changed = sqlx::query("insert into connector_inbound(id,connection_id,connection_revision,binding_revision,event_id,conversation_key,sender_id,payload,state,explanation,created_at) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) on conflict(connection_id,event_id) do nothing")
        .bind(id).bind(connection).bind(revision).bind(binding).bind(event).bind(conversation).bind(sender).bind(payload)
        .bind(if accepted { "received" } else { "denied" }).bind(if accepted { "Verified delivery saved before normal admission." } else { "Sender, destination, action or response policy denied this event." }).bind(now)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if !accepted {
        // Keep only a short window of denied identities, all without text.
        const MAX_DENIED_INBOUND: i64 = 256;
        sqlx::query(
            "delete from connector_inbound where connection_id=$1 and state='denied'
             and rowid <= (select rowid from connector_inbound where connection_id=$1
                 and state='denied' order by rowid desc limit 1 offset $2)",
        )
        .bind(connection)
        .bind(MAX_DENIED_INBOUND)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    Ok(changed == 1)
}
#[derive(Clone)]
pub(crate) struct InboundRecord {
    pub id: String,
    pub conversation_key: String,
    pub state: String,
}
pub(crate) async fn pending_inbound(
    db: &Database,
    after: &str,
) -> anyhow::Result<Vec<InboundRecord>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as("select p.id,p.conversation_key,p.state from (select i.id,i.conversation_key,i.state,row_number() over (partition by i.conversation_key order by i.created_at,i.rowid) as position from connector_inbound i where i.state in ('received','admitting','reconciling')) p where p.state in ('admitting','reconciling') or (p.position=1 and not exists(select 1 from connector_inbound o where o.conversation_key=p.conversation_key and o.state in ('admitting','reconciling'))) order by (p.id<=$1),p.id limit 32")
        .bind(after).fetch_all(db.pool()).await?;
    Ok(rows
        .into_iter()
        .map(|(id, conversation_key, state)| InboundRecord {
            id,
            conversation_key,
            state,
        })
        .collect())
}
pub(crate) async fn claim_inbound(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query("update connector_inbound set state='admitting' where id=$1 and state='received' and not exists(select 1 from connector_inbound other where other.id!=$1 and other.conversation_key=(select conversation_key from connector_inbound where id=$1) and other.state in ('admitting','reconciling'))").bind(id).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}
pub(crate) async fn settle_inbound(
    tx: &mut Transaction<'_>,
    id: &str,
    state: &str,
    work: Option<&str>,
    chat: Option<i64>,
    reason: &str,
    now: i64,
) -> anyhow::Result<()> {
    let row: (String, String, i64) = sqlx::query_as(
        "select connection_id,conversation_key,binding_revision from connector_inbound where id=$1",
    )
    .bind(id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if let Some(chat) = chat {
        sqlx::query("insert into connector_conversations(conversation_key,connection_id,binding_revision,chat_id) values($1,$2,$3,$4) on conflict(conversation_key) do nothing")
            .bind(&row.1).bind(&row.0).bind(row.2).bind(chat).execute(&mut **tx.transaction_mut()).await?;
        let existing: i64 = sqlx::query_scalar(
            "select chat_id from connector_conversations where conversation_key=$1",
        )
        .bind(&row.1)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        anyhow::ensure!(
            existing == chat,
            "Admission bridge returned a different conversation for this external thread."
        );
    }
    let changed = sqlx::query("update connector_inbound set state=$2,work_id=$3,explanation=$4,payload=case when $2 in ('admitted','blocked','denied') then '{}' else payload end where id=$1 and state in ('admitting','reconciling','received')")
        .bind(id).bind(state).bind(work).bind(reason).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        audit(tx, &row.0, state, now, reason, work).await?;
    }
    Ok(())
}
#[derive(Clone)]
pub(crate) struct DeliveryRecord {
    pub id: String,
    pub principal_id: String,
    pub connection_id: String,
    pub connection_revision: i64,
    pub binding_revision: i64,
    pub bot_id: String,
    pub payload: Option<String>,
}
#[derive(Debug)]
pub(crate) struct DeliveryQueueFull;
impl std::fmt::Display for DeliveryQueueFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connector delivery queue is full.")
    }
}
impl std::error::Error for DeliveryQueueFull {}

pub(crate) async fn enqueue(
    tx: &mut Transaction<'_>,
    id: &str,
    principal: &str,
    connection: &str,
    revision: i64,
    binding: i64,
    bot: &str,
    payload: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<DeliveryView> {
    let existing: Option<(String,String,String)> = sqlx::query_as("select intent_hash,state,explanation from connector_deliveries where id=$1 and principal_id=$2").bind(id).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((old, state, explanation)) = existing {
        anyhow::ensure!(
            old == hash,
            ConnectorRefused("Operation ID belongs to different outbound intent.".into())
        );
        return Ok(DeliveryView {
            id: id.into(),
            state: serde_json::from_value(serde_json::Value::String(state))?,
            explanation,
        });
    }
    // Only outstanding deliveries consume queue capacity. Terminal identities
    // remain for idempotency; deleting them would permit an old send to replay.
    let pending: i64 = sqlx::query_scalar("select count(*) from connector_deliveries where connection_id=$1 and state in ('pending','claimed')")
        .bind(connection).fetch_one(&mut **tx.transaction_mut()).await?;
    if pending >= 256 {
        return Err(DeliveryQueueFull.into());
    }
    sqlx::query("insert into connector_deliveries(id,principal_id,connection_id,connection_revision,binding_revision,bot_id,payload,intent_hash,state,explanation,created_at,updated_at) values($1,$2,$3,$4,$5,$6,$7,$8,'pending','External send accepted; not yet sent.',$9,$9)")
        .bind(id).bind(principal).bind(connection).bind(revision).bind(binding).bind(bot).bind(payload).bind(hash).bind(now).execute(&mut **tx.transaction_mut()).await?;
    audit(
        tx,
        connection,
        "send_pending",
        now,
        "Explicit external send accepted; not yet sent.",
        None,
    )
    .await?;
    Ok(DeliveryView {
        id: id.into(),
        state: DeliveryState::Pending,
        explanation: "External send accepted; not yet sent.".into(),
    })
}
pub(crate) async fn delivery(
    db: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<DeliveryView>> {
    let row: Option<(String,String)> = sqlx::query_as("select d.state,d.explanation from connector_deliveries d join users u on u.id=d.principal_id where d.id=$1 and d.principal_id=$2 and u.enabled=true")
        .bind(id).bind(principal).fetch_optional(db.pool()).await?;
    row.map(|r| {
        Ok(DeliveryView {
            id: id.into(),
            state: serde_json::from_value(serde_json::Value::String(r.0))?,
            explanation: r.1,
        })
    })
    .transpose()
}
fn delivery_row(row: &sqlx::sqlite::SqliteRow) -> anyhow::Result<DeliveryRecord> {
    Ok(DeliveryRecord {
        id: row.try_get("id")?,
        principal_id: row.try_get("principal_id")?,
        connection_id: row.try_get("connection_id")?,
        connection_revision: row.try_get("connection_revision")?,
        binding_revision: row.try_get("binding_revision")?,
        bot_id: row.try_get("bot_id")?,
        // SQLite permits non-text storage in this column. Keep the ledger key
        // so the caller can block a pending row or skip an invalid receipt.
        payload: row.try_get("payload").ok(),
    })
}

/// Oldest due delivery for an idle connection.
pub(crate) async fn next_pending_delivery(
    db: &Database,
    busy: &[String],
) -> anyhow::Result<Option<DeliveryRecord>> {
    loop {
        let mut query = sqlx::QueryBuilder::new(
            "select d.id,d.principal_id,d.connection_id,d.connection_revision,d.binding_revision,d.bot_id,d.payload from connector_deliveries d where d.state='pending' and d.updated_at<=unixepoch()",
        );
        if !busy.is_empty() {
            query.push(" and d.connection_id not in (");
            let mut ids = query.separated(",");
            for connection in busy {
                ids.push_bind(connection.as_str());
            }
            ids.push_unseparated(")");
        }
        let Some(row) = query
            .push(" and not exists(select 1 from connector_deliveries earlier where earlier.connection_id=d.connection_id and earlier.state='pending' and earlier.updated_at<=unixepoch() and (earlier.created_at,earlier.id)<(d.created_at,d.id)) order by d.created_at,d.id limit 1")
            .build()
            .fetch_optional(db.pool())
            .await?
        else {
            return Ok(None);
        };
        if let Ok(record) = delivery_row(&row) {
            return Ok(Some(record));
        }

        // Settle by receipt ID without decoding the unreadable intent fields.
        let id: String = row.try_get("id")?;
        let mut tx = db.write_transaction().await?;
        settle_delivery(
            &mut tx,
            &id,
            DeliveryState::Blocked,
            None,
            "Saved message data is invalid; no message sent.",
            crate::storage::unix_timestamp()? as i64,
        )
        .await?;
        tx.commit().await?;
    }
}

const ECHO_WINDOW_SECONDS: i64 = 600;

pub(crate) async fn uncertain_deliveries(
    db: &Database,
    connection: &str,
    revision: i64,
    binding: i64,
) -> anyhow::Result<Vec<DeliveryRecord>> {
    // Bound both reads using the binding index. Claims can be confirmed even
    // before dispatch returns; unknown receipts only match recent echoes.
    let rows = sqlx::query(
        "with claimed as (
            select id,principal_id,connection_id,connection_revision,binding_revision,bot_id,payload,state,updated_at
            from connector_deliveries
            where connection_id=$1 and connection_revision=$2 and binding_revision=$3 and state='claimed' and payload!='{}'
            order by updated_at desc,id limit 256
        ), recent as (
            select id,principal_id,connection_id,connection_revision,binding_revision,bot_id,payload,state,updated_at
            from connector_deliveries
            where connection_id=$1 and connection_revision=$2 and binding_revision=$3 and state='unknown' and payload!='{}' and updated_at>=unixepoch()-$4
            order by updated_at desc,id limit 256
        )
        select * from claimed union all select * from recent order by state,updated_at desc,id limit 256",
    )
    .bind(connection)
    .bind(revision)
    .bind(binding)
    .bind(ECHO_WINDOW_SECONDS)
    .fetch_all(db.pool())
    .await?;
    Ok(rows
        .iter()
        .filter_map(|row| match delivery_row(row) {
            Ok(record) => Some(record),
            Err(_) => {
                tracing::warn!(connection_id = %connection, "Skipping invalid delivery receipt");
                None
            }
        })
        .collect())
}

pub(crate) async fn clear_unreconcilable_delivery_payloads(db: &Database) -> anyhow::Result<()> {
    // Preserve the receipt and intent hash: clearing a body never permits replay.
    sqlx::query(
        "update connector_deliveries set payload='{}' where id in (
            select d.id from connector_deliveries d
            where d.state='unknown' and d.payload!='{}' and (
                d.updated_at<unixepoch()-$1 or not exists(
                    select 1 from connector_connections c
                    join connector_bot_bindings b on b.connection_id=c.id and b.bot_id=c.bot_id and b.principal_id=c.principal_id
                    where c.id=d.connection_id and c.revision=d.connection_revision and c.active=1
                        and c.service in ('slack','discord') and b.revision=d.binding_revision
                )
            ) order by d.updated_at,d.id limit 256
        )",
    )
    .bind(ECHO_WINDOW_SECONDS)
    .execute(db.pool())
    .await?;
    Ok(())
}

pub(crate) async fn discard_invalid_unknown(
    tx: &mut Transaction<'_>,
    row: &DeliveryRecord,
    now: i64,
) -> anyhow::Result<()> {
    // Unknown payloads can only be cleared, not replaced.
    let updated = sqlx::query("update connector_deliveries set payload='{}',explanation='The send outcome is unknown and the saved message data is invalid.' where id=$1 and state='unknown' and payload!='{}'")
        .bind(&row.id).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if updated != 0 {
        audit(
            tx,
            &row.connection_id,
            "send_data_invalid",
            now,
            "Saved message data is invalid; the unknown send will not be retried.",
            None,
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn confirm_observed_delivery(
    tx: &mut Transaction<'_>,
    id: &str,
    external: &str,
    now: i64,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update connector_deliveries set state='sent',external_id=$2,payload='{}',explanation='Authenticated platform echo reconciled the original claimed send.',updated_at=$3 where id=$1 and state in ('claimed','unknown')")
        .bind(id).bind(external).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        let connection: String =
            sqlx::query_scalar("select connection_id from connector_deliveries where id=$1")
                .bind(id)
                .fetch_one(&mut **tx.transaction_mut())
                .await?;
        audit(
            tx,
            &connection,
            "sent_reconciled",
            now,
            "Authenticated platform echo reconciled the original send; no replay.",
            None,
        )
        .await?;
    }
    Ok(())
}
pub(crate) async fn claim_delivery(
    tx: &mut Transaction<'_>,
    id: &str,
    now: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("update connector_deliveries set state='claimed',updated_at=$2,explanation='Send claimed; interrupted or lost acknowledgement requires reconciliation.' where id=$1 and state='pending'")
        .bind(id).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}
/// HTTP 429 confirms no acceptance. Keep the original payload and operation.
/// Delay all queued rows for this connection after a failed metadata check.
/// updated_at already holds the earliest retry time for pending deliveries.
pub(crate) async fn defer_delivery_checks(
    tx: &mut Transaction<'_>,
    connection: &str,
    delay: u64,
    reason: &str,
    now: i64,
) -> anyhow::Result<()> {
    let retry_at = now.saturating_add(i64::try_from(delay.clamp(1, 86400))?);
    sqlx::query("update connector_deliveries set updated_at=max(updated_at,$2),explanation=$3 where connection_id=$1 and state='pending'")
        .bind(connection).bind(retry_at).bind(reason).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn retry_rate_limited_delivery(
    tx: &mut Transaction<'_>,
    id: &str,
    delay: u64,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("update connector_deliveries set state='pending',updated_at=$2,explanation='Platform rate limited the message; queued for retry with current authorization.' where id=$1 and state='claimed'")
        .bind(id).bind(now + delay as i64).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn settle_delivery(
    tx: &mut Transaction<'_>,
    id: &str,
    state: DeliveryState,
    external_id: Option<&str>,
    reason: &'static str,
    now: i64,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update connector_deliveries set state=$2,external_id=$3,explanation=$4,updated_at=$5,payload=case when $2 in ('sent','rejected','blocked') or ($2='unknown' and exists(select 1 from connector_connections c where c.id=connector_deliveries.connection_id and c.service='telegram')) then '{}' else payload end where id=$1 and state in ('pending','claimed')")
        .bind(id).bind(delivery_key(state)).bind(external_id).bind(reason).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        let connection: String =
            sqlx::query_scalar("select connection_id from connector_deliveries where id=$1")
                .bind(id)
                .fetch_one(&mut **tx.transaction_mut())
                .await?;
        audit(tx, &connection, delivery_key(state), now, reason, None).await?;
    }
    Ok(())
}
pub(crate) async fn recover_delivery_claims(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    sqlx::query("update connector_deliveries set state='unknown',explanation='Delivery stopped before confirmation. The message might have been sent and will not be retried.',payload=case when exists(select 1 from connector_connections c where c.id=connector_deliveries.connection_id and c.service='telegram') then '{}' else payload end where state='claimed'")
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn recover(db: &Database) -> anyhow::Result<()> {
    let mut tx = db.write_transaction().await?;
    recover_delivery_claims(&mut tx).await?;
    sqlx::query("update connector_inbound set state='reconciling' where state='admitting'")
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("update connector_connections set status='starting',explanation='Runtime restarted; awaiting a verified transport connection.' where active=1").execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod capacity_tests {
    use super::*;

    #[tokio::test]
    async fn retired_definitions_do_not_exhaust_configuration() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        transport::seed_runtime_test_records(&db).await;
        let draft = ConnectorDraft {
            service: ConnectorService::Telegram,
            label: "Fixture".into(),
            bot_id: "bot_a".into(),
            access: ConnectorAccess {
                destinations: vec![],
                sender_ids: vec![],
                actions: vec![],
                response_mode: ResponseMode::MentionOrDirect,
            },
        };
        let refs = CredentialRefs {
            bot: "fixture".into(),
            app: None,
        };
        let mut tx = db.write_transaction().await.unwrap();
        for index in 0..128 {
            let id = format!("retired-{index}");
            save(&mut tx, "owner", &id, None, &draft, &refs, 0)
                .await
                .unwrap();
            lifecycle(
                &mut tx,
                "owner",
                &ConnectorLifecycle {
                    id,
                    expected_revision: 1,
                    action: LifecycleAction::Remove,
                },
                0,
            )
            .await
            .unwrap();
        }
        save(&mut tx, "owner", "current", None, &draft, &refs, 0)
            .await
            .unwrap();
        assert_eq!(list(&mut tx, "owner").await.unwrap().len(), 1);
        tx.commit().await.unwrap();
    }
}

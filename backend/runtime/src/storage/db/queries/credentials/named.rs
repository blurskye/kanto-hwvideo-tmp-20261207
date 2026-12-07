//! Named-secret metadata, values and audit queries.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    events::{AppEvent, ChangeDomain},
    network_settings::NetworkConfiguration,
    secrets::*,
};

pub(crate) mod http_identity;
pub(crate) mod spaces;

#[derive(Debug)]
pub enum Denied {
    Authority,
    Conflict,
}
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Authority => "Secrets aren't available right now.",
            Self::Conflict => "Secret revision changed.",
        })
    }
}
impl std::error::Error for Denied {}

// Backend-only custody reference; deliberately no Debug/Serialize.
pub struct Record {
    pub view: SecretView,
    pub value_key: Option<String>,
    pub revoked: bool,
    pub deleted: bool,
}
type Row = (String, i64, String, Option<String>, bool, bool, i64, bool);
fn decode(row: Row, now: i64) -> anyhow::Result<Record> {
    let definition: SecretDefinition = serde_json::from_str(&row.2)?;
    let state = if row.4 || row.5 {
        SecretState::Revoked
    } else if definition.expires_at.is_some_and(|expiry| expiry <= now) {
        SecretState::Expired
    } else if row.7 {
        SecretState::Configured
    } else {
        SecretState::Unavailable
    };
    Ok(Record {
        view: SecretView {
            reference: SecretRef {
                id: row.0,
                revision: row.1,
            },
            definition,
            state,
            updated_at: row.6,
        },
        value_key: row.3,
        revoked: row.4,
        deleted: row.5,
    })
}

/// Revalidate current enabled role and project ownership in the write boundary.
pub async fn authorize(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    admin: bool,
) -> anyhow::Result<()> {
    let role: Option<String> =
        sqlx::query_scalar("select role from users where id=$1 and enabled=true")
            .bind(principal)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if role.is_none() || (admin && role.as_deref() != Some("admin")) {
        return Err(Denied::Authority.into());
    }
    if let Some(project) = project {
        let exists: bool = sqlx::query_scalar(
            "select exists(select 1 from workspaces where id=$1 and principal_id=$2)",
        )
        .bind(project)
        .bind(principal)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        if !exists {
            return Err(Denied::Authority.into());
        }
    }
    Ok(())
}
pub async fn record(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    now: i64,
) -> anyhow::Result<Option<Record>> {
    let row: Option<Row> = sqlx::query_as("select s.id,s.revision,s.definition,s.value_key,s.revoked,s.deleted,s.updated_at,v.key is not null from named_secrets s left join credential_values v on v.key=s.value_key where s.principal_id=$1 and s.id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|r| decode(r, now)).transpose()
}
pub async fn list(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    bot: Option<&str>,
    space: Option<&str>,
    after: &str,
    now: i64,
) -> anyhow::Result<(Vec<Record>, Option<String>)> {
    let rows: Vec<Row> = sqlx::query_as(
        "select s.id,s.revision,s.definition,s.value_key,s.revoked,s.deleted,s.updated_at,v.key is not null
         from named_secrets s left join credential_values v on v.key=s.value_key
         where s.principal_id=$1 and not s.deleted and s.id>$5 and (
             ($4 is not null and json_extract(s.definition,'$.owner.kind')='space'
                             and json_extract(s.definition,'$.owner.id')=$4)
             or ($3 is not null and json_extract(s.definition,'$.owner.kind')='bot'
                                and json_extract(s.definition,'$.owner.id')=$3)
             or ($2 is not null and (s.project_id=$2 or exists(
                     select 1 from named_secret_project_grants g where g.workspace_id=$2 and g.secret_id=s.id)))
             or ($2 is null and $3 is null and $4 is null and json_extract(s.definition,'$.owner.kind')='you')
         ) order by s.id limit 101",
    ).bind(principal).bind(project).bind(bot).bind(space).bind(after)
      .fetch_all(&mut **tx.transaction_mut()).await?;
    let more = rows.len() > 100;
    let items = rows
        .into_iter()
        .take(100)
        .map(|r| decode(r, now))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let next_after = if more {
        items.last().map(|r| r.view.reference.id.clone())
    } else {
        None
    };
    Ok((items, next_after))
}

/// Every saved secret of the principal, in any project, for the attention feed.
/// Metadata only; the value key never leaves this owner.
pub async fn list_all(
    tx: &mut Transaction<'_>,
    principal: &str,
    now: i64,
) -> anyhow::Result<Vec<Record>> {
    let rows: Vec<Row> = sqlx::query_as("select s.id,s.revision,s.definition,s.value_key,s.revoked,s.deleted,s.updated_at,v.key is not null from named_secrets s left join credential_values v on v.key=s.value_key where s.principal_id=$1 and s.deleted=false order by s.id limit 500")
        .bind(principal).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter().map(|r| decode(r, now)).collect()
}

/// Scope and name filtering happens in SQLite; discovery fetches no plaintext.
pub async fn shell_records(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    bot: Option<&str>,
    spaces: &[&str],
    names: Option<&[String]>,
    require_project_grant: bool,
    now: i64,
) -> anyhow::Result<Vec<Record>> {
    let names = names.map(serde_json::to_string).transpose()?;
    let spaces = serde_json::to_string(spaces)?;
    let rows: Vec<Row> = sqlx::query_as(
        "select s.id,s.revision,s.definition,s.value_key,s.revoked,s.deleted,s.updated_at,v.key is not null
         from named_secrets s left join credential_values v on v.key=s.value_key
         where s.principal_id=$1 and not s.deleted and not s.revoked
           and case json_extract(s.definition,'$.owner.kind')
             when 'bot' then json_extract(s.definition,'$.owner.id')=$3
             when 'project' then s.project_id=$2
             when 'space' then json_extract(s.definition,'$.owner.id') in (select value from json_each($5))
             when 'you' then ($4 is null or json_extract(s.definition,'$.name') in (select value from json_each($4)))
                and (not $6 or exists(
                   select 1 from project_directories d
                   join workspaces w on w.id=d.directory_id and w.principal_id=d.principal_id and not w.forgotten
                   join projects p on p.id=d.project_id and not p.forgotten
                   join project_owners o on o.project_id=p.id and o.principal_id=d.principal_id
                   where d.directory_id=$2 and d.principal_id=$1 and (
                     exists(select 1 from json_each(case when json_valid(p.secrets) then p.secrets end)
                            where value=json_extract(s.definition,'$.name'))
                     or exists(select 1 from named_secret_project_grants g where g.workspace_id=w.id and g.secret_id=s.id)
                   )))
             else false end order by s.id",
    ).bind(principal).bind(project).bind(bot).bind(names).bind(spaces).bind(require_project_grant)
      .fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter().map(|row| decode(row, now)).collect()
}

/// Every current project the bot reaches, plus its own secrets and explicit
/// machine grants. The database supplies project provenance and ownership.
pub(crate) async fn bot_usable_records(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
    projects: &[&str],
    any_project: bool,
    ids: &[&str],
    now: i64,
) -> anyhow::Result<Vec<Record>> {
    let rows: Vec<Row> = sqlx::query_as(
        "with reachable as (
             select w.id as directory_id,p.id as project_id
             from workspaces w
             left join project_directories d on d.directory_id=w.id and d.principal_id=$1
             left join projects p on p.id=d.project_id and not p.forgotten
               and exists(select 1 from project_owners o where o.project_id=p.id and o.principal_id=$1)
             where w.principal_id=$1 and not w.forgotten
               and not exists(select 1 from scratch_folders sf where sf.workspace_id=w.id)
               and ($4 or p.made_by=$2 or w.id in (select value from json_each($3)))
         )
         select s.id,s.revision,s.definition,s.value_key,s.revoked,s.deleted,s.updated_at,v.key is not null
         from named_secrets s left join credential_values v on v.key=s.value_key
         where s.principal_id=$1 and not s.deleted and not s.revoked
           and case json_extract(s.definition,'$.owner.kind')
             when 'bot' then json_extract(s.definition,'$.owner.id')=$2
             when 'project' then s.project_id in (select directory_id from reachable)
             when 'space' then exists(
                 select 1 from project_secret_spaces g join reachable r on r.project_id=g.project_id
                 join secret_spaces ns on ns.id=g.space_id and ns.principal_id=$1
                 where g.space_id=json_extract(s.definition,'$.owner.id'))
             when 'you' then s.id in (select value from json_each($5)) or exists(
                 select 1 from named_secret_project_grants g join reachable r on r.directory_id=g.workspace_id
                 where g.secret_id=s.id)
             else false end
         order by s.id",
    )
    .bind(principal)
    .bind(bot)
    .bind(serde_json::to_string(projects)?)
    .bind(any_project)
    .bind(serde_json::to_string(ids)?)
    .fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter().map(|row| decode(row, now)).collect()
}

pub async fn value(tx: &mut Transaction<'_>, key: &str) -> anyhow::Result<Option<String>> {
    let stored: Option<String> =
        sqlx::query_scalar("select value from credential_values where key=$1")
            .bind(key)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    stored
        .map(|value| tx.database().vault()?.unseal("value", key, &value))
        .transpose()
}

/// Reserve a distinct display name for an imported personal secret.
pub(crate) async fn personal_name_exists(
    tx: &mut Transaction<'_>,
    principal: &str,
    name: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from named_secrets where principal_id=$1
         and project_id is null and deleted=false and json_extract(definition,'$.owner.kind')='you' and json_extract(definition,'$.name')=$2)",
    )
    .bind(principal)
    .bind(name)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub async fn insert_value(tx: &mut Transaction<'_>, key: &str, value: &str) -> anyhow::Result<()> {
    let value = tx.database().vault()?.seal("value", key, value)?;
    sqlx::query("insert into credential_values(key,value) values($1,$2)")
        .bind(key)
        .bind(value)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn sweep_unused_values(tx: &mut Transaction<'_>) -> anyhow::Result<u64> {
    // Binary range for the named namespace only. Live references stay intact.
    Ok(sqlx::query("delete from credential_values where key>='named.' and key<'named/' and not exists(select 1 from named_secrets where value_key=credential_values.key)")
        .execute(&mut **tx.transaction_mut()).await?.rows_affected())
}

pub async fn remove_unused_value(tx: &mut Transaction<'_>, key: &str) -> anyhow::Result<()> {
    sqlx::query("delete from credential_values where key=$1 and not exists(select 1 from named_secrets where value_key=$1)")
        .bind(key).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn has_project_grants(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from named_secret_project_grants where secret_id=$1)",
    )
    .bind(id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// True when this request changed the project roster.
pub(crate) async fn set_project_grant(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &kanto_contracts::secrets::SetProjectSecretGrant,
) -> anyhow::Result<bool> {
    let conn = tx.transaction_mut();
    let sql = if request.granted {
        "insert into named_secret_project_grants(workspace_id,secret_id) values($1,$2) on conflict do nothing"
    } else {
        "delete from named_secret_project_grants where workspace_id=$1 and secret_id=$2"
    };
    let changed = sqlx::query(sql)
        .bind(&request.project.directory_id)
        .bind(&request.reference.id)
        .execute(&mut **conn)
        .await?
        .rows_affected()
        != 0;
    if changed {
        tx.touch(principal);
    }
    Ok(changed)
}

pub async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    expected: Option<i64>,
    definition: &SecretDefinition,
    key: &str,
    action: SecretAuditAction,
    now: i64,
) -> anyhow::Result<SecretView> {
    let revision = expected
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(Denied::Conflict)?;
    let definition_json = serde_json::to_string(definition)?;
    let changed = match expected {
        None => sqlx::query("insert into named_secrets(id,principal_id,project_id,revision,definition,value_key,updated_at) values($1,$2,$3,1,$4,$5,$6) on conflict(id) do nothing")
            .bind(id).bind(principal).bind(definition.owner.project_id()).bind(&definition_json).bind(key).bind(now)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected(),
        Some(expected) => sqlx::query("update named_secrets set project_id=$1,revision=revision+1,definition=$2,value_key=$3,revoked=false,updated_at=$4 where principal_id=$5 and id=$6 and revision=$7 and deleted=false")
            .bind(definition.owner.project_id()).bind(&definition_json).bind(key).bind(now).bind(principal).bind(id).bind(expected)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected(),
    };
    if changed != 1 {
        return Err(Denied::Conflict.into());
    }
    let reference = SecretRef {
        id: id.into(),
        revision,
    };
    audit(tx, principal, &reference, action, None, now).await?;
    tx.touch(principal);
    Ok(record(tx, principal, id, now)
        .await?
        .ok_or(Denied::Conflict)?
        .view)
}
pub async fn retire(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &SecretRef,
    deleted: bool,
    now: i64,
) -> anyhow::Result<SecretView> {
    // At the last revision, retirement still removes the value and cannot revive it.
    let revision = reference.revision.saturating_add(1);
    let changed = sqlx::query("update named_secrets set revision=$6,value_key=null,revoked=true,deleted=$1,updated_at=$2 where principal_id=$3 and id=$4 and revision=$5 and deleted=false and ($1 or not revoked or revision<$6)")
        .bind(deleted).bind(now).bind(principal).bind(&reference.id).bind(reference.revision).bind(revision)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed != 1 {
        return Err(Denied::Conflict.into());
    }
    sqlx::query("delete from named_secret_project_grants where secret_id=$1")
        .bind(&reference.id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    let view = record(tx, principal, &reference.id, now)
        .await?
        .ok_or(Denied::Conflict)?
        .view;
    tx.touch(principal);
    audit(
        tx,
        principal,
        &view.reference,
        if deleted {
            SecretAuditAction::Deleted
        } else {
            SecretAuditAction::Revoked
        },
        None,
        now,
    )
    .await?;
    Ok(view)
}
pub async fn audit(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &SecretRef,
    action: SecretAuditAction,
    consumer: Option<&SecretConsumer>,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("insert into named_secret_audit(secret_id,principal_id,revision,action,consumer,at) values($1,$2,$3,$4,$5,$6)")
        .bind(&reference.id).bind(principal).bind(reference.revision).bind(serde_json::to_string(&action)?)
        .bind(consumer.map(serde_json::to_string).transpose()?).bind(now)
        .execute(&mut **tx.transaction_mut()).await?;
    // Saves and retirements audit in this same boundary; resolutions audit too.
    // Announce only the domain, once the entire outcome commits.
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Secrets,
        },
    );
    Ok(())
}
pub async fn audit_page(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    before: i64,
) -> anyhow::Result<SecretAuditPage> {
    let rows: Vec<(i64,i64,String,Option<String>,i64)> = sqlx::query_as("select sequence,revision,action,consumer,at from named_secret_audit where principal_id=$1 and secret_id=$2 and sequence<$3 order by sequence desc limit 101")
        .bind(principal).bind(id).bind(before).fetch_all(&mut **tx.transaction_mut()).await?;
    let more = rows.len() > 100;
    let entries = rows
        .into_iter()
        .take(100)
        .map(|r| {
            Ok(SecretAuditView {
                sequence: r.0,
                reference: SecretRef {
                    id: id.into(),
                    revision: r.1,
                },
                action: serde_json::from_str(&r.2)?,
                consumer: r.3.as_deref().map(serde_json::from_str).transpose()?,
                at: r.4,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let next_before = if more {
        entries.last().map(|r| r.sequence)
    } else {
        None
    };
    Ok(SecretAuditPage {
        entries,
        next_before,
    })
}

pub(crate) async fn network_revision(tx: &mut Transaction<'_>) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("select revision from network_settings where id=1")
            .fetch_optional(&mut **tx.transaction_mut())
            .await?
            .unwrap_or(0),
    )
}
pub async fn load_network(tx: &mut Transaction<'_>) -> anyhow::Result<(i64, NetworkConfiguration)> {
    let row: Option<(i64, String)> =
        sqlx::query_as("select revision,configuration from network_settings where id=1")
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    match row {
        Some((rev, json)) => Ok((rev, serde_json::from_str(&json)?)),
        None => Ok((0, NetworkConfiguration::default())),
    }
}
pub async fn save_network(
    tx: &mut Transaction<'_>,
    principal: &str,
    expected: i64,
    configuration: &NetworkConfiguration,
    now: i64,
) -> anyhow::Result<i64> {
    let revision = expected.checked_add(1).ok_or(Denied::Conflict)?;
    let json = serde_json::to_string(configuration)?;
    let changed = sqlx::query("insert into network_settings(id,revision,configuration,updated_at) values(1,1,$1,$2) on conflict(id) do update set revision=network_settings.revision+1,configuration=excluded.configuration,updated_at=excluded.updated_at where network_settings.revision=$3")
        .bind(json).bind(now).bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed != 1 {
        return Err(Denied::Conflict.into());
    }
    let actual: i64 = sqlx::query_scalar("select revision from network_settings where id=1")
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    if actual != revision {
        return Err(Denied::Conflict.into());
    }
    sqlx::query("insert into network_settings_audit(principal_id,revision,at) values($1,$2,$3)")
        .bind(principal)
        .bind(revision)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn network_wrong_initial_revision_rolls_back_no_partial_audit() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::identity::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::queries::projects::migrate_workspaces(&db)
            .await
            .unwrap();
        crate::storage::db::migrations::named_secrets::migrate(&db)
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(
            save_network(&mut tx, "owner", 5, &NetworkConfiguration::default(), 1)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(load_network(&mut tx).await.unwrap().0, 0);
    }
}

pub(crate) async fn count_owned_by_bot(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
) -> anyhow::Result<u64> {
    let count: i64 = sqlx::query_scalar(
        "select count(*) from named_secrets where principal_id=$1 and deleted=false and json_extract(definition,'$.owner.kind')='bot' and json_extract(definition,'$.owner.id')=$2",
    ).bind(principal).bind(bot).fetch_one(&mut **tx.transaction_mut()).await?;
    Ok(count.try_into()?)
}

pub(crate) async fn delete_owned_by_bot(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
    now: i64,
) -> anyhow::Result<()> {
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "select id,revision,value_key from named_secrets where principal_id=$1 and deleted=false and json_extract(definition,'$.owner.kind')='bot' and json_extract(definition,'$.owner.id')=$2 order by id",
    ).bind(principal).bind(bot).fetch_all(&mut **tx.transaction_mut()).await?;
    for (id, revision, key) in rows {
        retire(tx, principal, &SecretRef { id, revision }, true, now).await?;
        if let Some(key) = key {
            remove_unused_value(tx, &key).await?;
        }
    }
    Ok(())
}

/// Bot-owned grants for this server only; metadata, never credential bytes.
pub(crate) async fn bot_mcp_records(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
    server: &str,
    now: i64,
) -> anyhow::Result<Vec<Record>> {
    let rows: Vec<Row> = sqlx::query_as(
        "select s.id,s.revision,s.definition,s.value_key,s.revoked,s.deleted,s.updated_at,v.key is not null
         from named_secrets s left join credential_values v on v.key=s.value_key
         where s.principal_id=$1 and s.deleted=false and json_extract(s.definition,'$.owner.kind')='bot' and json_extract(s.definition,'$.owner.id')=$2
           and exists (select 1 from json_each(s.definition,'$.consumers') c
             where json_extract(c.value,'$.kind')='mcp_environment'
               and json_extract(c.value,'$.id')=$3)
         order by s.id limit 33",
    ).bind(principal).bind(bot).bind(server).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter().map(|row| decode(row, now)).collect()
}

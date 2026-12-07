//! Concrete scoped pool/CAS and shared route custody queries. No provider I/O.
use crate::providers::pools::{CapacityFacts, ConcreteRoute, FailureDomain};
use crate::storage::db::{Database, Transaction};
use kanto_contracts::providers::pools::*;

pub async fn principal_allowed(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')",
    )
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub async fn run_allowed(
    tx: &mut Transaction<'_>,
    principal: &str,
    run: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from agent_runs where id=$1 and lifecycle_status in ('queued','running') and cancel_requested_at is null and json_extract(request_json,'$.execution_principal')=$2)")
        .bind(run).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?)
}

#[derive(sqlx::FromRow)]
struct PoolRow {
    id: String,
    revision: i64,
    retired: bool,
    default_provider: Option<String>,
    payload: String,
}
fn decode(row: PoolRow) -> anyhow::Result<PoolView> {
    anyhow::ensure!(
        row.payload.len() <= 1024 * 1024,
        "Pool configuration exceeds bound."
    );
    Ok(PoolView {
        id: row.id,
        revision: row.revision,
        retired: row.retired,
        default_provider: row.default_provider,
        configuration: serde_json::from_str(&row.payload)?,
    })
}
pub async fn load(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<PoolView>> {
    sqlx::query_as::<_, PoolRow>("select id,revision,retired,default_provider,payload from provider_pools where id=$1 and principal_id=$2")
        .bind(id).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?.map(decode).transpose()
}
#[derive(sqlx::FromRow)]
struct ListedPool {
    #[sqlx(flatten)]
    pool: PoolRow,
    more: bool,
}

pub async fn list(
    database: &Database,
    principal: &str,
    after: Option<&str>,
    limit: u16,
) -> anyhow::Result<PoolPage> {
    // Rank only IDs and byte lengths. Fetch the payloads after the prefix has
    // been cut, so even SQLx's read-ahead cannot buffer the omitted payloads.
    let rows = sqlx::query_as::<_, ListedPool>(
        "with candidates as (
            select id,octet_length(payload) as bytes from provider_pools
            where principal_id=$1 and ($2 is null or id>$2)
              and exists(select 1 from users where id=$1 and enabled=true and role='admin')
            order by id limit $3+1
         ), ranked as (
            select id,row_number() over (order by id) as position,
                sum(bytes) over (order by id) as total_bytes,count(*) over () as candidate_count
            from candidates
         )
         select p.id,p.revision,p.retired,p.default_provider,p.payload,
                ranked.position<ranked.candidate_count as more
         from ranked join provider_pools p on p.id=ranked.id
         where ranked.position<=$3 and ranked.total_bytes<=$4 order by ranked.id",
    )
    .bind(principal)
    .bind(after)
    .bind(i64::from(limit))
    .bind(2_i64 * 1024 * 1024)
    .fetch_all(database.pool())
    .await?;
    let more = rows.last().is_some_and(|row| row.more);
    let pools = rows
        .into_iter()
        .map(|row| decode(row.pool))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let next_after = if more {
        pools.last().map(|p| p.id.clone())
    } else {
        None
    };
    let page = PoolPage { pools, next_after };
    anyhow::ensure!(
        serde_json::to_vec(&page)?.len() <= 3 * 1024 * 1024,
        "Pool response exceeds bound; narrow page size."
    );
    Ok(page)
}

pub async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    view: &PoolView,
    expected: i64,
    now: i64,
    action: &str,
) -> anyhow::Result<bool> {
    let payload = serde_json::to_string(&view.configuration)?;
    anyhow::ensure!(
        payload.len() <= 1024 * 1024,
        "Pool configuration exceeds bound."
    );
    // Slug conflicts produce a typed domain conflict rather than a secret-bearing driver error.
    let collision: bool = sqlx::query_scalar(
        "select exists(select 1 from provider_pools where principal_id=$1 and slug=$2 and id<>$3)",
    )
    .bind(principal)
    .bind(&view.configuration.slug)
    .bind(&view.id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if collision {
        return Ok(false);
    }
    let sql = if expected == 0 {
        "insert into provider_pools(id,principal_id,slug,default_provider,revision,retired,payload,updated_at) select $1,$2,$3,$4,$5,$6,$7,$8 where $9=0 and $10 is not null on conflict(id) do nothing"
    } else {
        "update provider_pools set slug=$3,default_provider=$4,revision=$5,retired=$6,payload=$7,updated_at=$8 where id=$1 and principal_id=$2 and revision=$9 and (retired=false or $10='account_removed')"
    };
    let changed = sqlx::query(sql)
        .bind(&view.id)
        .bind(principal)
        .bind(&view.configuration.slug)
        .bind(&view.default_provider)
        .bind(view.revision)
        .bind(view.retired)
        .bind(payload)
        .bind(now)
        .bind(expected)
        .bind(action)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed != 1 {
        return Ok(false);
    }
    sqlx::query("insert into provider_pool_audit(pool_id,principal_id,revision,action,at) values($1,$2,$3,$4,$5)")
        .bind(&view.id).bind(principal).bind(view.revision).bind(action).bind(now).execute(&mut **tx.transaction_mut()).await?;
    tx.publish(
        principal,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Pools,
        },
    );
    Ok(true)
}

/// Count targets, not member rows: a member may serve several aliases.
pub(crate) async fn account_route_count_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
) -> anyhow::Result<u64> {
    let count: i64 = sqlx::query_scalar(
        "select count(*) from provider_pools p, json_each(p.payload,'$.aliases') a,
           json_each(a.value,'$.targets') t
         where p.principal_id=$1 and json_extract(t.value,'$.provider_id')=$2
           and json_extract(t.value,'$.account_id')=$3",
    )
    .bind(principal)
    .bind(provider)
    .bind(account)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok(u64::try_from(count)?)
}

/// Drop the member and its targets, leaving historical route reservations intact.
/// Bump and audit each affected pool so stale edits cannot restore a removed target.
pub(crate) async fn remove_account_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
    now: i64,
) -> anyhow::Result<u64> {
    let ids: Vec<String> = sqlx::query_scalar(
        "select p.id from provider_pools p where p.principal_id=$1 and (
            exists(select 1 from json_each(p.payload,'$.members') m
                   where json_extract(m.value,'$.provider_id')=$2
                     and json_extract(m.value,'$.account_id')=$3)
            or exists(select 1 from json_each(p.payload,'$.aliases') a, json_each(a.value,'$.targets') t
                   where json_extract(t.value,'$.provider_id')=$2
                     and json_extract(t.value,'$.account_id')=$3))",
    ).bind(principal).bind(provider).bind(account)
        .fetch_all(&mut **tx.transaction_mut()).await?;
    let mut count = 0;
    for id in ids {
        let Some(mut pool) = load(tx, principal, &id).await? else {
            continue;
        };
        pool.configuration
            .members
            .retain(|m| m.provider_id != provider || m.account_id != account);
        for alias in &mut pool.configuration.aliases {
            let before = alias.targets.len();
            alias
                .targets
                .retain(|t| t.provider_id != provider || t.account_id != account);
            count += u64::try_from(before - alias.targets.len())?;
        }
        let revision = pool.revision;
        pool.revision = revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Pool revision exhausted."))?;
        anyhow::ensure!(
            save(tx, principal, &pool, revision, now, "account_removed").await?,
            "Pool changed during account removal."
        );
    }
    Ok(count)
}

pub async fn activity(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &PoolActivityRequest,
) -> anyhow::Result<PoolActivityPage> {
    let rows: Vec<(i64, i64, String, i64)> = sqlx::query_as("select a.sequence,a.revision,a.action,a.at from provider_pool_audit a join provider_pools p on p.id=a.pool_id where a.pool_id=$1 and p.principal_id=$2 and a.sequence>$3 order by a.sequence limit $4")
        .bind(&request.pool_id).bind(principal).bind(i64::try_from(request.after_sequence)?).bind(i64::from(request.limit) + 1).fetch_all(&mut **tx.transaction_mut()).await?;
    let mut changes = rows
        .into_iter()
        .map(|(sequence, revision, action, at)| {
            Ok(PoolActivity {
                sequence: u64::try_from(sequence)?,
                revision,
                at,
                change: match action.as_str() {
                    "save" => PoolChange::Save,
                    "account_removed" => PoolChange::AccountRemoved,
                    "retire" => PoolChange::Retire,
                    _ => anyhow::bail!("Invalid pool audit action."),
                },
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let next_after = if changes.len() > usize::from(request.limit) {
        changes.truncate(usize::from(request.limit));
        changes.last().map(|c| c.sequence)
    } else {
        None
    };
    Ok(PoolActivityPage {
        pool_id: request.pool_id.clone(),
        changes,
        next_after,
    })
}

/// Only safe account/capability observations; protected credentials are never selected.
#[derive(sqlx::FromRow)]
pub struct AccountSnapshot {
    pub label: String,
    pub method: String,
    pub account_id: String,
    pub provider_id: String,
    pub enabled: bool,
    pub credential_present: bool,
    pub valid: bool,
    pub revision: i64,
    pub model_revision: i64,
    pub observation: Option<String>,
}
pub(crate) async fn account_exists(
    tx: &mut Transaction<'_>,
    principal: &str,
    account: &str,
    provider: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from provider_accounts a join provider_account_scopes s on s.account_id=a.id where a.id=$1 and a.provider_id=$2 and s.principal_id=$3)")
        .bind(account).bind(provider).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?)
}

/// Exact-account checks must not enumerate unrelated catalogs. Dispatch checks
/// need only scope metadata; acceptance also reads the selected observation.
pub async fn account_snapshot(
    tx: &mut Transaction<'_>,
    principal: &str,
    account: &str,
    include_observation: bool,
) -> anyhow::Result<Option<AccountSnapshot>> {
    Ok(sqlx::query_as::<_, AccountSnapshot>("select a.id as account_id,a.provider_id,a.label,a.method,a.enabled,exists(select 1 from provider_credentials c where c.account_id=a.id and substr(c.protected_blob,1,12) != 'bootstrap://' and substr(c.protected_blob,1,10) != 'keyring://') as credential_present,s.valid,s.revision,s.model_revision,case when $3 then s.observation else null end as observation from provider_accounts a join provider_account_scopes s on s.account_id=a.id where s.principal_id=$1 and a.id=$2")
        .bind(principal).bind(account).bind(include_observation).fetch_optional(&mut **tx.transaction_mut()).await?)
}

#[derive(sqlx::FromRow)]
struct CapacityRow {
    capacity_key: String,
    revision: i64,
    max_concurrent: i64,
    quota_blocked: Option<bool>,
    quota_observed_at: Option<f64>,
    comparison_group: Option<String>,
    remaining_ppm: Option<i64>,
    next_reset_at: Option<i64>,
    recovery_at: Option<i64>,
    quota_account: Option<String>,
    quota_revision: Option<i64>,
    cooldown_until: Option<i64>,
    observed_at: f64,
    valid_until: i64,
}
fn capacity(row: CapacityRow) -> anyhow::Result<CapacityFacts> {
    Ok(CapacityFacts {
        key: row.capacity_key,
        revision: row.revision,
        max_concurrent: u16::try_from(row.max_concurrent)?,
        quota_blocked: row.quota_blocked,
        // Older rows only recorded a single observation time.
        quota_observed_at: row
            .quota_observed_at
            .or_else(|| row.quota_blocked.map(|_| row.observed_at)),
        comparison_group: row.comparison_group,
        remaining_ppm: row.remaining_ppm.map(u32::try_from).transpose()?,
        next_reset_at: row.next_reset_at,
        recovery_at: row.recovery_at,
        quota_account: row.quota_account,
        quota_revision: row.quota_revision,
        cooldown_until: row.cooldown_until,
        observed_at: row.observed_at,
        valid_until: row.valid_until,
    })
}
pub async fn capacity_facts(
    tx: &mut Transaction<'_>,
    key: &str,
) -> anyhow::Result<Option<CapacityFacts>> {
    sqlx::query_as::<_, CapacityRow>("select capacity_key,revision,max_concurrent,quota_blocked,cast(quota_observed_at as real) as quota_observed_at,comparison_group,remaining_ppm,next_reset_at,cooldown_until,cast(observed_at as real) as observed_at,valid_until,recovery_at,quota_account,quota_revision from provider_route_capacity where capacity_key=$1")
        .bind(key).fetch_optional(&mut **tx.transaction_mut()).await?.map(capacity).transpose()
}
/// Last dispatched conversation route for this chat, not its parent's chat
/// or a request that was rejected/not sent.
pub(crate) async fn chat_route(
    database: &Database,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<crate::providers::pools::ExactRoute>> {
    let payload: Option<String> = sqlx::query_scalar("select p.route_json from provider_route_reservations p join agent_runs r on r.id=p.run_id left join provider_usage_attempts u on u.attempt_id=p.id and u.principal_id=p.principal_id where p.principal_id=$1 and r.chat_id=$2 and p.state in ('dispatching','completed','partial','unknown') and (u.operation is null or u.operation='conversation') order by p.created_at desc,p.rowid desc limit 1")
        .bind(principal).bind(chat).fetch_optional(database.pool()).await?;
    payload
        .map(|value| {
            let route: ConcreteRoute = serde_json::from_str(&value)?;
            Ok(route.exact())
        })
        .transpose()
}

/// Last dispatched model/account for this run only, never a previous chat turn.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn run_conversation_route(
    database: &Database,
    principal: &str,
    run: &str,
) -> anyhow::Result<Option<crate::providers::pools::ExactRoute>> {
    let value: Option<String> = sqlx::query_scalar("select p.route_json from provider_route_reservations p join provider_usage_attempts u on u.attempt_id=p.id and u.principal_id=p.principal_id where p.principal_id=$1 and p.run_id=$2 and p.state in ('dispatching','completed','partial','unknown') and u.operation='conversation' order by p.created_at desc,p.rowid desc limit 1")
        .bind(principal).bind(run).fetch_optional(database.pool()).await?;
    value
        .map(|value| Ok(serde_json::from_str::<ConcreteRoute>(&value)?.exact()))
        .transpose()
}

pub async fn subject_binding(
    tx: &mut Transaction<'_>,
    account: &str,
) -> anyhow::Result<Option<(String, i64)>> {
    Ok(sqlx::query_as(
        "select subject_key,revision from provider_route_subject_bindings where account_id=$1",
    )
    .bind(account)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}
/// A verified quota identity is published by the backend adapter/usage owner only.
/// Rebinding under live reservations is denied; otherwise old account-only claims
/// would evade the new shared subject ceiling.
pub async fn bind_subject(
    tx: &mut Transaction<'_>,
    account: &str,
    subject: &str,
) -> anyhow::Result<bool> {
    let existing = subject_binding(tx, account).await?;
    if existing.as_ref().is_some_and(|(key, _)| key == subject) {
        return Ok(true);
    }
    let open: bool = sqlx::query_scalar("select exists(select 1 from provider_route_reservations where account_id=$1 and state in ('reserved','dispatching')) or exists(select 1 from accepted_single_provider_operations where account_id=$1 and state in ('accepted','dispatching'))")
        .bind(account).fetch_one(&mut **tx.transaction_mut()).await?;
    if open {
        return Ok(false);
    }
    sqlx::query("insert into provider_route_subject_bindings(account_id,subject_key,revision) values($1,$2,1) on conflict(account_id) do update set subject_key=excluded.subject_key,revision=revision+1")
        .bind(account).bind(subject).execute(&mut **tx.transaction_mut()).await?;
    Ok(true)
}
pub async fn publish_capacity(
    tx: &mut Transaction<'_>,
    facts: &CapacityFacts,
    expected: i64,
) -> anyhow::Result<bool> {
    let sql = if expected == 0 {
        "insert into provider_route_capacity(capacity_key,revision,max_concurrent,quota_blocked,comparison_group,remaining_ppm,next_reset_at,cooldown_until,observed_at,valid_until,quota_observed_at,recovery_at,quota_account,quota_revision) select $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$13,$14,$15 where $12=0 on conflict(capacity_key) do nothing"
    } else {
        "update provider_route_capacity set revision=$2,max_concurrent=$3,quota_blocked=$4,comparison_group=$5,remaining_ppm=$6,next_reset_at=$7,cooldown_until=$8,observed_at=$9,valid_until=$10,quota_observed_at=$11,recovery_at=$13,quota_account=$14,quota_revision=$15 where capacity_key=$1 and revision=$12 and observed_at<=$9"
    };
    Ok(sqlx::query(sql)
        .bind(&facts.key)
        .bind(facts.revision)
        .bind(i64::from(facts.max_concurrent))
        .bind(facts.quota_blocked)
        .bind(&facts.comparison_group)
        .bind(facts.remaining_ppm.map(i64::from))
        .bind(facts.next_reset_at)
        .bind(facts.cooldown_until)
        .bind(facts.observed_at)
        .bind(facts.valid_until)
        .bind(facts.quota_observed_at)
        .bind(expected)
        .bind(facts.recovery_at)
        .bind(&facts.quota_account)
        .bind(facts.quota_revision)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected()
        == 1)
}

#[derive(Debug, Clone, Default)]
pub struct Pressure {
    pub active: u64,
    pub attempts: u64,
    pub tokens: u64,
}
/// Live slots shared by the routed and direct ledgers. Each matching operation
/// is counted once, regardless of the aliases that reference it.
pub(crate) async fn active_slots(
    tx: &mut Transaction<'_>,
    account: Option<&str>,
    subject: Option<&str>,
) -> anyhow::Result<u64> {
    let count: i64 = sqlx::query_scalar(
        "select
            (select count(*) from provider_route_reservations
             where state in ('reserved','dispatching')
               and (account_id=$1 or subject_key=$2)) +
            (select count(*) from accepted_single_provider_operations
             where state in ('accepted','dispatching')
               and (account_id=$1 or subject_key=$2))",
    )
    .bind(account)
    .bind(subject)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok(u64::try_from(count)?)
}

pub(crate) async fn pool_pressure(
    tx: &mut Transaction<'_>,
    pool: &str,
    count_tokens: bool,
) -> anyhow::Result<Pressure> {
    let row: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "select count(case when state in ('reserved','dispatching') then 1 end), count(*),
            coalesce(sum(tokens & 65535),0),
            coalesce(sum((tokens >> 16) & 65535),0),
            coalesce(sum((tokens >> 32) & 65535),0),
            coalesce(sum(tokens >> 48),0)
         from (select state, case when $2 and state not in ('not_sent','rejected')
                                  then tokens else 0 end as tokens
               from provider_route_reservations where pool_id=$1)",
    )
    .bind(pool)
    .bind(count_tokens)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    // Sum bounded pieces in SQLite, then combine exactly up to u64::MAX.
    let tokens = [row.5, row.4, row.3, row.2]
        .into_iter()
        .try_fold(0_u64, |total, part| {
            Ok::<_, std::num::TryFromIntError>(
                total
                    .saturating_mul(65536)
                    .saturating_add(u64::try_from(part)?),
            )
        })?;
    Ok(Pressure {
        active: u64::try_from(row.0)?,
        attempts: u64::try_from(row.1)?,
        tokens,
    })
}

/// A single account/subject is counted once, regardless of how many pool aliases
/// reference it. `active` is live concurrency: a slot is held only while its owner
/// is still reserving or sending. Unknown and partial outcomes have no owner left
/// to finish them, so they release the slot but keep their attempt and tokens for
/// usage and budget.
#[cfg(test)]
pub async fn pressure(
    tx: &mut Transaction<'_>,
    account: Option<&str>,
    subject: Option<&str>,
    pool: Option<&str>,
) -> anyhow::Result<Pressure> {
    let row: (i64, i64, i64) = sqlx::query_as("select coalesce(sum(case when state in ('reserved','dispatching') then 1 else 0 end),0),count(*),coalesce(sum(case when state in ('not_sent','rejected') then 0 else tokens end),0) from provider_route_reservations where ($1 is not null and account_id=$1) or ($2 is not null and subject_key=$2) or ($3 is not null and pool_id=$3)")
        .bind(account).bind(subject).bind(pool).fetch_one(&mut **tx.transaction_mut()).await?;
    let additional = super::inference::additional_pressure(tx, account, subject).await?;
    Ok(Pressure {
        active: u64::try_from(row.0)?
            .checked_add(additional.active)
            .ok_or_else(|| {
                anyhow::anyhow!("Shared provider capacity exceeds its storage bound.")
            })?,
        attempts: u64::try_from(row.1)?
            .checked_add(additional.attempts)
            .ok_or_else(|| {
                anyhow::anyhow!("Shared provider attempts exceed their storage bound.")
            })?,
        tokens: u64::try_from(row.2)?
            .checked_add(additional.tokens)
            .ok_or_else(|| {
                anyhow::anyhow!("Shared provider token commitment exceeds its storage bound.")
            })?,
    })
}

pub async fn logical_scope_matches(
    tx: &mut Transaction<'_>,
    principal: &str,
    logical: &str,
    run: &str,
    pool: Option<&str>,
    alias: Option<&str>,
    revision: Option<i64>,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select not exists(select 1 from provider_route_reservations where principal_id=$1 and logical_id=$2 and (run_id<>$3 or pool_id is not $4 or alias_id is not $5 or pool_revision is not $6))")
        .bind(principal).bind(logical).bind(run).bind(pool).bind(alias).bind(revision).fetch_one(&mut **tx.transaction_mut()).await?)
}

#[derive(sqlx::FromRow)]
struct ReservationRow {
    id: String,
    ordinal: i64,
    state: String,
    route_json: String,
    safe_retry: bool,
    failure_scope_json: Option<String>,
}
#[derive(Clone)]
pub struct ReservationRecord {
    pub id: String,
    pub ordinal: u8,
    pub state: String,
    pub route: ConcreteRoute,
    pub safe_retry: bool,
    pub failure_domain: Option<FailureDomain>,
}
pub async fn attempts(
    tx: &mut Transaction<'_>,
    principal: &str,
    logical: &str,
) -> anyhow::Result<Vec<ReservationRecord>> {
    let rows = sqlx::query_as::<_, ReservationRow>("select id,ordinal,state,route_json,safe_retry,failure_scope_json from provider_route_reservations where principal_id=$1 and logical_id=$2 order by ordinal limit 4")
        .bind(principal).bind(logical).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter()
        .map(|r| {
            Ok(ReservationRecord {
                id: r.id,
                ordinal: u8::try_from(r.ordinal)?,
                state: r.state,
                route: serde_json::from_str(&r.route_json)?,
                safe_retry: r.safe_retry,
                failure_domain: r
                    .failure_scope_json
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?,
            })
        })
        .collect()
}
pub async fn reserve(
    tx: &mut Transaction<'_>,
    principal: &str,
    run: &str,
    logical: &str,
    record: &ReservationRecord,
    tokens: u64,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("insert into provider_route_reservations(id,principal_id,run_id,logical_id,ordinal,pool_id,alias_id,pool_revision,account_id,subject_key,tokens,state,route_json,created_at) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'reserved',$12,$13)")
        .bind(&record.id).bind(principal).bind(run).bind(logical).bind(i64::from(record.ordinal)).bind(&record.route.pool_id)
        .bind(&record.route.alias_id).bind(record.route.pool_revision).bind(&record.route.account_id).bind(&record.route.subject_key)
        .bind(i64::try_from(tokens)?).bind(serde_json::to_string(&record.route)?).bind(now).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub async fn begin_dispatch(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    run: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("update provider_route_reservations set state='dispatching' where id=$1 and principal_id=$2 and run_id=$3 and state='reserved'")
        .bind(id).bind(principal).bind(run).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}
/// Settlement is once-only. Reconcile unknown/partial only from actual adapter
/// evidence; no timeout-based release or implicit new physical attempt.
/// Called after a usage observation wins its revision CAS in the same writer.
/// This never changes effect state or frees ambiguous custody. Independent
/// operations without native reservations update no commitment rows.
pub async fn reconcile_reported_tokens_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    attempt_id: &str,
    total: u64,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        total <= i64::MAX as u64,
        "Measured usage outside storage range"
    );
    sqlx::query("update provider_route_reservations set tokens=$1 where id=$2 and principal_id=$3 and state in ('dispatching','unknown','partial','completed')")
        .bind(total as i64).bind(attempt_id).bind(principal).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub async fn settle(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    state: &str,
    safe_retry: bool,
    confirmed_unsent: bool,
    failure_domain: Option<&FailureDomain>,
    tokens: Option<u64>,
    now: i64,
) -> anyhow::Result<bool> {
    let old: String = sqlx::query_scalar(
        "select state from provider_route_reservations where id=$1 and principal_id=$2",
    )
    .bind(id)
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let allowed = match state {
        // A stale volatile flag/aborted commit waiter cannot refund a durable
        // generation marker. Only the original still-reserved row proves this
        // local pre-dispatch closure unless the sender explicitly refused the
        // frame after taking the marker but before attempting the send.
        "not_sent" => old == "reserved" || (confirmed_unsent && old == "dispatching"),
        "rejected" => matches!(old.as_str(), "dispatching" | "unknown"),
        "completed" => matches!(old.as_str(), "dispatching" | "unknown" | "partial"),
        "unknown" | "partial" => old == "dispatching",
        _ => false,
    };
    if !allowed {
        return Ok(false);
    }
    Ok(sqlx::query("update provider_route_reservations set state=$3,safe_retry=$4,tokens=coalesce($5,tokens),settled_at=$6,failure_scope_json=$8 where id=$1 and principal_id=$2 and state=$7")
        .bind(id).bind(principal).bind(state).bind(safe_retry).bind(tokens.map(i64::try_from).transpose()?)
        .bind(now).bind(old).bind(failure_domain.map(serde_json::to_string).transpose()?).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}

/// Called only after claiming an abandoned run's physical lock.
pub(crate) async fn end_run_abandoned(
    database: &Database,
    run: &str,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    super::usage_reporting::end_abandoned_in(&mut tx, Some(run), now).await?;
    crate::storage::db::queries::runs::provider_sessions::interrupt_abandoned_in(&mut tx, run)
        .await?;
    sqlx::query("update provider_route_reservations set state=case when state='reserved' then 'not_sent' else 'unknown' end,safe_retry=(state='reserved'),settled_at=$2 where run_id=$1 and state in ('reserved','dispatching')")
        .bind(run).bind(now).execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

pub(crate) async fn has_active_run_reservations(
    database: &Database,
    run: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from provider_route_reservations where run_id=$1 and state in ('reserved','dispatching'))")
        .bind(run).fetch_one(database.pool()).await?)
}

/// Installation startup runs before any owner exists, so reservations still open
/// from the last process are abandoned. One never sent closes as not sent; one
/// that may have been sent becomes unknown, which keeps its usage and no-replay
/// record but releases its slot.
pub(crate) async fn end_abandoned_in(tx: &mut Transaction<'_>, now: i64) -> anyhow::Result<()> {
    super::usage_reporting::end_abandoned_in(tx, None, now).await?;
    sqlx::query("update provider_route_reservations set state=case when state='reserved' then 'not_sent' else 'unknown' end,safe_retry=(state='reserved'),settled_at=$1 where state in ('reserved','dispatching')")
        .bind(now).execute(&mut **tx.transaction_mut()).await?;
    super::inference::end_abandoned_in(tx, now).await
}

/// One proven failure domain has one durable cooldown, shared by all pools.
/// Extending it preserves allowance/concurrency facts, never declares recovery.
pub async fn extend_cooldown(
    tx: &mut Transaction<'_>,
    key: &str,
    until: i64,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("insert into provider_route_capacity(capacity_key,revision,max_concurrent,cooldown_until,observed_at,valid_until) values($1,1,1,$2,$3,$3) on conflict(capacity_key) do update set revision=revision+1,cooldown_until=max(coalesce(cooldown_until,0),excluded.cooldown_until)")
        .bind(key).bind(until).bind(now).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;

pub(crate) async fn accounts_for_effort_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar("select account_id from provider_account_scopes s join provider_accounts a on a.id=s.account_id where s.principal_id=$1 and a.provider_id=$2 and s.valid=true and a.enabled=true order by s.account_id limit 32")
        .bind(principal).bind(provider).fetch_all(&mut **tx.transaction_mut()).await?)
}

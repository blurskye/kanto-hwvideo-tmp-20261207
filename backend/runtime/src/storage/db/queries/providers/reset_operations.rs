//! Durable subject-wide reset claims. Unknown effects remain locked; no lease-expiry replay.
use super::usage_reporting::publish_account_change_in;
use crate::storage::db::{Database, Transaction};
use kanto_contracts::providers::usage::reporting::*;

pub(crate) struct Policy {
    pub revision: u64,
    pub mode: ResetPolicy,
    pub reserve: u64,
    pub daily_limit: Option<u64>,
    pub work_limit: Option<u64>,
}
fn state(s: ResetState) -> &'static str {
    match s {
        ResetState::Claimed => "claimed",
        ResetState::Dispatching => "dispatching",
        ResetState::CheckingOutcome => "checking_outcome",
        ResetState::Confirmed => "confirmed",
        ResetState::NotConsumed => "not_consumed",
        ResetState::RecoveryVerified => "recovery_verified",
    }
}
fn parse(s: &str) -> anyhow::Result<ResetState> {
    Ok(match s {
        "claimed" => ResetState::Claimed,
        "dispatching" => ResetState::Dispatching,
        "checking_outcome" => ResetState::CheckingOutcome,
        "confirmed" => ResetState::Confirmed,
        "not_consumed" => ResetState::NotConsumed,
        "recovery_verified" => ResetState::RecoveryVerified,
        _ => anyhow::bail!("Invalid reset state"),
    })
}
pub(crate) async fn policy(
    database: &Database,
    principal: &str,
    account: &str,
) -> anyhow::Result<Policy> {
    let row: Option<(i64, String, i64, Option<i64>, Option<i64>)> = sqlx::query_as("select revision,policy,reserve_count,daily_limit,work_limit from provider_reset_policies where principal_id=$1 and account_id=$2")
        .bind(principal).bind(account).fetch_optional(database.pool()).await?;
    match row {
        None => Ok(Policy {
            revision: 0,
            mode: ResetPolicy::ManualOnly,
            reserve: 0,
            daily_limit: None,
            work_limit: None,
        }),
        Some((revision, mode, reserve, daily_limit, work_limit)) => Ok(Policy {
            revision: revision as u64,
            mode: serde_json::from_value(serde_json::Value::String(mode))?,
            reserve: reserve as u64,
            daily_limit: daily_limit.map(|v| v as u64),
            work_limit: work_limit.map(|v| v as u64),
        }),
    }
}
pub(crate) async fn save_policy(
    database: &Database,
    principal: &str,
    account: &str,
    expected: u64,
    mode: ResetPolicy,
    reserve: u64,
    daily: Option<u64>,
    work: Option<u64>,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let mode = serde_json::to_value(mode)?.as_str().unwrap().to_owned();
    if expected > 0 {
        let changed = sqlx::query("update provider_reset_policies set revision=revision+1,policy=$4,reserve_count=$5,daily_limit=$6,work_limit=$7 where account_id=$1 and principal_id=$2 and revision=$3 and exists(select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id join users u on u.id=s.principal_id where s.account_id=$1 and s.principal_id=$2 and a.enabled=true and u.enabled=true and u.role='admin')")
            .bind(account).bind(principal).bind(expected as i64).bind(mode).bind(reserve as i64).bind(daily.map(|v| v as i64)).bind(work.map(|v| v as i64))
            .execute(&mut **tx.transaction_mut()).await?.rows_affected();
        if changed == 1 {
            publish_account_change_in(&mut tx, principal);
        }
        tx.commit().await?;
        return Ok(changed == 1);
    }
    let changed = sqlx::query("insert into provider_reset_policies(account_id,principal_id,revision,policy,reserve_count,daily_limit,work_limit) select $1,$2,1,$4,$5,$6,$7 where $3=0 and exists(select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id join users u on u.id=s.principal_id where s.account_id=$1 and s.principal_id=$2 and a.enabled=true and u.enabled=true and u.role='admin') on conflict(account_id) do update set revision=revision+1,policy=excluded.policy,reserve_count=excluded.reserve_count,daily_limit=excluded.daily_limit,work_limit=excluded.work_limit where provider_reset_policies.principal_id=$2 and revision=$3")
        .bind(account).bind(principal).bind(expected as i64).bind(mode).bind(reserve as i64).bind(daily.map(|v| v as i64)).bind(work.map(|v| v as i64))
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        publish_account_change_in(&mut tx, principal);
    }
    tx.commit().await?;
    Ok(changed == 1)
}
type OperationRow = (String, String, String, i64, String, i64, i64);
fn decode(row: OperationRow) -> anyhow::Result<ResetOperation> {
    let (operation_id, provider_id, account_id, quota_revision, s, revision, updated_at) = row;
    Ok(ResetOperation {
        operation_id,
        provider_id,
        account_id,
        quota_revision: quota_revision as u64,
        state: parse(&s)?,
        revision: revision as u64,
        updated_at,
    })
}
pub(crate) async fn operation(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<ResetOperation>> {
    let row: Option<OperationRow> = sqlx::query_as("select operation_id,provider_id,account_id,quota_revision,state,revision,updated_at from provider_reset_operations where operation_id=$1 and principal_id=$2")
        .bind(id).bind(principal).fetch_optional(database.pool()).await?;
    row.map(decode).transpose()
}
/// The most recently changed operation of each account, in one query. A reload shows the same
/// operation the user last saw, including an outcome that is still unknown.
pub(crate) async fn latest_per_account(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Vec<ResetOperation>> {
    let rows: Vec<OperationRow> = sqlx::query_as("select operation_id,provider_id,account_id,quota_revision,state,revision,updated_at from (select *,row_number() over (partition by account_id order by updated_at desc,rowid desc) as rn from provider_reset_operations where principal_id=$1) where rn=1")
        .bind(principal).fetch_all(database.pool()).await?;
    rows.into_iter().map(decode).collect()
}
/// Read confirmed spends (including those whose quota recovery is still pending).
pub(crate) async fn history_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &ResetHistoryRequest,
) -> anyhow::Result<ResetHistoryPage> {
    let before = request.before.as_ref();
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "select operation_id,coalesce(effect_at,updated_at) as used_at,affected_windows
         from provider_reset_operations
         where principal_id=$1 and provider_id=$2 and account_id=$3
           and state in ('confirmed','recovery_verified')
           and ($4 is null or (coalesce(effect_at,updated_at),operation_id)<($4,$5))
         order by used_at desc,operation_id desc limit $6",
    )
    .bind(principal)
    .bind(&request.provider_id)
    .bind(&request.account_id)
    .bind(before.map(|cursor| cursor.used_at))
    .bind(before.map(|cursor| cursor.operation_id.as_str()))
    .bind((RESET_HISTORY_PAGE_SIZE + 1) as i64)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    let more = rows.len() > RESET_HISTORY_PAGE_SIZE;
    let resets = rows
        .into_iter()
        .take(RESET_HISTORY_PAGE_SIZE)
        .map(|(id, used_at, windows)| decode_used_reset(id, used_at, windows))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let next_before = resets
        .last()
        .filter(|_| more)
        .map(|row| ResetHistoryCursor {
            used_at: row.used_at,
            operation_id: row.operation_id.clone(),
        });
    Ok(ResetHistoryPage {
        resets,
        next_before,
    })
}

fn decode_used_reset(
    operation_id: String,
    used_at: i64,
    windows: Option<String>,
) -> anyhow::Result<UsedReset> {
    let windows: Option<Vec<String>> = windows.as_deref().map(serde_json::from_str).transpose()?;
    let kind = match windows.as_deref() {
        Some([one]) if one == "primary" => Some(SavedResetKind::Session),
        Some([one, two])
            if (one == "primary" && two == "secondary")
                || (one == "secondary" && two == "primary") =>
        {
            Some(SavedResetKind::Full)
        }
        _ => None,
    };
    Ok(UsedReset {
        operation_id,
        used_at,
        kind,
    })
}

/// Confirmed redemptions retain their dispatch instant even after reconciliation.
pub(crate) async fn used_per_account(
    database: &Database,
    principal: &str,
) -> anyhow::Result<std::collections::BTreeMap<String, Vec<UsedReset>>> {
    let rows: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
        "select account_id,operation_id,used_at,affected_windows from (
             select o.account_id,o.operation_id,coalesce(o.effect_at,o.updated_at) as used_at,o.affected_windows,
                    row_number() over (partition by o.account_id order by coalesce(o.effect_at,o.updated_at) desc,o.operation_id desc) as n
             from provider_reset_operations o join provider_accounts a
                 on a.id=o.account_id and a.provider_id=o.provider_id
             where o.principal_id=$1
                 and o.state in ('confirmed','recovery_verified')
         ) where n<=32 order by account_id,n",
    )
    .bind(principal)
    .fetch_all(database.pool()).await?;
    let mut history = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (account, id, used_at, windows) in rows {
        history
            .entry(account)
            .or_default()
            .push(decode_used_reset(id, used_at, windows)?);
    }
    Ok(history)
}

/// Startup settlement under the exclusive installation lease. A claim that never dispatched, and a
/// dispatch whose physical guard never passed (`effect_at` null), cannot have reached the provider,
/// so it is released. A passed guard may have sent the POST, so it waits for reconciliation.
pub(crate) async fn recover_interrupted(database: &Database, now: i64) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    let principals: Vec<String> = sqlx::query_scalar("update provider_reset_operations set state=case when state='dispatching' and effect_at is not null then 'checking_outcome' else 'not_consumed' end,revision=revision+1,updated_at=$1 where state in ('claimed','dispatching') returning principal_id")
        .bind(now).fetch_all(&mut **tx.transaction_mut()).await?;
    for principal in &principals {
        publish_account_change_in(&mut tx, principal);
    }
    tx.commit().await?;
    Ok(principals.len() as u64)
}

/// Atomic insert-first claim under account/current user/quota/policy predicates. Conflict is an
/// existing subject flight, not permission to generate another operation ID and spend.
pub(crate) async fn claim(
    database: &Database,
    principal: &str,
    request: &RedeemReset,
    subject: &str,
    benefit: &str,
    work: Option<&str>,
    policy_revision: u64,
    now: i64,
    automatic: bool,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("insert into provider_reset_operations(operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,work_id,state,revision,updated_at,affected_windows) select $1,$2,$3,$4,$5,$6,$7,$8,'claimed',0,$9,(select json_extract(b.value,'$.affected_windows') from provider_quota_samples q, json_each(q.payload,'$.benefits') b where q.account_id=$4 and json_extract(b.value,'$.id')=$7 limit 1) where exists(select 1 from provider_quota_samples q join provider_accounts a on a.id=q.account_id join provider_account_scopes s on s.account_id=a.id join users u on u.id=s.principal_id where q.account_id=$4 and q.principal_id=$2 and q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id) and q.revision=$6 and q.observed_at<=$9 and q.fresh_until>$9 and a.enabled=true and s.principal_id=$2 and s.valid=true and s.revision=q.revision and u.enabled=true and u.role='admin') and coalesce((select revision from provider_reset_policies where account_id=$4 and principal_id=$2),0)=$10 and ($11=false or (select policy from provider_reset_policies where account_id=$4 and principal_id=$2) in ('on_account_exhaustion','on_pool_exhaustion')) and coalesce(json_extract((select payload from provider_quota_samples where account_id=$4),'$.available_reset_count'),0)>coalesce((select max(p.reserve_count) from provider_reset_policies p join provider_quota_samples q on q.account_id=p.account_id where q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id)),0) and ($11=false or not exists(select 1 from provider_quota_samples q left join provider_reset_policies p on p.account_id=q.account_id where q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id) and coalesce(p.policy,'manual_only')='manual_only')) and ((select min(p.daily_limit) from provider_reset_policies p join provider_quota_samples q on q.account_id=p.account_id where q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id)) is null or (select count(*) from provider_reset_operations r where r.provider_id=$3 and r.subject_key=$5 and coalesce(r.effect_at,r.claimed_at,r.updated_at)>=$12 and r.state<>'not_consumed') < (select min(p.daily_limit) from provider_reset_policies p join provider_quota_samples q on q.account_id=p.account_id where q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id))) and ($8 is null or (select min(p.work_limit) from provider_reset_policies p join provider_quota_samples q on q.account_id=p.account_id where q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id)) is null or (select count(*) from provider_reset_operations r where r.provider_id=$3 and r.subject_key=$5 and r.work_id=$8 and r.state<>'not_consumed') < (select min(p.work_limit) from provider_reset_policies p join provider_quota_samples q on q.account_id=p.account_id where q.provider_id=$3 and q.subject_key=$5 and exists(select 1 from provider_accounts live where live.id=q.account_id))) on conflict do nothing")
        .bind(&request.operation_id).bind(principal).bind(&request.provider_id).bind(&request.account_id).bind(subject)
        .bind(request.expected_quota_revision as i64).bind(benefit).bind(work).bind(now).bind(policy_revision as i64).bind(automatic).bind(now.div_euclid(86400)*86400)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        publish_account_change_in(&mut tx, principal);
    }
    tx.commit().await?;
    Ok(changed == 1)
}
/// Claim-to-dispatch conditional current grant check. The bridge must also revalidate cancellation.
pub(crate) async fn dispatch(
    database: &Database,
    principal: &str,
    id: &str,
    policy_revision: u64,
    now: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update provider_reset_operations set state='dispatching',revision=revision+1,updated_at=$3 where operation_id=$1 and principal_id=$2 and state='claimed' and exists(select 1 from provider_accounts a join provider_account_scopes s on s.account_id=a.id join users u on u.id=s.principal_id where a.id=provider_reset_operations.account_id and a.enabled=true and s.principal_id=$2 and s.valid=true and s.revision=provider_reset_operations.quota_revision and u.enabled=true and u.role='admin') and exists(select 1 from provider_quota_samples q where q.account_id=provider_reset_operations.account_id and q.revision=provider_reset_operations.quota_revision and q.fresh_until>$3) and coalesce((select revision from provider_reset_policies p where p.account_id=provider_reset_operations.account_id and p.principal_id=$2),0)=$4")
        .bind(id).bind(principal).bind(now).bind(policy_revision as i64).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        publish_account_change_in(&mut tx, principal);
    }
    tx.commit().await?;
    Ok(changed == 1)
}
/// Positive authorization at the LAST physical boundary, not just claim time.
/// Current subject-wide stricter policies, expiry and allowance still gate it.
pub(crate) async fn effect_current(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    id: &str,
    policy_revision: u64,
    now: i64,
) -> anyhow::Result<bool> {
    let changed=sqlx::query("update provider_reset_operations set effect_at=$3 where operation_id=$1 and principal_id=$2 and effect_at is null and exists(
        select 1 from provider_reset_operations r
        join provider_quota_samples q on q.account_id=r.account_id and q.provider_id=r.provider_id and q.subject_key=r.subject_key and q.revision=r.quota_revision
        join provider_accounts a on a.id=r.account_id and a.provider_id=r.provider_id
        join provider_account_scopes s on s.account_id=a.id and s.principal_id=r.principal_id and s.revision=q.revision
        join users u on u.id=r.principal_id
        where r.operation_id=$1 and r.principal_id=$2 and r.state='dispatching' and a.enabled=true and s.valid=true and u.enabled=true and u.role='admin'
        and q.observed_at<=$3 and q.fresh_until>$3 and json_extract(q.payload,'$.ordinary_usage_allowed')=0
        and coalesce((select revision from provider_reset_policies where account_id=r.account_id and principal_id=$2),0)=$4
        and r.authority_json=(select json_group_array(json_object('account',account_id,'scope',scope_revision,'policy',policy_revision)) from (
            select shared.account_id,sc.revision as scope_revision,coalesce(p.revision,0) as policy_revision from provider_quota_samples shared
            join provider_account_scopes sc on sc.account_id=shared.account_id left join provider_reset_policies p on p.account_id=shared.account_id
            where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id) order by shared.account_id))
        and json_extract(q.payload,'$.available_reset_count')>coalesce((select max(p.reserve_count) from provider_reset_policies p join provider_quota_samples shared on shared.account_id=p.account_id where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id)),0)
        and (r.work_id is null or not exists(select 1 from provider_quota_samples shared left join provider_reset_policies p on p.account_id=shared.account_id where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id) and coalesce(p.policy,'manual_only')='manual_only'))
        and ((select min(p.daily_limit) from provider_reset_policies p join provider_quota_samples shared on shared.account_id=p.account_id where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id)) is null or
            (select count(*) from provider_reset_operations other where other.operation_id<>r.operation_id and other.provider_id=r.provider_id and other.subject_key=r.subject_key and other.state<>'not_consumed' and coalesce(other.effect_at,other.claimed_at,other.updated_at)>=$5)<
            (select min(p.daily_limit) from provider_reset_policies p join provider_quota_samples shared on shared.account_id=p.account_id where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id)))
        and (r.work_id is null or (select min(p.work_limit) from provider_reset_policies p join provider_quota_samples shared on shared.account_id=p.account_id where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id)) is null or
            (select count(*) from provider_reset_operations other where other.operation_id<>r.operation_id and other.provider_id=r.provider_id and other.subject_key=r.subject_key and other.state<>'not_consumed' and other.work_id=r.work_id)<
            (select min(p.work_limit) from provider_reset_policies p join provider_quota_samples shared on shared.account_id=p.account_id where shared.provider_id=r.provider_id and shared.subject_key=r.subject_key and exists(select 1 from provider_accounts live where live.id=shared.account_id)))
        and exists(select 1 from json_each(q.payload,'$.benefits') b where json_extract(b.value,'$.id')=r.benefit_id and json_extract(b.value,'$.available')=1 and (json_extract(b.value,'$.expires_at') is null or json_extract(b.value,'$.expires_at')>$3)))")
        .bind(id).bind(principal).bind(now).bind(i64::try_from(policy_revision)?).bind(now.div_euclid(86400)*86400)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    Ok(changed == 1)
}

/// Positive remaining budget from the existing accepted task-family owner.
/// Missing ordinary-chat budget is NOT unlimited authority to spend a benefit.
/// Parent supplies the same bounded-chat ledger branch when installed.
pub(crate) async fn model_budget_eligible_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    run: &str,
    now: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from agent_runs r join task_executions t on t.run_id=coalesce(r.root_run_id,r.id) join users u on u.id=t.principal_id where r.id=$1 and t.principal_id=$2 and t.model_used<t.model_limit and t.deadline>$3 and t.limit_reason is null and r.lifecycle_status in ('queued','running') and r.cancel_requested_at is null and u.enabled=true and u.role='admin')")
        .bind(run).bind(principal).bind(now).fetch_one(&mut **tx.transaction_mut()).await?)
}

/// Protected read-only binding for uncertain-result reconciliation. The caller
/// verifies ownership and never dispatches another consume from this record.
pub(crate) async fn benefit_for_operation(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("select benefit_id from provider_reset_operations where operation_id=$1 and principal_id=$2")
        .bind(id).bind(principal).fetch_optional(database.pool()).await?)
}

// Revisions are account-local. A different account must have observed the
// same subject after the effect, not just have a larger revision number.
const RECOVERED_ALLOWANCE: &str = "exists(
    select 1 from provider_quota_samples q
    join provider_accounts a on a.id=q.account_id and a.provider_id=q.provider_id
    join provider_account_scopes s on s.account_id=a.id and s.principal_id=q.principal_id
    join users u on u.id=s.principal_id
    where q.principal_id=r.principal_id and q.provider_id=r.provider_id and q.subject_key=r.subject_key
      and ($3 is null or q.account_id=$3)
      and ((q.account_id=r.account_id and q.revision>r.quota_revision)
        or (q.account_id<>r.account_id and q.observed_at>coalesce(r.effect_at,r.updated_at)))
      and q.observed_at<=$2 and q.fresh_until>$2
      and json_extract(q.payload,'$.ordinary_usage_allowed')=true
      and a.enabled=true and s.valid=true and s.revision=q.revision and u.enabled=true and u.role='admin')";

pub(super) async fn verify_published_quota_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
    subject: &str,
) -> anyhow::Result<()> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "update provider_reset_operations as r set state='recovery_verified',revision=revision+1,updated_at=$2
         where r.principal_id=$1 and r.provider_id=$4 and r.subject_key=$5
           and r.state='confirmed' and {RECOVERED_ALLOWANCE}"
    ));
    sql.build()
        .bind(principal)
        .bind(crate::providers::usage_reporting::now())
        .bind(account)
        .bind(provider)
        .bind(subject)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn verify_recovery(
    database: &Database,
    principal: &str,
    request: &RedeemReset,
    now: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let quota_revision = i64::try_from(request.expected_quota_revision)?;
    let mut sql = sqlx::QueryBuilder::new(format!(
        "update provider_reset_operations as r set state='recovery_verified',revision=revision+1,updated_at=$2
         where r.principal_id=$1 and r.operation_id=$4 and r.provider_id=$5
           and r.account_id=$6 and r.quota_revision=$7 and r.state='confirmed' and {RECOVERED_ALLOWANCE}"
    ));
    let changed = sql
        .build()
        .bind(principal)
        .bind(now)
        .bind(None::<&str>)
        .bind(&request.operation_id)
        .bind(&request.provider_id)
        .bind(&request.account_id)
        .bind(quota_revision)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    let verified = if changed == 1 {
        publish_account_change_in(&mut tx, principal);
        true
    } else {
        sqlx::query_scalar(
            "select exists(select 1 from provider_reset_operations
             where operation_id=$1 and principal_id=$2 and provider_id=$3 and account_id=$4
               and quota_revision=$5 and state='recovery_verified')",
        )
        .bind(&request.operation_id)
        .bind(principal)
        .bind(&request.provider_id)
        .bind(&request.account_id)
        .bind(quota_revision)
        .fetch_one(&mut **tx.transaction_mut())
        .await?
    };
    tx.commit().await?;
    Ok(verified)
}

pub(crate) async fn transition(
    database: &Database,
    principal: &str,
    id: &str,
    expected: ResetState,
    next: ResetState,
    now: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update provider_reset_operations set state=$4,revision=revision+1,updated_at=$5 where operation_id=$1 and principal_id=$2 and state=$3")
        .bind(id).bind(principal).bind(state(expected)).bind(state(next)).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        publish_account_change_in(&mut tx, principal);
    }
    tx.commit().await?;
    Ok(changed == 1)
}
#[cfg(test)]
mod tests;

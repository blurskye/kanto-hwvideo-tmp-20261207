//! Named scoped collection/history queries. No external provider work in transactions.
use crate::storage::db::{Database, Transaction};
use futures_util::TryStreamExt;
use kanto_contracts::providers::{quota::SubjectSnapshot, usage::reporting::*};
use sqlx::{QueryBuilder, Sqlite};

pub(super) fn publish_account_change_in(tx: &mut Transaction<'_>, principal: &str) {
    publish_change_in(tx, principal);
    tx.publish(
        principal,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Accounts,
        },
    );
}

pub(super) fn publish_change_in(tx: &mut Transaction<'_>, principal: &str) {
    tx.publish(
        principal,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Usage,
        },
    );
}

fn label<T: serde::Serialize>(value: &T) -> anyhow::Result<String> {
    Ok(serde_json::to_value(value)?
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Invalid usage enum"))?
        .to_owned())
}
// SQLite measures the stored bytes and does not return oversized payloads.
const BOUNDED_PAYLOAD: &str =
    "case when length(cast(payload as blob)) <= 32768 then cast(payload as blob) end";
const BOUNDED_ATTEMPT_ID: &str = "case when typeof(attempt_id)='text'
    and length(cast(attempt_id as blob)) between 1 and 256 then cast(attempt_id as blob) end";
const VALID_LOGICAL_ID: &str = "typeof(logical_id)='text'
    and length(cast(logical_id as blob)) between 1 and 256
    and instr(logical_id,char(0))=0
    and logical_id not glob ('*[' || char(1) || '-' || char(31) ||
                             char(127) || '-' || char(159) || ']*')";
const REPORT_ROWS: usize = 20_000;
const REPORT_BYTES: usize = 16 * 1024 * 1024;
const PAGE_BYTES: usize = 3 * 1024 * 1024 - 1024;

fn decode_report_attempt(
    payload: Option<&[u8]>,
    attempt_id: Option<&[u8]>,
    logical_id: &[u8],
    time: i64,
) -> Option<AttemptView> {
    let attempt_id = attempt_id?;
    let row: AttemptView = serde_json::from_slice(payload?).ok()?;
    if row.attempt_id.as_bytes() != attempt_id
        || row.logical_id.as_bytes() != logical_id
        || row.logical_started_at != time
    {
        return None;
    }
    crate::providers::usage_reporting::validate_attempt(&row).ok()?;
    Some(row)
}

pub(crate) async fn insert_attempt_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    row: &AttemptView,
) -> anyhow::Result<bool> {
    let payload = serde_json::to_string(row)?;
    let changed = sqlx::query("insert into provider_usage_attempts(attempt_id,logical_id,principal_id,logical_started_at,started_at,observed_at,revision,provider_id,account_id,pool_id,alias_id,model_id,project_id,agent_id,operation,origin,outcome,account_label,payload) select $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19 where exists(select 1 from provider_accounts a join provider_account_scopes s on s.account_id=a.id join users u on u.id=s.principal_id where a.id=$9 and a.provider_id=$8 and a.enabled=true and s.principal_id=$3 and u.enabled=true and u.role='admin') and (select count(*) from provider_usage_attempts x where x.logical_id=$2)<16 and not exists(select 1 from provider_usage_attempts x where x.logical_id=$2 and (x.principal_id<>$3 or x.logical_started_at<>$4)) on conflict(attempt_id) do nothing")
        .bind(&row.attempt_id).bind(&row.logical_id).bind(principal).bind(row.logical_started_at)
        .bind(row.started_at).bind(row.observed_at).bind(row.revision as i64)
        .bind(&row.route.provider_id).bind(&row.route.account_id).bind(&row.route.pool_id).bind(&row.route.alias_id)
        .bind(&row.route.model_id).bind(&row.project_id).bind(&row.agent_id).bind(&row.operation)
        .bind(label(&row.origin)?).bind(label(&row.outcome)?).bind(&row.route.account_label).bind(payload)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        publish_change_in(tx, principal);
    }
    Ok(changed == 1)
}

async fn attempt_payload_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<(Vec<u8>, Option<i64>)>> {
    Ok(sqlx::query_as(
        "select cast(payload as blob), case when typeof(revision)='integer' then revision end
         from provider_usage_attempts where attempt_id=$1 and principal_id=$2",
    )
    .bind(id)
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

fn decode_attempt(payload: &[u8]) -> anyhow::Result<AttemptView> {
    anyhow::ensure!(payload.len() <= 32768, "Invalid usage record size");
    Ok(serde_json::from_slice(payload)?)
}

pub(crate) async fn attempt_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<AttemptView>> {
    attempt_payload_in(tx, principal, id)
        .await?
        .map(|(payload, _)| decode_attempt(&payload))
        .transpose()
}

/// Recovery can close the transcription without a usable attempt, but not after a failed read.
pub(crate) async fn recoverable_attempt_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<AttemptView>> {
    let Some((payload, Some(revision))) = attempt_payload_in(tx, principal, id).await? else {
        return Ok(None);
    };
    Ok(decode_attempt(&payload).ok().filter(|attempt| {
        attempt.attempt_id == id
            && (0..i64::MAX).contains(&revision)
            && attempt.revision == revision as u64
            && matches!(attempt.outcome, Outcome::Pending | Outcome::Unknown)
            && crate::providers::usage_reporting::validate_attempt(attempt).is_ok()
    }))
}
pub(crate) async fn revise_attempt_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    row: &AttemptView,
    expected: u64,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("update provider_usage_attempts set payload=$4,revision=$5,observed_at=$6,outcome=$7 where attempt_id=$1 and principal_id=$2 and revision=$3")
        .bind(&row.attempt_id).bind(principal).bind(i64::try_from(expected)?).bind(serde_json::to_string(row)?)
        .bind(i64::try_from(row.revision)?).bind(row.observed_at).bind(label(&row.outcome)?)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        publish_change_in(tx, principal);
    }
    Ok(changed == 1)
}

/// Close historical Pending observations together with their abandoned routes.
/// Preserve the original route and any unknown measurements.
pub(crate) async fn end_abandoned_in(
    tx: &mut Transaction<'_>,
    run: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let rows: Vec<(String, String, String)> = sqlx::query_as("select u.principal_id,u.payload,r.state from provider_usage_attempts u join provider_route_reservations r on r.id=u.attempt_id and r.principal_id=u.principal_id where u.outcome='pending' and r.state in ('reserved','dispatching') and ($1 is null or r.run_id=$1)")
        .bind(run).fetch_all(&mut **tx.transaction_mut()).await?;
    for (principal, payload, state) in rows {
        let mut row: AttemptView = serde_json::from_str(&payload)?;
        let expected = row.revision;
        row.revision += 1;
        row.observed_at = now;
        row.outcome = if state == "reserved" {
            Outcome::Failed
        } else {
            Outcome::Unknown
        };
        anyhow::ensure!(
            revise_attempt_in(tx, &principal, &row, expected).await?,
            "Abandoned usage observation changed during recovery."
        );
    }
    Ok(())
}

/// Accepted lineage, including scheduler follow-up before its handle binding.
/// Labels/operation-id string patterns never establish a schedule origin.
pub(crate) async fn run_origin(
    database: &Database,
    principal: &str,
    run: &str,
    worker: bool,
) -> anyhow::Result<Origin> {
    if worker {
        return Ok(Origin::Worker);
    }
    let (scheduled,task):(bool,bool)=sqlx::query_as("select exists(select 1 from prompt_schedule_occurrences o join task_executions t on t.principal_id=o.principal_id and t.operation_id=o.operation_id and t.intent_hash=o.intent_hash where t.run_id=$1 and t.principal_id=$2),exists(select 1 from task_executions where run_id=$1 and principal_id=$2)")
        .bind(run).bind(principal).fetch_one(database.pool()).await?;
    Ok(if scheduled {
        Origin::Schedule
    } else if task {
        Origin::Other
    } else {
        Origin::Chat
    })
}

fn filtered(
    principal: &str,
    q: &UsageQuery,
    projection: &str,
) -> anyhow::Result<QueryBuilder<Sqlite>> {
    let mut sql = QueryBuilder::new(projection.to_owned());
    sql.push(" from provider_usage_attempts where principal_id=")
        .push_bind(principal.to_owned());
    sql.push(" and logical_started_at>=")
        .push_bind(q.from)
        .push(" and logical_started_at<")
        .push_bind(q.until);
    for (column, value) in [
        ("provider_id", &q.provider_id),
        ("account_id", &q.account_id),
        ("pool_id", &q.pool_id),
        ("alias_id", &q.alias_id),
        ("model_id", &q.model_id),
        ("project_id", &q.project_id),
        ("agent_id", &q.agent_id),
        ("operation", &q.operation),
    ] {
        if let Some(value) = value {
            sql.push(" and ")
                .push(column)
                .push("=")
                .push_bind(value.clone());
        }
    }
    if let Some(value) = q.origin {
        sql.push(" and origin=").push_bind(label(&value)?);
    }
    if let Some(value) = q.outcome {
        sql.push(" and outcome=").push_bind(label(&value)?);
    }
    if !q.search.is_empty() {
        sql.push(" and (instr(unicode_lower(account_label),unicode_lower(")
            .push_bind(q.search.clone())
            .push("))>0 or instr(unicode_lower(model_id),unicode_lower(")
            .push_bind(q.search.clone())
            .push("))>0)");
    }
    Ok(sql)
}

pub(crate) async fn report_rows(
    database: &Database,
    principal: &str,
    q: &UsageQuery,
) -> anyhow::Result<(Vec<AttemptView>, bool)> {
    let mut sql = filtered(
        principal,
        q,
        &format!(
            "select case when {VALID_LOGICAL_ID} then cast(logical_id as blob) end, \
             logical_started_at,{BOUNDED_ATTEMPT_ID},{BOUNDED_PAYLOAD}"
        ),
    )?;
    sql.push(" order by logical_started_at,logical_id,started_at,attempt_id limit ")
        .push_bind((REPORT_ROWS + 1) as i64);
    let mut stream = sql
        .build_query_as::<(Option<Vec<u8>>, i64, Option<Vec<u8>>, Option<Vec<u8>>)>()
        .fetch(database.pool());
    let mut rows = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for scanned in 0..=REPORT_ROWS {
        let Some((id, time, attempt_id, payload)) = stream.try_next().await? else {
            break;
        };
        bytes += payload.as_ref().map_or(0, Vec::len);
        if scanned == REPORT_ROWS || bytes > REPORT_BYTES {
            truncated = true;
            break;
        }
        if let Some(row) = id.as_deref().and_then(|id| {
            decode_report_attempt(payload.as_deref(), attempt_id.as_deref(), id, time)
        }) {
            rows.push(row);
        } else {
            truncated = true;
        }
    }
    Ok((rows, truncated))
}

pub(crate) async fn requests(
    database: &Database,
    principal: &str,
    q: &UsageQuery,
) -> anyhow::Result<RequestPage> {
    let mut ids = filtered(principal, q, "select logical_id,logical_started_at")?;
    ids.push(" and ").push(VALID_LOGICAL_ID);
    before_cursor(&mut ids, q.cursor.as_ref());

    let mut invalid = filtered(principal, q, "select exists(select 1")?;
    invalid.push(" and not (").push(VALID_LOGICAL_ID).push(")");
    before_cursor(&mut invalid, q.cursor.as_ref());
    invalid.push(")");
    ids.push(" group by logical_id,logical_started_at order by logical_started_at desc,logical_id desc limit ")
        .push_bind(i64::from(q.page_size) + 1);

    // Expand all attempts for a matched key, including failover predecessors.
    // Both key selection and row expansion see the same database snapshot.
    let mut tx = database.transaction().await?;
    let partial = invalid
        .build_query_scalar::<bool>()
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    let mut keys: Vec<(String, i64)> = ids
        .build_query_as()
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    let limit = usize::from(q.page_size);
    let has_more = keys.len() > limit;
    keys.truncate(limit);
    let mut page = RequestPage {
        requests: Vec::new(),
        next: None,
        partial,
        observed_at: crate::providers::usage_reporting::now(),
    };
    let mut bytes = 0;
    let mut last = None;
    for (id, time) in keys {
        let mut request = LogicalRequest {
            id,
            attempts: Vec::new(),
        };
        let mut sql = QueryBuilder::<Sqlite>::new(format!(
            "select {BOUNDED_ATTEMPT_ID},{BOUNDED_PAYLOAD} \
             from provider_usage_attempts where principal_id="
        ));
        sql.push_bind(principal)
            .push(" and logical_id=")
            .push_bind(request.id.clone())
            .push(" and logical_started_at=")
            .push_bind(time)
            .push(" order by started_at,attempt_id limit 17");
        let payloads: Vec<(Option<Vec<u8>>, Option<Vec<u8>>)> = sql
            .build_query_as()
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
        page.partial |= payloads.len() > 16;
        for (attempt_id, payload) in payloads.into_iter().take(16) {
            if let Some(row) = decode_report_attempt(
                payload.as_deref(),
                attempt_id.as_deref(),
                request.id.as_bytes(),
                time,
            ) {
                request.attempts.push(row);
            } else {
                page.partial = true;
            }
        }
        // Account for the comma between items; the remaining KiB is for the envelope and cursor.
        if !request.attempts.is_empty() {
            let size = serde_json::to_vec(&request)?.len() + 1;
            if bytes + size > PAGE_BYTES {
                page.next = last;
                return Ok(page);
            }
            bytes += size;
        }
        last = Some(Cursor {
            logical_id: request.id.clone(),
            started_at: time,
        });
        if !request.attempts.is_empty() {
            page.requests.push(request);
        }
    }
    if has_more {
        page.next = last;
    }
    Ok(page)
}

fn before_cursor(sql: &mut QueryBuilder<Sqlite>, cursor: Option<&Cursor>) {
    if let Some(c) = cursor {
        sql.push(" and (logical_started_at<")
            .push_bind(c.started_at)
            .push(" or (logical_started_at=")
            .push_bind(c.started_at)
            .push(" and logical_id<")
            .push_bind(c.logical_id.clone())
            .push("))");
    }
}

/// Safe metadata for the route actually selected in this acceptance writer.
pub(crate) async fn account_label_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
) -> anyhow::Result<String> {
    sqlx::query_scalar("select a.label from provider_accounts a join provider_account_scopes s on s.account_id=a.id where a.id=$1 and a.provider_id=$2 and s.principal_id=$3 and a.enabled=true and s.valid=true")
        .bind(account).bind(provider).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?
        .ok_or_else(|| anyhow::anyhow!("Selected route account metadata is unavailable."))
}

pub(crate) async fn collection_start(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "select min(logical_started_at) from provider_usage_attempts where principal_id=$1",
    )
    .bind(principal)
    .fetch_one(database.pool())
    .await?)
}

pub(crate) async fn publish_quota(
    database: &Database,
    principal: &str,
    subject_key: &str,
    row: &SubjectSnapshot,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = publish_quota_in(&mut tx, principal, subject_key, row).await?;
    tx.commit().await?;
    Ok(changed)
}

/// Throttle provider reads without treating the attempt as a quota observation.
pub(crate) async fn record_refresh_attempt(
    database: &Database,
    principal: &str,
    provider: &str,
    account: &str,
    revision: i64,
    now: i64,
    retry_before: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query(
        "insert into provider_quota_refresh_attempts(account_id,principal_id,revision,attempted_at)
         select $1,$2,$3,$4 where exists(
            select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id
            join users u on u.id=s.principal_id
            where s.account_id=$1 and s.principal_id=$2 and s.valid=true and s.revision=$3
              and a.provider_id=$5 and a.enabled=true and u.enabled=true and u.role='admin'
         )
         on conflict(account_id) do update set principal_id=excluded.principal_id,
            revision=excluded.revision,attempted_at=excluded.attempted_at
         where provider_quota_refresh_attempts.principal_id<>excluded.principal_id
            or provider_quota_refresh_attempts.revision<>excluded.revision
            or provider_quota_refresh_attempts.attempted_at<$6",
    )
    .bind(account)
    .bind(principal)
    .bind(revision)
    .bind(now)
    .bind(provider)
    .bind(retry_before)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(changed == 1)
}

pub(crate) async fn publish_passive_quota(
    database: &Database,
    principal: &str,
    row: &SubjectSnapshot,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    // Ordinary samples never update the reset snapshot or its subject key.
    let changed = sqlx::query(
        "insert into provider_passive_quota(account_id,principal_id,revision,observed_at,fresh_until,payload)
         select $1,$2,$3,$4,$5,$6 where exists(
            select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id
            where s.account_id=$1 and s.principal_id=$2 and s.valid=true and s.revision=$3 and a.provider_id=$7
         )
         on conflict(account_id) do update set principal_id=excluded.principal_id,revision=excluded.revision,
            observed_at=excluded.observed_at,fresh_until=excluded.fresh_until,payload=excluded.payload
         where provider_passive_quota.revision<excluded.revision or (
            provider_passive_quota.revision=excluded.revision
            and (excluded.fresh_until>excluded.observed_at or provider_passive_quota.fresh_until<=excluded.observed_at)
            and (
              provider_passive_quota.observed_at<excluded.observed_at or (
                provider_passive_quota.observed_at=excluded.observed_at
                and provider_passive_quota.fresh_until=provider_passive_quota.observed_at
                and excluded.fresh_until>excluded.observed_at
              )
            )
         )",
    )
    .bind(&row.account_id)
    .bind(principal)
    .bind(i64::try_from(row.revision)?)
    .bind(row.observed_at)
    .bind(row.fresh_until)
    .bind(serde_json::to_string(row)?)
    .bind(&row.provider_id)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    if changed == 1 {
        tx.touch(principal);
        publish_change_in(&mut tx, principal);
    }
    tx.commit().await?;
    Ok(changed == 1)
}

pub(crate) async fn publish_quota_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    subject_key: &str,
    row: &SubjectSnapshot,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("insert into provider_quota_samples(account_id,provider_id,principal_id,subject_key,revision,observed_at,fresh_until,payload) select $1,$2,$3,$4,$5,$6,$7,$8 where exists(select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id where s.account_id=$1 and s.principal_id=$3 and a.provider_id=$2 and s.valid=true and s.revision=$5) on conflict(account_id) do update set subject_key=excluded.subject_key,revision=excluded.revision,observed_at=excluded.observed_at,fresh_until=excluded.fresh_until,payload=excluded.payload where provider_quota_samples.principal_id=excluded.principal_id and provider_quota_samples.provider_id=excluded.provider_id and ((provider_quota_samples.revision<excluded.revision and provider_quota_samples.observed_at<=excluded.observed_at) or (provider_quota_samples.revision=excluded.revision and (provider_quota_samples.observed_at<excluded.observed_at or (provider_quota_samples.observed_at=excluded.observed_at and provider_quota_samples.fresh_until=provider_quota_samples.observed_at and excluded.fresh_until>excluded.observed_at))))")
        .bind(&row.account_id).bind(&row.provider_id).bind(principal).bind(subject_key).bind(row.revision as i64)
        .bind(row.observed_at).bind(row.fresh_until).bind(serde_json::to_string(row)?)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        super::reset_operations::verify_published_quota_in(
            tx,
            principal,
            &row.provider_id,
            &row.account_id,
            subject_key,
        )
        .await?;
        tx.touch(principal);
        publish_account_change_in(tx, principal);
    }
    Ok(changed == 1)
}
/// New authenticated reset/usage fact advances the account scope CAS without
/// rewriting its model/credential/cached-observation bytes. Quota and revision
/// publication either BOTH commit or BOTH roll back.
pub(crate) async fn publish_reset_quota(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    account: &str,
    expected: i64,
    row: &SubjectSnapshot,
) -> anyhow::Result<bool> {
    anyhow::ensure!(
        expected >= 0
            && expected < i64::MAX
            && row.revision == u64::try_from(expected + 1)?
            && row.account_id == account
            && row.provider_id == "openai",
        "Invalid reset quota publication identity."
    );
    let changed = sqlx::query("update provider_account_scopes set revision=revision+1 where account_id=$1 and principal_id=$2 and revision=$3 and valid=true and exists(select 1 from provider_accounts a join users u on u.id=$2 where a.id=$1 and a.provider_id='openai' and a.enabled=true and u.enabled=true and u.role='admin')")
        .bind(account).bind(principal).bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed != 1 {
        return Ok(false);
    }
    let subject_key = crate::providers::usage_reporting::subject_key(row);
    let changed = sqlx::query("insert into provider_quota_samples(account_id,provider_id,principal_id,subject_key,revision,observed_at,fresh_until,payload) values($1,'openai',$2,$3,$4,$5,$6,$7) on conflict(account_id) do update set subject_key=excluded.subject_key,revision=excluded.revision,observed_at=excluded.observed_at,fresh_until=excluded.fresh_until,payload=excluded.payload where provider_quota_samples.principal_id=excluded.principal_id and provider_quota_samples.provider_id=excluded.provider_id and provider_quota_samples.revision<excluded.revision and provider_quota_samples.observed_at<=excluded.observed_at")
        .bind(account).bind(principal).bind(&subject_key).bind(i64::try_from(row.revision)?)
        .bind(row.observed_at).bind(row.fresh_until).bind(serde_json::to_string(row)?)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    // The caller commits the scope advance and the sample together, or drops the transaction.
    if changed == 1 {
        super::reset_operations::verify_published_quota_in(
            tx,
            principal,
            &row.provider_id,
            account,
            &subject_key,
        )
        .await?;
        tx.touch(principal);
        publish_account_change_in(tx, principal);
    }
    Ok(changed == 1)
}

pub(crate) async fn quota(
    database: &Database,
    principal: &str,
    account: &str,
) -> anyhow::Result<Option<SubjectSnapshot>> {
    let payload: Option<String> = sqlx::query_scalar("select q.payload from provider_quota_samples q join provider_account_scopes s on s.account_id=q.account_id where q.account_id=$1 and q.principal_id=$2 and s.principal_id=$2 and s.valid=true and s.revision=q.revision")
        .bind(account).bind(principal).fetch_optional(database.pool()).await?;
    payload.map(|p| Ok(serde_json::from_str(&p)?)).transpose()
}
/// The same scoped sample the account list can show, rechecked by a writer.
pub(crate) async fn enabled_quota_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    account: &str,
) -> anyhow::Result<Option<SubjectSnapshot>> {
    let payload: Option<String> = sqlx::query_scalar(
        "select q.payload from provider_quota_samples q
         join provider_account_scopes s on s.account_id=q.account_id and s.principal_id=q.principal_id
             and s.revision=q.revision and s.valid=true
         join provider_accounts a on a.id=q.account_id and a.provider_id=q.provider_id and a.enabled=true
         join users u on u.id=q.principal_id and u.enabled=true and u.role='admin'
         where q.principal_id=$1 and q.account_id=$2",
    )
    .bind(principal)
    .bind(account)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    payload
        .map(|payload| {
            anyhow::ensure!(payload.len() <= 128 * 1024, "Invalid quota record size");
            Ok(serde_json::from_str(&payload)?)
        })
        .transpose()
}

pub(crate) async fn quota_for_routing(
    database: &Database,
    principal: &str,
    account: &str,
) -> anyhow::Result<(Option<SubjectSnapshot>, Option<SubjectSnapshot>)> {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "select q.payload,p.payload from provider_account_scopes s
         left join provider_quota_samples q on q.account_id=s.account_id and q.principal_id=s.principal_id and q.revision=s.revision
         left join provider_passive_quota p on p.account_id=s.account_id and p.principal_id=s.principal_id and p.revision=s.revision
         where s.account_id=$1 and s.principal_id=$2 and s.valid=true",
    )
    .bind(account)
    .bind(principal)
    .fetch_optional(database.pool())
    .await?;
    let (quota, passive) = row.unwrap_or_default();
    Ok((
        quota.map(|p| serde_json::from_str(&p)).transpose()?,
        passive.map(|p| serde_json::from_str(&p)).transpose()?,
    ))
}

/// One bounded list query, including paused accounts; no global active-account selection.
pub(crate) async fn accounts(
    database: &Database,
    principal: &str,
) -> anyhow::Result<
    Vec<(
        String,
        String,
        String,
        String,
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
    )>,
> {
    // Do not fetch every account's full multi-MiB model catalog for monitoring. SQLite projects
    // ONLY the safe cached usage envelope; invalid JSON fails rather than fabricating unavailable.
    let rows = sqlx::query_as("select a.id,a.provider_id,a.method,a.label,a.enabled,case when s.observation is not null then json_object('models',json('[]'),'usage',json_extract(s.observation,'$.usage'),'cached_at',json_extract(s.observation,'$.cached_at')) end,q.payload,p.payload,case when s.valid=true then s.revision end from provider_accounts a join provider_account_scopes s on s.account_id=a.id left join provider_quota_samples q on q.account_id=a.id and q.principal_id=s.principal_id and q.provider_id=a.provider_id and q.revision=s.revision and s.valid=true left join provider_passive_quota p on p.account_id=a.id and p.principal_id=s.principal_id and p.revision=s.revision and s.valid=true where s.principal_id=$1 order by a.label,a.id limit 501")
        .bind(principal).fetch_all(database.pool()).await?;
    Ok(rows)
}

#[cfg(test)]
pub(crate) mod tests;

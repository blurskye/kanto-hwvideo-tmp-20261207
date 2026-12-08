//! Provider operation writes/received evidence and current shared-budget reads.
//! No provider HTTP, credential decoding, principal minting or retry policy.
use super::pools;
use crate::storage::db::{Database, Transaction};
use futures_util::TryStreamExt;

pub(crate) struct AcceptedIntent<'a> {
    pub principal: &'a str,
    pub operation: &'a str,
    pub hash: &'a str,
    pub provider: &'a str,
    pub account: &'a str,
    pub model: &'a str,
    pub model_revision: i64,
    pub account_revision: i64,
    pub subject: Option<&'a str>,
    pub subject_revision: Option<i64>,
    pub input_ceiling: u64,
    pub output_ceiling: u64,
    pub deadline: i64,
    pub now: i64,
}

pub(crate) async fn existing(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
) -> anyhow::Result<Option<(String, String)>> {
    Ok(sqlx::query_as("select intent_hash,state from accepted_single_provider_operations where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(operation).fetch_optional(&mut **tx.transaction_mut()).await?)
}

/// Inspect lifetime direct accounting in tests. Live checks use pools::active_slots.
#[cfg(test)]
pub(crate) async fn additional_pressure(
    tx: &mut Transaction<'_>,
    account: Option<&str>,
    subject: Option<&str>,
) -> anyhow::Result<pools::Pressure> {
    use futures_util::TryStreamExt;

    sqlx::query_as::<_, (String, i64)>(
        "select state, input_ceiling+output_ceiling
         from accepted_single_provider_operations where account_id=$1 or subject_key=$2",
    )
    .bind(account)
    .bind(subject)
    .fetch(&mut **tx.transaction_mut())
    .err_into::<anyhow::Error>()
    .try_fold(
        pools::Pressure::default(),
        |mut pressure, (state, tokens)| async move {
            pressure.attempts += 1;
            pressure.active += u64::from(matches!(state.as_str(), "accepted" | "dispatching"));
            if state != "not_sent" {
                pressure.tokens = pressure.tokens.saturating_add(u64::try_from(tokens)?);
            }
            Ok(pressure)
        },
    )
    .await
}

pub(crate) async fn accept(
    tx: &mut Transaction<'_>,
    intent: &AcceptedIntent<'_>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        pools::principal_allowed(tx, intent.principal).await?,
        "Provider operation is not authorized."
    );
    anyhow::ensure!(
        intent.input_ceiling > 0
            && intent.output_ceiling > 0
            && intent
                .input_ceiling
                .checked_add(intent.output_ceiling)
                .is_some_and(|n| n <= i64::MAX as u64),
        "Provider reservation needs finite positive catalog ceilings."
    );
    sqlx::query("insert into accepted_single_provider_operations(principal_id,operation_id,intent_hash,provider_id,account_id,model_id,model_revision,account_revision,subject_key,subject_revision,request_json,input_ceiling,output_ceiling,deadline,state,created_at) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,'accepted',$15)")
        .bind(intent.principal).bind(intent.operation).bind(intent.hash).bind(intent.provider).bind(intent.account)
        .bind(intent.model).bind(intent.model_revision).bind(intent.account_revision).bind(intent.subject).bind(intent.subject_revision)
        .bind("{}").bind(i64::try_from(intent.input_ceiling)?).bind(i64::try_from(intent.output_ceiling)?)
        .bind(intent.deadline).bind(intent.now).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

/// Current no-generation transport authority. An upgrade GET must not mark the
/// accepted generation dispatched. Check the SAME identity/deadline/cancel row;
/// an already uncertain or settled operation cannot be revived by a probe.
#[cfg(test)]
pub(crate) async fn check_current(
    database: &Database,
    principal: &str,
    operation: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    check_current_in(&mut tx, principal, operation, hash, now).await
}

pub(crate) async fn check_current_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<()> {
    let current: bool = sqlx::query_scalar("select exists(select 1 from accepted_single_provider_operations where principal_id=$1 and operation_id=$2 and intent_hash=$3 and state in ('accepted','dispatching') and deadline>$4 and cancel_requested_at is null) and exists(select 1 from users where id=$1 and enabled=1 and role='admin')")
        .bind(principal).bind(operation).bind(hash).bind(now).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        current,
        "Accepted provider operation is no longer eligible."
    );
    Ok(())
}

/// Consume the original physical-generation claim ONCE. Dispatching custody
/// permits current checks/received settlement, never another generation send.
/// The domain rechecks its original caller and captured binding in THIS writer.
pub(crate) async fn begin_generation_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update accepted_single_provider_operations set state='dispatching' where principal_id=$1 and operation_id=$2 and intent_hash=$3 and state='accepted' and deadline>$4 and cancel_requested_at is null and exists(select 1 from users where id=$1 and enabled=1 and role='admin')")
        .bind(principal).bind(operation).bind(hash).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Original provider operation already claimed generation or is no longer eligible; no second send was authorized.");
    Ok(())
}

#[cfg(test)]
pub(crate) async fn begin_generation(
    database: &Database,
    principal: &str,
    operation: &str,
    hash: &str,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    begin_generation_in(&mut tx, principal, operation, hash, now).await?;
    tx.commit().await
}

pub(crate) async fn settle(
    database: &Database,
    principal: &str,
    operation: &str,
    completed: bool,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    settle_in(&mut tx, principal, operation, completed, now).await?;
    tx.commit().await
}

pub(crate) async fn settle_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    completed: bool,
    now: i64,
) -> anyhow::Result<Option<String>> {
    let state = if completed { "completed" } else { "unknown" };
    let changed = sqlx::query("update accepted_single_provider_operations set state=case when state='accepted' then 'not_sent' else $3 end,settled_at=$4 where principal_id=$1 and operation_id=$2 and state in ('accepted','dispatching')")
        .bind(principal).bind(operation).bind(state).bind(now).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 0 {
        return Ok(None);
    }
    Ok(Some(sqlx::query_scalar("select state from accepted_single_provider_operations where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(operation).fetch_one(&mut **tx.transaction_mut()).await?))
}

/// Installation startup closes direct operations that no owner survived to settle.
/// Never dispatched becomes not sent; possibly dispatched becomes unknown.
pub(crate) async fn end_abandoned_in(tx: &mut Transaction<'_>, now: i64) -> anyhow::Result<()> {
    let operations: Vec<(String, String, String)> = sqlx::query_as("select principal_id,operation_id,state from accepted_single_provider_operations where state in ('accepted','dispatching')")
        .fetch_all(&mut **tx.transaction_mut()).await?;
    for (principal, operation, state) in operations {
        let id = usage_attempt_id(&principal, &operation)?;
        if let Some(mut usage) = super::usage_reporting::attempt_in(tx, &principal, &id).await? {
            use kanto_contracts::providers::usage::reporting::Outcome;
            if usage.outcome == Outcome::Pending {
                let expected = usage.revision;
                usage.revision += 1;
                usage.observed_at = now;
                usage.outcome = if state == "accepted" {
                    Outcome::Rejected
                } else {
                    Outcome::Unknown
                };
                // Older operations can have several usage samples. Read only
                // usage and merge it without loading their transcripts.
                let mut events = sqlx::query_scalar::<_, String>("select event_json from single_provider_received_events where principal_id=$1 and operation_id=$2 and case when json_valid(event_json) then json_extract(event_json,'$.type') end='usage' order by sequence")
                    .bind(&principal).bind(&operation).fetch(&mut **tx.transaction_mut());
                while let Some(event) = events.try_next().await? {
                    if let Ok(kanto_contracts::providers::wire::ChatStreamEvent::Usage {
                        input_tokens,
                        output_tokens,
                        cache_read_tokens,
                        cache_write_tokens,
                    }) = serde_json::from_str(&event)
                    {
                        use crate::providers::usage_reporting::observe_token_count;
                        observe_token_count(&mut usage.tokens.input, input_tokens);
                        observe_token_count(&mut usage.tokens.output, output_tokens);
                        observe_token_count(&mut usage.tokens.cached_input, cache_read_tokens);
                        observe_token_count(&mut usage.tokens.cache_write, cache_write_tokens);
                        usage.tokens.source = "Provider stream; cache/reasoning subset semantics and billed total unavailable".into();
                    }
                }
                drop(events);
                anyhow::ensure!(
                    super::usage_reporting::revise_attempt_in(tx, &principal, &usage, expected)
                        .await?,
                    "Abandoned direct usage changed during recovery."
                );
            }
        }
    }
    sqlx::query("update accepted_single_provider_operations set state=case when state='accepted' then 'not_sent' else 'unknown' end,settled_at=$1 where state in ('accepted','dispatching')")
        .bind(now).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) fn usage_attempt_id(principal: &str, operation: &str) -> anyhow::Result<String> {
    Ok(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        &serde_json::to_vec(&(principal, operation))?,
    )
    .to_string())
}

pub(crate) async fn cancel(
    database: &Database,
    principal: &str,
    operation: &str,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("update accepted_single_provider_operations set cancel_requested_at=coalesce(cancel_requested_at,$3) where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(operation).bind(now).execute(database.pool()).await?;
    Ok(())
}

pub(crate) async fn receive_usage(
    database: &Database,
    principal: &str,
    operation: &str,
    usage: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    // Update the latest cumulative sample rather than keeping a frame history.
    let changed = sqlx::query("update single_provider_received_events set event_json=$3 where sequence=(select max(sequence) from single_provider_received_events where principal_id=$1 and operation_id=$2 and case when json_valid(event_json) then json_extract(event_json,'$.type') end='usage')")
        .bind(principal).bind(operation).bind(usage).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 0 {
        sqlx::query("insert into single_provider_received_events(principal_id,operation_id,event_json) values($1,$2,$3)")
            .bind(principal).bind(operation).bind(usage).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await
}

/// Same accepted counter owner as tasks/hooks/connectors. No debit here: the
/// generation slot was reserved by execution. Historical missing bounds deny.
pub(crate) async fn model_budget_current(
    database: &Database,
    run: &str,
    now: i64,
) -> anyhow::Result<bool> {
    crate::storage::db::queries::tasks::model_budget_current(database, run, now).await
}

#[cfg(test)]
pub(crate) mod tests;

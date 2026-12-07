//! One accepted counter owner per work tree. No scheduler, defaults or replay.
use crate::storage::db::{Database, Transaction};
use anyhow::{ensure, Result};
#[cfg(test)]
pub(super) mod tests;

/// Exact connection-owner identity, not URL or matching database contents.
/// Parent supplies this opaque connection seam (lease slot AND generation).
pub(crate) fn same_database(left: &Database, right: &Database) -> bool {
    left.same_instance(right)
}

/// Product policy resolves these limits BEFORE acceptance. No UI/default authority.
pub(crate) struct AcceptedChatBudget {
    pub model_attempts: u32,
    pub tool_calls: u32,
    pub deadline: i64,
}
/// SAME run acceptance writer; immutable intent, including on lost-ACK retry.
pub(crate) async fn accept_chat_budget(
    tx: &mut Transaction<'_>,
    principal: &str,
    run: &str,
    budget: &AcceptedChatBudget,
) -> Result<()> {
    ensure!(
        budget.model_attempts > 0 && budget.deadline > 0,
        "Accepted chat limits unavailable."
    );
    let authorized: bool = sqlx::query_scalar("select exists(select 1 from agent_runs r join users u on u.id=$2 where r.id=$1 and coalesce(r.root_run_id,r.id)=r.id and r.lifecycle_status='queued' and u.enabled=true and u.role='admin' and json_extract(r.request_json,'$.execution_principal')=$2) and not exists(select 1 from task_executions where run_id=$1) and not exists(select 1 from connector_work_admissions where run_id=$1)")
        .bind(run).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
    ensure!(
        authorized,
        "Chat budget does not match a newly accepted ordinary root."
    );
    sqlx::query("insert into accepted_settings_chat_effect_budgets(run_id,principal_id,model_limit,tool_limit,deadline) values($1,$2,$3,$4,$5) on conflict(run_id) do nothing")
        .bind(run).bind(principal).bind(i64::from(budget.model_attempts)).bind(i64::from(budget.tool_calls)).bind(budget.deadline).execute(&mut **tx.transaction_mut()).await?;
    let exact: bool = sqlx::query_scalar("select exists(select 1 from accepted_settings_chat_effect_budgets where run_id=$1 and principal_id=$2 and model_limit=$3 and tool_limit=$4 and deadline=$5)")
        .bind(run).bind(principal).bind(i64::from(budget.model_attempts)).bind(i64::from(budget.tool_calls)).bind(budget.deadline).fetch_one(&mut **tx.transaction_mut()).await?;
    ensure!(
        exact,
        "Accepted chat budget differs; never raise limits on retry."
    );
    Ok(())
}

/// Every attempt and late Finished hook spends the same accepted ledger.
/// Only the task's current-attempt pointer changes; its counter row is never
/// copied. Chat counters stay on the original run for the whole linked chain.
pub(crate) async fn continue_budget(
    tx: &mut Transaction<'_>,
    principal: &str,
    previous: &str,
    next: &str,
    now: i64,
) -> Result<bool> {
    let Some((owner, budget_run)) = ledger(tx, previous).await? else {
        return Ok(false);
    };
    let now = now
        .saturating_sub(super::super::runs::questions::waiting_seconds_in(tx, &budget_run).await?);
    match owner {
        Ledger::Task => Ok(sqlx::query("update task_executions set run_id=$2 where run_id=$1 and principal_id=$3 and limit_reason is null and deadline>$4 and model_used<model_limit and tool_used<=tool_limit")
            .bind(budget_run).bind(next).bind(principal).bind(now)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1),
        Ledger::Chat => Ok(sqlx::query_scalar("select exists(select 1 from accepted_settings_chat_effect_budgets where run_id=$1 and principal_id=$2 and model_used<model_limit and tool_used<=tool_limit and deadline>$3)")
            .bind(budget_run).bind(principal).bind(now)
            .fetch_one(&mut **tx.transaction_mut()).await?),
        Ledger::Connector => Ok(false),
    }
}

#[derive(Clone, Copy)]
enum Ledger {
    Task,
    Connector,
    Chat,
}
async fn ledger(tx: &mut Transaction<'_>, run: &str) -> Result<Option<(Ledger, String)>> {
    // Both directions matter: old workers may finalize after the task's
    // current-attempt pointer has advanced, and new attempts use old chat rows.
    let row: (Option<String>, bool, Option<String>) = sqlx::query_as("with recursive attempts(id) as (select coalesce(root_run_id,id) from agent_runs where id=$1 union select r.previous_run_id from agent_runs r join attempts a on r.id=a.id where r.previous_run_id is not null union select r.id from agent_runs r join attempts a on r.previous_run_id=a.id) select (select run_id from task_executions where run_id in (select id from attempts)),exists(select 1 from connector_work_admissions where run_id=$1),(select run_id from accepted_settings_chat_effect_budgets where run_id in (select id from attempts))")
        .bind(run).fetch_one(&mut **tx.transaction_mut()).await?;
    ensure!(
        u8::from(row.0.is_some()) + u8::from(row.1) + u8::from(row.2.is_some()) <= 1,
        "Conflicting accepted counter owners; no effect."
    );
    Ok(if let Some(run) = row.0 {
        Some((Ledger::Task, run))
    } else if row.1 {
        Some((Ledger::Connector, run.to_owned()))
    } else {
        row.2.map(|run| (Ledger::Chat, run))
    })
}
/// Limits of the accepted owner, not a second workflow/task budget. Ordinary
/// chats currently have no accepted concurrency dimension; None preserves that
/// policy rather than inventing a default from a resource ceiling.
pub(crate) struct AcceptedWorkLimits {
    pub worker_limit: Option<i64>,
    pub deadline: i64,
}
pub(crate) async fn accepted_work_limits_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> Result<AcceptedWorkLimits> {
    let (owner, budget_run) = ledger(tx, run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Accepted shared work limits are unavailable."))?;
    let (worker_limit, deadline): (Option<i64>, i64) = match owner {
        Ledger::Task => sqlx::query_as("select worker_limit,deadline from task_executions where run_id=$1")
            .bind(&budget_run).fetch_one(&mut **tx.transaction_mut()).await?,
        Ledger::Chat => sqlx::query_as("select null,deadline from accepted_settings_chat_effect_budgets where run_id=$1")
            .bind(&budget_run).fetch_one(&mut **tx.transaction_mut()).await?,
        Ledger::Connector => anyhow::bail!("Connector sender-scoped worker execution is unavailable; no worker authority was acquired."),
    };
    let waiting = super::super::runs::questions::waiting_seconds_in(tx, &budget_run).await?;
    Ok(AcceptedWorkLimits {
        worker_limit,
        deadline: deadline.saturating_add(waiting),
    })
}
pub(crate) async fn accepted_work_limits(
    database: &Database,
    run: &str,
) -> Result<AcceptedWorkLimits> {
    let mut tx = database.transaction().await?;
    let limits = accepted_work_limits_in(&mut tx, run).await?;
    tx.commit().await?;
    Ok(limits)
}
/// The accepted elapsed deadline, including time spent waiting for human answers.
pub(crate) async fn accepted_deadline(database: &Database, run: &str) -> Result<Option<i64>> {
    let mut tx = database.transaction().await?;
    let Some((owner, budget_run)) = ledger(&mut tx, run).await? else {
        tx.commit().await?;
        return Ok(None);
    };
    let query = match owner {
        Ledger::Task => "select deadline from task_executions where run_id=$1",
        Ledger::Chat => {
            "select deadline from accepted_settings_chat_effect_budgets where run_id=$1"
        }
        Ledger::Connector => "select deadline from connector_work_admissions where run_id=$1",
    };
    let deadline: i64 = sqlx::query_scalar(query)
        .bind(&budget_run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    let waiting = super::super::runs::questions::waiting_seconds_in(&mut tx, &budget_run).await?;
    tx.commit().await?;
    Ok(Some(deadline.saturating_add(waiting)))
}

/// Admission of workers uses the same live owner as tools, models and hooks.
/// The delegation tool slot was already debited; a real model worker still
/// needs model room, while a model-free script or progress callback does not.
pub(crate) async fn require_dispatch_in(
    tx: &mut Transaction<'_>,
    run: &str,
    model_work: bool,
) -> Result<()> {
    let (owner, budget_run) = ledger(tx, run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Accepted shared work limits are unavailable."))?;
    let sql = match owner {
        Ledger::Task => "select exists(select 1 from task_executions where run_id=$1 and model_used<model_limit and limit_reason is null)",
        Ledger::Chat => "select exists(select 1 from accepted_settings_chat_effect_budgets where run_id=$1 and model_used<model_limit)",
        Ledger::Connector => anyhow::bail!("Connector sender-scoped worker execution is unavailable; no worker authority was acquired."),
    };
    let now = crate::storage::unix_timestamp()? as i64;
    ensure!(
        ledger_eligible_in(tx, run, false, now, owner, &budget_run).await?,
        "Accepted shared tool/deadline limits expired or authority changed; no new worker admitted."
    );
    if !model_work {
        return Ok(());
    }
    let room: bool = sqlx::query_scalar(sql)
        .bind(budget_run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    ensure!(
        room,
        "Accepted shared model-attempt limit reached; no new worker admitted."
    );
    Ok(())
}
pub(crate) async fn require_dispatch(database: &Database, run: &str) -> Result<()> {
    let mut tx = database.transaction().await?;
    require_dispatch_in(&mut tx, run, false).await?;
    tx.commit().await
}
async fn debit(
    tx: &mut Transaction<'_>,
    run: &str,
    model: bool,
    terminal: bool,
    until: i64,
) -> Result<Option<bool>> {
    let Some((owner, budget_run)) = ledger(tx, run).await? else {
        return Ok(None);
    };
    let until = until
        .saturating_sub(super::super::runs::questions::waiting_seconds_in(tx, &budget_run).await?);
    // Closed static queries; no caller-selected SQL identifiers. Every debit is
    // conditional on remaining ORIGINAL limits, current root/attempt and owner.
    let sql=match (owner,model) {
        (Ledger::Task,false)=>"update task_executions set tool_used=tool_used+1 where run_id=$4 and tool_used<tool_limit and deadline>=$2 and limit_reason is null and exists(select 1 from users u where u.id=task_executions.principal_id and u.enabled=true and u.role='admin') and exists(select 1 from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id) join agent_runs budget on budget.id=$4 where r.id=$1 and r.cancel_requested_at is null and root.cancel_requested_at is null and budget.cancel_requested_at is null and (r.lifecycle_status='running' or ($3=1 and r.lifecycle_status in ('completed','failed'))) and ((root.lifecycle_status in ('queued','running') or (r.id<>root.id and root.lifecycle_status='completed')) or ($3=1 and root.lifecycle_status in ('completed','failed'))))",
        (Ledger::Task,true)=>"update task_executions set model_used=model_used+1 where run_id=$4 and $3=0 and model_used<model_limit and deadline>=$2 and limit_reason is null and exists(select 1 from users u where u.id=task_executions.principal_id and u.enabled=true and u.role='admin') and exists(select 1 from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id) join agent_runs budget on budget.id=$4 where r.id=$1 and r.cancel_requested_at is null and root.cancel_requested_at is null and budget.cancel_requested_at is null and r.lifecycle_status='running' and (root.lifecycle_status in ('queued','running') or (r.id<>root.id and root.lifecycle_status='completed')))",
        (Ledger::Connector,false)=>"update connector_work_admissions set tool_used=tool_used+1 where run_id=$1 and run_id=$4 and tool_used<tool_limit and deadline>=$2 and exists(select 1 from agent_runs r join users u on u.id=json_extract(connector_work_admissions.authority,'$.owner_id') where r.id=$1 and r.cancel_requested_at is null and u.enabled=true and u.role='admin' and (r.lifecycle_status='running' or ($3=1 and r.lifecycle_status in ('completed','failed'))))",
        (Ledger::Connector,true)=>"update connector_work_admissions set model_used=model_used+1 where $3=0 and run_id=$1 and run_id=$4 and model_used<model_limit and deadline>=$2 and exists(select 1 from agent_runs r join users u on u.id=json_extract(connector_work_admissions.authority,'$.owner_id') where r.id=$1 and r.cancel_requested_at is null and u.enabled=true and u.role='admin' and r.lifecycle_status='running')",
        (Ledger::Chat,false)=>"update accepted_settings_chat_effect_budgets set tool_used=tool_used+1 where run_id=$4 and tool_used<tool_limit and deadline>=$2 and exists(select 1 from users u where u.id=accepted_settings_chat_effect_budgets.principal_id and u.enabled=true and u.role='admin') and exists(select 1 from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id) join agent_runs budget on budget.id=$4 where r.id=$1 and r.cancel_requested_at is null and root.cancel_requested_at is null and budget.cancel_requested_at is null and (r.lifecycle_status='running' or ($3=1 and r.lifecycle_status in ('completed','failed'))) and ((root.lifecycle_status in ('queued','running') or (r.id<>root.id and root.lifecycle_status='completed')) or ($3=1 and root.lifecycle_status in ('completed','failed'))))",
        (Ledger::Chat,true)=>"update accepted_settings_chat_effect_budgets set model_used=model_used+1 where run_id=$4 and $3=0 and model_used<model_limit and deadline>=$2 and exists(select 1 from users u where u.id=accepted_settings_chat_effect_budgets.principal_id and u.enabled=true and u.role='admin') and exists(select 1 from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id) join agent_runs budget on budget.id=$4 where r.id=$1 and r.cancel_requested_at is null and root.cancel_requested_at is null and budget.cancel_requested_at is null and r.lifecycle_status='running' and (root.lifecycle_status in ('queued','running') or (r.id<>root.id and root.lifecycle_status='completed')))",
    };
    Ok(Some(
        sqlx::query(sql)
            .bind(run)
            .bind(until)
            .bind(terminal)
            .bind(&budget_run)
            .execute(&mut **tx.transaction_mut())
            .await?
            .rows_affected()
            == 1,
    ))
}
/// Inspect the same ledger after a model slot was reserved; no second debit.
pub(crate) async fn model_budget_current(database: &Database, run: &str, now: i64) -> Result<bool> {
    let mut tx = database.transaction().await?;
    let Some((owner, budget_run)) = ledger(&mut tx, run).await? else {
        return Ok(false);
    };
    let now = now.saturating_sub(
        super::super::runs::questions::waiting_seconds_in(&mut tx, &budget_run).await?,
    );
    let sql = match owner {
        Ledger::Task => "select exists(select 1 from task_executions where run_id=$1 and model_used>0 and model_used<=model_limit and deadline>$2 and limit_reason is null)",
        Ledger::Connector => "select exists(select 1 from connector_work_admissions where run_id=$1 and model_used>0 and model_used<=model_limit and deadline>$2)",
        Ledger::Chat => "select exists(select 1 from accepted_settings_chat_effect_budgets where run_id=$1 and model_used>0 and model_used<=model_limit and deadline>$2)",
    };
    Ok(sqlx::query_scalar(sql)
        .bind(budget_run)
        .bind(now)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

/// Debit a model call in the same writer as its usage admission.
pub(crate) async fn reserve_model_effect_in(tx: &mut Transaction<'_>, run: &str) -> Result<bool> {
    let until = i64::try_from(crate::storage::unix_timestamp()?)?.saturating_add(1);
    Ok(debit(tx, run, true, false, until).await? == Some(true))
}

/// Parent tasks::limits uses BEFORE its old unbounded-chat branch. Connector
/// sealed grant revalidation remains mandatory; counters never grant effects.
pub(crate) async fn reserve_shared_effect(
    database: &Database,
    run: &str,
    model: bool,
    record_reason: bool,
) -> Result<Option<bool>> {
    let mut tx = database.write_transaction().await?;
    let value = reserve_shared_effect_in(&mut tx, run, model, record_reason).await?;
    tx.commit().await?;
    Ok(value)
}

pub(crate) async fn reserve_shared_effect_in(
    tx: &mut Transaction<'_>,
    run: &str,
    model: bool,
    record_reason: bool,
) -> Result<Option<bool>> {
    let now = crate::storage::unix_timestamp()? as i64 + 1;
    let value = debit(tx, run, model, false, now).await?;
    if record_reason && value == Some(false) {
        if let Some((Ledger::Task, budget_run)) = ledger(tx, run).await? {
            let adjusted = now.saturating_sub(
                super::super::runs::questions::waiting_seconds_in(tx, &budget_run).await?,
            );
            let sql = if model {
                "update task_executions set limit_reason=coalesce(limit_reason,case when deadline<$2 then 'Elapsed-time limit reached' else 'Model-attempt limit reached' end) where run_id=$1 and (deadline<$2 or model_used>=model_limit)"
            } else {
                "update task_executions set limit_reason=coalesce(limit_reason,case when deadline<$2 then 'Elapsed-time limit reached' else 'Tool-call limit reached' end) where run_id=$1 and (deadline<$2 or tool_used>=tool_limit)"
            };
            sqlx::query(sql)
                .bind(&budget_run)
                .bind(adjusted)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    Ok(value)
}
pub(crate) async fn reserve(
    database: &Database,
    run: &str,
    seconds: u16,
    terminal: bool,
    now: i64,
) -> Result<bool> {
    let until = now
        .checked_add(i64::from(seconds))
        .ok_or_else(|| anyhow::anyhow!("Hook deadline overflow."))?;
    let mut tx = database.write_transaction().await?;
    let value = debit(&mut tx, run, false, terminal, until)
        .await?
        .unwrap_or(false);
    tx.commit().await?;
    Ok(value)
}
/// Recheck after reservation. Equality is allowed because the slot was debited.
pub(crate) async fn still_eligible(
    database: &Database,
    run: &str,
    terminal: bool,
    now: i64,
) -> Result<bool> {
    let mut tx = database.transaction().await?;
    let value = still_eligible_in(&mut tx, run, terminal, now).await?;
    tx.commit().await?;
    Ok(value)
}
/// A command already accepted by a run keeps its spent budget and current
/// principal checks, but has its own timeout and is not stopped with that run.
pub(crate) async fn job_eligible(database: &Database, run: &str) -> Result<bool> {
    let mut tx = database.transaction().await?;
    let Some((owner, budget_run)) = ledger(&mut tx, run).await? else {
        return Ok(false);
    };
    let sql = match owner {
        Ledger::Task => "select exists(select 1 from task_executions t join users u on u.id=t.principal_id where t.run_id=$1 and t.tool_used<=t.tool_limit and u.enabled=true and u.role='admin')",
        Ledger::Chat => "select exists(select 1 from accepted_settings_chat_effect_budgets t join users u on u.id=t.principal_id where t.run_id=$1 and t.tool_used<=t.tool_limit and u.enabled=true and u.role='admin')",
        Ledger::Connector => "select exists(select 1 from connector_work_admissions t join users u on u.id=json_extract(t.authority,'$.owner_id') where t.run_id=$1 and t.tool_used<=t.tool_limit and u.enabled=true and u.role='admin')",
    };
    let eligible = sqlx::query_scalar(sql)
        .bind(budget_run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    tx.rollback().await?;
    Ok(eligible)
}

/// Connector notification claim consumes the SAME writer, without a debit.
pub(crate) async fn still_eligible_in(
    tx: &mut Transaction<'_>,
    run: &str,
    terminal: bool,
    now: i64,
) -> Result<bool> {
    let Some((owner, budget_run)) = ledger(tx, run).await? else {
        return Ok(false);
    };
    ledger_eligible_in(tx, run, terminal, now, owner, &budget_run).await
}

async fn ledger_eligible_in(
    tx: &mut Transaction<'_>,
    run: &str,
    terminal: bool,
    now: i64,
    owner: Ledger,
    budget_run: &str,
) -> Result<bool> {
    let now = now
        .saturating_sub(super::super::runs::questions::waiting_seconds_in(tx, budget_run).await?);
    let sql = match owner {
        Ledger::Task=>"select exists(select 1 from task_executions t join agent_runs budget on budget.id=t.run_id join agent_runs r on r.id=$1 join agent_runs root on root.id=coalesce(r.root_run_id,r.id) join users u on u.id=t.principal_id where t.run_id=$4 and t.tool_used<=t.tool_limit and t.deadline>$2 and t.limit_reason is null and u.enabled=true and u.role='admin' and r.cancel_requested_at is null and root.cancel_requested_at is null and budget.cancel_requested_at is null and (r.lifecycle_status='running' or ($3=1 and r.lifecycle_status in ('completed','failed'))) and ((root.lifecycle_status in ('queued','running') or (r.id<>root.id and root.lifecycle_status='completed')) or ($3=1 and root.lifecycle_status in ('completed','failed'))))",
        Ledger::Connector=>"select exists(select 1 from connector_work_admissions t join agent_runs r on r.id=t.run_id join users u on u.id=json_extract(t.authority,'$.owner_id') where r.id=$1 and t.run_id=$4 and t.tool_used<=t.tool_limit and t.deadline>$2 and u.enabled=true and u.role='admin' and r.cancel_requested_at is null and (r.lifecycle_status='running' or ($3=1 and r.lifecycle_status in ('completed','failed'))))",
        Ledger::Chat=>"select exists(select 1 from accepted_settings_chat_effect_budgets t join agent_runs budget on budget.id=t.run_id join agent_runs r on r.id=$1 join agent_runs root on root.id=coalesce(r.root_run_id,r.id) join users u on u.id=t.principal_id where t.run_id=$4 and t.tool_used<=t.tool_limit and t.deadline>$2 and u.enabled=true and u.role='admin' and r.cancel_requested_at is null and root.cancel_requested_at is null and budget.cancel_requested_at is null and (r.lifecycle_status='running' or ($3=1 and r.lifecycle_status in ('completed','failed'))) and ((root.lifecycle_status in ('queued','running') or (r.id<>root.id and root.lifecycle_status='completed')) or ($3=1 and root.lifecycle_status in ('completed','failed'))))",
    };
    Ok(sqlx::query_scalar(sql)
        .bind(run)
        .bind(now)
        .bind(terminal)
        .bind(budget_run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

/// SDK sessions cannot count hidden HTTP attempts. Require the actual accepted
/// ledger to leave that dimension unlimited; keep its real tool/time limits.
pub(crate) async fn require_session_budget(database: &Database, run: &str) -> Result<()> {
    let mut tx = database.transaction().await?;
    require_session_budget_in(&mut tx, run).await
}

pub(crate) async fn require_session_budget_in(tx: &mut Transaction<'_>, run: &str) -> Result<()> {
    let (owner, budget_run) = ledger(tx, run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Accepted session limits unavailable."))?;
    let sql = match owner {
        Ledger::Task => "select model_limit from task_executions where run_id=$1",
        Ledger::Chat => {
            "select model_limit from accepted_settings_chat_effect_budgets where run_id=$1"
        }
        Ledger::Connector => "select model_limit from connector_work_admissions where run_id=$1",
    };
    let limit: i64 = sqlx::query_scalar(sql)
        .bind(budget_run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    ensure!(limit == i64::from(u32::MAX), "Claude Agent SDK hides individual inference requests and cannot enforce the accepted model-attempt limit. Choose the direct Claude API provider or explicitly configure an unlimited model-attempt allowance. Tool and elapsed limits are still enforced; no attempt was invented or debited.");
    Ok(())
}

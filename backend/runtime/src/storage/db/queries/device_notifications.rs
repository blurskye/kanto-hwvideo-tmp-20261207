//! One durable cursor; only settlement's existing writer creates publication facts.
use crate::{device_notifications::CursorReset, storage::db::Transaction};
use kanto_contracts::{
    device_notifications::NotificationPage,
    device_preferences::{CommittedNotification, NotificationKind},
    events::{AppEvent, ChangeDomain},
};
use sqlx::Row;

pub(crate) async fn authorize(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<()> {
    let enabled: Option<(bool,)> = sqlx::query_as("select enabled from users where id=$1")
        .bind(principal)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    anyhow::ensure!(
        enabled == Some((true,)),
        "Notification principal is unavailable."
    );
    Ok(())
}
#[cfg(test)]
async fn enqueue(
    tx: &mut Transaction<'_>,
    principal: &str,
    event: &str,
    kind: NotificationKind,
) -> anyhow::Result<()> {
    enqueue_for_run(tx, principal, event, kind, None).await
}

pub(crate) fn changed(tx: &mut Transaction<'_>, principal: &str) {
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Notifications,
        },
    );
}

fn valid_event_id(event: &str) -> bool {
    !event.is_empty() && event.len() <= 128 && !event.chars().any(char::is_control)
}

pub(crate) async fn enqueue_for_run(
    tx: &mut Transaction<'_>,
    principal: &str,
    event: &str,
    kind: NotificationKind,
    run: Option<&str>,
) -> anyhow::Result<()> {
    anyhow::ensure!(valid_event_id(event), "Invalid notification identity.");
    // Revoked/retired recipients do not acquire a delivery grant from terminal
    // publication. Skip them without preventing accepted work from settling.
    let inserted = sqlx::query(
        "insert into device_committed_notifications(
            principal_id,event_id,kind_json,run_id
         )
         select u.id,$2,$3,$4
         from users u
         where u.id=$1 and u.enabled=1
         on conflict(principal_id,event_id) do nothing",
    )
    .bind(principal)
    .bind(event)
    .bind(serde_json::to_string(&kind)?)
    .bind(run)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    if inserted != 0 {
        changed(tx, principal);
    }
    Ok(())
}
/// Parent's runs/lifecycle SQL owner calls INSIDE finish_agent_run_in_transaction
/// only after its conditional write won, before committing terminal/result/report.
/// Re-read the actual winning terminal and backend-captured principal; no sender
/// Principal is constructed and no private snapshot is exposed.
pub(crate) async fn publish_run_settlement(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<()> {
    let row:Option<(Option<String>,String)>=sqlx::query_as("select case when json_valid(r.request_json) then case when json_type(r.request_json,'$.execution_principal')='text' then json_extract(r.request_json,'$.execution_principal') end end,r.lifecycle_status from agent_runs r where r.id=$1")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?;
    let Some((Some(principal), state)) = row else {
        return Ok(());
    };
    use kanto_contracts::schedules::ScheduleOutcome;
    let state = match super::schedules::outcome_for_run_in(tx, run).await? {
        Some(outcome) if outcome.is_quiet() => return Ok(()),
        Some(ScheduleOutcome::Failed) => "failed",
        _ => state.as_str(),
    };
    match state {
        "completed" => {
            enqueue_for_run(
                tx,
                &principal,
                &format!("run-completed:{run}"),
                NotificationKind::Completion,
                Some(run),
            )
            .await?
        }
        "failed" => {
            enqueue_for_run(
                tx,
                &principal,
                &format!("run-failed:{run}"),
                NotificationKind::Failure,
                Some(run),
            )
            .await?
        }
        "cancelled" | "interrupted" => (),
        _ => return Ok(()),
    }
    // Operation ID alone is not scheduled lineage. Only the exact SAME accepted
    // owner/occurrence/run/capture and task intent may publish schedule results.
    let occurrences:Vec<(String,String)>=sqlx::query_as("select o.id,o.principal_id from prompt_schedule_occurrences o join schedule_effect_authority_captures c on c.occurrence_id=o.id and c.run_id=o.run_id and c.principal_id=o.principal_id join task_executions t on t.task_id=o.task_id and t.chat_id=o.chat_id and t.run_id=o.run_id and t.principal_id=o.principal_id and t.operation_id=o.operation_id and t.intent_hash=o.intent_hash where o.run_id=$1 and o.principal_id=$2 and o.state='submitted' and coalesce(o.outcome,'done') not in ('nothing_changed','skipped') order by o.sequence limit 33")
        .bind(run).bind(&principal).fetch_all(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        occurrences.len() <= 32,
        "Schedule notification bound exceeded."
    );
    for (id, owner) in occurrences {
        enqueue_for_run(
            tx,
            &owner,
            &format!("schedule-result:{id}"),
            NotificationKind::Schedule,
            Some(run),
        )
        .await?;
    }
    Ok(())
}
/// Schedule binding can commit AFTER a fast run terminal. Both publication
/// callsites join the same durable identities and deduplicate the factual result.
pub(crate) async fn publish_schedule_result_in(
    tx: &mut Transaction<'_>,
    occurrence: &str,
) -> anyhow::Result<()> {
    let row:Option<(String,String,String)>=sqlx::query_as("select o.principal_id,r.lifecycle_status,r.id from prompt_schedule_occurrences o join agent_runs r on r.id=o.run_id join schedule_effect_authority_captures c on c.occurrence_id=o.id and c.run_id=r.id and c.principal_id=o.principal_id join task_executions t on t.task_id=o.task_id and t.chat_id=o.chat_id and t.run_id=r.id and t.principal_id=o.principal_id and t.operation_id=o.operation_id and t.intent_hash=o.intent_hash where o.id=$1 and o.state='submitted' and coalesce(o.outcome,'done') not in ('nothing_changed','skipped')")
        .bind(occurrence).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((principal, state, run)) = row {
        if ["completed", "failed", "cancelled", "interrupted"].contains(&state.as_str()) {
            enqueue_for_run(
                tx,
                &principal,
                &format!("schedule-result:{occurrence}"),
                NotificationKind::Schedule,
                Some(&run),
            )
            .await?;
        }
    }
    Ok(())
}
pub(crate) async fn page(
    tx: &mut Transaction<'_>,
    principal: &str,
    runtime: &str,
    after: Option<u64>,
    limit: u16,
) -> anyhow::Result<NotificationPage> {
    anyhow::ensure!(
        (1..=32).contains(&limit)
            && !runtime.is_empty()
            && runtime.len() <= 128
            && !runtime.chars().any(char::is_control),
        "Invalid notification page."
    );
    // Defense in depth for internal readers: a query is not a grant. Ingress
    // still must supply its VERIFIED current caller/session/runtime scope.
    authorize(tx, principal).await?;
    let (baseline,): (i64,) = sqlx::query_as(
        "select coalesce(max(cursor),0) from device_committed_notifications where principal_id=$1",
    )
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let baseline = u64::try_from(baseline)?;
    if after.is_some_and(|after| after > baseline) {
        return Err(CursorReset.into());
    }
    let open_requests = sqlx::query(
        "select n.event_id from device_committed_notifications n
        left join agent_runs r on r.id=n.run_id and r.lifecycle_status='running'
        where n.principal_id=$1
        and ((n.kind_json='\"sign_in\"' and exists(
            select 1 from provider_accounts a left join provider_account_scopes s on s.account_id=a.id
            join users u on u.id=n.principal_id and u.role='admin' and u.enabled=true
            where a.id=substr(n.event_id,9) and a.enabled=true and s.account_id is null))
        or (n.kind_json='\"question\"' and exists(
            select 1 from pending_questions q where q.id=substr(n.event_id,10) and q.run_id=r.id and q.status='pending'))
        or (n.kind_json='\"bot_ask\"' and exists(
            select 1 from bot_asks a where a.id=substr(n.event_id,9) and a.run_id=r.id and a.answer is null)))",
    )
    .bind(principal)
    .fetch_all(&mut **tx.transaction_mut())
    .await?
    .into_iter()
    .filter_map(|row| match row.try_get::<String, _>("event_id") {
        Ok(id) if valid_event_id(&id) => Some(id),
        _ => {
            tracing::warn!("Skipping an invalid stored open notification request");
            None
        }
    })
    .collect();
    let mut page = NotificationPage {
        open_requests,
        runtime_id: runtime.into(),
        baseline,
        next: baseline,
        more: false,
        events: vec![],
    };
    if let Some(after) = after {
        let rows = sqlx::query(
            "select n.cursor,n.event_id,n.kind_json
             from device_committed_notifications n
             where n.principal_id=$1 and n.cursor>$2 order by n.cursor limit $3",
        )
        .bind(principal)
        .bind(after as i64)
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        page.more = rows.len() > usize::from(limit);
        page.next = after;
        for row in rows.into_iter().take(usize::from(limit)) {
            let cursor = u64::try_from(row.try_get::<i64, _>("cursor")?)?;
            page.next = cursor;
            let (Ok(event_id), Ok(json)) = (
                row.try_get::<String, _>("event_id"),
                row.try_get::<String, _>("kind_json"),
            ) else {
                tracing::warn!(cursor, "Skipping an invalid stored notification");
                continue;
            };
            let kind = if json.len() <= 64 && valid_event_id(&event_id) {
                serde_json::from_str(&json).ok()
            } else {
                None
            };
            let Some(kind) = kind else {
                tracing::warn!(cursor, "Skipping an invalid stored notification");
                continue;
            };
            page.events.push(CommittedNotification {
                event_id,
                cursor,
                kind,
            });
        }
        if !page.more {
            page.next = baseline;
        }
    }
    Ok(page)
}
#[cfg(test)]
mod tests;

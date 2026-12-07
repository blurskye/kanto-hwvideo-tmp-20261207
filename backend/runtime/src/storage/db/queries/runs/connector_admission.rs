//! Connector ordinary-chat acceptance participates in the SAME run writer.
//! This is an admission/budget ledger, not another dispatcher or agent loop.
use crate::{identity::connector_delegation::DelegatedAuthority, storage::db::Transaction};

pub(crate) struct AcceptedEvent {
    pub run_id: String,
    pub chat_id: i64,
    pub intent_hash: String,
}
pub(crate) async fn accepted(
    tx: &mut Transaction<'_>,
    event: &str,
) -> anyhow::Result<Option<AcceptedEvent>> {
    let row: Option<(String,i64,String)> = sqlx::query_as("select a.run_id,a.chat_id,a.intent_hash from connector_work_admissions a join agent_runs r on r.id=a.run_id where a.event_id=$1")
        .bind(event).fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(row.map(|r| AcceptedEvent {
        run_id: r.0,
        chat_id: r.1,
        intent_hash: r.2,
    }))
}
pub(crate) async fn conversation_busy(tx: &mut Transaction<'_>, key: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from connector_conversations c join agent_runs r on r.chat_id=c.chat_id where c.conversation_key=$1 and r.lifecycle_status in ('queued','running','cancelling'))")
        .bind(key).fetch_one(&mut **tx.transaction_mut()).await?)
}
pub(crate) async fn isolated_chat(
    tx: &mut Transaction<'_>,
    authority: &DelegatedAuthority,
) -> anyhow::Result<Option<i64>> {
    let row: Option<(i64,Option<String>,Option<i64>)> = sqlx::query_as("select c.id,(select cb.bot_id from chat_bots cb where cb.chat_id=c.id order by cb.position,cb.bot_id limit 1),c.project_id from connector_conversations t join chats c on c.id=t.chat_id where t.conversation_key=$1 and t.connection_id=$2 and t.binding_revision=$3")
        .bind(&authority.conversation_key).bind(&authority.connection_id).bind(authority.binding_revision).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((chat, bot, project)) = row {
        let expected_project = project_for_directory(
            tx,
            &authority.owner_id,
            authority.restrictions.project_directory_id.as_deref(),
        )
        .await?;
        anyhow::ensure!(
            bot.as_deref() == Some(authority.bot_id.as_str()) && project == expected_project,
            "External thread changed Bot/project identity; no unrelated history was admitted."
        );
        Ok(Some(chat))
    } else {
        Ok(None)
    }
}
pub(crate) async fn thread_current(
    tx: &mut Transaction<'_>,
    authority: &DelegatedAuthority,
    chat: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from connector_conversations t join chats c on c.id=t.chat_id where t.chat_id=$1 and t.conversation_key=$2 and t.connection_id=$3 and t.binding_revision=$4 and (select cb.bot_id from chat_bots cb where cb.chat_id=c.id order by cb.position,cb.bot_id limit 1)=$5 and (($6 is null and c.project_id is null) or exists(select 1 from project_directories d join workspaces w on w.id=d.directory_id join projects p on p.id=d.project_id left join project_owners o on o.project_id=p.id where d.project_id=c.project_id and d.directory_id=$6 and d.principal_id=$7 and w.principal_id=$7 and (o.principal_id is null or o.principal_id=$7))))")
        .bind(chat).bind(&authority.conversation_key).bind(&authority.connection_id).bind(authority.binding_revision).bind(&authority.bot_id)
        .bind(&authority.restrictions.project_directory_id).bind(&authority.owner_id).fetch_one(&mut **tx.transaction_mut()).await?)
}
pub(crate) async fn project_for_directory(
    tx: &mut Transaction<'_>,
    owner: &str,
    directory: Option<&str>,
) -> anyhow::Result<Option<i64>> {
    let Some(directory) = directory else {
        return Ok(None);
    };
    let project: Option<i64> = sqlx::query_scalar("select d.project_id from project_directories d join workspaces w on w.id=d.directory_id join projects p on p.id=d.project_id left join project_owners o on o.project_id=p.id where d.directory_id=$1 and d.principal_id=$2 and w.principal_id=$2 and (o.principal_id is null or o.principal_id=$2)")
        .bind(directory).bind(owner).fetch_optional(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        project.is_some(),
        "Explicit delegated project directory has no current authorized project record."
    );
    Ok(project)
}
pub(crate) async fn record_acceptance(
    tx: &mut Transaction<'_>,
    authority: &DelegatedAuthority,
    hash: &str,
    run: &str,
    chat: i64,
    deadline: i64,
) -> anyhow::Result<()> {
    sqlx::query("insert into connector_work_admissions(event_id,intent_hash,run_id,chat_id,authority,model_limit,tool_limit,deadline) values($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(&authority.event_id).bind(hash).bind(run).bind(chat).bind(serde_json::to_string(authority)?)
        .bind(i64::from(authority.restrictions.limits.model_attempts)).bind(i64::from(authority.restrictions.limits.tool_calls)).bind(deadline)
        .execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("insert into connector_conversations(conversation_key,connection_id,binding_revision,chat_id) values($1,$2,$3,$4) on conflict(conversation_key) do nothing")
        .bind(&authority.conversation_key).bind(&authority.connection_id).bind(authority.binding_revision).bind(chat).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("insert into connector_reply_captures(run_id,after_message_id) select $1,coalesce(max(id),0) from messages where chat_id=$2")
        .bind(run).bind(chat).execute(&mut **tx.transaction_mut()).await?;
    let retained: i64 =
        sqlx::query_scalar("select chat_id from connector_conversations where conversation_key=$1")
            .bind(&authority.conversation_key)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        retained == chat,
        "External thread admission collided with a different conversation."
    );
    Ok(())
}
/// Bounded seek discovery by the existing connector daemon effect owner. It
/// cannot discover/adopt an ordinary run without the original accepted ledger.
pub(crate) async fn recovery_page(
    database: &crate::storage::db::Database,
    after: &str,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar("select a.run_id from connector_work_admissions a join agent_runs r on r.id=a.run_id and r.chat_id=a.chat_id where a.run_id>$1 and r.lifecycle_status in ('queued','running','cancelling') order by a.run_id limit 32")
        .bind(after).fetch_all(database.pool()).await?)
}

pub(crate) struct BoundAdmission {
    pub authority: DelegatedAuthority,
    pub chat_id: i64,
    pub deadline: i64,
    pub active: bool,
    pub stopped: bool,
}
pub(crate) async fn bound(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<BoundAdmission>> {
    let row: Option<(String,i64,i64,String,Option<i64>)> = sqlx::query_as("select a.authority,a.chat_id,a.deadline,r.lifecycle_status,r.cancel_requested_at from connector_work_admissions a join agent_runs r on r.id=a.run_id and r.chat_id=a.chat_id where a.run_id=$1")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|r| {
        Ok(BoundAdmission {
            authority: serde_json::from_str(&r.0)?,
            chat_id: r.1,
            deadline: r.2,
            active: matches!(r.3.as_str(), "queued" | "running"),
            stopped: r.4.is_some()
                || matches!(r.3.as_str(), "cancelling" | "cancelled" | "interrupted"),
        })
    })
    .transpose()
}
/// Called by ordinary local admission before continuing ANY existing chat.
/// Connector threads have separate ingress; knowing a chat ID is not consent
/// to expose its private history or strip its stored delegated authority.
pub(crate) async fn chat_is_connector(tx: &mut Transaction<'_>, chat: i64) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from connector_conversations where chat_id=$1)")
            .bind(chat)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}
pub(crate) async fn required_hooks_apply(
    tx: &mut Transaction<'_>,
    authority: &DelegatedAuthority,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from hook_definitions where principal_id=$1 and enabled=1 and retired=0 and (scope_kind='machine' or (scope_kind='bot' and scope_id=$2) or (scope_kind='project' and scope_id=$3)) and json_extract(payload,'$.draft.failure_policy')='required' and json_extract(payload,'$.draft.event') in ('before_run','before_tool','before_success'))")
        .bind(&authority.owner_id)
        .bind(&authority.bot_id)
        .bind(&authority.restrictions.project_directory_id)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

#[derive(Clone, Copy)]
pub(crate) enum BudgetEffect {
    Model,
    Tool,
}
pub(crate) async fn reserve(
    tx: &mut Transaction<'_>,
    run: &str,
    effect: BudgetEffect,
    now: i64,
) -> anyhow::Result<bool> {
    // Closed static queries; counters reserve before dispatch, not on success.
    // A failed/uncertain effect retains its cost. Recovery never resets limits.
    let sql = match effect {
        BudgetEffect::Model => "update connector_work_admissions set model_used=model_used+1 where run_id=$1 and model_used<model_limit and deadline>$2 and exists(select 1 from agent_runs r where r.id=$1 and r.lifecycle_status='running' and r.cancel_requested_at is null)",
        BudgetEffect::Tool => "update connector_work_admissions set tool_used=tool_used+1 where run_id=$1 and tool_used<tool_limit and deadline>$2 and exists(select 1 from agent_runs r where r.id=$1 and r.lifecycle_status='running' and r.cancel_requested_at is null)",
    };
    Ok(sqlx::query(sql)
        .bind(run)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected()
        == 1)
}

/// Terminal delegated runs with an original acceptance boundary. Failed runs
/// get a fixed notice, never provider errors or partial output.
pub(crate) async fn completed_replies(
    database: &crate::storage::db::Database,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar("select c.run_id from connector_reply_captures c join connector_work_admissions a on a.run_id=c.run_id join agent_runs r on r.id=c.run_id where r.lifecycle_status in ('completed','failed') and r.cancel_requested_at is null and c.delivery_id is null and c.blocked_reason is null order by c.run_id limit 32")
        .fetch_all(database.pool()).await?)
}
pub(crate) async fn record_reply_delivery(
    tx: &mut Transaction<'_>,
    run: &str,
    id: &str,
) -> anyhow::Result<()> {
    sqlx::query("update connector_reply_captures set delivery_id=$2,text=null where run_id=$1 and text is not null and delivery_id is null")
        .bind(run).bind(id).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn block_reply(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<()> {
    sqlx::query("update connector_reply_captures set text=null,blocked_reason='Reply admission/output is unconfirmed or unavailable. Existing delivery receipts remain authoritative; no automatic replay.' where run_id=$1 and delivery_id is null")
        .bind(run).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn capture_reply(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<String>> {
    let row: Option<(i64,Option<i64>,Option<String>,i64,String)> = sqlx::query_as("select c.after_message_id,c.message_id,c.text,r.chat_id,r.lifecycle_status from connector_reply_captures c join connector_work_admissions a on a.run_id=c.run_id join agent_runs r on r.id=c.run_id and r.chat_id=a.chat_id where c.run_id=$1 and c.delivery_id is null and c.blocked_reason is null and r.lifecycle_status in ('completed','failed') and r.cancel_requested_at is null")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?;
    let Some((after, _message, text, chat, state)) = row else {
        return Ok(None);
    };
    if text.is_some() {
        return Ok(text);
    }
    if state == "failed" {
        let text = "The Bot couldn't finish this request. Open its chat in Kanto for details.";
        // A failure notice has no assistant message; retain only its fixed text.
        sqlx::query("update connector_reply_captures set text=$2 where run_id=$1 and text is null")
            .bind(run)
            .bind(text)
            .execute(&mut **tx.transaction_mut())
            .await?;
        return Ok(Some(text.into()));
    }
    // A later ordinary turn can already exist. The next user boundary excludes
    // it, even if this completed reply is enqueued only after restart.
    let next_user: Option<i64> = sqlx::query_scalar(
        "select min(id) from messages where chat_id=$1 and role='user' and steered=false and id>$2",
    )
    .bind(chat)
    .bind(after)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let response: Option<(i64,String)> = sqlx::query_as("select id,content from messages where chat_id=$1 and role='assistant' and id>$2 and ($3 is null or id<$3) order by id desc limit 1")
        .bind(chat).bind(after).bind(next_user).fetch_optional(&mut **tx.transaction_mut()).await?;
    let Some((id, text)) = response else {
        sqlx::query("update connector_reply_captures set blocked_reason='The Bot finished without an answer.' where run_id=$1 and delivery_id is null")
            .bind(run).execute(&mut **tx.transaction_mut()).await?;
        return Ok(None);
    };
    anyhow::ensure!(
        !text.trim().is_empty() && text.len() <= 512 * 1024,
        "Completed connector canonical reply is empty or exceeds its capture bound."
    );
    sqlx::query("update connector_reply_captures set message_id=$2,text=$3 where run_id=$1 and message_id is null")
        .bind(run).bind(id).bind(&text).execute(&mut **tx.transaction_mut()).await?;
    Ok(Some(text))
}

#[cfg(test)]
pub(crate) mod tests;

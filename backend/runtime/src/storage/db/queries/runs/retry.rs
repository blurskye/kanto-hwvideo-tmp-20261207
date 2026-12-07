//! Canonical turn and retry receipt reads and writes inside chat admission.
use super::observation::{VISIBLE_RUN_FROM, VISIBLE_RUN_WHERE};
use crate::storage::db::{Database, Transaction};
use kanto_contracts::attachments::StoredAttachment;
use kanto_contracts::conversations::transcript::FailedRunNotice;
use kanto_contracts::runs::{
    submissions::{RetryReceipt, RetryRequest},
    StartedAgentRun,
};

const FAILED_ROOT: &str = "r.lifecycle_status='failed' and r.depth=0 and r.parent_run_id is null";
const NOT_USAGE_LIMIT: &str = "not exists(select 1 from agent_run_events e where e.run_id=r.id
    and json_extract(e.event_json,'$.type')='run_failed'
    and json_extract(e.event_json,'$.stop.type')='usage_limit')";
const NO_SUCCESSOR: &str = "not exists(select 1 from agent_runs newer where newer.chat_id=r.chat_id
    and newer.parent_run_id is null and newer.rowid>r.rowid)
    and not exists(select 1 from run_retry_receipts retry where retry.source_run_id=r.id)";
const RETRYABLE: &str = "r.previous_run_id is null
    and not exists(select 1 from task_executions t where t.chat_id=r.chat_id or t.run_id=r.id)
    and not exists(select 1 from connector_conversations t where t.chat_id=r.chat_id)
    and not exists(select 1 from agent_run_events e where e.run_id=r.id
        and json_extract(e.event_json,'$.outcome')='unknown')";
const USER_TURN: &str =
    "m.id=r.user_turn_message_id and m.chat_id=r.chat_id and m.role='user' and not m.steered";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SourceTurn {
    pub snapshot: String,
    pub message_id: i64,
    pub prompt: String,
    pub attachments: Vec<StoredAttachment>,
}

pub(crate) async fn source(
    tx: &mut Transaction<'_>,
    owner: &str,
    request: &RetryRequest,
) -> anyhow::Result<Option<SourceTurn>> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "select r.request_json,m.id,m.content,m.attachments_json from {VISIBLE_RUN_FROM}
        join messages m on {USER_TURN}
        where r.id=$2 and r.chat_id=$3 and {VISIBLE_RUN_WHERE}
            and {FAILED_ROOT} and {NOT_USAGE_LIMIT} and {NO_SUCCESSOR} and {RETRYABLE}"
    ));
    let row: Option<(String, i64, String, Option<String>)> = sql
        .build_query_as()
        .bind(owner)
        .bind(&request.source_run_id)
        .bind(request.chat_id)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    row.map(|(snapshot, message_id, prompt, attachments)| {
        Ok(SourceTurn {
            snapshot,
            message_id,
            prompt,
            attachments: attachments
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
        })
    })
    .transpose()
}

/// Project only the linked error, not other error rows in the same chat.
pub(crate) async fn transcript_notice(
    database: &Database,
    principal: &str,
    chat: i64,
    message: i64,
) -> anyhow::Result<Option<FailedRunNotice>> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "select r.id,m.id is not null and ({RETRYABLE}),substr(r.error,1,{read}) from {VISIBLE_RUN_FROM}
         left join messages m on {USER_TURN}
         where r.terminal_message_id=$2 and r.chat_id=$3 and {VISIBLE_RUN_WHERE}
             and {FAILED_ROOT} and {NOT_USAGE_LIMIT} and {NO_SUCCESSOR}",
        read = crate::runs::failure::READ_CHARS
    ));
    let row: Option<(String, bool, Option<String>)> = sql
        .build_query_as()
        .bind(principal)
        .bind(message)
        .bind(chat)
        .fetch_optional(database.pool())
        .await?;
    let Some((run_id, retry_allowed, error)) = row else {
        return Ok(None);
    };
    let scrubber = crate::runs::failure::scrubber(database).await;
    Ok(Some(FailedRunNotice {
        run_id,
        retry_allowed,
        reason: crate::runs::failure::reason(scrubber.as_ref(), error.as_deref()),
    }))
}

pub(crate) async fn record_user_turn(
    tx: &mut Transaction<'_>,
    run: &str,
    message: i64,
) -> anyhow::Result<()> {
    sqlx::query("update agent_runs set user_turn_message_id=$2 where id=$1")
        .bind(run)
        .bind(message)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn receipt(
    tx: &mut Transaction<'_>,
    owner: &str,
    request: &RetryRequest,
) -> anyhow::Result<Option<RetryReceipt>> {
    let row: Option<(String, i64, String, String)> = sqlx::query_as(
        "select source_run_id,chat_id,run_id,title from run_retry_receipts where runtime_id=$1 and principal_id=$2 and operation_id=$3",
    ).bind(&request.runtime_id).bind(owner).bind(&request.operation_id)
     .fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(
        row.map(|(source_run_id, chat_id, run_id, title)| RetryReceipt {
            request: RetryRequest {
                source_run_id,
                chat_id,
                ..request.clone()
            },
            run: StartedAgentRun {
                run_id,
                chat_id,
                title,
            },
        }),
    )
}

pub(crate) async fn record(
    tx: &mut Transaction<'_>,
    owner: &str,
    request: &RetryRequest,
    run: &StartedAgentRun,
) -> anyhow::Result<()> {
    sqlx::query("insert into run_retry_receipts(runtime_id,principal_id,operation_id,source_run_id,chat_id,run_id,title)
        values($1,$2,$3,$4,$5,$6,$7)")
        .bind(&request.runtime_id).bind(owner).bind(&request.operation_id)
        .bind(&request.source_run_id).bind(request.chat_id).bind(&run.run_id).bind(&run.title)
        .execute(&mut **tx.transaction_mut()).await?;
    super::super::live::announce_run_in(tx, &run.run_id).await?;
    tx.publish(
        owner,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Sidebar,
        },
    );
    tx.touch(owner);
    Ok(())
}

pub(crate) async fn current_inputs(
    tx: &mut Transaction<'_>,
    owner: &str,
    chat: i64,
    project: Option<&str>,
    bot: Option<(&str, i64)>,
    attachments: &[StoredAttachment],
) -> anyhow::Result<bool> {
    let (bot_id, rev) = bot.unzip();
    let valid: bool = sqlx::query_scalar(
        "select exists(select 1 from chats c where c.id=$1
            and (c.project_id is null or exists(select 1 from project_directories d
                where d.project_id=c.project_id and d.directory_id=$3 and d.principal_id=$2))
            and ($4 is null or exists(select 1 from bots b join chat_bots cb on cb.bot_id=b.id
                where cb.chat_id=$1 and b.id=$4 and b.principal_id=$2 and b.revision=$5)))",
    )
    .bind(chat)
    .bind(owner)
    .bind(project)
    .bind(bot_id)
    .bind(rev)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !valid {
        return Ok(false);
    }
    for file in attachments {
        let valid: bool = sqlx::query_scalar(
            "select exists(select 1 from attachment_scopes s join attachments a on a.id=s.id
                where s.id=$1 and s.principal_id=$2 and s.workspace_id=$3 and not s.retired
                and (s.chat_id is null or s.chat_id=$4))",
        )
        .bind(&file.id)
        .bind(owner)
        .bind(project)
        .bind(chat)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        if !valid {
            return Ok(false);
        }
    }
    Ok(true)
}

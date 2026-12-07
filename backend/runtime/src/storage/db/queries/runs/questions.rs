//! Durable user questions and their run events share the same writer.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::runs::{questions::*, AgentEvent};

type Row = (
    String,
    i64,
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<i64>,
    String,
    Option<String>,
);
fn decode(r: Row) -> anyhow::Result<PendingQuestion> {
    Ok(PendingQuestion {
        id: r.0,
        chat_id: r.1,
        run_id: r.2,
        tool_call_id: r.3,
        questions: serde_json::from_str(&r.4)?,
        handoff: r.9.map(|json| serde_json::from_str(&json)).transpose()?,
        created_at: r.5,
        answers: r.6.map(|s| serde_json::from_str(&s)).transpose()?,
        answered_at: r.7,
        status: match r.8.as_str() {
            "pending" => QuestionStatus::Pending,
            "answered" => QuestionStatus::Answered,
            "dismissed" => QuestionStatus::Dismissed,
            "cancelled" => QuestionStatus::Cancelled,
            _ => anyhow::bail!("Invalid question status."),
        },
    })
}

pub(crate) async fn eligible_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from agent_runs r join run_original_authority_bindings b on b.run_id=r.id join run_original_authority_roots a on a.run_id=b.source_run_id where r.id=$1 and r.parent_run_id is null and r.depth=0 and r.lifecycle_status='running' and r.cancel_requested_at is null and a.origin in ('session','device') and json_extract(r.request_json,'$.connector_delegation') is null)")
        .bind(run).fetch_one(&mut **tx.transaction_mut()).await?)
}
pub(crate) async fn eligible(database: &Database, run: &str) -> anyhow::Result<bool> {
    eligible_in(&mut database.transaction().await?, run).await
}
pub(crate) async fn load_in(
    tx: &mut Transaction<'_>,
    id: &str,
) -> anyhow::Result<Option<PendingQuestion>> {
    let row: Option<Row> = sqlx::query_as("select id,chat_id,run_id,tool_call_id,questions_json,created_at,answer_json,answered_at,status,handoff_json from pending_questions where id=$1")
        .bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(decode).transpose()
}
pub(crate) async fn for_call(
    database: &Database,
    run: &str,
    call: &str,
) -> anyhow::Result<Option<PendingQuestion>> {
    for_call_in(&mut database.transaction().await?, run, call).await
}

pub(crate) async fn for_call_in(
    tx: &mut Transaction<'_>,
    run: &str,
    call: &str,
) -> anyhow::Result<Option<PendingQuestion>> {
    let row: Option<Row> = sqlx::query_as("select id,chat_id,run_id,tool_call_id,questions_json,created_at,answer_json,answered_at,status,handoff_json from pending_questions where run_id=$1 and tool_call_id=$2")
        .bind(run).bind(call).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(decode).transpose()
}

pub(crate) async fn pending_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Vec<PendingQuestion>> {
    let rows: Vec<Row> = sqlx::query_as("select id,chat_id,run_id,tool_call_id,questions_json,created_at,answer_json,answered_at,status,handoff_json from pending_questions where run_id=$1 and status='pending' order by created_at,id")
        .bind(run).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter().map(decode).collect()
}
/// A pending question with the bot and project directory of the run that asked it.
pub(crate) struct Waiting {
    pub question: PendingQuestion,
    pub bot_id: Option<String>,
    pub project_id: Option<String>,
}

/// Every unanswered question of a running run the principal may observe, across
/// chats, oldest first. Answering stays with `runs::questions::answer`.
pub(crate) async fn pending_for_principal(
    database: &Database,
    principal: &str,
    limit: i64,
) -> anyhow::Result<Vec<Waiting>> {
    let mut sql = sqlx::QueryBuilder::new("select q.id,q.chat_id,q.run_id,q.tool_call_id,q.questions_json,q.created_at,q.answer_json,q.answered_at,q.status,q.handoff_json,coalesce(json_extract(r.request_json,'$.bot_id'),(select cb.bot_id from chat_bots cb where cb.chat_id=c.id order by cb.position,cb.bot_id limit 1)),json_extract(r.request_json,'$.workspace_id') from pending_questions q join agent_runs r on r.id=q.run_id join chats c on c.id=r.chat_id join users u on u.id=$1 and u.enabled=true and u.role='admin' where q.status='pending' and r.lifecycle_status='running' and ");
    sql.push(super::observation::VISIBLE_RUN_WHERE)
        .push(" order by q.created_at,q.id limit $2");
    let rows: Vec<WaitingRow> = sql
        .build_query_as()
        .bind(principal)
        .bind(limit)
        .fetch_all(database.pool())
        .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Waiting {
                question: decode((r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9))?,
                bot_id: r.10,
                project_id: r.11,
            })
        })
        .collect()
}
type WaitingRow = (
    String,
    i64,
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<i64>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(crate) async fn insert_in(tx: &mut Transaction<'_>, q: &PendingQuestion) -> anyhow::Result<()> {
    anyhow::ensure!(
        eligible_in(tx, &q.run_id).await?,
        "Only a person-started root chat run can ask the user."
    );
    super::original_authority::require_current_local_in(tx, &q.run_id).await?;
    let inserted = sqlx::query("insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,status,handoff_json) select $1,$2,$3,$4,$5,$6,'pending',$7 from agent_runs where id=$3 and chat_id=$2")
        .bind(&q.id).bind(q.chat_id).bind(&q.run_id).bind(&q.tool_call_id)
        .bind(serde_json::to_string(&q.questions)?).bind(q.created_at).bind(q.handoff.map(|target| serde_json::to_string(&target)).transpose()?)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(inserted == 1, "Question belongs to another chat.");
    let principal: Option<String> = sqlx::query_scalar(
        "select json_extract(request_json,'$.execution_principal') from agent_runs where id=$1",
    )
    .bind(&q.run_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if let Some(principal) = principal {
        tx.touch(&principal);
        crate::storage::db::queries::device_notifications::enqueue_for_run(
            tx,
            &principal,
            &format!("question:{}", q.id),
            kanto_contracts::device_preferences::NotificationKind::Question,
            Some(&q.run_id),
        )
        .await?;
    }
    super::events::append_in(
        tx,
        &q.run_id,
        AgentEvent::QuestionUpdated {
            question: q.clone(),
        },
    )
    .await
}
pub(crate) enum Resolution {
    Answered(Vec<Vec<String>>),
    Dismissed,
    Cancelled,
}

pub(crate) async fn finish_in(
    tx: &mut Transaction<'_>,
    q: &mut PendingQuestion,
    resolution: Resolution,
) -> anyhow::Result<()> {
    let now = crate::storage::unix_timestamp()? as i64;
    let (status, stored_status, answers) = match resolution {
        Resolution::Answered(answers) => (QuestionStatus::Answered, "answered", Some(answers)),
        Resolution::Dismissed => (QuestionStatus::Dismissed, "dismissed", None),
        Resolution::Cancelled => (QuestionStatus::Cancelled, "cancelled", None),
    };
    let changed = sqlx::query("update pending_questions set answer_json=$2,answered_at=$3,status=$4 where id=$1 and status='pending'")
        .bind(&q.id).bind(answers.as_ref().map(serde_json::to_string).transpose()?)
        .bind(now).bind(stored_status).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Question was already answered or cancelled.");
    q.status = status;
    q.answers = answers;
    q.answered_at = Some(now);
    if let Some(owner) = crate::storage::db::queries::live::run_owner_in(tx, &q.run_id).await? {
        tx.touch(&owner);
        crate::storage::db::queries::device_notifications::changed(tx, &owner);
    }
    super::events::append_in(
        tx,
        &q.run_id,
        AgentEvent::QuestionUpdated {
            question: q.clone(),
        },
    )
    .await
}

/// Subtract human waiting from elapsed time without changing accepted limits.
pub(crate) async fn waiting_seconds_in(
    tx: &mut Transaction<'_>,
    budget_run: &str,
) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("with recursive attempts(id) as (select $1 union select r.previous_run_id from agent_runs r join attempts a on r.id=a.id where r.previous_run_id is not null union select r.id from agent_runs r join attempts a on r.previous_run_id=a.id), tree(id) as (select id from attempts union select r.id from agent_runs r join tree on r.parent_run_id=tree.id), waits(started,ended) as (select created_at,coalesce(answered_at,unixepoch()) from pending_questions where run_id in (select id from attempts) union all select created_at,coalesce(answered_at,unixepoch()) from bot_asks where run_id in (select id from tree)), spans as (select started, ended, max(ended) over (order by started,ended rows between unbounded preceding and 1 preceding) as previous_end from waits) select coalesce(sum(max(0,ended-max(started,coalesce(previous_end,started)))),0) from spans")
        .bind(budget_run).fetch_one(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn cancel_run(database: &Database, run: &str) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    for mut question in pending_in(&mut tx, run).await? {
        finish_in(&mut tx, &mut question, Resolution::Cancelled).await?;
    }
    tx.commit().await
}

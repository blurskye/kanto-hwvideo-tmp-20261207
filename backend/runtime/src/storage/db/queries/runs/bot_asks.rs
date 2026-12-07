use super::{events, observation};
use crate::storage::db::{queries::live, Database, Transaction};
use kanto_contracts::{
    bots::{BotAsk, BotAskAnswer, BotScope, ToolWaiting},
    runs::AgentEvent,
};

type Row = (
    String,
    String,
    String,
    i64,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<bool>,
    i64,
    Option<String>,
);
macro_rules! select_asks {
    ($($tail:literal),+) => {
        concat!("select a.id,a.run_id,a.bot_id,a.chat_id,a.call_id,a.scope,a.action,a.command,a.command_truncated,a.created_at,a.answer", $($tail),+)
    };
}

fn decode(r: Row) -> anyhow::Result<BotAsk> {
    let (
        id,
        run_id,
        bot_id,
        chat_id,
        call_id,
        scope,
        action,
        command,
        command_truncated,
        created_at,
        answer,
    ) = r;
    Ok(BotAsk {
        id,
        run_id,
        bot_id,
        chat_id,
        call_id,
        action,
        command,
        command_truncated,
        created_at,
        scope: BotScope::from_key(&scope)
            .ok_or_else(|| anyhow::anyhow!("Unknown bot ask scope."))?,
        answer: match answer.as_deref() {
            None => None,
            Some("allowed") => Some(BotAskAnswer::Allowed),
            Some("denied_by_you") => Some(BotAskAnswer::DeniedByYou),
            Some("stopped") => Some(BotAskAnswer::Stopped),
            _ => anyhow::bail!("Unknown bot ask answer."),
        },
    })
}

pub(crate) async fn load_in(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<Option<BotAsk>> {
    let row: Option<Row> = sqlx::query_as(select_asks!(" from bot_asks a where a.id=$1"))
        .bind(id)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    row.map(decode).transpose()
}

pub(crate) async fn find_in(
    tx: &mut Transaction<'_>,
    run: &str,
    call: Option<&str>,
    scope: &BotScope,
) -> anyhow::Result<Option<BotAsk>> {
    let row: Option<Row> = sqlx::query_as(select_asks!(
        " from bot_asks a where a.run_id=$1 and a.scope=$2 and
         coalesce(case when a.scope not like 'secret:%' then a.call_id end,'')=$3"
    ))
    .bind(run)
    .bind(scope.key())
    .bind(if matches!(scope, BotScope::Secret(_)) {
        ""
    } else {
        call.unwrap_or_default()
    })
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    row.map(decode).transpose()
}

/// The request a project ask waits on instead of adding one: this run's own
/// earlier Deny first, else an open request from the same bot for the same
/// project in any running run. One open request per bot and project.
pub(crate) async fn standing_in(
    tx: &mut Transaction<'_>,
    run: &str,
    bot: &str,
    scope: &BotScope,
) -> anyhow::Result<Option<BotAsk>> {
    let row: Option<Row> = sqlx::query_as(select_asks!(
        " from bot_asks a join agent_runs r on r.id=a.run_id where a.bot_id=$2 and a.scope=$3 and
         ((a.run_id=$1 and a.answer='denied_by_you')
          or (a.answer is null and r.lifecycle_status='running' and r.cancel_requested_at is null))
         order by a.answer is null,a.created_at,a.id limit 1"
    ))
    .bind(run)
    .bind(bot)
    .bind(scope.key())
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    row.map(decode).transpose()
}

pub(crate) async fn insert_in(tx: &mut Transaction<'_>, ask: &BotAsk) -> anyhow::Result<()> {
    let changed = sqlx::query("insert into bot_asks(id,run_id,bot_id,chat_id,call_id,scope,action,command,command_truncated,created_at)
        select $1,r.id,$3,r.chat_id,$5,$6,$7,$8,$9,$10 from agent_runs r
        join bots b on b.id=$3 and b.principal_id=json_extract(r.request_json,'$.execution_principal')
        where r.id=$2 and r.chat_id=$4 and r.lifecycle_status='running' and r.cancel_requested_at is null
        and json_extract(r.request_json,'$.bot_id')=$3 and json_extract(r.request_json,'$.connector_delegation') is null")
        .bind(&ask.id).bind(&ask.run_id).bind(&ask.bot_id).bind(ask.chat_id).bind(&ask.call_id)
        .bind(ask.scope.key()).bind(&ask.action).bind(&ask.command).bind(ask.command_truncated).bind(ask.created_at)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "The bot or run has stopped.");
    if let Some(owner) = live::run_owner_in(tx, &ask.run_id).await? {
        crate::storage::db::queries::device_notifications::enqueue_for_run(
            tx,
            &owner,
            &format!("bot-ask:{}", ask.id),
            kanto_contracts::device_preferences::NotificationKind::BotAsk,
            Some(&ask.run_id),
        )
        .await?;
    }
    changed_in(tx, ask).await
}

pub(crate) async fn finish_in(
    tx: &mut Transaction<'_>,
    ask: &mut BotAsk,
    answer: BotAskAnswer,
) -> anyhow::Result<()> {
    if ask.answer.is_some() {
        return Ok(());
    }
    let key = match answer {
        BotAskAnswer::Allowed => "allowed",
        BotAskAnswer::DeniedByYou => "denied_by_you",
        BotAskAnswer::Stopped => "stopped",
    };
    sqlx::query(
        "update bot_asks set answer=$2,answered_at=unixepoch() where id=$1 and answer is null",
    )
    .bind(&ask.id)
    .bind(key)
    .execute(&mut **tx.transaction_mut())
    .await?;
    ask.answer = Some(answer);
    changed_in(tx, ask).await
}

async fn changed_in(tx: &mut Transaction<'_>, ask: &BotAsk) -> anyhow::Result<()> {
    if let Some(owner) = live::run_owner_in(tx, &ask.run_id).await? {
        tx.touch(&owner);
        if ask.answer.is_some() {
            crate::storage::db::queries::device_notifications::changed(tx, &owner);
        }
    }
    live::announce_run_in(tx, &ask.run_id).await?;
    events::append_in(
        tx,
        &ask.run_id,
        AgentEvent::BotAskUpdated {
            ask: ask.clone(),
            waiting: ask.answer.is_none().then(|| ToolWaiting::BotAsk {
                ask_id: ask.id.clone(),
            }),
            outcome: ask.answer,
        },
    )
    .await
}

pub(crate) async fn for_call_in(
    tx: &mut Transaction<'_>,
    run: &str,
    call: &str,
) -> anyhow::Result<Vec<BotAsk>> {
    let rows: Vec<Row> = sqlx::query_as(select_asks!(
        " from bot_asks a where a.run_id=$1 and a.call_id=$2 order by a.created_at,a.id"
    ))
    .bind(run)
    .bind(call)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    rows.into_iter().map(decode).collect()
}

pub(crate) async fn stop_run(database: &Database, run: &str) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let rows: Vec<Row> = sqlx::query_as(select_asks!(
        " from bot_asks a where a.run_id=$1 and a.answer is null"
    ))
    .bind(run)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    for row in rows {
        finish_in(&mut tx, &mut decode(row)?, BotAskAnswer::Stopped).await?;
    }
    tx.commit().await
}

pub(crate) struct Waiting {
    pub ask: BotAsk,
    pub bot_name: String,
    pub project_id: Option<String>,
}
type WaitingRow = (
    String,
    String,
    String,
    i64,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<bool>,
    i64,
    Option<String>,
    String,
    Option<String>,
);

pub(crate) async fn pending_for_principal(
    database: &Database,
    principal: &str,
    limit: i64,
) -> anyhow::Result<Vec<Waiting>> {
    let mut sql = sqlx::QueryBuilder::new(select_asks!(
        ",b.name,json_extract(r.request_json,'$.workspace_id') from "
    ));
    sql.push(observation::VISIBLE_RUN_FROM)
        .push(" join bot_asks a on a.run_id=r.id join bots b on b.id=a.bot_id and b.principal_id=$1 where a.answer is null and r.lifecycle_status='running' and r.cancel_requested_at is null and ")
        .push(observation::VISIBLE_RUN_WHERE)
        .push(" order by a.created_at,a.id limit $2");
    let rows: Vec<WaitingRow> = sql
        .build_query_as()
        .bind(principal)
        .bind(limit)
        .fetch_all(database.pool())
        .await?;
    rows.into_iter()
        .map(
            |(
                id,
                run,
                bot,
                chat,
                call,
                scope,
                action,
                command,
                command_truncated,
                created,
                answer,
                bot_name,
                project_id,
            )| {
                Ok(Waiting {
                    ask: decode((
                        id,
                        run,
                        bot,
                        chat,
                        call,
                        scope,
                        action,
                        command,
                        command_truncated,
                        created,
                        answer,
                    ))?,
                    bot_name,
                    project_id,
                })
            },
        )
        .collect()
}

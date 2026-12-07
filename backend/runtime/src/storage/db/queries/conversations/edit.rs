//! Authorized sidebar mutation statements. The caller owns the transaction,
//! the principal check and the meaning of a compare-and-swap miss.

use crate::storage::db::{with_transaction, Transaction};
use kanto_contracts::conversations::edit::ChatEditSnapshot;

const CHAT_ROW_SQLITE: &str = "select title,project_id from chats where id=$1";
const LAST_MESSAGE: &str = concat!(
    "select coalesce(max(id),0) from messages where chat_id=$1 and ",
    super::transcript::visible_message!()
);
/// Runs reachable from this chat through parent links (its workers, however deep).
macro_rules! related {
    () => {
        "with recursive related(id,chat_id,lifecycle_status) as (select id,chat_id,lifecycle_status from agent_runs where chat_id=$1 union select r.id,r.chat_id,r.lifecycle_status from agent_runs r join related p on r.parent_run_id=p.id) "
    };
}
/// Live related runs, and related runs in another chat that has work of its own.
const BLOCKED_RELATED: &str = concat!(
    related!(),
    "select (select count(*) from related where lifecycle_status not in ('completed','failed','cancelled','interrupted') or (chat_id<>$1 and exists(select 1 from agent_runs x where x.chat_id=related.chat_id and x.id not in (select id from related)))) + (select count(*) from conversation_calls where state='active' and (chat_id=$1 or chat_id in (select chat_id from related)))"
);
/// Chats that exist only for this chat's workers; they go with it.
// Walk from the roots of the reachable set. A run has only one parent, so
// no cycle is reachable from those roots. Missing visits identify a cycle.
const WORKER_CHATS: &str = concat!(
    related!(),
    ", ranked(id,chat_id,depth) as (
        select r.id,r.chat_id,0 from related r join agent_runs a on a.id=r.id
        where not exists(select 1 from related p where p.id=a.parent_run_id)
        union all
        select r.id,r.chat_id,p.depth+1 from agent_runs r join ranked p on r.parent_run_id=p.id
    ), workers as (
        select chat_id,max(depth) as depth from ranked where chat_id<>$1 group by chat_id
    ), checked as (
        select (select count(*) from related)=(select count(*) from ranked) as acyclic
    )
    select workers.chat_id,checked.acyclic from checked left join workers on true
    order by workers.depth desc,workers.chat_id"
);
const RENAME: &str = "update chats set title=$1 where id=$2";
const DETACH_ATTACHMENTS: &str = "update attachment_scopes set chat_id=null where chat_id=$1";
const DELETE: &str = "delete from chats where id=$1";

/// SQLite serializes writers on the transaction's first write, so the row read
/// plus the delete check cannot interleave with another writer.
pub async fn chat_row(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<Option<(String, Option<i64>)>> {
    {
        let conn = tx.transaction_mut();
        Ok(sqlx::query_as(CHAT_ROW_SQLITE)
            .bind(chat_id)
            .fetch_optional(&mut **conn)
            .await?)
    }
}

pub(crate) async fn snapshot(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<Option<ChatEditSnapshot>> {
    let row: Option<(String, Option<i64>, Option<String>, i64)> = sqlx::query_as(concat!(
        "select c.title,c.project_id,p.title,
            (select coalesce(max(id),0) from messages where chat_id=c.id and ",
        super::transcript::visible_message!(),
        ") from chats c left join projects p on p.id=c.project_id where c.id=$1"
    ))
    .bind(chat_id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    Ok(row.map(
        |(title, project_id, project_title, last_message_id)| ChatEditSnapshot {
            title,
            project_id,
            project_title,
            last_message_id,
        },
    ))
}

pub async fn last_message_id(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(LAST_MESSAGE)
        .bind(chat_id)
        .fetch_one(&mut **conn)
        .await?))
}

/// Count runs reachable from this chat that are still live or whose chat is not
/// just a worker of this one.
pub async fn blocked_related_runs(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(BLOCKED_RELATED)
        .bind(chat_id)
        .fetch_one(&mut **conn)
        .await?))
}

pub async fn worker_chats(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<Vec<i64>> {
    let rows: Vec<(Option<i64>, bool)> = sqlx::query_as(WORKER_CHATS)
        .bind(chat_id)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    anyhow::ensure!(
        rows.first().is_some_and(|(_, acyclic)| *acyclic),
        "Stored run ancestry contains a cycle."
    );
    Ok(rows.into_iter().filter_map(|(chat, _)| chat).collect())
}

pub async fn rename(tx: &mut Transaction<'_>, chat_id: i64, title: &str) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query(RENAME)
            .bind(title)
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

/// Saved files and their project/principal grants stay intact; only the chat
/// binding is dropped.
pub async fn detach_chat_attachments(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query(DETACH_ATTACHMENTS)
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn delete(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("delete from worker_steering where run_id in (select id from agent_runs where chat_id=$1) or applied_message_id in (select id from messages where chat_id=$1)")
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        sqlx::query("update task_executions set caller_chat_id=null where caller_chat_id=$1")
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        sqlx::query(DELETE)
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

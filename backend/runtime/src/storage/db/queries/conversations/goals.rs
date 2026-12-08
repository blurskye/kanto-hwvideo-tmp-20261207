//! Chat goal rows. The goal text normalization and the "reload before
//! updating" conflict policy stay with `crate::conversations::goals`.

use crate::storage::db::{Database, Transaction};
use kanto_contracts::conversations::ChatGoal;

pub async fn load_chat_goal(database: &Database, chat_id: i64) -> anyhow::Result<ChatGoal> {
    let query = "select g.value,g.revision from chats c left join chat_goals g on g.chat_id=c.id where c.id=$1";
    let row: Option<(Option<String>, Option<i64>)> = {
        let pool = database.pool();
        sqlx::query_as(query)
            .bind(chat_id)
            .fetch_optional(pool)
            .await?
    };
    let (value, revision) = row.ok_or_else(|| anyhow::anyhow!("Chat does not exist."))?;
    Ok(ChatGoal {
        chat_id,
        value,
        revision: revision.unwrap_or(0).try_into()?,
    })
}

/// Insert a chat and its first goal row in one transaction. The caller has
/// already normalized the goal text.
pub(crate) async fn create_chat_goal(
    transaction: &mut Transaction<'_>,
    value: &str,
) -> anyhow::Result<ChatGoal> {
    let chat_id: i64 =
        sqlx::query_scalar("insert into chats (title) values ('New chat') returning id")
            .fetch_one(&mut **transaction.transaction_mut())
            .await?;
    sqlx::query("insert into chat_goals(chat_id,revision,value) values($1,1,$2)")
        .bind(chat_id)
        .bind(value)
        .execute(&mut **transaction.transaction_mut())
        .await?;
    super::sidebar::publish_chat_change(transaction, chat_id).await?;
    Ok(ChatGoal {
        chat_id,
        revision: 1,
        value: Some(value.to_owned()),
    })
}

/// Compare-and-swap the goal row. `None` means the chat vanished or another
/// writer changed the expected revision; the caller maps that to its conflict.
pub(crate) async fn save_chat_goal(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    expected_revision: u64,
    value: Option<&str>,
) -> anyhow::Result<Option<ChatGoal>> {
    let expected = i64::try_from(expected_revision)?;
    anyhow::ensure!(expected < i64::MAX, "Goal revision exhausted.");
    let query = if expected == 0 {
        "insert into chat_goals(chat_id,value,revision) select $1,$2,$3+1 where exists(select 1 from chats where id=$1) on conflict(chat_id) do nothing returning revision"
    } else {
        "update chat_goals set value=$2,revision=revision+1 where chat_id=$1 and revision=$3 returning revision"
    };
    let revision: Option<i64> = sqlx::query_scalar(query)
        .bind(chat_id)
        .bind(value)
        .bind(expected)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    let Some(revision) = revision else {
        return Ok(None);
    };
    Ok(Some(ChatGoal {
        chat_id,
        revision: revision.try_into()?,
        value: value.map(str::to_owned),
    }))
}

//! Plain-text history scoped to the owner's ordinary project chats.
use crate::{runs::coordinator::MAX_TOOL_CONTEXT_CHARS, storage::db::Transaction};
use serde::Serialize;

const PAGE: usize = 24;
// Even when every character needs a six-character JSON escape, one message
// fits under the tool output cap with space for the envelope and cursor.
const MESSAGE_CHARS: i64 = 3_800;

fn fit_page<T: Serialize>(
    mut newest_first: Vec<T>,
    id: impl Fn(&T) -> i64,
) -> anyhow::Result<(Vec<T>, Option<i64>)> {
    let mut remaining = MAX_TOOL_CONTEXT_CHARS - 128;
    let mut kept = 0;
    for item in newest_first.iter().take(PAGE) {
        let cost = serde_json::to_string(item)?.chars().count() + 1;
        let Some(budget) = remaining.checked_sub(cost) else {
            break;
        };
        remaining = budget;
        kept += 1;
    }
    anyhow::ensure!(
        newest_first.is_empty() || kept > 0,
        "Project chat item is too large."
    );
    let more = kept < newest_first.len();
    newest_first.truncate(kept);
    let next_before = newest_first.last().filter(|_| more).map(id);
    Ok((newest_first, next_before))
}

// Separate bot chats, worker chats and connector threads are not "your chats".
// The resume marker distinguishes a turn in an ordinary chat from a new worker chat.
macro_rules! eligible {
    () => {
        "c.project_id=$1
         and exists(select 1 from project_owners where project_id=c.project_id and principal_id=$2)
         and not exists(select 1 from chat_bots where chat_id=c.id)
         and not exists(select 1 from connector_conversations where chat_id=c.id)
         and not exists(select 1 from task_executions where chat_id=c.id)
         and not exists(select 1 from agent_runs r where r.chat_id=c.id and (
           json_extract(case when json_valid(r.request_json) then r.request_json end,'$.execution_principal')<>$2
           or (r.parent_run_id is not null and
             json_extract(case when json_valid(r.request_json) then r.request_json end,'$.project_resume_chat') is not c.id)))"
    };
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Chat {
    pub id: i64,
    title: String,
}

pub(crate) async fn list_in(
    tx: &mut Transaction<'_>,
    project: i64,
    owner: &str,
    before: i64,
) -> anyhow::Result<(Vec<Chat>, Option<i64>)> {
    let rows = sqlx::query_as::<_, Chat>(concat!(
        "select c.id,substr(c.title,1,256) as title from chats c where ",
        eligible!(),
        " and c.id<$3 order by c.id desc limit $4"
    ))
    .bind(project)
    .bind(owner)
    .bind(before)
    .bind((PAGE + 1) as i64)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    fit_page(rows, |row| row.id)
}

pub(crate) async fn eligible_in(
    tx: &mut Transaction<'_>,
    project: i64,
    owner: &str,
    chat: i64,
) -> anyhow::Result<bool> {
    let matches: bool = sqlx::query_scalar(concat!(
        "select exists(select 1 from chats c where ",
        eligible!(),
        " and c.id=$3)"
    ))
    .bind(project)
    .bind(owner)
    .bind(chat)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok(matches)
}

pub(crate) async fn active_call_in(tx: &mut Transaction<'_>, chat: i64) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from conversation_calls where chat_id=$1 and state='active')",
    )
    .bind(chat)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Message {
    pub id: i64,
    pub role: String,
    pub text: String,
}

pub(crate) async fn messages_in(
    tx: &mut Transaction<'_>,
    chat: i64,
    before: i64,
) -> anyhow::Result<(Vec<Message>, Option<i64>)> {
    let rows = sqlx::query_as::<_, Message>(concat!(
        "select id,role,substr(content,1,$1) as text from messages
         where chat_id=$2 and id<$3 and role in ('user','assistant') and ",
        super::super::conversations::transcript::not_hidden_retry!(),
        " order by id desc limit $4"
    ))
    .bind(MESSAGE_CHARS)
    .bind(chat)
    .bind(before)
    .bind((PAGE + 1) as i64)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    let (mut rows, next_before) = fit_page(rows, |row| row.id)?;
    rows.reverse();
    Ok((rows, next_before))
}

pub(crate) async fn input_id_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("select min(id) from messages where run_id=$1 and role='user'")
            .bind(run)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_project_chat_pages_keep_a_cursor_and_complete_json() {
        let rows = (1..=3)
            .rev()
            .map(|id| Message {
                id,
                role: "user".into(),
                text: "\u{0001}".repeat(MESSAGE_CHARS as usize),
            })
            .collect();
        let (messages, next_before) = fit_page(rows, |row| row.id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(next_before, Some(3));
        let encoded =
            serde_json::json!({ "messages": messages, "next_before": next_before }).to_string();
        assert_eq!(crate::runs::coordinator::bounded(&encoded), encoded);
    }
}

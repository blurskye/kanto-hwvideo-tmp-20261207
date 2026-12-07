//! Chat rows, project binding and the statement-level fork primitives. The
//! fork orchestration, expected-revision conflicts and authority checks stay
//! with the conversation domain.

use crate::storage::db::{with_transaction, Database, Transaction};
use kanto_contracts::conversations::sessions::StoredChatSummary;

/// Tests the captured project binding, including an originally unbound chat.
pub(crate) async fn chat_project_matches_in(
    tx: &mut Transaction<'_>,
    chat: i64,
    project: Option<i64>,
) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from chats where id=$1 and project_id is $2)")
            .bind(chat)
            .bind(project)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) fn chat_title(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or_default();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return "New chat".into();
    }
    let Some((limit, _)) = line.char_indices().nth(80) else {
        return line;
    };
    let prefix = &line[..limit];
    let cut = prefix
        .rfind(' ')
        .filter(|&space| prefix[..space].chars().count() > 40)
        .unwrap_or(limit);
    prefix[..cut].trim_end().to_owned()
}

#[cfg(test)]
#[test]
fn chat_title_uses_the_first_line_and_cuts_at_a_word_when_possible() {
    assert_eq!(chat_title("Check this"), "Check this");
    let first_words = "雪".repeat(45);
    let long_word = "x".repeat(80);
    assert_eq!(
        chat_title(&format!("{first_words} {long_word}")),
        first_words
    );
    assert_eq!(chat_title(&"x".repeat(81)), long_word);
    assert_eq!(
        chat_title(&format!("a {long_word}")),
        format!("a {}", "x".repeat(78))
    );
    assert_eq!(
        chat_title("  Check  \t  this  \r\nIgnore this line"),
        "Check this"
    );
    assert_eq!(chat_title(" \n\t"), "New chat");
}

pub async fn create_chat(database: &Database, title: &str) -> anyhow::Result<i64> {
    create_chat_in_project(database, title, None).await
}

pub async fn create_chat_in_project(
    database: &Database,
    title: &str,
    project: Option<i64>,
) -> anyhow::Result<i64> {
    let mut tx = database.write_transaction().await?;
    let chat_id = insert_chat_in(&mut tx, title, project).await?;
    super::sidebar::publish_chat_change(&mut tx, chat_id).await?;
    tx.commit().await?;
    Ok(chat_id)
}

pub(crate) async fn insert_chat_in(
    tx: &mut Transaction<'_>,
    title: &str,
    project: Option<i64>,
) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("insert into chats(title,project_id) values($1,$2) returning id")
            .bind(chat_title(title))
            .bind(project)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

/// Chat-side statement of the project selection transaction: bind only when the
/// chat has no project yet, so a concurrent choice is never overwritten.
const BIND_CHAT_PROJECT_ONCE_SQL: &str = "update chats set project_id=$1,updated_at=current_timestamp where id=$2 and (project_id is null or project_id=$1)";

/// Bind a chat to a project only when it has none. Returns affected rows; the
/// caller owns the transaction and the authority checks.
pub async fn bind_chat_project_once(
    tx: &mut Transaction<'_>,
    project_id: i64,
    chat_id: i64,
) -> anyhow::Result<u64> {
    with_transaction!(tx, |conn| Ok(sqlx::query(BIND_CHAT_PROJECT_ONCE_SQL)
        .bind(project_id)
        .bind(chat_id)
        .execute(&mut **conn)
        .await?
        .rows_affected()))
}

/// Chat-side statement of the explicit project selection transaction.
const UPDATE_CHAT_PROJECT_SQL: &str =
    "update chats set project_id=$1,updated_at=current_timestamp where id=$2";

/// Point a chat at a project (or none). Returns affected rows; the caller owns
/// the transaction and the "chat no longer exists" check.
pub async fn set_chat_project(
    tx: &mut Transaction<'_>,
    project_id: Option<i64>,
    chat_id: i64,
) -> anyhow::Result<u64> {
    let current: Option<Option<i64>> =
        sqlx::query_scalar("select project_id from chats where id=$1")
            .bind(chat_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let moving = current.is_some_and(|current| current != project_id);
    if moving {
        anyhow::ensure!(
            !crate::storage::db::queries::attachments::chat_has_attachments_in(tx, chat_id).await?,
            "A chat with attachments cannot move to another project. Start a new chat in that project."
        );
        // The saved path is relative to the old project, not the destination.
        crate::storage::db::queries::runs::chat_admission::save_worktree(tx, chat_id, None).await?;
    }
    let changed = sqlx::query(UPDATE_CHAT_PROJECT_SQL)
        .bind(project_id)
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed != 0 && moving {
        super::runtime_selections::clear_worktree(tx, chat_id).await?;
    }
    Ok(changed)
}

// Fork statements executed by the conversations owner inside one transaction.

pub async fn fork_source(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    principal: &str,
) -> anyhow::Result<Option<(String, Option<i64>)>> {
    with_transaction!(tx, |conn| {
        Ok(sqlx::query_as(
        "select c.title,c.project_id from chats c where c.id=$1 and not exists(select 1 from project_owners p where p.project_id=c.project_id and p.principal_id<>$2) and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$2))"
    )
    .bind(chat_id)
    .bind(principal)
    .fetch_optional(&mut **conn)
    .await?,)
    })
}

const FORK_INSERT_SQLITE_SQL: &str = "insert into chats(title,project_id) values($1,$2)";
const FORK_BOTS_SQL: &str = "insert into chat_bots(chat_id,bot_id,position) select $1,bot_id,position from chat_bots where chat_id=$2";

/// Insert the fork's chat row and return its id.
pub async fn insert_fork(
    tx: &mut Transaction<'_>,
    title: &str,
    project_id: Option<i64>,
) -> anyhow::Result<i64> {
    {
        let conn = tx.transaction_mut();
        Ok(sqlx::query(FORK_INSERT_SQLITE_SQL)
            .bind(title)
            .bind(project_id)
            .execute(&mut **conn)
            .await?
            .last_insert_rowid())
    }
}

/// The fork keeps the source chat's bots in the same order.
pub async fn copy_fork_bots(
    tx: &mut Transaction<'_>,
    fork_id: i64,
    chat_id: i64,
) -> anyhow::Result<()> {
    sqlx::query(FORK_BOTS_SQL)
        .bind(fork_id)
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    super::sidebar::publish_chat_change(tx, fork_id).await
}

// A fork is an explicit portable-history transfer. Rebuild from canonical rows,
// not a source-chat native checkpoint, and never relabel protected replay.
const FORK_MESSAGES_SQL: &str = "insert into messages(chat_id,role,content,tool_name,tool_title,tool_target,tool_success,created_at,provider_payload_json,tool_presentation_json,attachments_json,bot_id,steered,reminder_prompt_names) select $1,role,content,tool_name,tool_title,tool_target,tool_success,created_at,case when role='runtime_compaction' then null when json_valid(provider_payload_json) and json_type(provider_payload_json,'$.role') is not null then json_remove(provider_payload_json,'$.native') else provider_payload_json end,tool_presentation_json,attachments_json,bot_id,steered,reminder_prompt_names from messages where chat_id=$2 and id<=$3 and not exists(select 1 from unsent_messages u where u.message_id=messages.id) order by id";
const FORK_SELECTIONS_SQL: &str = "insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant,updated_at,access_scope,model_selection_json,worktree_path) select $1,agent_id,provider_id,model_id,thinking_variant,updated_at,access_scope,model_selection_json,worktree_path from chat_runtime_selections where chat_id=$2";
const FORK_GOALS_SQL: &str =
    "insert into chat_goals(chat_id,value,revision) select $1,value,1 from chat_goals where chat_id=$2";

const FORK_ACTIVE_RUN_SQL: &str = "select exists(select 1 from agent_runs where chat_id=$1 and lifecycle_status in ('queued','running','cancelling'))";

/// Whether the chat has work in progress. Its copied history may then end inside a
/// tool call whose result has not been recorded yet.
pub async fn fork_has_active_run(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar::<_, bool>(
        FORK_ACTIVE_RUN_SQL
    )
    .bind(chat_id)
    .fetch_one(&mut **conn)
    .await?))
}

const MESSAGE_IN_CHAT_SQL: &str =
    "select exists(select 1 from messages where id=$2 and chat_id=$1)";

/// Whether the cutoff belongs to this chat, not an arbitrary numeric prefix.
pub async fn message_in_chat(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    message_id: i64,
) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar::<_, bool>(
        MESSAGE_IN_CHAT_SQL
    )
    .bind(chat_id)
    .bind(message_id)
    .fetch_one(&mut **conn)
    .await?))
}

pub(crate) type MessagePositions = std::collections::HashMap<i64, (Option<i64>, Option<i64>, u32)>;

/// Read positions and unread answers together so they reflect the same snapshot.
pub(crate) async fn message_positions(
    database: &Database,
    owner: Option<&str>,
    chat_ids: &[i64],
) -> anyhow::Result<MessagePositions> {
    let rows: Vec<(i64, Option<i64>, Option<i64>, u32)> = sqlx::query_as(concat!(
        "select ids.value, s.seen_through,
                (select max(id) from messages where chat_id=ids.value and ",
        super::transcript::readable_message!(),
        "), (select count(*) from messages where chat_id=ids.value
               and role='assistant' and id>coalesce(s.seen_through,0) and ",
        super::transcript::not_hidden_retry!(),
        ") from json_each($1) ids
             left join chat_seen s on s.chat_id=ids.value and s.owner_id=$2"
    ))
    .bind(serde_json::to_string(chat_ids)?)
    .bind(owner)
    .fetch_all(database.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(chat, seen, last, unread)| (chat, (seen, last, unread)))
        .collect())
}

/// Check chat access and advance the watermark in the same writer.
pub(crate) async fn mark_seen_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    chat_id: i64,
    through: i64,
) -> anyhow::Result<bool> {
    if !super::sidebar::chat_viewers(tx, &[chat_id])
        .await?
        .iter()
        .any(|id| id == owner)
    {
        return Ok(false);
    }
    // An internal caller can pass a private row as its cutoff. Mark only the
    // readable prefix, and still require the cutoff itself to belong to this chat.
    let readable: Option<i64> = sqlx::query_scalar(concat!(
        "select max(id) from messages where chat_id=$1 and id<=$2
         and exists(select 1 from messages cutoff where cutoff.chat_id=$1 and cutoff.id=$2)
         and ",
        super::transcript::readable_message!()
    ))
    .bind(chat_id)
    .bind(through)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let Some(through) = readable else {
        return Ok(false);
    };
    let changed = sqlx::query(
        "insert into chat_seen(owner_id,chat_id,seen_through) values($1,$2,$3)
         on conflict(owner_id,chat_id) do update set seen_through=excluded.seen_through
         where excluded.seen_through > chat_seen.seen_through",
    )
    .bind(owner)
    .bind(chat_id)
    .bind(through)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    if changed != 0 {
        tx.publish(
            owner,
            kanto_contracts::events::AppEvent::DataChanged {
                domain: kanto_contracts::events::ChangeDomain::Sidebar,
            },
        );
    }
    Ok(true)
}

/// Only a call in the copied prefix without its result is an open exchange.
/// Background reports are independent input, not evidence of an unfinished call.
const FORK_OPEN_EXCHANGE_SQL: &str = "select exists(select 1 from messages c join messages a on a.chat_id=c.chat_id and a.id<=c.id join json_each(case when json_valid(a.provider_payload_json) then a.provider_payload_json else '{}' end,'$.tool_calls') call where c.id=$2 and c.chat_id=$1 and c.role<>'user' and a.role='assistant' and not exists(select 1 from messages t where t.chat_id=$1 and t.role='tool' and t.id>a.id and t.id<=c.id and json_extract(case when json_valid(t.provider_payload_json) then t.provider_payload_json else '{}' end,'$.tool_call_id')=json_extract(call.value,'$.id')))";

pub async fn fork_has_open_tool_exchange(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    message_id: i64,
) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar::<_, bool>(
        FORK_OPEN_EXCHANGE_SQL
    )
    .bind(chat_id)
    .bind(message_id)
    .fetch_one(&mut **conn)
    .await?))
}

pub async fn copy_fork_messages(
    tx: &mut Transaction<'_>,
    fork_id: i64,
    chat_id: i64,
    through_message_id: i64,
) -> anyhow::Result<Option<i64>> {
    with_transaction!(tx, |conn| {
        sqlx::query(FORK_MESSAGES_SQL)
            .bind(fork_id)
            .bind(chat_id)
            .bind(through_message_id)
            .execute(&mut **conn)
            .await?;
        // The insert preserves source order, so pair the two ID sequences in
        // this same writer. Tool-call identities are provider IDs, not row IDs.
        let source: Vec<i64> =
            sqlx::query_scalar("select id from messages where chat_id=$1 and id<=$2 order by id")
                .bind(chat_id)
                .bind(through_message_id)
                .fetch_all(&mut **conn)
                .await?;
        let copied: Vec<i64> =
            sqlx::query_scalar("select id from messages where chat_id=$1 order by id")
                .bind(fork_id)
                .fetch_all(&mut **conn)
                .await?;
        anyhow::ensure!(
            source.len() == copied.len(),
            "Fork history copy is incomplete."
        );
        let ids: std::collections::BTreeMap<_, _> =
            source.into_iter().zip(copied.iter().copied()).collect();
        let last_message_id = copied.last().copied();
        let captures: Vec<(i64, String)> = sqlx::query_as(
            "select id,tool_presentation_json from messages where chat_id=$1 and role='runtime_injection' and tool_presentation_json is not null",
        )
        .bind(fork_id)
        .fetch_all(&mut **conn)
        .await?;
        for (id, raw) in captures {
            let Ok(mut position) =
                serde_json::from_str::<kanto_contracts::inspection::CapturePosition>(&raw)
            else {
                continue;
            };
            position.after_message = position.after_message.and_then(|id| match id {
                0 => Some(0),
                id => ids.get(&id).copied(),
            });
            position.compaction_id = position.compaction_id.and_then(|id| ids.get(&id).copied());
            sqlx::query("update messages set tool_presentation_json=$1 where id=$2 and chat_id=$3")
                .bind(serde_json::to_string(&position)?)
                .bind(id)
                .bind(fork_id)
                .execute(&mut **conn)
                .await?;
        }
        Ok(last_message_id)
    })
}

pub async fn copy_fork_selection(
    tx: &mut Transaction<'_>,
    fork_id: i64,
    chat_id: i64,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query(FORK_SELECTIONS_SQL)
            .bind(fork_id)
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn copy_fork_goal(
    tx: &mut Transaction<'_>,
    fork_id: i64,
    chat_id: i64,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query(FORK_GOALS_SQL)
            .bind(fork_id)
            .bind(chat_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

/// Summary returned by the domain fork operation after its transaction commits.
pub fn fork_summary(
    fork_id: i64,
    title: String,
    project_id: Option<i64>,
    bot_ids: Vec<String>,
    last_message_id: Option<i64>,
) -> StoredChatSummary {
    StoredChatSummary {
        started_by: None,
        running_since: None,
        queued: false,
        unread: 0,
        order: None,
        id: fork_id,
        seen_through: None,
        last_message_id,
        title,
        updated_at: String::new(),
        project_id,
        bot_ids,
        limited: false,
        resets_at: None,
        stop: None,
    }
}

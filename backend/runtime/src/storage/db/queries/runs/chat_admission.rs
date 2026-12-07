//! Atomic chat-run admission writes shared by the runs admission transaction.
//! The run domain decides whether current principal, bot, project and active-run
//! authority allow admission; these functions perform the row lock, conditional
//! checks and inserts with static SQL so every record commits or rolls back
//! together. No SQLx type appears in a domain signature.

pub use crate::storage::db::queries::conversations::runtime_selections::save_runtime_selection;
use crate::storage::db::{with_transaction, Transaction};
use kanto_contracts::attachments::StoredAttachment;
use kanto_contracts::conversations::ChatGoal;

/// Lock an existing chat row for the admission check-then-insert window. Two
/// same-chat admissions serialize here instead of racing to insert two active
/// runs. Returns false when the chat row no longer exists.
pub async fn lock_chat(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<bool> {
    let q = "update chats set updated_at=updated_at where id=$1";
    with_transaction!(tx, |conn| Ok(sqlx::query(q)
        .bind(chat_id)
        .execute(&mut **conn)
        .await?
        .rows_affected()
        == 1))
}

/// Recheck the caller's current enabled administrator grant inside the
/// transaction, so revocation between preparation and commit loses the race.
pub async fn principal_enabled(
    tx: &mut Transaction<'_>,
    principal_id: &str,
) -> anyhow::Result<bool> {
    let q = "select exists(select 1 from users where id=$1 and enabled=true and role='admin')";
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(q)
        .bind(principal_id)
        .fetch_one(&mut **conn)
        .await?))
}

/// Recheck the prepared directory and optional project record after writer
/// acquisition. Match preparation's existing ownership predicates: directories
/// are principal-owned; project records may be unowned or owned by this caller.
/// This does not select a new project or resolve an Auto/default binding.
pub async fn project_available(
    tx: &mut Transaction<'_>,
    principal_id: &str,
    directory_id: &str,
    project_record: Option<i64>,
) -> anyhow::Result<bool> {
    let q = "select exists(select 1 from workspaces where id=$2 and principal_id=$1) and ($3 is null or exists(select 1 from projects p left join project_owners o on o.project_id=p.id where p.id=$3 and (o.principal_id is null or o.principal_id=$1)))";
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(q)
        .bind(principal_id)
        .bind(directory_id)
        .bind(project_record)
        .fetch_one(&mut **conn)
        .await?))
}

/// Whether the chat still belongs to the project and directory used to prepare its worktree.
pub(crate) async fn chat_project_matches(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    principal_id: &str,
    directory_id: Option<&str>,
    project_record: Option<i64>,
) -> anyhow::Result<bool> {
    let q = "select exists(select 1 from chats c join project_directories d on d.project_id=c.project_id
        where c.id=$1 and d.principal_id=$2 and d.directory_id=$3 and c.project_id=$4)";
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(q)
        .bind(chat_id)
        .bind(principal_id)
        .bind(directory_id)
        .bind(project_record)
        .fetch_one(&mut **conn)
        .await?))
}

macro_rules! active_root_in_chat {
    () => {
        "r.chat_id=$1 and (r.parent_run_id is null or not exists(select 1 from agent_runs p where p.id=r.parent_run_id and p.chat_id=r.chat_id)) and r.lifecycle_status in ('queued','running','cancelling')"
    };
}

pub(crate) use active_root_in_chat;

/// Whether this chat already owns a non-terminal root attempt. The predicate is
/// the same one `latest_active_run_in` uses: independent worker chats and
/// legacy same-chat child runs do not block a new root run.
pub async fn active_root_run_exists(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<bool> {
    let q = concat!(
        "select exists(select 1 from agent_runs r where ",
        active_root_in_chat!(),
        ")"
    );
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(q)
        .bind(chat_id)
        .fetch_one(&mut **conn)
        .await?))
}

/// Name an untouched precreated chat on its first accepted message.
pub async fn name_placeholder_chat(
    tx: &mut Transaction<'_>,
    chat: i64,
    title: &str,
) -> anyhow::Result<()> {
    sqlx::query("update chats set title=$2 where id=$1 and title='New chat' and not exists(select 1 from messages where chat_id=$1 and role='user')")
        .bind(chat).bind(title).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub async fn insert_chat(
    tx: &mut Transaction<'_>,
    title: &str,
    project: Option<i64>,
) -> anyhow::Result<i64> {
    let q = "insert into chats(title,project_id) values($1,$2) returning id";
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(q)
        .bind(title)
        .bind(project)
        .fetch_one(&mut **conn)
        .await?))
}

/// Bind a newly admitted thread to an owned bot, or reaffirm its existing
/// identity. A run may never replace the binding; authority is rechecked in SQL.
pub async fn bind_chat_bot(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    bot_id: &str,
    principal_id: &str,
) -> anyhow::Result<bool> {
    crate::storage::db::queries::bots::bind_in(tx, principal_id, chat_id, bot_id).await
}

/// The user's submitted turn with its already-authorized attachment manifest.
/// `title` preserves the ingress-visible request label (for example a plan
/// request) without giving ingress a second write path.
pub async fn insert_user_message(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    content: &str,
    title: Option<&str>,
    attachments: &[StoredAttachment],
) -> anyhow::Result<i64> {
    super::super::conversations::save_message_in(
        tx,
        &crate::conversations::StoredMessage {
            steered: false,
            bot_id: None,
            id: 0,
            chat_id,
            role: "user".into(),
            content: content.into(),
            tool_name: None,
            tool_title: title.map(str::to_owned),
            tool_target: None,
            tool_success: None,
            provider_payload_json: None,
            tool_presentation_json: None,
            attachments: attachments.to_vec(),
        },
    )
    .await
}

/// Captured next-send preference, in the SAME transaction as admitted run and
/// runtime selection. No update touches an existing admitted request snapshot.
pub async fn save_access_scope(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    scope: kanto_contracts::runs::access::AccessScope,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        let changed =
            sqlx::query("update chat_runtime_selections set access_scope=$2 where chat_id=$1")
                .bind(chat_id)
                .bind(scope.as_str())
                .execute(&mut **conn)
                .await?
                .rows_affected();
        anyhow::ensure!(changed == 1, "Chat runtime selection is unavailable.");
        Ok(())
    })
}

/// The chat's worktree for later sends, saved with the admitted run.
pub async fn save_worktree(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    path: Option<&str>,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("update chat_runtime_selections set worktree_path=$2 where chat_id=$1")
            .bind(chat_id)
            .bind(path)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn load_goal(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<ChatGoal> {
    let q = "select g.value,g.revision from chats c left join chat_goals g on g.chat_id=c.id where c.id=$1";
    let row: Option<(Option<String>, Option<i64>)> =
        with_transaction!(tx, |conn| Ok::<_, anyhow::Error>(
            sqlx::query_as(q)
                .bind(chat_id)
                .fetch_optional(&mut **conn)
                .await?
        ))?;
    let (value, revision) = row.ok_or_else(|| anyhow::anyhow!("Chat does not exist."))?;
    Ok(ChatGoal {
        chat_id,
        value,
        revision: revision.unwrap_or(0).try_into()?,
    })
}

/// Finalize backend captures inside the SAME acceptance writer, after the
/// provisional queued row/budget exist and before any commit or execution.
pub(crate) async fn freeze_queued_request(
    tx: &mut Transaction<'_>,
    run_id: &str,
    principal: &str,
    provisional: &str,
    captured: &str,
) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| {
        Ok(sqlx::query("update agent_runs set request_json=$4 where id=$1 and lifecycle_status='queued' and request_json=$3 and json_extract(request_json,'$.execution_principal')=$2 and json_extract($4,'$.execution_principal')=$2 and json_extract($4,'$.chat_id')=chat_id and exists(select 1 from users where id=$2 and enabled=true and role='admin')")
            .bind(run_id).bind(principal).bind(provisional).bind(captured)
            .execute(&mut **conn).await?.rows_affected() == 1)
    })
}

pub async fn insert_run(
    tx: &mut Transaction<'_>,
    run_id: &str,
    chat_id: i64,
    request_json: &str,
) -> anyhow::Result<()> {
    let q = "insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,root_run_id,depth,reasoning_protocol) values($1,$2,$3,'queued','queued','queued',$1,0,1)";
    with_transaction!(tx, |conn| {
        sqlx::query(q)
            .bind(run_id)
            .bind(chat_id)
            .bind(request_json)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

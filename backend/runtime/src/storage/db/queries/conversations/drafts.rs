//! Scoped draft statements. The conversation domain owns admission, comparison,
//! quota policy and the single commit (including losing conflict branches).
use crate::storage::db::Transaction;
use kanto_contracts::conversations::drafts::ComposerDraft;

// Match existing legacy chat policy, but deny foreign project/bot/task chats.
// The principal comes from live backend authority, never request JSON.
const AUTHORIZED: &str = "select exists(select 1 from users where id=$1 and enabled=true and role='admin') and ($2=0 or exists(select 1 from chats c where c.id=$2 and not exists(select 1 from project_owners p where p.project_id=c.project_id and p.principal_id<>$1) and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$1)) and not exists(select 1 from task_executions t join agent_runs r on coalesce(r.root_run_id,r.id)=t.run_id where r.chat_id=c.id and t.principal_id<>$1)))";

/// None means denied/missing, not an empty draft. Revision0 is only absence in
/// an authorized scope. Poll revisions without materializing unchanged text.
pub(crate) async fn authorized_revision(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<u64>> {
    let conn = tx.transaction_mut();
    let authorized: bool = sqlx::query_scalar(AUTHORIZED)
        .bind(principal)
        .bind(chat)
        .fetch_one(&mut **conn)
        .await?;
    if !authorized {
        return Ok(None);
    }
    let revision: Option<i64> = sqlx::query_scalar(
        "select revision from composer_drafts where principal_id=$1 and chat_id=$2",
    )
    .bind(principal)
    .bind(chat)
    .fetch_optional(&mut **conn)
    .await?;
    if let Some(revision) = revision {
        anyhow::ensure!(revision > 0, "Invalid stored composer revision.");
    }
    Ok(Some(revision.unwrap_or(0).try_into()?))
}

/// Read within the caller's transaction for one authorized snapshot.
pub(crate) async fn authorized_snapshot(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<ComposerDraft>> {
    let conn = tx.transaction_mut();
    let authorized: bool = sqlx::query_scalar(AUTHORIZED)
        .bind(principal)
        .bind(chat)
        .fetch_one(&mut **conn)
        .await?;
    if !authorized {
        return Ok(None);
    }
    // Bound even corrupted storage reads; never silently clip oversize text.
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "select revision,case when length(cast(text as blob))<=262144 then text else null end from composer_drafts where principal_id=$1 and chat_id=$2",
    ).bind(principal).bind(chat).fetch_optional(&mut **conn).await?;
    Ok(Some(match row {
        None => ComposerDraft {
            chat_id: chat,
            revision: 0,
            text: String::new(),
        },
        Some((revision, text)) => {
            anyhow::ensure!(revision > 0, "Invalid stored composer revision.");
            ComposerDraft {
                chat_id: chat,
                revision: revision.try_into()?,
                text: text
                    .ok_or_else(|| anyhow::anyhow!("Stored composer text exceeds bounds."))?,
            }
        }
    }))
}

/// Active draft usage excluding the replaced slot and empty revision tombstones.
pub(crate) async fn other_draft_usage(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<(i64, i64)> {
    let conn = tx.transaction_mut();
    Ok(sqlx::query_as("select count(*),coalesce(sum(length(cast(text as blob))),0) from composer_drafts where principal_id=$1 and chat_id<>$2 and text<>''")
        .bind(principal).bind(chat).fetch_one(&mut **conn).await?)
}

/// Caller holds BEGIN IMMEDIATE, established resource authority and compared
/// exact expected revision. Retain a conditional CAS as a storage invariant.
pub(crate) async fn replace(
    tx: &mut Transaction<'_>,
    principal: &str,
    current: &ComposerDraft,
    text: &str,
) -> anyhow::Result<()> {
    let conn = tx.transaction_mut();
    let expected = i64::try_from(current.revision)?;
    let next = expected
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Composer revision exhausted."))?;
    let changed = sqlx::query("insert into composer_drafts(principal_id,chat_id,saved_chat_id,revision,text) select $1,$2,$3,$4,$5 where ($6=0 or exists(select 1 from composer_drafts where principal_id=$1 and chat_id=$2 and revision=$6)) on conflict(principal_id,chat_id) do update set revision=excluded.revision,text=excluded.text where composer_drafts.revision=$6")
        .bind(principal).bind(current.chat_id).bind((current.chat_id > 0).then_some(current.chat_id))
        .bind(next).bind(text).bind(expected).execute(&mut **conn).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Composer comparison changed inside write admission."
    );
    Ok(())
}

/// Keep the text of a save that lost to a newer draft, newest `keep` per
/// principal. Text already kept for this chat is not stored twice, so a client
/// retrying the same losing save adds nothing.
pub(crate) async fn keep_losing_text(
    tx: &mut Transaction<'_>,
    principal: &str,
    current: &ComposerDraft,
    expected_revision: u64,
    text: &str,
    now: i64,
    keep: i64,
) -> anyhow::Result<()> {
    let conn = tx.transaction_mut();
    sqlx::query("insert into composer_draft_conflicts(principal_id,chat_id,saved_chat_id,expected_revision,observed_revision,text,created_at) select $1,$2,$3,$4,$5,$6,$7 where not exists(select 1 from composer_draft_conflicts where principal_id=$1 and chat_id=$2 and text=$6)")
        .bind(principal)
        .bind(current.chat_id)
        .bind((current.chat_id > 0).then_some(current.chat_id))
        .bind(i64::try_from(expected_revision)?)
        .bind(i64::try_from(current.revision)?)
        .bind(text)
        .bind(now)
        .execute(&mut **conn)
        .await?;
    sqlx::query("delete from composer_draft_conflicts where principal_id=$1 and id not in (select id from composer_draft_conflicts where principal_id=$1 order by id desc limit $2)")
        .bind(principal)
        .bind(keep)
        .execute(&mut **conn)
        .await?;
    Ok(())
}

/// One kept losing text with what the list shows beside it.
#[derive(sqlx::FromRow)]
pub(crate) struct RecoveredRow {
    pub id: i64,
    pub chat_id: i64,
    pub chat_title: Option<String>,
    pub project_id: Option<i64>,
    pub text: String,
    pub saved_at: i64,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    /// A submission consumed the draft between the losing save's base and
    /// the revision it lost to.
    pub interrupted: bool,
    /// That submission's sent text.
    pub sent_text: Option<String>,
}

/// One page of kept losing texts, newest first, plus the principal's total.
pub(crate) async fn recovered_page(
    tx: &mut Transaction<'_>,
    principal: &str,
    before: Option<i64>,
    limit: i64,
) -> anyhow::Result<(Vec<RecoveredRow>, i64)> {
    let conn = tx.transaction_mut();
    // The newest submission that consumed this draft after the losing save's
    // base revision and before the revision it lost to. A New chat draft takes
    // the model of the chat that submission made.
    let rows = sqlx::query_as(
        "select k.id,k.chat_id,c.title as chat_title,c.project_id,k.text,k.created_at as saved_at,
            s.provider_id,s.model_id,r.run_id is not null as interrupted,m.content as sent_text
         from composer_draft_conflicts k
         left join chats c on c.id=k.saved_chat_id
         left join composer_submission_receipts r on r.rowid=(
             select x.rowid from composer_submission_receipts x
             where x.principal_id=k.principal_id and x.draft_disposition='consumed'
               and x.draft_chat_id=k.chat_id and x.draft_revision>=k.expected_revision
               and x.resulting_draft_revision<=k.observed_revision
             order by x.draft_revision desc limit 1)
         left join messages m on m.id=r.user_message_id and m.role='user'
         left join chat_runtime_selections s on s.chat_id=coalesce(k.saved_chat_id,r.chat_id)
         where k.principal_id=$1 and ($2 is null or k.id<$2) order by k.id desc limit $3",
    )
    .bind(principal)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut **conn)
    .await?;
    let total =
        sqlx::query_scalar("select count(*) from composer_draft_conflicts where principal_id=$1")
            .bind(principal)
            .fetch_one(&mut **conn)
            .await?;
    Ok((rows, total))
}

/// False when the principal has no such recovered draft.
pub(crate) async fn discard_recovered(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: i64,
) -> anyhow::Result<bool> {
    let conn = tx.transaction_mut();
    Ok(
        sqlx::query("delete from composer_draft_conflicts where principal_id=$1 and id=$2")
            .bind(principal)
            .bind(id)
            .execute(&mut **conn)
            .await?
            .rows_affected()
            == 1,
    )
}

/// Consume only the exact snapshot the composer submitted. This joins the
/// caller's run-admission transaction; newer remote edits are never erased.
pub(crate) async fn consume_submitted(
    tx: &mut Transaction<'_>,
    principal: &str,
    submitted: &ComposerDraft,
) -> anyhow::Result<bool> {
    let Some(current) = authorized_snapshot(tx, principal, submitted.chat_id).await? else {
        anyhow::bail!("Submitted composer scope is unavailable.");
    };
    if current.revision != submitted.revision
        || current.text != submitted.text
        || current.text.is_empty()
    {
        return Ok(false);
    }
    replace(tx, principal, &current, "").await?;
    Ok(true)
}

#[cfg(test)]
pub(crate) mod tests;

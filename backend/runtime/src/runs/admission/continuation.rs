//! Idle-root continuation. When background workers report to a conversation
//! whose root attempt already completed, admit ONE linked attempt from that
//! root's frozen request: pins, instructions, project, bot, access scope and
//! the authorized attachment manifest come from the stored snapshot, never from
//! today's defaults. The shared budget ledger and the original accepted
//! authority follow the attempt; tool policy and hooks are captured afresh like
//! any new attempt. A stopped, failed, revoked or exhausted root is not
//! resurrected: its reports stay queued, inspectable and marked with the
//! reason, for the conversation's next root.
use super::{freeze_prepared_in, original_authority};
use crate::identity::{IdentityService, Principal};
use crate::runs::{context::AdmittedRunRequest, coordinator::RunContext, service};
use crate::storage::db::queries::{
    runs::{chat_admission, root_reports as report_queries},
    tasks as budget_queries,
};
use crate::storage::db::{Database, Transaction};
use kanto_contracts::runs::AgentRunMode;

/// Admit the continuation of `chat`'s latest root attempt, or None when it
/// cannot or should not continue right now. The caller starts the new attempt
/// after this commit, exactly like a freshly admitted chat run.
pub(crate) async fn admit(context: &RunContext<'_>, chat: i64) -> anyhow::Result<Option<String>> {
    let Some(_admission) = context.handles.lifecycle.try_admit() else {
        return Ok(None);
    };
    let database = context.database;
    let Some((previous, stored)) = report_queries::continuable_root(database, chat).await? else {
        return Ok(None);
    };
    let mut request = AdmittedRunRequest::decode_stored_snapshot(&stored)?;
    let principal = request.execution_principal.clone().unwrap_or_default();
    // Frozen pins stay frozen, but current authority must still allow new effects.
    if request.workflow.is_some()
        || request.mode != AgentRunMode::Build
        || request.connector_delegation.is_some()
    {
        return refuse(
            database,
            chat,
            &previous,
            "This root cannot be continued automatically.",
        )
        .await;
    }
    if let Some(reason) = service::incomplete_snapshot_reason(&request) {
        return refuse(database, chat, &previous, reason).await;
    }
    if let Some(reason) = service::current_authority_denial(database, &previous, &request).await? {
        return refuse(database, chat, &previous, reason).await;
    }
    let Some(role) = IdentityService::new(database.clone())
        .user_role(&principal)
        .await?
        .filter(|role| role.as_str() == "admin")
    else {
        return refuse(
            database,
            chat,
            &previous,
            "The root's owner is no longer an enabled administrator.",
        )
        .await;
    };
    let next = service::new_run_id();
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let mut tx = database.write_transaction().await?;
    // The writer reservation serializes dispatchers: the loser finds the
    // conversation busy or the root already continued and changes nothing.
    let unchanged = report_queries::continuable_root_in(&mut tx, chat)
        .await?
        .is_some_and(|(id, _)| id == previous)
        && chat_admission::lock_chat(&mut tx, chat).await?
        && !chat_admission::active_root_run_exists(&mut tx, chat).await?;
    if !unchanged {
        tx.rollback().await?;
        return Ok(None);
    }
    let principal = Principal::verified(principal, role);
    if let Err(error) = write_in(
        &mut tx,
        context,
        &principal,
        &previous,
        &next,
        &mut request,
        now,
    )
    .await
    {
        tx.rollback().await?;
        if super::is_refusal(&error) {
            return refuse(database, chat, &previous, &error.to_string()).await;
        }
        return Err(error);
    }
    tx.commit().await?;
    Ok(Some(next))
}

/// Write a successor after the caller has locked its chat and checked eligibility.
pub(super) async fn write_in(
    tx: &mut Transaction<'_>,
    context: &RunContext<'_>,
    principal: &Principal,
    previous: &str,
    next: &str,
    request: &mut AdmittedRunRequest,
    now: i64,
) -> anyhow::Result<()> {
    // The original files remain available to their history, not as new input.
    request.attachment_ids.clear();
    let chat = request.chat_id;
    let goal = chat_admission::load_goal(tx, chat).await?;
    request.bind_chat(chat, request.prompt.clone(), goal);
    let provisional = request.encode_snapshot()?;
    report_queries::insert_continuation_in(tx, next, chat, &provisional, previous).await?;
    anyhow::ensure!(
        budget_queries::continue_budget(tx, principal.user_id(), previous, next, now).await?,
        "The root has no remaining accepted work limits."
    );
    freeze_prepared_in(tx, context, principal, next, request, false).await?;
    anyhow::ensure!(
        chat_admission::freeze_queued_request(
            tx,
            next,
            principal.user_id(),
            &provisional,
            &request.encode_snapshot()?,
        )
        .await?,
        "Continuation snapshot changed before acceptance."
    );
    original_authority::continue_in(tx, previous, next, request).await
}

/// A permanent refusal for this root is recorded on its waiting reports so the
/// dispatcher stops re-evaluating them; the next root of the conversation
/// still receives them.
async fn refuse(
    database: &Database,
    chat: i64,
    previous: &str,
    reason: &str,
) -> anyhow::Result<Option<String>> {
    report_queries::block(database, chat, previous, reason).await?;
    Ok(None)
}

//! Saved-limits installation for new ordinary root admission. The query reads the
//! configuration revision using the same writer that will accept the root, hooks
//! and composer snapshot; no saved limits means no limits.
use crate::{
    runs::admission::{ChatBudgetLimits, ChatBudgetPolicy},
    storage::db::queries,
};
use std::sync::Arc;

pub(crate) fn policy() -> ChatBudgetPolicy {
    Arc::new(|tx, scope| {
        Box::pin(async move {
            let saved = resolve_saved_chat_budget_in(
                tx,
                &scope.principal_id,
                scope.chat_id,
                scope.configuration_revision,
                scope.agent_id.as_deref(),
                scope.bot_id.as_deref(),
                scope.project_directory_id.as_deref(),
            )
            .await?;
            anyhow::ensure!(
                Some(saved.revision) == scope.configuration_revision,
                "Saved chat policy changed before acceptance."
            );
            Ok(ChatBudgetLimits {
                model_attempts: saved.limits.model_attempts,
                tool_calls: saved.limits.tool_calls,
                elapsed_seconds: saved.limits.elapsed_seconds,
            })
        })
    })
}

struct StoredChatBudgetPolicy {
    revision: i64,
    limits: kanto_contracts::configuration::OrdinaryChatBudget,
}

async fn resolve_saved_chat_budget_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    chat: i64,
    expected_configuration_revision: Option<i64>,
    agent: Option<&str>,
    bot: Option<&str>,
    project: Option<&str>,
) -> anyhow::Result<StoredChatBudgetPolicy> {
    use kanto_contracts::configuration::OrdinaryChatBudget;
    anyhow::ensure!(
        chat > 0 && expected_configuration_revision.is_some_and(|r| r > 0),
        "Saved chat budget requires the prepared configuration revision."
    );
    anyhow::ensure!(
        queries::configuration::chat_budget::current_scope_in(tx, principal, chat, bot, project)
            .await?,
        "Chat budget scope lost its current authorized owner."
    );
    let value = queries::configuration::load_configuration_in(tx).await?;
    if Some(value.revision) != expected_configuration_revision {
        return Err(crate::configuration::service::Failure::Conflict.into());
    }
    anyhow::ensure!(
        agent.is_none_or(|id| value.agents.iter().any(|a| a.id == id)),
        "Prepared chat agent is no longer in the saved configuration."
    );
    let limits = value
        .preferences
        .chat_budget
        .unwrap_or(OrdinaryChatBudget::UNLIMITED);
    anyhow::ensure!(
        limits.valid(),
        "Saved ordinary-chat model/time limits are invalid."
    );
    Ok(StoredChatBudgetPolicy {
        revision: value.revision,
        limits,
    })
}

/// Disposable owner fixtures need a queued acceptance before driving children,
/// effect revocation or recovery. This is absent from production builds and
/// uses the same preparer/writer; the parent supplies only its narrow queued
/// acceptance seam, not another admission/execution implementation.
#[cfg(any(test, feature = "test-support"))]
pub async fn queue_saved_chat_fixture(
    context: &crate::runs::coordinator::RunContext<'_>,
    intent: kanto_contracts::runs::AgentChatIntent,
    fixture_run_id: &str,
) -> anyhow::Result<crate::runs::admission::AdmittedChatRun> {
    anyhow::ensure!(
        !fixture_run_id.is_empty()
            && fixture_run_id.len() <= 128
            && fixture_run_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Invalid disposable run label."
    );
    let caller = context.admission_caller.as_ref().ok_or_else(|| {
        anyhow::anyhow!("Fixture requires an original authenticated admission caller.")
    })?;
    caller.require_resources(
        context.database,
        caller.principal().user_id(),
        &context.credentials,
    )?;
    anyhow::ensure!(
        Arc::ptr_eq(caller.owner(), &context.handles.lifecycle),
        "Fixture caller belongs to another execution owner."
    );
    let _original_admission =
        crate::runs::admission::original_authority::begin(context, caller.principal()).await?;
    let prepared = crate::runs::admission::prepare_agent_chat(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        caller.principal(),
        intent,
        crate::runs::admission::AdmissionScope::Conversation,
    )
    .await?;
    crate::runs::admission::persist_queued_chat_fixture(
        context,
        caller.principal(),
        prepared,
        fixture_run_id,
    )
    .await
}

#[cfg(test)]
mod tests;

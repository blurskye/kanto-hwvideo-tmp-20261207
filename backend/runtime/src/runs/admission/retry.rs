//! Deliberate new roots from canonical user turns. No composer or quota continuation.
use super::{original_authority, AdmissionScope};
use crate::storage::db::{
    queries::{
        self,
        runs::{chat_admission, observation, retry as repo},
    },
    Transaction,
};
use crate::{
    identity::Principal,
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
};
use kanto_contracts::providers::pools::ModelSelection;
use kanto_contracts::runs::{
    submissions::{RetryOutcome, RetryReceipt, RetryRequest},
    AgentChatIntent, StartedAgentRun,
};

#[derive(Debug, Clone, Copy)]
enum Refusal {
    Ineligible,
    Conflict,
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ineligible => "This run can't be tried again.",
            Self::Conflict => "This chat or retry changed. Open the chat and try again.",
        })
    }
}
impl std::error::Error for Refusal {}

#[derive(Debug)]
pub struct Unconfirmed;
impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Couldn't confirm the retry. Check the chat before trying again.")
    }
}
impl std::error::Error for Unconfirmed {}

pub(super) struct Capture {
    pub(super) request: RetryRequest,
    source: repo::SourceTurn,
    bot_revision: Option<i64>,
}

pub(super) async fn observe_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    request: &RetryRequest,
) -> anyhow::Result<Option<RetryReceipt>> {
    let Some(receipt) = repo::receipt(tx, principal.user_id(), request).await? else {
        return Ok(None);
    };
    if observation::scoped_state_in(tx, principal.user_id(), &receipt.run.run_id)
        .await?
        .is_none()
        || observation::scoped_state_in(tx, principal.user_id(), &receipt.request.source_run_id)
            .await?
            .is_none()
    {
        return Err(Refusal::Ineligible.into());
    }
    if !receipt.matches(request) {
        return Err(Refusal::Conflict.into());
    }
    Ok(Some(receipt))
}

pub(super) async fn require_current_inputs(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    capture: &Capture,
    prepared: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let owner = principal.user_id();
    let chat = capture.request.chat_id;
    let Some(source) = repo::source(tx, owner, &capture.request).await? else {
        return Err(Refusal::Ineligible.into());
    };
    if source != capture.source || chat_admission::active_root_run_exists(tx, chat).await? {
        return Err(Refusal::Conflict.into());
    }
    let configuration = queries::configuration::load_configuration_in(tx).await?;
    if prepared.configuration.as_ref().map(|c| c.revision) != Some(configuration.revision)
        || prepared.agent_id.as_ref().is_some_and(|id| {
            !configuration
                .agents
                .iter()
                .any(|a| &a.id == id && a.is_main_agent)
        })
    {
        return Err(Refusal::Ineligible.into());
    }
    if !repo::current_inputs(
        tx,
        owner,
        chat,
        prepared.project_directory_id(),
        prepared.bot_id().zip(capture.bot_revision),
        &source.attachments,
    )
    .await?
    {
        return Err(Refusal::Ineligible.into());
    }
    let (Some(account), Some(provider)) = (
        prepared.preferred_account_id.as_deref(),
        prepared.preferred_provider_id.as_deref(),
    ) else {
        return Err(Refusal::Ineligible.into());
    };
    if !queries::providers::pools::account_snapshot(tx, owner, account, false)
        .await?
        .is_some_and(|a| {
            a.enabled
                && a.valid
                && a.provider_id == provider
                && Some(a.model_revision) == prepared.catalog_revision
        })
    {
        return Err(Refusal::Ineligible.into());
    }
    Ok(())
}

fn outcome(result: anyhow::Result<RetryOutcome>) -> anyhow::Result<RetryOutcome> {
    match result {
        Err(error) if error.is::<Unconfirmed>() => Err(error),
        Err(error) if matches!(error.downcast_ref::<Refusal>(), Some(Refusal::Conflict)) => {
            Ok(RetryOutcome::Conflict)
        }
        Err(error) if super::is_refusal(&error) => Ok(RetryOutcome::Ineligible),
        other => other,
    }
}

async fn read(
    context: &RunContext<'_>,
    principal: &Principal,
    runtime: &str,
    request: &RetryRequest,
) -> anyhow::Result<(Option<RetryReceipt>, Option<repo::SourceTurn>)> {
    if !request.is_valid() || request.runtime_id != runtime {
        return Err(Refusal::Ineligible.into());
    }
    let mut tx = context.database.transaction().await?;
    original_authority::require_in(context, &mut tx, principal).await?;
    let receipt = observe_in(&mut tx, principal, request).await?;
    let source = if receipt.is_none() {
        repo::source(&mut tx, principal.user_id(), request).await?
    } else {
        None
    };
    tx.rollback().await?;
    Ok((receipt, source))
}

/// Read-only observation: no preparation, budget, draft mutation or startup.
pub async fn status(
    context: &RunContext<'_>,
    principal: &Principal,
    runtime: &str,
    request: &RetryRequest,
) -> anyhow::Result<RetryOutcome> {
    outcome(
        read(context, principal, runtime, request)
            .await
            .map(|(receipt, source)| {
                receipt
                    .map(RetryOutcome::Accepted)
                    .unwrap_or(if source.is_some() {
                        RetryOutcome::NotObserved
                    } else {
                        RetryOutcome::Ineligible
                    })
            }),
    )
}

pub async fn admit(
    context: &RunContext<'_>,
    principal: &Principal,
    runtime: &str,
    request: RetryRequest,
) -> anyhow::Result<RetryOutcome> {
    outcome(admit_inner(context, principal, runtime, request).await)
}

async fn prepare(
    context: &RunContext<'_>,
    principal: &Principal,
    request: RetryRequest,
    source: repo::SourceTurn,
) -> anyhow::Result<(super::PreparedChat, Capture)> {
    let mut original = AdmittedRunRequest::decode_stored_snapshot(&source.snapshot)?;
    if original.chat_id != request.chat_id
        || original.prompt != source.prompt
        || original.user_attachments()? != source.attachments
        || original.workflow.is_some()
        || original.connector_delegation.is_some()
        || original.answers_run.is_some()
        || original.memory_worker
        || original.voice_call.is_some()
    {
        return Err(Refusal::Ineligible.into());
    }
    let provider = original
        .preferred_provider_id
        .clone()
        .ok_or(Refusal::Ineligible)?;
    let account = original
        .preferred_account_id
        .clone()
        .ok_or(Refusal::Ineligible)?;
    let model = original
        .preferred_model_id
        .clone()
        .ok_or(Refusal::Ineligible)?;
    let selection = match original.model_selection.as_ref() {
        Some(selection @ ModelSelection::Direct { .. }) => selection.clone(),
        Some(ModelSelection::PoolAlias { .. }) => {
            let route = original
                .selected_pool
                .as_ref()
                .ok_or(Refusal::Ineligible)?
                .exact_targets()
                .into_iter()
                .find(|r| {
                    r.provider_id == provider && r.account_id == account && r.model_id == model
                })
                .ok_or(Refusal::Ineligible)?;
            ModelSelection::Direct {
                provider_id: provider.clone(),
                account_id: account.clone(),
                model_id: model.clone(),
                protocol: route.protocol,
            }
        }
        None => return Err(Refusal::Ineligible.into()),
    };
    let bot_revision = match original.bot_id() {
        Some(id) => Some(
            queries::bots::by_id(context.database, principal.user_id(), id)
                .await?
                .ok_or(Refusal::Ineligible)?
                .revision,
        ),
        None => None,
    };
    let access = original.access_scope.ok_or(Refusal::Ineligible)?;
    let intent = AgentChatIntent {
        project_directory_id: original.project_directory_id.clone(),
        preferred_account_id: Some(account.clone()),
        model_selection: Some(selection.clone()),
        chat_id: request.chat_id,
        bot_id: original.bot_id.clone(),
        access_scope: access,
        mode: original.mode,
        prompt: source.prompt.clone(),
        agent_id: original.agent_id.clone(),
        preferred_provider_id: Some(provider.clone()),
        preferred_model_id: Some(model.clone()),
        thinking_variant: original.thinking_variant,
        speed_variant: original.speed_variant,
        attachment_ids: original.attachment_ids.clone(),
        codemode: original
            .configuration
            .as_ref()
            .map(|c| c.preferences.model_rules.all.codemode()),
        worktree: original.worktree.as_ref().map(|t| t.path.clone()),
    };
    super::validate_intent(&intent).map_err(crate::tasks::InvalidInput)?;
    let mut prepared = super::prepare_context(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        principal,
        intent,
        AdmissionScope::Conversation,
        false,
        None,
        true,
    )
    .await?;
    if let (Some(original), Some(next)) = (&mut original.worktree, &mut prepared.request.worktree) {
        // Keep the recorded owner. An older checkout can get its first identity
        // from the verified descriptor opened for this retry.
        next.owner.clone_from(&original.owner);
        if original.directory_identity.is_none() {
            original.directory_identity = next.directory_identity;
        }
    }
    let next = &prepared.request;
    if next.bot_id != original.bot_id
        || next.agent_id != original.agent_id
        || next.project_directory_id != original.project_directory_id
        || next.preferred_provider_id.as_ref() != Some(&provider)
        || next.preferred_account_id.as_ref() != Some(&account)
        || next.preferred_model_id.as_ref() != Some(&model)
        || next.model_selection.as_ref() != Some(&selection)
        || next.worktree.as_ref().map(|tree| &tree.path)
            != original.worktree.as_ref().map(|tree| &tree.path)
        || next.thinking_variant != original.thinking_variant
        || next.speed_variant != original.speed_variant
        || next.access_scope != Some(access)
        || next.user_attachments()? != source.attachments
    {
        return Err(Refusal::Ineligible.into());
    }
    prepared.request.worktree = original.worktree;
    Ok((
        prepared,
        Capture {
            request,
            source,
            bot_revision,
        },
    ))
}

async fn admit_inner(
    context: &RunContext<'_>,
    principal: &Principal,
    runtime: &str,
    request: RetryRequest,
) -> anyhow::Result<RetryOutcome> {
    let (receipt, source) = read(context, principal, runtime, &request).await?;
    if let Some(receipt) = receipt {
        return Ok(RetryOutcome::Accepted(receipt));
    }
    let result = prepare(
        context,
        principal,
        request.clone(),
        source.ok_or(Refusal::Ineligible)?,
    )
    .await;
    let (prepared, capture) = match result {
        Ok(prepared) => prepared,
        Err(error) => {
            if let (Some(receipt), _) = read(context, principal, runtime, &request).await? {
                return Ok(RetryOutcome::Accepted(receipt));
            }
            return Err(error);
        }
    };
    let accepted = super::save_chat_run(
        context,
        principal,
        prepared,
        None,
        None,
        None,
        Some(&capture),
    )
    .await?;
    if accepted.first_acceptance {
        if let Err(error) = super::start_committed_chat(context, &accepted.admitted).await {
            tracing::warn!(%error, "Accepted retry retained for queued startup");
        }
    }
    Ok(RetryOutcome::Accepted(RetryReceipt {
        request,
        run: StartedAgentRun {
            run_id: accepted.admitted.run_id,
            chat_id: accepted.admitted.chat_id,
            title: accepted.admitted.title,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::{admission::original_authority::tests::fixture, lifecycle};

    #[tokio::test]
    async fn observes_only_the_accepted_retry_and_copies_the_canonical_turn() {
        let f = fixture().await;
        let source = f.queue("retry-source").await;
        let context = f.context();
        assert!(lifecycle::settle(
            context.database,
            &source.run_id,
            lifecycle::TerminalStatus::Failed,
            None
        )
        .await
        .unwrap());
        let request = RetryRequest {
            runtime_id: "1".repeat(32),
            chat_id: source.chat_id,
            source_run_id: source.run_id.clone(),
            operation_id: "retry-operation-1".into(),
        };
        let owner = f.caller.principal();
        let turn =
            crate::storage::db::queries::conversations::load_chat(context.database, source.chat_id)
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.role == "user")
                .unwrap();
        assert_eq!(
            status(&context, owner, &request.runtime_id, &request)
                .await
                .unwrap(),
            RetryOutcome::NotObserved
        );
        let accepted = admit(&context, owner, &request.runtime_id, request.clone())
            .await
            .unwrap();
        let RetryOutcome::Accepted(receipt) = &accepted else {
            panic!("retry was not accepted")
        };
        assert!(receipt.matches(&request));
        assert_eq!(
            status(&context, owner, &request.runtime_id, &request)
                .await
                .unwrap(),
            accepted
        );
        assert_eq!(
            admit(&context, owner, &request.runtime_id, request.clone())
                .await
                .unwrap(),
            accepted
        );
        let turns: Vec<_> =
            crate::storage::db::queries::conversations::load_chat(context.database, source.chat_id)
                .await
                .unwrap()
                .into_iter()
                .filter(|row| row.role == "user" && row.content == turn.content)
                .collect();
        assert_eq!(turns.len(), 2);
        assert_ne!(turns[1].id, turn.id);
        let mut different = request.clone();
        different.chat_id += 1;
        assert_eq!(
            status(&context, owner, &request.runtime_id, &different)
                .await
                .unwrap(),
            RetryOutcome::Conflict
        );
    }
}

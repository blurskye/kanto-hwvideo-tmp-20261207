//! Disposable original native-compaction owner. Uses actual task admission,
//! physical run claim, observed pins, shared counters and production preparation.
//! This is not a general constructor or a replacement Conversation receipt.
#![cfg(all(feature = "test-support", unix))]
use super::*;
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::{Admission, RuntimeResources},
    runs::coordinator::RunOwner,
};
use kanto_contracts::{
    runs::{access::AccessScope, AgentChatIntent},
    tasks::{SubmitTask, TaskLimits},
};
use std::sync::Arc;

pub struct Owned {
    prepared: crate::providers::inference::compaction::Prepared,
    receipt: Arc<crate::runs::execution::stream::operation::Receipt>,
    resources: RuntimeResources,
    run: String,
    _owner: Arc<RunOwner>,
    _admission: Admission,
}
impl Owned {
    pub fn model(&self) -> &crate::providers::Model {
        &self.prepared.model
    }
    pub async fn send(
        self,
    ) -> anyhow::Result<(
        Vec<ChatMessage>,
        kanto_contracts::inspection::RequestMetrics,
    )> {
        let Self {
            prepared,
            receipt,
            resources,
            run,
            _owner,
            _admission,
        } = self;
        let result = prepared.send().await;
        match &result {
            Ok((_, metrics)) => {
                receipt.observe(&crate::providers::ChatStreamEvent::Usage {
                    input_tokens: metrics.input_tokens,
                    output_tokens: metrics.output_tokens,
                    cache_read_tokens: metrics.cache_read_tokens,
                    cache_write_tokens: metrics.cache_write_tokens,
                });
                receipt.observe(&crate::providers::ChatStreamEvent::Finish {
                    reason: FinishReason::Stop,
                });
                receipt.observe(&crate::providers::ChatStreamEvent::Done);
            }
            Err(error) => receipt.failure(error),
        }
        receipt.settle(&resources.store.database).await?;
        // A successful transport probe is not completion of a general task.
        // Close the owned attempt honestly; never replay/refund an uncertain send.
        crate::runs::lifecycle::settle(
            &resources.store.database,
            &run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            Some("Owned native transport probe ended; no task completion asserted."),
        )
        .await?;
        drop(_owner);
        drop(_admission);
        result
    }
}

pub async fn prepare(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    input: ChatRequest,
) -> anyhow::Result<Owned> {
    // The immutable fixture's backend-issued scope is not incoming authority.
    // Require exactly its source and pins; production APIs cannot call this leaf.
    anyhow::ensure!(
        input.provider_id == "fixture-native"
            && input.account_id.as_deref() == Some("fixture-account")
            && input.model_id == "fixture"
            && input.cache_key.as_deref() == Some("fixture-scope")
            && input.api_key.is_empty()
            && input.tools.is_empty()
            && input.messages == vec![ChatMessage::text(ChatRole::User, "Task")],
        "Not the original owned native fixture intent."
    );
    let admission = caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    let task = crate::runs::admission::admit_task(
        &context,
        caller.principal(),
        &SubmitTask {
            operation_id: "original-native-compaction".into(),
            request: AgentChatIntent {
                codemode: None,
                prompt: "Task".into(),
                access_scope: AccessScope::ReadOnly,
                chat_id: 0,
                preferred_provider_id: Some(input.provider_id.clone()),
                preferred_model_id: Some(input.model_id.clone()),
                preferred_account_id: input.account_id.clone(),
                project_directory_id: None,
                model_selection: None,
                bot_id: None,
                mode: kanto_contracts::runs::AgentRunMode::Build,
                agent_id: None,
                thinking_variant: None,
                speed_variant: None,
                attachment_ids: vec![],
                worktree: None,
            },
            acceptance_criteria: vec![
                "Observe the original native transport without asserting task completion.".into(),
            ],
            limits: TaskLimits {
                model_attempts: 2,
                tool_calls: 1,
                parallel_workers: 0,
                elapsed_seconds: 60,
            },
        },
    )
    .await?;
    let owner = crate::runs::coordinator::try_acquire_run_owner(&resources.data_dir, &task.run_id)?
        .ok_or_else(|| anyhow::anyhow!("Original native run is already physically owned."))?;
    anyhow::ensure!(
        crate::runs::lifecycle::mark_running(&resources.store.database, &task.run_id).await?,
        "Original native run did not enter Running."
    );
    let context = context.with_run_owner(Some(owner.clone()));
    let (_, request, _, _, _) =
        crate::runs::service::load_execution(&resources.store.database, &task.run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Original accepted native request is unavailable."))?;
    let mut runtimes = crate::runs::coordinator::resolve_runtimes(
        &context,
        caller.principal().user_id(),
        Some(&input.provider_id),
        Some(&input.model_id),
        input.account_id.as_deref(),
    )
    .await?;
    anyhow::ensure!(
        runtimes.len() == 1,
        "Original exact native route is unavailable."
    );
    let runtime = runtimes.pop().unwrap();
    let (prepared, receipt) =
        super::prepare_native(&context, &request, &runtime, input, &task.run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Observed original native capability is absent."))?;
    Ok(Owned {
        prepared,
        receipt,
        resources: resources.clone(),
        run: task.run_id,
        _owner: owner,
        _admission: admission,
    })
}

//! Private schedule -> common task acceptance bridge. Daemon supplies its ONE
//! installed admission/context; schedule timers cannot construct another loop.
use super::{q, task_intent, Failure};
use crate::{
    identity::Principal,
    runs::context::AdmittedRunRequest,
    storage::db::{Database, Transaction},
};
use kanto_contracts::{
    schedules::*,
    tasks::{SubmitTask, TaskHandle},
};
use std::sync::Arc;
pub type ScheduleAdmission = Arc<
    dyn Fn(
            Principal,
            ScheduledSubmission,
        ) -> crate::integrations::communication::AdmissionFuture<'static, TaskHandle>
        + Send
        + Sync,
>;
/// Cannot be built from ingress DTOs. Exact occurrence/configuration and live
/// role/Bot epoch evidence were resolved from the owning runtime database.
pub struct ScheduledSubmission {
    occurrence: q::Occurrence,
    input: SubmitTask,
    epochs: q::authority::Epochs,
}
impl ScheduledSubmission {
    pub fn intent(&self) -> &SubmitTask {
        &self.input
    }
    /// Existing local chat selected by the owner, if this run reuses one.
    pub(crate) fn target_chat(&self) -> Option<i64> {
        self.occurrence.definition.target_chat_id
    }

    pub(crate) async fn require_target_in(
        &self,
        tx: &mut Transaction<'_>,
        principal: &Principal,
        chat: i64,
    ) -> anyhow::Result<()> {
        super::check_target_in(tx, principal, &self.occurrence.definition, chat).await
    }

    /// Exact saved workflow version pinned by this occurrence, if it runs one.
    pub fn scheduled_workflow(&self) -> Option<&ScheduledWorkflow> {
        self.occurrence.definition.workflow.as_ref()
    }
    /// An already committed task ACK may be reconciled, but never rebound to a
    /// new occurrence or synthesized from an ordinary task's operation ID.
    pub(crate) async fn require_committed_in(
        &self,
        tx: &mut Transaction<'_>,
        principal: &Principal,
        run: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            principal.user_id() == self.occurrence.principal
                && q::authority::matches_capture_in(
                    tx,
                    &self.occurrence.view.id,
                    run,
                    principal.user_id()
                )
                .await?,
            "Existing task does not carry this exact scheduled acceptance."
        );
        Ok(())
    }
    pub(crate) async fn capture(
        tx: &mut Transaction<'_>,
        occurrence: q::Occurrence,
    ) -> anyhow::Result<Self> {
        let input = task_intent(&occurrence)?;
        let epochs = q::authority::epochs(
            tx,
            &occurrence.principal,
            occurrence.definition.bot_id.as_deref(),
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Schedule current owner/bot authority is unavailable."))?;
        Ok(Self {
            occurrence,
            input,
            epochs,
        })
    }
    /// Parent/common admission calls after ALL preparation waits, in the SAME
    /// acceptance writer after inserting run, before commit. Any failure rolls
    /// back task/chat/prompt/run/captures together. Never after ACK or inference.
    pub async fn freeze(
        &self,
        tx: &mut Transaction<'_>,
        principal: &Principal,
        request: &AdmittedRunRequest,
        run: &str,
    ) -> anyhow::Result<()> {
        let o = &self.occurrence;
        let d = &o.definition;
        anyhow::ensure!(
            principal.is_admin()
                && principal.user_id() == o.principal
                && request.execution_principal.as_deref() == Some(o.principal.as_str())
                && d.target_chat_id.is_none_or(|chat| chat == request.chat_id)
                && request.prompt == d.prompt
                && request.project_directory_id == d.project_directory_id
                && request.access_scope == Some(d.access_scope)
                && d.bot_id
                    .as_ref()
                    .is_none_or(|id| request.bot_id.as_ref() == Some(id))
                && d.agent_id
                    .as_ref()
                    .is_none_or(|id| request.agent_id.as_ref() == Some(id))
                && request.connector_delegation.is_none(),
            "Schedule prepared work differs from its exact accepted occurrence."
        );
        match &d.selection {
            ScheduleSelection::Direct {
                provider_id,
                account_id,
                model_id,
            } => anyhow::ensure!(
                request.selected_pool.is_none()
                    && request.preferred_provider_id.as_ref() == Some(provider_id)
                    && request.preferred_account_id.as_ref() == Some(account_id)
                    && request.preferred_model_id.as_ref() == Some(model_id),
                "Schedule exact selection was substituted."
            ),
            ScheduleSelection::Pool {
                pool_id,
                alias_id,
                revision,
            } => {
                let expected = kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                    pool_id: pool_id.clone(),
                    alias_id: alias_id.clone(),
                    revision: *revision,
                };
                let selected = request
                    .selected_pool
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Schedule pool capture is missing."))?;
                anyhow::ensure!(
                    selected.intent() == &expected
                        && request.model_selection.as_ref() == Some(&expected),
                    "Schedule pool revision was substituted."
                );
                crate::providers::pools::recheck_admission(tx, selected, &o.principal, 0).await?;
            }
        }
        let current = q::find_occurrence(tx, &o.principal, &o.view.id)
            .await?
            .ok_or(Failure::Unavailable)?;
        let schedule = q::load(tx, &o.principal, &o.view.schedule_id)
            .await?
            .ok_or(Failure::Unavailable)?;
        anyhow::ensure!(
            current.view.state == OccurrenceState::Admitting
                && current.definition == *d
                && schedule.revision == o.view.schedule_revision
                && !schedule.retired
                && schedule.definition == *d,
            "Schedule occurrence/configuration changed while common admission was preparing."
        );
        super::check_run_in(tx, principal, d).await?;
        let mut expected = self.epochs.clone();
        if d.bot_id.is_none() && request.bot_id.is_some() {
            let actual = q::authority::epochs(tx, &o.principal, request.bot_id.as_deref())
                .await?
                .ok_or_else(|| {
                    anyhow::anyhow!("Resolved schedule bot authority is unavailable.")
                })?;
            anyhow::ensure!(
                actual.owner == expected.owner,
                "Schedule owner role epoch changed during preparation."
            );
            expected = actual;
        }
        q::authority::freeze(
            tx,
            &o.view.id,
            run,
            &o.principal,
            request.bot_id.as_deref(),
            &expected,
        )
        .await
    }
}
pub(crate) async fn ask_to_post(
    context: &crate::runs::coordinator::RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<bool> {
    use kanto_contracts::bots::{BotAskAnswer, BotScope};
    let database = context.database;
    if !q::authority::is_scheduled_root(database, run).await? {
        return Ok(true);
    }
    require_current_effect(database, run).await?;
    if crate::runs::bot_asks::current_bot(database, request)
        .await?
        .is_some_and(|bot| bot.ask_first.contains(&BotScope::Messages))
    {
        let answer = crate::runs::bot_asks::ask(
            database,
            &context.handles,
            request,
            run,
            None,
            BotScope::Messages,
            "post a message".into(),
            None,
        )
        .await?;
        if answer != BotAskAnswer::Allowed {
            return Ok(false);
        }
        require_current_effect(database, run).await?;
    }
    Ok(true)
}

/// Current effect owner calls for inference/compaction/tools/files/children,
/// after waits immediately before effects. Scheduled descendants share capture.
pub async fn require_current_effect(database: &Database, run: &str) -> anyhow::Result<()> {
    anyhow::ensure!(q::authority::current(database, run).await? != Some(false), "Schedule captured owner/bot authority changed or its atomic admission capture is missing. No new effect is authorized.");
    Ok(())
}

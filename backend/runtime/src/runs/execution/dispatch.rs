//! Narrow HTTP wrapper over the existing run effect authority. Capture once,
//! before credential/session waits; every auxiliary/final request consumes it.
use crate::{
    configuration::network::{HttpDispatchEffect, HttpDispatchGuard},
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::Database,
};
use std::{future::Future, pin::Pin, sync::Arc};

struct RunDispatch {
    // Keep the original physical run claim through an actor-owned exchange,
    // including cancellation after its submitting future has been dropped.
    _physical_owner: Box<dyn Send + Sync>,
    authority: crate::projects::effect::LiveAuthority,
    database: Database,
    run: String,
    receipt: Option<Arc<super::stream::operation::Receipt>>,
}
impl RunDispatch {
    async fn authorize_current(&self, generation: bool) -> anyhow::Result<()> {
        (self.authority)().await?;
        if let Some(receipt) = &self.receipt {
            receipt.authorize_current(&self.database, &self.run).await?;
        }
        // Read-only allowance discovery runs before routing reserves a model
        // attempt. Generation (including receipt-less sends) still requires it.
        anyhow::ensure!(
            (!generation && self.receipt.is_none())
                || crate::storage::db::queries::providers::inference::model_budget_current(
                    &self.database,
                    &self.run,
                    i64::try_from(crate::storage::unix_timestamp()?)?,
                )
                .await?,
            "Accepted shared provider limits expired or are unavailable; no new request was sent."
        );
        // Budget/instruction reads may wait. Recheck the SAME admitted
        // role/grants/schedule/cancellation after those reads, not defaults.
        (self.authority)().await
    }
}
impl HttpDispatchGuard for RunDispatch {
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.authorize_current(false))
    }

    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        // Auxiliary requests such as token exchange check the current grant. They do
        // not claim the run's generation; only the inference send does.
        self.authorize_effect(HttpDispatchEffect::Current)
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.authorize_current(effect == HttpDispatchEffect::Generation)
                .await?;
            if effect == HttpDispatchEffect::Generation {
                if let Some(receipt) = &self.receipt {
                    receipt.begin_generation(&self.database, &self.run).await?;
                }
                // The original reservation writer may wait. Never send from the
                // earlier grant snapshot after that wait.
                self.authorize_current(true).await?;
            }
            Ok(())
        })
    }
}

pub(crate) fn provider_http_guard_with_receipt(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    receipt: Option<Arc<super::stream::operation::Receipt>>,
) -> Arc<dyn HttpDispatchGuard> {
    Arc::new(RunDispatch {
        _physical_owner: Box::new(context.capture_provider_context()),
        authority: context.provider_effect_authority(request, run),
        database: context.database.clone(),
        run: run.into(),
        receipt,
    })
}

/// The existing shared counter owner includes ordinary chat, task descendants
/// and connector admission. Never reserve again for OAuth/model/poll requests.
pub(crate) async fn reserve_model(context: &RunContext<'_>, run: &str) -> anyhow::Result<()> {
    // Task work records its limit reason and stops the task. Ordinary chat and
    // connector work only refuse this attempt; callers such as compaction may
    // treat that refusal as non-fatal.
    if crate::storage::db::queries::tasks::task_for_run(context.database, run)
        .await?
        .is_some()
    {
        return crate::tasks::limits::reserve_model(context.database, run).await;
    }
    let reserved = crate::storage::db::queries::tasks::reserve_shared_effect(
        context.database,
        run,
        true,
        false,
    )
    .await?;
    require_chat_model_reservation(reserved)
}

/// Debit in the same writer as the realtime transcription's first dispatch.
pub(crate) async fn reserve_model_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    run: &str,
    task: bool,
) -> anyhow::Result<Option<bool>> {
    if task {
        if let Some(reserved) =
            crate::runs::admission::delegated_connectors::reserve_in(tx, run, true).await?
        {
            return Ok(Some(reserved));
        }
    }
    crate::storage::db::queries::tasks::reserve_shared_effect_in(tx, run, true, task).await
}

pub(crate) async fn require_model_reservation(
    database: &Database,
    run: &str,
    task: bool,
    reserved: Option<bool>,
) -> anyhow::Result<()> {
    if task {
        crate::tasks::limits::require_reservation(database, run, reserved).await
    } else {
        require_chat_model_reservation(reserved)
    }
}

fn require_chat_model_reservation(reserved: Option<bool>) -> anyhow::Result<()> {
    match reserved {
        Some(true) => Ok(()),
        Some(false) => anyhow::bail!(
            "Accepted shared model-attempt or elapsed limit reached; no provider request was sent."
        ),
        None => anyhow::bail!(
            "Accepted provider work limits are unavailable; no provider request was sent."
        ),
    }
}

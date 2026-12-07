//! Original caller admission and durable capture; never a second execution
//! owner, synthetic login or caller-disposal cancellation signal.
use crate::{
    identity::Principal,
    resources::Admission,
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::{queries::runs::original_authority as queries, Transaction},
};

pub(crate) async fn begin(
    context: &RunContext<'_>,
    principal: &Principal,
) -> anyhow::Result<Admission> {
    let caller = context.admission_caller.as_ref().ok_or_else(|| anyhow::anyhow!(
        "Ordinary work requires its original authenticated session/device caller; Principal alone cannot authorize acceptance."))?;
    caller.require_original_context(context, principal)?;
    caller
        .admit_for(context.database, principal.user_id(), &context.credentials)
        .await
}

pub(crate) async fn require_in(
    context: &RunContext<'_>,
    tx: &mut Transaction<'_>,
    principal: &Principal,
) -> anyhow::Result<()> {
    let caller = context.admission_caller.as_ref().ok_or_else(|| {
        anyhow::anyhow!(
            "Original authenticated admission caller is missing; no new work is authorized."
        )
    })?;
    caller.require_original_context(context, principal)?;
    caller.verify_in_transaction(tx).await
}

pub(crate) async fn freeze_in(
    context: &RunContext<'_>,
    tx: &mut Transaction<'_>,
    principal: &Principal,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let caller = context
        .admission_caller
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Original admission caller is missing."))?;
    caller.require_original_context(context, principal)?;
    require_bot_engine_in(tx, request).await?;
    let capture = caller.capture_original_in(tx).await?;
    queries::freeze_root_in(tx, run, request, &capture).await?;
    require_accepted_in(context, tx, run, request).await
}

/// A later bot's turn inherits the accepted authority of the run before it. The caller
/// is not present, so nothing new is captured; the inherited origin must still be current.
pub(crate) async fn continue_in(
    tx: &mut Transaction<'_>,
    previous: &str,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    require_bot_engine_in(tx, request).await?;
    queries::continue_root_in(tx, previous, run, request).await?;
    require_accepted_in_tx(tx, run, request).await
}

async fn require_accepted_in_tx(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        queries::current_in(tx, run, request).await?,
        "Original accepted authority changed before commit; no new effect is authorized."
    );
    Ok(())
}

/// A run was prepared with its bot's engine before this transaction began. If the
/// bot was edited since, the run must not be accepted on the engine it had before.
pub(crate) async fn require_bot_engine_in(
    tx: &mut Transaction<'_>,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let (Some(bot), Some(principal)) = (request.bot_id(), request.execution_principal()) else {
        return Ok(());
    };
    let saved = crate::storage::db::queries::bots::engine_in(tx, principal, bot).await?;
    anyhow::ensure!(
        saved.as_ref() == request.engine(),
        "The bot changed while this run was starting. Send the message again."
    );
    Ok(())
}

pub(crate) async fn require_accepted_in(
    context: &RunContext<'_>,
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !context.handles.lifecycle.is_stopping() && queries::current_in(tx, run, request).await?,
        "Original accepted authority changed before commit; no new effect is authorized."
    );
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;

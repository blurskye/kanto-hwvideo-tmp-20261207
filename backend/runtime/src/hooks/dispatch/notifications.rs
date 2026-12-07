//! Revalidates the original hook authority before connector notification enqueue or send claims.

use super::*;

pub(super) fn unix_nanos(time: std::time::SystemTime) -> Result<i64> {
    Ok(i64::try_from(
        time.duration_since(std::time::UNIX_EPOCH)?.as_nanos(),
    )?)
}

fn before_deadline(deadline: i64) -> Result<bool> {
    let now = unix_nanos(std::time::SystemTime::now())?;
    Ok(now < deadline)
}

/// Existing connector delivery calls this immediately before its durable send
/// claim, retaining the original hook invocation ID in its outbox intent. It
/// does NOT authorize a different bot/destination or send an external message.
pub async fn require_notification_effect(
    resources: &RuntimeResources,
    invocation_id: &str,
) -> Result<()> {
    validation::id(invocation_id)?;
    let (view, capture, deadline) =
        q::notification_continuation(&resources.store.database, invocation_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Hook notification continuation unavailable."))?;
    ensure!(
        view.state == HookInvocationState::Running,
        "Hook notification is no longer eligible; pending/unknown outcomes are not replayed."
    );
    let hook = capture
        .hooks
        .iter()
        .find(|h| {
            h.definition.id == view.hook_id && h.definition.revision == view.definition_revision
        })
        .ok_or_else(|| anyhow::anyhow!("Hook notification snapshot unavailable."))?;
    ensure!(
        matches!(
            hook.definition.draft.action,
            HookAction::ConnectorNotification { .. }
        ),
        "Invocation is not a connector notification."
    );
    ensure!(
        before_deadline(deadline)?,
        "Hook notification deadline expired; no new send."
    );
    let run = capture
        .run_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Hook notification work unavailable."))?;
    let (_, request, _, _, _) =
        crate::runs::service::load_execution(&resources.store.database, run)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Hook notification work unavailable."))?;
    let context = for_run(
        resources,
        &request,
        run,
        Arc::new(capture.clone()),
        view.event,
        false,
        Arc::new(|_| {
            Box::pin(async {
                anyhow::bail!("Notification continuation cannot reserve or dispatch another hook.")
            })
        }),
    )
    .await?;
    current(&context, hook).await?;
    ensure!(
        before_deadline(deadline)?,
        "Hook notification deadline expired; no new send."
    );
    Ok(())
}
/// Final connector enqueue/send claim callback. Composition installs this only
/// on the connector runtime sharing resources.store.database; the opaque tx
/// is that owner's already-acquired writer, never a client-selected handle.
/// No action, reservation, secret resolution, pool reopen or network wait here.
pub async fn require_notification_effect_in(
    resources: &RuntimeResources,
    tx: &mut Transaction<'_>,
    invocation_id: &str,
) -> Result<()> {
    validation::id(invocation_id)?;
    ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime stopped before notification claim."
    );
    let now = crate::storage::unix_timestamp()? as i64;
    let (view, capture, deadline) = q::notification_continuation_in(tx, invocation_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Original notification invocation unavailable."))?;
    ensure!(
        view.state == HookInvocationState::Running && !capture.is_test,
        "Notification no longer has an eligible original claim; no replay."
    );
    let hook = capture
        .hooks
        .iter()
        .find(|hook| {
            hook.definition.id == view.hook_id
                && hook.definition.revision == view.definition_revision
        })
        .ok_or_else(|| anyhow::anyhow!("Original notification definition unavailable."))?;
    let HookAction::ConnectorNotification {
        bot_id,
        destination,
    } = &hook.definition.draft.action
    else {
        anyhow::bail!("Invocation is not a connector notification.")
    };
    ensure!(
        capture.bot_id.as_deref() == Some(bot_id.as_str())
            && hook.definition.draft.event == view.event,
        "Notification Bot/event differs from captured intent."
    );
    ensure!(
        before_deadline(deadline)? && q::active_in(tx, &capture.principal_id, hook).await?,
        "Notification expired or hook activation was revoked."
    );
    ensure!(
        q::scope_authorized(tx, &capture.principal_id, &hook.definition.draft.scope).await?
            && q::scope_authorized(
                tx,
                &capture.principal_id,
                &HookScope::Bot {
                    bot_id: bot_id.clone()
                }
            )
            .await?,
        "Notification original scope was revoked."
    );
    let run = capture
        .run_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Notification run unavailable."))?;
    ensure!(
        capture
            .connectors
            .iter()
            .any(|binding| binding.principal_id == capture.principal_id
                && binding.bot_id == *bot_id
                && binding.destination == *destination
                && binding.work_run_id.as_deref() == Some(run)),
        "Original notification destination binding unavailable; no current-Bot fallback."
    );
    let (status, raw) = q::notification_run_in(tx, &capture.principal_id, run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Original notification run authority unavailable."))?;
    let request = crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&raw)?;
    ensure!(
        request.connector_delegation.is_none()
            && request.project_directory_id == capture.directory_id
            && request.bot_id == capture.bot_id
            && request.execution_principal.as_deref() == Some(capture.principal_id.as_str()),
        "Notification capture differs from accepted run; sender is not a Principal."
    );
    ensure!(
        crate::runs::service::incomplete_snapshot_reason(&request).is_none(),
        "Notification accepted snapshot is incomplete."
    );
    let terminal = matches!(view.event, HookEventKind::Finished | HookEventKind::Failed);
    ensure!(
        status
            == match view.event {
                HookEventKind::Finished => "completed",
                HookEventKind::Failed => "failed",
                _ => "running",
            },
        "Notification does not match authoritative committed run state."
    );
    ensure!(
        crate::storage::db::queries::tasks::budget_eligible_in(tx, run, terminal, now).await?,
        "Notification original accepted budget/deadline is unavailable."
    );
    let policy =
        crate::storage::db::queries::tool_policy_settings::load(tx, &capture.principal_id).await?;
    ensure!(
        policy.revision == request.tool_policy_revision.unwrap_or(0),
        "Notification permissions changed since acceptance."
    );
    crate::policy::settings::intersect(
        &policy.policy,
        &format!("hook:{}", hook.definition.id),
        &crate::policy::settings::MeasuredEffect {
            project: capture.directory_id.as_deref(),
            path: None,
            program: None,
            host: None,
            path_confined: false,
            program_confined: false,
            network_confined: false,
        },
    )?;
    ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime stopped before final notification claim."
    );
    ensure!(
        before_deadline(deadline)?,
        "Hook notification deadline expired; no new send."
    );
    Ok(())
}

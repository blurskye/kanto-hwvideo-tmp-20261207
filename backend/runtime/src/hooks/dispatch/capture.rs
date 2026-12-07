//! Freezes hooks during admission and reconstructs context from the accepted run capture.

use super::*;

fn valid_for_capture(hook: &q::StoredHook) -> Result<bool> {
    let draft = &hook.definition.draft;
    match validation::validate(draft) {
        Ok(()) => Ok(true),
        Err(_) if draft.failure_policy == HookFailurePolicy::Warn => Ok(false),
        Err(error) => Err(error),
    }
}

/// Admission's transaction must encompass accepted run AND its capture.
/// Each actual engine declares exact observable events; empty/unknown fails closed.
#[cfg(test)]
pub(super) async fn freeze(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    capture_id: &str,
    run_id: String,
    directory_id: Option<String>,
    bot_id: Option<String>,
    connectors: Vec<HookConnectorBinding>,
    observable: &[HookEventKind],
) -> Result<()> {
    validation::id(capture_id)?;
    validation::id(&run_id)?;
    ensure!(
        principal.is_admin()
            && q::scope_authorized(tx, principal.user_id(), &HookScope::Machine).await?,
        "Hook admission authority unavailable."
    );
    ensure!(
        connectors.len() <= MAX_HOOKS,
        "Connector notification capture exceeds bounds."
    );
    for binding in &connectors {
        ensure!(
            Some(&binding.bot_id) == bot_id.as_ref()
                && binding.principal_id == principal.user_id()
                && binding.binding_revision > 0
                && binding.work_run_id.as_deref() == Some(run_id.as_str()),
            "Connector capture must belong to the admitted durable Bot/principal."
        );
    }
    let captured = q::capture(
        tx,
        principal.user_id(),
        capture_id,
        Some(run_id),
        directory_id,
        bot_id,
        connectors,
        valid_for_capture,
    )
    .await?;
    for hook in captured.hooks {
        configuration::authority(tx, principal, &hook.definition.draft).await?;
        ensure!(
            hook.definition.draft.failure_policy != HookFailurePolicy::Required
                || observable.contains(&hook.definition.draft.event),
            "Engine cannot enforce required hook {}. Reject before admission/provider dispatch.",
            hook.definition.id
        );
    }
    Ok(())
}
/// Common local admission's already-prepared immutable request. This also
/// rejects required action/project incompatibility before commit, not
/// after a paid turn reaches BeforeSuccess. Never derive the principal from
/// client fields or a delegated sender; delegated sealed authority needs its
/// own verified preparation consumer in the admission owner.
pub(crate) async fn freeze_prepared(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    run_id: &str,
    request: &crate::runs::context::AdmittedRunRequest,
    connectors: Vec<HookConnectorBinding>,
    observable: &[HookEventKind],
    installation: &HookInstallation,
) -> Result<()> {
    ensure!(
        request.connector_delegation.is_none(),
        "Local hook preparation cannot mint Principal authority for a delegated sender."
    );
    ensure!(
        request.execution_principal.as_deref() == Some(principal.user_id()),
        "Prepared hook request has another principal."
    );
    validation::id(run_id)?;
    let capture_id = super::run_capture_id(run_id);
    validation::id(&capture_id)?;
    ensure!(
        principal.is_admin()
            && q::scope_authorized(tx, principal.user_id(), &HookScope::Machine).await?,
        "Hook admission authority unavailable."
    );
    ensure!(
        connectors.len() <= MAX_HOOKS
            && connectors.iter().all(|binding| {
                Some(&binding.bot_id) == request.bot_id.as_ref()
                    && binding.principal_id == principal.user_id()
                    && binding.binding_revision > 0
                    && binding.work_run_id.as_deref() == Some(run_id)
            }),
        "Connector capture must belong to the admitted durable Bot/principal."
    );
    let mut hooks = q::applicable(
        tx,
        principal.user_id(),
        request.project_directory_id.as_deref(),
        request.bot_id.as_deref(),
        Some(run_id),
    )
    .await?;
    // Machine and project hooks may observe a specific Bot, but never other runs.
    hooks.retain(|hook| match &hook.definition.draft.action {
        HookAction::ConnectorNotification { bot_id, .. } => {
            request.bot_id.as_ref() == Some(bot_id)
                && !matches!(
                    &hook.definition.draft.scope,
                    HookScope::Bot { bot_id: scoped } if scoped != bot_id
                )
        }
        _ => true,
    });
    let mut validated = Vec::with_capacity(hooks.len());
    for hook in hooks {
        if valid_for_capture(&hook)? {
            validated.push(hook);
        }
    }
    let hooks = validated;
    let mut connectors = connectors;
    for hook in &hooks {
        let draft = &hook.definition.draft;
        if let HookAction::ConnectorNotification {
            bot_id,
            destination,
        } = &draft.action
        {
            if !connectors
                .iter()
                .any(|binding| &binding.bot_id == bot_id && &binding.destination == destination)
            {
                // Without an original binding the action can only warn, never send.
                if let Ok(binding) = crate::integrations::communication::capture_notification_in(
                    tx,
                    principal,
                    bot_id,
                    destination.clone(),
                    Some(run_id),
                )
                .await
                {
                    connectors.push(binding);
                }
            }
            continue;
        }
        configuration::authority(tx, principal, draft).await?;
        if draft.failure_policy == HookFailurePolicy::Required {
            ensure!(
                observable.contains(&draft.event),
                "Engine cannot enforce required hook {}. Reject before admission/provider dispatch.",
                hook.definition.id
            );
            validation::require_installation(draft, installation)?;
            validation::require_attempt(draft, request)?;
        }
    }
    q::insert_capture(
        tx,
        &q::CaptureRecord {
            id: capture_id,
            principal_id: principal.user_id().into(),
            run_id: Some(run_id.into()),
            is_test: false,
            directory_id: request.project_directory_id.clone(),
            bot_id: request.bot_id.clone(),
            connectors,
            hooks,
        },
    )
    .await
}

/// The delegated writer refuses required gates. Optional hooks are skipped:
/// their effects cannot borrow a login principal from the sealed sender grant.
pub(crate) async fn freeze_delegated(
    tx: &mut Transaction<'_>,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
) -> Result<()> {
    let delegated = request
        .connector_delegation
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Delegated authority unavailable."))?;
    ensure!(
        request.execution_principal.as_deref() == Some(delegated.owner_id.as_str()),
        "Delegated capture owner mismatch."
    );
    q::insert_capture(
        tx,
        &q::CaptureRecord {
            id: super::run_capture_id(run),
            principal_id: delegated.owner_id.clone(),
            run_id: Some(run.into()),
            is_test: false,
            directory_id: request.project_directory_id.clone(),
            bot_id: request.bot_id.clone(),
            connectors: vec![],
            hooks: vec![],
        },
    )
    .await
}

/// Context constructed only from a protected stored run and its persisted capture.
/// Terminal events use current grants but do not require a terminal run to be Running.
pub(crate) async fn for_run(
    resources: &RuntimeResources,
    request: &crate::runs::context::AdmittedRunRequest,
    run_id: &str,
    capture: Arc<q::CaptureRecord>,
    event: HookEventKind,
    background_job: bool,
    reserve: HookBudgetReservation,
) -> Result<HookContext> {
    ensure!(
        request.connector_delegation.is_none(),
        "Hook actions cannot construct a Principal for an external sender."
    );
    let principal_id = request
        .execution_principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Hook principal unavailable."))?;
    let role = resources
        .store
        .identity()
        .user_role(principal_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Hook principal is unavailable."))?;
    ensure!(role == "admin", "Hook principal was revoked.");
    let principal = Principal::verified(principal_id.into(), role);
    ensure!(
        capture.principal_id == principal_id
            && !capture.is_test
            && capture.run_id.as_deref() == Some(run_id)
            && capture.directory_id == request.project_directory_id
            && capture.bot_id == request.bot_id,
        "Hook capture does not match durable run provenance."
    );
    let tool_policy_revision = request.tool_policy_revision.unwrap_or(0);
    let database = resources.store.database.clone();
    let request = request.clone();
    let checkout = request.worktree.as_ref().map(|tree| tree.path.clone());
    let run = run_id.to_owned();
    let requirement = if background_job {
        crate::policy::access::RunStatusRequirement::BackgroundCommand
    } else {
        crate::policy::access::RunStatusRequirement::Running
    };
    let live: LiveAuthority = Arc::new(move || {
        let database = database.clone();
        let request = request.clone();
        let run = run.clone();
        Box::pin(async move {
            if matches!(event, HookEventKind::Finished | HookEventKind::Failed) {
                let execution = crate::runs::service::load_execution(&database, &run)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("Run unavailable."))?;
                ensure!(
                    execution.1.execution_principal == request.execution_principal
                        && execution.0
                            == if event == HookEventKind::Finished {
                                kanto_contracts::runs::RunLifecycleState::Completed
                            } else {
                                kanto_contracts::runs::RunLifecycleState::Failed
                            },
                    "Terminal hook does not match committed outcome."
                );
                crate::runs::service::require_current_authority(&database, &run).await
            } else {
                crate::policy::access::require_bound_for(
                    &database,
                    &request,
                    &run,
                    request.chat_id,
                    requirement,
                )
                .await
            }
        })
    });
    live().await?;
    let connectors = capture.connectors.clone();
    Ok(HookContext {
        background_job,
        checkout,
        #[cfg(unix)]
        project_copy: None,
        #[cfg(unix)]
        run_sandbox: None,
        resources: resources.clone(),
        principal,
        file_directory_id: capture.directory_id.clone(),
        capture,
        live,
        reserve,
        connectors,
        expected_event: Some(event),
        tool_policy_revision,
    })
}

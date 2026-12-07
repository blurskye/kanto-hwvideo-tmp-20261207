//! Native context boundary, called by the existing coordinator before transcript
//! assembly. No second loop, admission, background job or external request.
use super::*;
use crate::{
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::queries::settings_context_memory::{
        self as settings, CapturedMemoryPolicyChanged,
    },
};
#[cfg(test)]
mod original_writer_tests;

/// Normal native memory tool dispatch uses this scoped service, never the
/// historical unscoped constructor. The orchestrator owns tool-start/budgets.
pub(crate) async fn execute_for_run(
    database: &Database,
    data_dir: &Path,
    credential_store: &CredentialStore,
    credentials: &crate::credentials::CredentialCustody,
    lifecycle: &std::sync::Arc<crate::resources::RuntimeLifecycle>,
    request: &AdmittedRunRequest,
    run_id: &str,
    call_id: &str,
    arguments: &serde_json::Value,
    captured_memory: Option<&kanto_contracts::memory::MemorySettingsSnapshot>,
) -> anyhow::Result<String> {
    crate::runs::service::require_current_authority(database, run_id).await?;
    crate::runs::cancellation::ensure_not_cancelled(database, run_id, lifecycle).await?;
    let user = request
        .execution_principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Memory tool has no admitted principal."))?;
    let role = crate::identity::IdentityService::new(database.clone())
        .user_role(user)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Memory principal is no longer enabled."))?;
    let principal = crate::identity::Principal::verified(user.into(), role);
    let scope_chat = request.memory_chat.unwrap_or(request.chat_id);
    let mut service = MemoryService::for_principal(
        database,
        data_dir,
        credential_store,
        &principal,
        Some(scope_chat),
    )
    .await?;
    let captured = captured_memory.ok_or_else(|| {
        anyhow::anyhow!("Memory policy was not captured at admission; no agent memory operation.")
    })?;
    anyhow::ensure!(
        service.settings_snapshot().await? == *captured,
        "Captured memory is off or its policy changed; no agent memory effect."
    );
    service.captured_policy = Some(captured.clone());
    service.bot_memory = Some(request.memory_layers());
    service.memory_worker = request.memory_worker;
    if let Some(bot) = request.memory_bot_id() {
        anyhow::ensure!(
            queries::owns_chat_bot(database, user, scope_chat, bot).await?,
            "Memory bot scope changed."
        );
        service.bot_id = Some(bot.to_owned());
    }
    if request.connector_delegation.is_some() {
        // A sender is not the owner: records stay in its own thread.
        anyhow::ensure!(
            captured.settings.layers.agent,
            "Connector thread memory is off."
        );
        service.session_only = true;
    }
    service.bind_accepted_run(run_id, lifecycle);
    service.model_turn =
        crate::tools::invocation::current_tool_run().and_then(|run| run.model_turn);
    service.provider_credentials = Some(credentials.clone());
    let result = service.execute_tool(scope_chat, call_id, arguments).await;
    crate::runs::service::require_current_authority(database, run_id).await?;
    crate::runs::cancellation::ensure_not_cancelled(database, run_id, lifecycle).await?;
    result
}

/// The profile a run's prompt gets from its captured policy. Memory agent runs
/// receive none: they are asked about the records and need not preload them.
pub(crate) async fn for_run(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run_id: &str,
    captured_memory: Option<&kanto_contracts::memory::MemorySettingsSnapshot>,
) -> anyhow::Result<Option<String>> {
    crate::runs::service::require_current_authority(context.database, run_id).await?;
    crate::runs::cancellation::ensure_not_cancelled(
        context.database,
        run_id,
        &context.handles.lifecycle,
    )
    .await?;
    // External sender is NOT an authenticated human. There is no sealed memory
    // grant vocabulary yet, so never mint an owner administrator for the profile.
    if request.connector_delegation.is_some() || request.memory_worker {
        return Ok(None);
    }
    // Disabled memory must not invoke its privileged owner at all.
    let Some(captured_memory) = captured_memory.filter(|_| request.memory_layers().enabled())
    else {
        return Ok(None);
    };
    let user = request
        .execution_principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Memory profile has no admitted principal."))?;
    let role = crate::identity::IdentityService::new(context.database.clone())
        .user_role(user)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Memory profile principal is no longer enabled."))?;
    let principal = crate::identity::Principal::verified(user.into(), role);
    let scope_chat = request.memory_chat.unwrap_or(request.chat_id);
    let mut service = MemoryService::for_principal(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &principal,
        Some(scope_chat),
    )
    .await?;
    if let Some(bot) = request.memory_bot_id() {
        anyhow::ensure!(
            queries::owns_chat_bot(context.database, user, scope_chat, bot).await?,
            "Memory bot scope changed."
        );
        service.bot_id = Some(bot.to_owned());
    }
    service.captured_policy = Some(captured_memory.clone());
    service.bot_memory = Some(request.memory_layers());
    let project = if let Some(directory) = request.project_directory_id() {
        let mut tx = context.database.transaction().await?;
        let project =
            crate::storage::db::queries::projects::linked_project(&mut tx, user, directory).await?;
        tx.commit().await?;
        project
    } else {
        None
    };
    let profile = service
        .profile(scope_chat, project, &captured_memory.settings)
        .await;
    crate::runs::service::require_current_authority(context.database, run_id).await?;
    crate::runs::cancellation::ensure_not_cancelled(
        context.database,
        run_id,
        &context.handles.lifecycle,
    )
    .await?;
    let profile = match profile {
        Ok(profile) => profile,
        Err(error) if error.is::<CapturedMemoryPolicyChanged>() => {
            warn_profile_policy_changed(run_id);
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let Some(profile) = profile else {
        return Ok(None);
    };
    // Inspection stores the actual included text plus source versions; it never
    // rebuilds an old prompt from current records or includes private replay.
    let provenance = serde_json::to_string(&profile.records)?;
    let captured = crate::conversations::inspection::capture_message(
        request.chat_id,
        &format!(
            "Memory profile · settings revision {} · {}",
            captured_memory.revision, provenance
        ),
        "sourced evidence",
        &profile.text,
        None,
    )?;
    match settings::record_profile_for_run(
        context.database,
        user,
        &captured,
        captured_memory,
        run_id,
        &context.handles.lifecycle,
    )
    .await
    {
        Ok(()) => Ok(Some(profile.text)),
        Err(error) if error.is::<CapturedMemoryPolicyChanged>() => {
            crate::runs::service::require_current_authority(context.database, run_id).await?;
            crate::runs::cancellation::ensure_not_cancelled(
                context.database,
                run_id,
                &context.handles.lifecycle,
            )
            .await?;
            warn_profile_policy_changed(run_id);
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn warn_profile_policy_changed(run_id: &str) {
    tracing::warn!(
        run_id,
        "Memory profile skipped because settings changed; start a new run to use them"
    );
}

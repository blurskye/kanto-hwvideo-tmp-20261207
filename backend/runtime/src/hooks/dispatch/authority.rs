//! Rechecks current hook grants, budgets and tool policy at each effect boundary.

use super::*;

pub(in crate::hooks) async fn current(context: &HookContext, hook: &q::StoredHook) -> Result<()> {
    ensure!(
        !context.resources.handles.lifecycle.is_stopping(),
        "Runtime stopped."
    );
    (context.live)().await?;
    if let Some(run) = context.capture.run_id.as_deref() {
        let terminal = matches!(
            context.expected_event,
            Some(HookEventKind::Finished | HookEventKind::Failed)
        );
        ensure!(
            if context.background_job {
                crate::storage::db::queries::tasks::job_budget_eligible(
                    &context.resources.store.database,
                    run,
                )
                .await?
            } else {
                crate::storage::db::queries::tasks::budget_eligible(
                    &context.resources.store.database,
                    run,
                    terminal,
                    crate::storage::unix_timestamp()? as i64,
                )
                .await?
            },
            "Accepted hook work-tree budget/deadline is unavailable."
        );
    }
    ensure!(
        q::active(
            &context.resources.store.database,
            context.principal.user_id(),
            hook,
            context.capture.is_test
        )
        .await?,
        "Hook disabled, retired, changed test definition or revoked activation."
    );
    let action = &hook.definition.draft.action;
    let command = action.command();
    if let Some(command) = command.filter(|command| !command.secrets.is_empty()) {
        let bindings: Vec<_> = command
            .secrets
            .iter()
            .map(|binding| {
                (
                    binding.environment_name.clone(),
                    kanto_contracts::secrets::SecretRef {
                        id: binding.secret_id.clone(),
                        revision: binding.expected_revision,
                    },
                )
            })
            .collect();
        crate::credentials::named::NamedSecrets::new(
            context.resources.store.database.clone(),
            context.resources.credentials.clone(),
        )
        .authorize_environment(
            context.principal.user_id(),
            context.command_project(&hook.definition.draft),
            kanto_contracts::secrets::SecretConsumerKind::HookEnvironment,
            &hook.definition.id,
            &bindings,
            crate::storage::unix_timestamp()? as i64,
        )
        .await
        .map_err(|_| HookSetupError::NamedSecrets)?;
    }
    let project = action
        .directory_id()
        .or_else(|| context.command_project(&hook.definition.draft));
    let path = match action {
        HookAction::Check {
            check: HookCheck::FileExists { path, .. },
        } => Some(path.as_str()),
        _ => None,
    };
    let program = command.map(|command| command.executable.as_str());
    let measured = crate::policy::settings::MeasuredEffect {
        project,
        path,
        program,
        host: None,
        path_confined: path.is_some(),
        program_confined: false,
        network_confined: false,
    };
    let policies =
        crate::policy::settings::ToolPolicies::new(context.resources.store.database.clone());
    // A bot's "Ask first" covers the model's tool calls. Hooks are commands the
    // person set up themselves, so they run without a second question.
    policies
        .require(
            context.principal.user_id(),
            context.tool_policy_revision,
            &format!("hook:{}", hook.definition.id),
            &measured,
        )
        .await?;
    if program.is_some() {
        policies
            .require(
                context.principal.user_id(),
                context.tool_policy_revision,
                "command_run",
                &measured,
            )
            .await?;
    }
    let mut tx = context.resources.store.database.transaction().await?;
    configuration::authority(&mut tx, &context.principal, &hook.definition.draft).await?;
    tx.rollback().await?;
    (context.live)().await
}
pub(super) fn effect_authority(context: &HookContext, hook: &q::StoredHook) -> LiveAuthority {
    let context = context.clone();
    let hook = hook.clone();
    Arc::new(move || {
        let context = context.clone();
        let hook = hook.clone();
        Box::pin(async move { current(&context, &hook).await })
    })
}

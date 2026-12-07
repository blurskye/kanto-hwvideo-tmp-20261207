//! Connects Linux hooks to protected command execution, managed formatting and
//! connector notifications.
//! `command_installation`, `command_run` and `notification_adapter` build or run
//! these effects using the daemon's existing resources.
//! It does not define hook rules or run a separate command supervisor; `hooks`
//! owns the rules and `execution::command` owns subprocesses.
#![cfg(target_os = "linux")]
mod formatter;
mod notification;
use crate::{
    credentials::named::NamedSecrets,
    execution::command::{self, TypedInvocation},
    hooks::{
        dispatch::HookSetupError, effect_directory, HookCommandDispatch, HookEffectResult,
        HookInstallation,
    },
    projects::Projects,
    resources::RuntimeResources,
};
use anyhow::{ensure, Result};
use kanto_contracts::{
    secrets::{SecretConsumerKind, SecretRef},
    tools::project::CommandStatus,
};
pub use notification::notification_adapter;
use std::{path::PathBuf, sync::Arc, time::Duration};

/// Installs the command, managed formatter and native command owners from the
/// daemon's existing resources. Connector notifications stay explicit: a hook
/// never opens one.
pub fn command_installation(resources: RuntimeResources) -> HookInstallation {
    let secrets = NamedSecrets::new(
        resources.store.database.clone(),
        resources.credentials.clone(),
    );
    let command_resources = resources.clone();
    let command_secrets = secrets.clone();
    let command = Arc::new(move |dispatch| {
        let resources = command_resources.clone();
        let secrets = command_secrets.clone();
        Box::pin(async move { run_command(&resources, secrets, dispatch).await })
            as crate::hooks::HookEffectFuture
    });
    let native_command: crate::hooks::NativeCommandAdapter =
        Arc::new(|dispatch: crate::hooks::NativeCommandDispatch| {
            Box::pin(async move {
                let authority = dispatch.authority;
                command::run_authorized(
                    &dispatch.owner,
                    dispatch.lease,
                    &dispatch.command,
                    authority,
                    dispatch.engine,
                    dispatch.cancelled,
                )
                .await
            })
        });
    HookInstallation {
        events: crate::hooks::installed_events(),
        command: Some(command),
        formatter: Some(formatter::adapter(resources, secrets)),
        notification: None,
        command_secrets: true,
        native_command: Some(native_command),
    }
}

pub async fn run_command(
    resources: &RuntimeResources,
    secrets: NamedSecrets,
    dispatch: HookCommandDispatch,
) -> Result<HookEffectResult> {
    match run_process(resources, secrets, dispatch, None).await {
        Ok(result) => Ok(classify(&result)),
        Err(error) if error.downcast_ref::<tokio::task::JoinError>().is_some() => {
            Ok(HookEffectResult::Unknown)
        }
        Err(error) => Err(error),
    }
}

async fn run_process(
    resources: &RuntimeResources,
    secrets: NamedSecrets,
    mut dispatch: HookCommandDispatch,
    formatter_input: Option<(Arc<crate::projects::Directory>, String, String)>,
) -> Result<command::CommandResult> {
    ensure!(
        !dispatch.hook_id.is_empty() && dispatch.hook_id.len() <= 128,
        "Accepted hook identity unavailable."
    );
    ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime stopped; no hook command started."
    );
    if let Some(sandbox) = dispatch.sandbox.take() {
        return run_in_copy(resources, dispatch, sandbox, formatter_input).await;
    }
    (dispatch.authority)().await?;
    let principal = dispatch.principal;
    let checkout = dispatch.checkout;
    let project = dispatch.project.clone();
    let projects = Projects::new(resources.store.database.clone());
    projects.authorize(&principal, &project).await?;
    let directory = Arc::new(
        effect_directory(
            &projects,
            principal.user_id(),
            &project,
            checkout.as_deref(),
        )
        .await?,
    );
    directory
        .check_directory(&dispatch.command.cwd)
        .map_err(|_| HookSetupError::WorkingDirectory)?;
    // Same physical lease, acquired before original effects take it. Never wait
    // recursively on a protected original effect and never create a second lock.
    let lease = directory.mutation_lease()?;
    let executable = PathBuf::from(dispatch.command.executable);
    let build_invocation = if formatter_input.is_some() {
        TypedInvocation::formatter
    } else {
        TypedInvocation::new
    };
    let invocation = build_invocation(
        executable.clone(),
        dispatch.command.arguments,
        dispatch.command.cwd,
        dispatch.stdin_metadata,
        u64::from(dispatch.timeout_seconds),
    )?;
    let bindings: Vec<_> = dispatch
        .command
        .secrets
        .into_iter()
        .map(|binding| {
            (
                binding.environment_name,
                SecretRef {
                    id: binding.secret_id,
                    revision: binding.expected_revision,
                },
            )
        })
        .collect();
    let hook_id = dispatch.hook_id;
    let authority = dispatch.authority;
    let before_spawn = {
        let authority = authority.clone();
        let lifecycle = resources.handles.lifecycle.clone();
        async move {
            ensure!(
                !lifecycle.is_stopping(),
                "Runtime stopped; no hook command started."
            );
            authority().await?;
            projects.authorize(&principal, &project).await?;
            let current = effect_directory(
                &projects,
                principal.user_id(),
                &project,
                checkout.as_deref(),
            )
            .await?;
            ensure!(
                directory.same_directory(&current)?,
                "Hook command project changed during preparation; no spawn."
            );
            ensure!(
                std::fs::metadata(&executable).is_ok_and(|metadata| metadata.is_file())
                    && rustix::fs::access(executable.as_path(), rustix::fs::Access::EXEC_OK)
                        .is_ok(),
                HookSetupError::Executable
            );
            let environment = if bindings.is_empty() {
                None
            } else {
                Some(
                    secrets
                        .resolve_environment(
                            principal.user_id(),
                            Some(&project),
                            SecretConsumerKind::HookEnvironment,
                            &hook_id,
                            &bindings,
                            crate::storage::unix_timestamp()? as i64,
                        )
                        .await
                        .map_err(|_| HookSetupError::NamedSecrets)?,
                )
            };
            authority().await?;
            ensure!(
                !lifecycle.is_stopping(),
                "Runtime stopped; no hook command started."
            );
            if let Some((frozen, path, revision)) = formatter_input {
                ensure!(
                    frozen.same_directory(&directory)?,
                    "Formatter directory changed before spawn."
                );
                if !formatter::matches_revision(&directory, &path, &revision)? {
                    return Err(HookSetupError::FormatterStale.into());
                }
            }
            Ok(environment)
        }
    };
    let custody = authority.clone();
    let lifecycle = resources.handles.lifecycle.clone();
    let cancelled = async move {
        loop {
            tokio::select! { biased; _ = lifecycle.wait_for_stop() => return Ok(()), result = authority() => result?, }
            tokio::select! { biased; _ = lifecycle.wait_for_stop() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}, }
        }
    };
    command::run_typed(
        &resources.handles.lifecycle,
        lease,
        invocation,
        before_spawn,
        Some(custody),
        cancelled,
    )
    .await
}
/// A hook runs through the run's own engine, as the run's shell commands do: on a bot
/// run's copy, or in the run's project for a hook not made for one project. The command
/// is the configured executable and arguments, each quoted, and the hook input goes to
/// stdin. The run's live authority already checks that the run still uses this folder.
async fn run_in_copy(
    resources: &RuntimeResources,
    dispatch: HookCommandDispatch,
    sandbox: crate::hooks::HookSandbox,
    formatter_input: Option<(Arc<crate::projects::Directory>, String, String)>,
) -> Result<command::CommandResult> {
    // The engines take secrets only with a shell command that has no input.
    ensure!(
        dispatch.command.secrets.is_empty(),
        HookSetupError::CopySecrets
    );
    let engine = sandbox.engine.ok_or(HookSetupError::CopyEngine)?;
    engine.health().map_err(|_| HookSetupError::CopyEngine)?;
    let authority = dispatch.authority;
    authority().await?;
    let directory = sandbox.directory;
    directory
        .check_directory(&dispatch.command.cwd)
        .map_err(|_| HookSetupError::WorkingDirectory)?;
    let lease = directory.mutation_lease()?;
    // Checked under the lease, so the file cannot change before the formatter reads it.
    if let Some((frozen, path, revision)) = &formatter_input {
        ensure!(
            frozen.same_directory(&directory)?,
            "Formatter directory changed before spawn."
        );
        if !formatter::matches_revision(&directory, path, revision)? {
            return Err(HookSetupError::FormatterStale.into());
        }
    }
    let request = command::CheckedCommand::new(kanto_contracts::tools::project::RunCommand {
        command: shell_line(&dispatch.command.executable, &dispatch.command.arguments),
        cwd: dispatch.command.cwd,
        timeout_seconds: Some(u64::from(dispatch.timeout_seconds).clamp(1, 1200)),
        background: false,
        notify: None,
    })?;
    let watched = authority.clone();
    let lifecycle = resources.handles.lifecycle.clone();
    let cancelled = async move {
        loop {
            tokio::select! { biased; _ = lifecycle.wait_for_stop() => return Ok(()), result = watched() => result?, }
            tokio::select! { biased; _ = lifecycle.wait_for_stop() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}, }
        }
    };
    command::run_authorized_with_input(
        &resources.handles.lifecycle,
        lease,
        &request,
        Some(dispatch.stdin_metadata),
        authority,
        engine,
        cancelled,
    )
    .await
}

/// `exec` of the executable and its arguments, each one single-quoted for `sh`.
fn shell_line(executable: &str, arguments: &[String]) -> String {
    let mut line = String::from("exec");
    for part in std::iter::once(executable).chain(arguments.iter().map(String::as_str)) {
        line.push_str(" '");
        line.push_str(&part.replace('\'', "'\\''"));
        line.push('\'');
    }
    line
}

fn classify(result: &command::CommandResult) -> HookEffectResult {
    if !result.outcome.cleanup_confirmed {
        return HookEffectResult::Unknown;
    }
    match result.outcome.status {
        CommandStatus::Exited if result.outcome.exit_code == Some(0) => HookEffectResult::Passed,
        CommandStatus::Exited
            if result.outcome.exit_code.is_some() || result.outcome.signal.is_some() =>
        {
            HookEffectResult::Denied
        }
        CommandStatus::TimedOut => HookEffectResult::TimedOut,
        CommandStatus::Cancelled => HookEffectResult::Cancelled,
        CommandStatus::OutputLimit | CommandStatus::Failed | CommandStatus::Exited => {
            HookEffectResult::Unknown
        }
    }
}
#[cfg(test)]
mod tests;

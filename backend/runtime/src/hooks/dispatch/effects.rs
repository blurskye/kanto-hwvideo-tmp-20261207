//! Builds bounded event metadata and invokes the installed command, formatter and connector owners.

use super::*;
use serde::Serialize;
use std::time::Duration;
use tokio::time::{self, Instant};

#[derive(Serialize)]
struct Metadata<'a> {
    schema_version: u16,
    event_id: &'a str,
    event: HookEventKind,
    run_id: &'a Option<String>,
    tool_kind: &'a Option<String>,
    file: Option<FileMetadata<'a>>,
    original_outcome: Option<HookOriginalOutcome>,
    file_target: &'a Option<kanto_contracts::projects::editor::FileTarget>,
    intent_fingerprint: &'a Option<String>,
    file_targets_observable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_absent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    needs_you: &'a Option<NeedsYouPayload>,
}
#[derive(Serialize)]
struct FileMetadata<'a> {
    directory_id: &'a str,
    path: &'a str,
    disk_revision: &'a str,
}
pub(super) fn metadata(event: &HookEvent, capture: &q::CaptureRecord) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(&Metadata {
        schema_version: HOOK_SCHEMA_VERSION,
        event_id: &event.id,
        event: event.kind,
        run_id: &capture.run_id,
        tool_kind: &event.tool_kind,
        file_target: &event.file_target,
        intent_fingerprint: &event.intent_fingerprint,
        file: event.file.as_ref().map(|f| FileMetadata {
            directory_id: &f.target.project_directory_id,
            path: &f.target.path,
            disk_revision: &f.revision.0,
        }),
        original_outcome: event.original_outcome,
        file_targets_observable: event.file_targets_observable,
        file_absent: event.file_absent.then_some(true),
        needs_you: &event.needs_you,
    })?;
    ensure!(
        payload.len() <= MAX_METADATA_BYTES,
        "Hook metadata exceeds its byte bound."
    );
    Ok(payload)
}
async fn preflight<'a>(
    context: &'a HookContext,
    hook: &q::StoredHook,
    event: &HookEvent,
    installation: &HookInstallation,
) -> Result<Option<&'a HookConnectorBinding>> {
    current(context, hook).await?;
    let draft = &hook.definition.draft;
    let support = validation::installed_support(draft, installation);
    ensure!(support.available, "Unsupported hook action.");
    // A Needs you hook is no part of an admitted run; its command's folder was authorized
    // when the hook was saved and is checked again by `current` above.
    if !context.capture.is_test && event.kind != HookEventKind::NeedsYou {
        let fixed = draft.action.directory_id().or(match &draft.scope {
            HookScope::Project { directory_id } => Some(directory_id.as_str()),
            HookScope::Machine | HookScope::Bot { .. } => None,
        });
        if let Some(directory) = fixed {
            ensure!(
                context.capture.directory_id.as_deref() == Some(directory),
                "Hook effect cannot expand the admitted run's exact project binding."
            );
        }
    }
    // A command not made for one project runs in the run's; a run without one skips it.
    if draft.action.command().is_some() {
        context
            .command_project(draft)
            .ok_or(HookSetupError::NoProject)?;
    }
    let binding = match &draft.action {
        HookAction::ConnectorNotification {
            bot_id,
            destination,
        } => Some(
            context
                .connectors
                .iter()
                .find(|binding| {
                    &binding.bot_id == bot_id
                        && &binding.destination == destination
                        && binding.principal_id == context.principal.user_id()
                        && context.capture.bot_id.as_ref() == Some(bot_id)
                })
                .ok_or(HookSetupError::ConnectorBinding)?,
        ),
        _ => None,
    };
    // Hooks use the chat's access and shared budget. An uncaptured connection
    // cannot send anything, so it warns without reserving a tool call.
    (context.reserve)(draft.timeout_seconds).await?;
    current(context, hook).await?;
    Ok(binding)
}

pub(super) async fn execute(
    context: &HookContext,
    hook: &q::StoredHook,
    event: &HookEvent,
    invocation: &str,
    installation: &HookInstallation,
    stdin_metadata: &[u8],
    notification_deadline: Option<std::time::SystemTime>,
) -> Result<HookEffectResult> {
    let draft = &hook.definition.draft;
    let deadline = Instant::now() + Duration::from_secs(u64::from(draft.timeout_seconds));
    let preflight = preflight(context, hook, event, installation);
    let binding = if matches!(
        &draft.action,
        HookAction::Check {
            check: HookCheck::FileExists { .. } | HookCheck::FileRevisionUnchanged
        }
    ) {
        match time::timeout_at(deadline, preflight).await {
            Ok(result) if Instant::now() < deadline => result?,
            _ => return Ok(HookEffectResult::TimedOut),
        }
    } else {
        preflight.await?
    };
    match &draft.action {
        HookAction::Check {
            check: HookCheck::FileExists { directory_id, path },
        } => {
            #[cfg(unix)]
            {
                file_check(context, hook, directory_id, path, None, deadline).await
            }
            #[cfg(not(unix))]
            {
                let _ = (directory_id, path);
                anyhow::bail!("File check unavailable.")
            }
        }
        HookAction::Check {
            check: HookCheck::FileRevisionUnchanged,
        } => {
            #[cfg(unix)]
            {
                if event.file_absent {
                    let target = event
                        .file_target
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("No exact captured file target."))?;
                    let directory = context.file_directory(&target.project_directory_id).await?;
                    let path = target.path.clone();
                    let latest =
                        tokio::task::spawn_blocking(move || directory.read_optional(&path))
                            .await??;
                    current(context, hook).await?;
                    return Ok(if latest.is_none() {
                        HookEffectResult::Passed
                    } else {
                        HookEffectResult::VersionConflict
                    });
                }
                let file = event
                    .file
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("No exact captured file target."))?;
                let directory_id = &file.target.project_directory_id;
                ensure!(
                    context.capture.directory_id.as_ref() == Some(directory_id),
                    "File event project differs from run."
                );
                file_check(
                    context,
                    hook,
                    directory_id,
                    &file.target.path,
                    Some(&file.revision.0),
                    deadline,
                )
                .await
            }
            #[cfg(not(unix))]
            {
                anyhow::bail!("Revision check unavailable.")
            }
        }
        HookAction::Command { command }
        | HookAction::Check {
            check: HookCheck::Command { command },
        } => {
            let adapter = installation
                .command
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Typed process owner unavailable."))?;
            let project = context
                .command_project(draft)
                .ok_or(HookSetupError::NoProject)?
                .to_owned();
            #[cfg(not(unix))]
            ensure!(
                matches!(draft.scope, HookScope::Project { .. }),
                HookSetupError::NoProject
            );
            adapter(HookCommandDispatch {
                invocation_id: invocation.to_owned(),
                hook_id: hook.definition.id.clone(),
                principal: context.principal.clone(),
                command: command.clone(),
                stdin_metadata: stdin_metadata.to_vec(),
                timeout_seconds: draft.timeout_seconds,
                authority: effect_authority(context, hook),
                checkout: context.checkout_for(&project),
                project,
                #[cfg(unix)]
                sandbox: context.command_sandbox(draft)?,
            })
            .await
        }
        HookAction::ManagedFormatter { command } => {
            let input = event
                .file
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Formatter immutable input unavailable."))?;
            ensure!(
                context.capture.directory_id.as_deref()
                    == Some(input.target.project_directory_id.as_str()),
                "Formatter scope mismatch."
            );
            let adapter = installation
                .formatter
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Guarded formatter publication unavailable."))?;
            #[cfg(not(unix))]
            ensure!(
                matches!(draft.scope, HookScope::Project { .. }),
                HookSetupError::NoProject
            );
            let checkout = context.checkout_for(&input.target.project_directory_id);
            // The adapter rechecks the captured disk revision under publication
            // custody; invoking an in-place formatter is forbidden.
            adapter(HookFormatterDispatch {
                invocation_id: invocation.to_owned(),
                hook_id: hook.definition.id.clone(),
                principal: context.principal.clone(),
                command: command.clone(),
                stdin_metadata: stdin_metadata.to_vec(),
                input,
                timeout_seconds: draft.timeout_seconds,
                authority: effect_authority(context, hook),
                checkout,
                #[cfg(unix)]
                sandbox: context.command_sandbox(draft)?,
            })
            .await
        }
        HookAction::ConnectorNotification { .. } => {
            let binding = binding.cloned().ok_or(HookSetupError::ConnectorBinding)?;
            let adapter = installation
                .notification
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Connector owner unavailable."))?;
            let deadline = notification_deadline
                .ok_or_else(|| anyhow::anyhow!("Hook notification deadline unavailable."))?;
            // The writer checks the same wall deadline. Wait on a monotonic
            // timer for what remains of the original invocation window.
            let now = tokio::time::Instant::now();
            let remaining = deadline
                .duration_since(std::time::SystemTime::now())
                .unwrap_or_default();
            adapter(HookNotificationDispatch {
                invocation_id: invocation.to_owned(),
                principal: context.principal.clone(),
                binding,
                run_id: context.capture.run_id.clone(),
                event: event.kind,
                outcome: event.original_outcome,
                deadline: now + remaining,
                authority: effect_authority(context, hook),
            })
            .await
        }
    }
}

#[cfg(unix)]
async fn file_check(
    context: &HookContext,
    hook: &q::StoredHook,
    directory_id: &str,
    path: &str,
    revision: Option<&str>,
    deadline: Instant,
) -> Result<HookEffectResult> {
    if Instant::now() >= deadline {
        return Ok(HookEffectResult::TimedOut);
    }
    let prepare = async {
        let directory = context.file_directory(directory_id).await?;
        current(context, hook).await?;
        Ok::<_, anyhow::Error>(directory)
    };
    let directory = match time::timeout_at(deadline, prepare).await {
        Ok(result) if Instant::now() < deadline => result?,
        _ => return Ok(HookEffectResult::TimedOut),
    };
    let path = path.to_owned();
    let revision = revision.map(str::to_owned);
    // Keep FileExists's last authority check at read start, but release it
    // (and the run owner it may hold) before entering the filesystem call.
    let authority = revision.is_none().then(|| {
        (
            tokio::runtime::Handle::current(),
            effect_authority(context, hook),
        )
    });
    let mut read = context
        .resources
        .handles
        .lifecycle
        .spawn_blocking_effect(
            context.capture.run_id.clone(),
            move || -> Result<HookEffectResult> {
                if Instant::now() >= deadline {
                    return Ok(HookEffectResult::TimedOut);
                }
                if let Some((executor, authority)) = authority {
                    let checked = executor.block_on(async move {
                        time::timeout_at(deadline, async move { authority().await }).await
                    });
                    match checked {
                        Ok(result) => result?,
                        Err(_) => return Ok(HookEffectResult::TimedOut),
                    }
                    if Instant::now() >= deadline {
                        return Ok(HookEffectResult::TimedOut);
                    }
                }
                if let Some(revision) = revision {
                    use sha2::Digest;
                    let latest = directory.read(&path)?;
                    let latest =
                        data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(latest.as_bytes()));
                    Ok(if latest == revision {
                        HookEffectResult::Passed
                    } else {
                        HookEffectResult::VersionConflict
                    })
                } else {
                    Ok(if directory.file_exists(&path)? {
                        HookEffectResult::Passed
                    } else {
                        HookEffectResult::Denied
                    })
                }
            },
        )
        .ok_or_else(|| anyhow::anyhow!("Runtime stopped before file check."))?;
    let result = match time::timeout_at(deadline, &mut read).await {
        Ok(result) if Instant::now() < deadline => result??,
        Ok(_) => return Ok(HookEffectResult::TimedOut),
        Err(_) => {
            // Abort a queued read, or join an active one before reporting cleanup.
            read.abort();
            let _ = read.await;
            return Ok(HookEffectResult::TimedOut);
        }
    };
    if result == HookEffectResult::TimedOut || Instant::now() >= deadline {
        return Ok(HookEffectResult::TimedOut);
    }
    match time::timeout_at(deadline, current(context, hook)).await {
        Ok(authority) if Instant::now() < deadline => {
            authority?;
            Ok(result)
        }
        _ => Ok(HookEffectResult::TimedOut),
    }
}

//! Managed formatting is a proposed edit, not an in-place formatter command.
use super::*;
use crate::{
    hooks::{FormatterAdapter, HookFormatterDispatch},
    projects::{effect, Directory},
};
use kanto_contracts::projects::editor::{FileSnapshot, MAX_FILE_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct FormatterInput<'a> {
    schema_version: u16,
    event: serde_json::Value,
    input: &'a FileSnapshot,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormatterOutput {
    schema_version: u16,
    formatted_content: String,
}

pub(super) fn adapter(resources: RuntimeResources, secrets: NamedSecrets) -> FormatterAdapter {
    Arc::new(move |dispatch| {
        let resources = resources.clone();
        let secrets = secrets.clone();
        Box::pin(async move { format(&resources, secrets, dispatch).await })
    })
}
async fn format(
    resources: &RuntimeResources,
    secrets: NamedSecrets,
    dispatch: HookFormatterDispatch,
) -> Result<HookEffectResult> {
    ensure!(dispatch.command.secrets.is_empty(), "Credential-bound formatter output is withheld by the supervisor; no proposed edit can be published.");
    ensure!(
        Directory::writable_path(&dispatch.input.target.path)
            .is_ok_and(|path| path == dispatch.input.target.path)
            && dispatch.input.revision.valid()
            && dispatch.input.content.len() <= MAX_FILE_BYTES,
        "Formatter immutable input unavailable."
    );
    ensure!(
        revision(&dispatch.input.content) == dispatch.input.revision.0,
        "Formatter input does not match its captured disk revision."
    );
    (dispatch.authority)().await?;
    let event: serde_json::Value = serde_json::from_slice(&dispatch.stdin_metadata)
        .map_err(|_| anyhow::anyhow!("Formatter event input invalid."))?;
    let input = serde_json::to_vec(&FormatterInput {
        schema_version: 1,
        event,
        input: &dispatch.input,
    })?;
    // A bot copy formats and publishes in the copy, never in the live project.
    let copy = dispatch.sandbox.is_some();
    let directory = match &dispatch.sandbox {
        Some(sandbox) => sandbox.directory.clone(),
        None => Arc::new(
            crate::hooks::effect_directory(
                &Projects::new(resources.store.database.clone()),
                dispatch.principal.user_id(),
                &dispatch.input.target.project_directory_id,
                dispatch.checkout.as_deref(),
            )
            .await?,
        ),
    };
    let authority = dispatch.authority;
    let result = super::run_process(
        resources,
        secrets,
        HookCommandDispatch {
            invocation_id: dispatch.invocation_id.clone(),
            hook_id: dispatch.hook_id,
            principal: dispatch.principal.clone(),
            command: dispatch.command,
            project: dispatch.input.target.project_directory_id.clone(),
            stdin_metadata: input,
            timeout_seconds: dispatch.timeout_seconds,
            authority: authority.clone(),
            checkout: dispatch.checkout.clone(),
            sandbox: dispatch.sandbox.clone(),
        },
        Some((
            directory.clone(),
            dispatch.input.target.path.clone(),
            dispatch.input.revision.0.clone(),
        )),
    )
    .await;
    let result = match result {
        Ok(result) => result,
        Err(error)
            if matches!(
                error.downcast_ref::<super::HookSetupError>(),
                Some(super::HookSetupError::FormatterStale)
            ) =>
        {
            return Ok(HookEffectResult::VersionConflict);
        }
        Err(error) if error.downcast_ref::<tokio::task::JoinError>().is_some() => {
            return Ok(HookEffectResult::Unknown)
        }
        Err(error) => return Err(error),
    };
    let classification = super::classify(&result);
    if classification != HookEffectResult::Passed {
        return Ok(classification);
    }
    let output = parse_output(
        &result.stdout,
        result.outcome.output_lossy,
        result.outcome.output_truncated,
    )?;
    // The process lease was settled/released. Publication obtains the normal
    // file-effect owner, rechecks live authority, then compares and writes under
    // that owner's lease. Captured input is never reopened as today's input.
    authority().await?;
    let frozen = directory.clone();
    let projects = Arc::new(Projects::new(resources.store.database.clone()));
    let principal = dispatch.principal;
    let project = dispatch.input.target.project_directory_id.clone();
    let checkout = dispatch.checkout;
    let final_authority: crate::projects::effect::LiveAuthority = Arc::new(move || {
        let authority = authority.clone();
        let projects = projects.clone();
        let principal = principal.clone();
        let project = project.clone();
        let frozen = frozen.clone();
        let checkout = checkout.clone();
        Box::pin(async move {
            authority().await?;
            // A copy's live authority already checks the run still uses this copy.
            if copy {
                return Ok(());
            }
            projects.authorize(&principal, &project).await?;
            let current = crate::hooks::effect_directory(
                &projects,
                principal.user_id(),
                &project,
                checkout.as_deref(),
            )
            .await?;
            ensure!(
                frozen.same_directory(&current)?,
                "Formatter directory changed before publication."
            );
            authority().await
        })
    });
    let input = dispatch.input;
    effect::mutate(
        resources.handles.lifecycle.clone(),
        None,
        directory,
        final_authority,
        move |directory| guarded_publish(directory, &input, &output.formatted_content),
    )
    .await
}
fn parse_output(stdout: &str, lossy: bool, truncated: bool) -> Result<FormatterOutput> {
    ensure!(
        !lossy && !truncated && stdout.len() <= command::FORMATTER_STDOUT_LIMIT,
        super::HookSetupError::FormatterProtocol
    );
    let output: FormatterOutput =
        serde_json::from_str(stdout).map_err(|_| super::HookSetupError::FormatterProtocol)?;
    ensure!(
        output.schema_version == 1 && output.formatted_content.len() <= MAX_FILE_BYTES,
        super::HookSetupError::FormatterProtocol
    );
    Ok(output)
}

// Keep the pre-spawn disk check for edits made outside the hook dispatcher.
pub(super) fn matches_revision(directory: &Directory, path: &str, expected: &str) -> Result<bool> {
    Ok(directory
        .read_optional(path)?
        .is_some_and(|content| revision(&content) == expected))
}

fn revision(content: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(content.as_bytes()))
}

/// Caller holds the SAME physical project mutation lease: the last disk
/// comparison and the bounded write both run under it. A preflight-only check
/// is unsafe.
fn guarded_publish(
    directory: &Directory,
    input: &FileSnapshot,
    proposed: &str,
) -> Result<HookEffectResult> {
    let before = directory.read(&input.target.path)?;
    if before != input.content || revision(&before) != input.revision.0 {
        return Ok(HookEffectResult::VersionConflict);
    }
    if proposed != before {
        directory.write_locked(
            &input.target.path,
            proposed,
            crate::projects::ExpectedFile::Content(&before),
        )?;
    }
    // Real disk observation, not an assumed response/empty success.
    let observed = directory.read(&input.target.path)?;
    ensure!(
        observed == proposed,
        "Formatter publication outcome not confirmed; reconcile same operation, no replay."
    );
    Ok(if proposed != before {
        HookEffectResult::Formatted
    } else {
        HookEffectResult::Passed
    })
}

#[cfg(test)]
mod tests;

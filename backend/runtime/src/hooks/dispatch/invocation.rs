//! Claims hook invocations, tracks their owned execution and commits actual outcomes.

use super::*;
use sha2::Digest;

pub(super) fn settlement(
    result: Result<HookEffectResult>,
    required: bool,
) -> (HookInvocationState, String) {
    let blocked = if required {
        HookInvocationState::Blocked
    } else {
        HookInvocationState::Warned
    };
    if let Err(error) = &result {
        if let Some(safe) = error.downcast_ref::<HookSetupError>() {
            return (blocked, safe.to_string());
        }
    }
    let (state, summary) = match result {
        Ok(HookEffectResult::Passed) => (HookInvocationState::Passed, "Check/action completed with a confirmed result."),
        Ok(HookEffectResult::Formatted) => (HookInvocationState::Passed, "Formatter applied its changes."),
        Ok(HookEffectResult::Denied) => (blocked, "Hook denied or check failed. Original accepted effects, if any, remain."),
        Ok(HookEffectResult::TimedOut) => (blocked, "Hook timed out; physical owner reports settled cleanup. Earlier effects remain."),
        Ok(HookEffectResult::Cancelled) => (HookInvocationState::Cancelled, "Hook cancelled. Earlier effects remain; cancellation is not failure."),
        Ok(HookEffectResult::Unknown) => (HookInvocationState::Unknown, "Outcome unknown. Reconcile; no automatic replay."),
        Ok(HookEffectResult::VersionConflict) => (blocked, "File changed on disk. No proposed edit was applied; newer bytes retained."),
        Err(error) if error.downcast_ref::<crate::runs::cancellation::RunCancelled>().is_some() =>
            (HookInvocationState::Cancelled, "Hook cancelled. Earlier effects remain; cancellation is not failure."),
        Err(_) => (blocked, "Hook unavailable, denied, stopped or budget exhausted. Inspect support/authority; no passing check is claimed."),
    };
    (state, summary.into())
}
#[cfg(all(test, target_os = "linux"))]
mod failure_tests {
    use super::*;
    #[test]
    fn safe_setup_failures_are_distinct_but_raw_diagnostics_are_withheld() {
        let (_, secrets) = settlement(Err(HookSetupError::NamedSecrets.into()), false);
        assert!(secrets.contains("named secrets"));
        #[cfg(target_os = "linux")]
        {
            let (_, directory) = settlement(Err(HookSetupError::WorkingDirectory.into()), false);
            let (_, formatter) = settlement(Err(HookSetupError::FormatterProtocol.into()), true);
            assert!(directory.contains("working directory"));
            assert!(formatter.contains("formatted_content JSON"));
            assert_ne!(directory, formatter);
        }
        let (_, raw) = settlement(
            Err(anyhow::anyhow!("fixture-secret: raw script output")),
            false,
        );
        assert!(!raw.contains("fixture-secret"));
        assert!(!raw.contains("raw script output"));
    }
}

async fn invoke(
    context: HookContext,
    hook: q::StoredHook,
    event: HookEvent,
    view: HookInvocationView,
    installation: HookInstallation,
    stdin_metadata: Arc<[u8]>,
    fingerprint: Arc<str>,
) -> Result<(HookInvocationView, bool)> {
    let database = &context.resources.store.database;
    let mut view = match q::claim(database, &context.capture, &view, &fingerprint).await? {
        q::Claim::Existing(view, formatted) => return Ok((view, formatted)),
        q::Claim::New(view) => view,
    };
    let deadline = matches!(
        hook.definition.draft.action,
        HookAction::ConnectorNotification { .. }
    )
    .then(|| {
        std::time::SystemTime::now()
            + std::time::Duration::from_secs(u64::from(hook.definition.draft.timeout_seconds))
    });
    let deadline_nanos = deadline.map(super::notifications::unix_nanos).transpose()?;
    ensure!(
        q::start(database, &view.id, deadline_nanos).await?,
        "Hook claim changed; no action dispatched."
    );
    let began = std::time::Instant::now();
    let result = execute(
        &context,
        &hook,
        &event,
        &view.id,
        &installation,
        &stdin_metadata,
        deadline,
    )
    .await;
    let required =
        hook.definition.draft.failure_policy == HookFailurePolicy::Required && event.kind.is_gate();
    let formatted = matches!(&result, Ok(HookEffectResult::Formatted));
    let (state, summary) = settlement(result, required);
    view.state = state;
    view.summary = summary.into();
    view.duration_ms = Some(began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64);
    // Never publish until settlement commits. Unknown/panic stays claimed and is
    // reconciled at restart. No output is logged or relayed to model context.
    ensure!(
        q::settle(database, &view, formatted).await?,
        "Hook settlement lost; inspect activity and do not replay."
    );
    Ok((view, formatted))
}
pub(crate) async fn dispatch(
    context: &HookContext,
    event: HookEvent,
    installation: &HookInstallation,
) -> Result<HookGateView> {
    let globs = context
        .capture
        .hooks
        .iter()
        .map(|hook| filters::compile_captured(&hook.definition.draft))
        .collect::<Result<Vec<_>>>()?;
    let (view, _) = dispatch_with_globs(context, event, installation, &globs).await?;
    Ok(view)
}

pub(in crate::hooks) async fn dispatch_with_globs(
    context: &HookContext,
    event: HookEvent,
    installation: &HookInstallation,
    globs: &[Option<globset::GlobSet>],
) -> Result<(HookGateView, Vec<q::StoredHook>)> {
    validation::id(&event.id)?;
    ensure!(
        context.expected_event.is_none_or(|kind| kind == event.kind),
        "Hook context/event lifecycle mismatch."
    );
    // A previously passing receipt never resurrects revoked/stopped authority.
    // The physical effect owner must ALSO recheck immediately at its own begin.
    if event.kind.is_gate() {
        (context.live)().await?;
    }
    if let Some(tool) = &event.tool_kind {
        validation::id(tool)?;
    }
    if let Some(target) = event
        .file_target
        .as_ref()
        .or_else(|| event.file.as_ref().map(|file| &file.target))
    {
        ensure!(
            context.file_directory_id.as_deref() == Some(target.project_directory_id.as_str()),
            "Hook file target differs from accepted file scope."
        );
        ensure!(
            event
                .file
                .as_ref()
                .is_none_or(|file| &file.target == target),
            "Hook snapshot/target mismatch."
        );
    }
    ensure!(
        !event.file_absent
            || (event.kind == HookEventKind::BeforeTool
                && event.file_target.is_some()
                && event.file.is_none()),
        "Invalid absent file revision."
    );
    if let Some(file) = &event.file {
        ensure!(
            file.revision.valid() && file.content.len() <= 512 * 1024,
            "Invalid bounded file event."
        );
    }
    if !context.capture.is_test {
        ensure!(
            !matches!(
                event.kind,
                HookEventKind::AfterTool
                    | HookEventKind::AfterFileEdit
                    | HookEventKind::Finished
                    | HookEventKind::Failed
            ) || event.original_outcome.is_some(),
            "After-effect event requires its actual original outcome."
        );
        ensure!(
            event.kind != HookEventKind::AfterFileEdit
                || event.original_outcome == Some(HookOriginalOutcome::Succeeded),
            "File-edit event is only emitted for committed edits."
        );
        ensure!(
            event.kind != HookEventKind::Failed
                || event.original_outcome == Some(HookOriginalOutcome::Failed),
            "Cancellation is not a failed event."
        );
        ensure!(
            event.kind != HookEventKind::Finished
                || event.original_outcome == Some(HookOriginalOutcome::Succeeded),
            "Finished notification requires committed completion."
        );
    }
    let mut invocations = Vec::new();
    let mut allowed = true;
    let mut required_hooks = Vec::new();
    ensure!(
        context.capture.hooks.len() == globs.len(),
        "Hook filters differ from capture."
    );
    let mut skip_formatters = false;
    let mut metadata_and_fingerprint = None;
    for (hook, globs) in context.capture.hooks.iter().zip(globs) {
        let Some(globs) = globs else { continue };
        let formatter = matches!(
            hook.definition.draft.action,
            HookAction::ManagedFormatter { .. }
        );
        if formatter && (skip_formatters || event.file.is_none()) {
            continue;
        }
        if !filters::matches(&hook.definition.draft, globs, &event)? {
            continue;
        }
        let view = HookInvocationView {
            sequence: 0,
            id: uuid::Uuid::new_v4().to_string(),
            hook_id: hook.definition.id.clone(),
            definition_revision: hook.definition.revision,
            event: event.kind,
            event_id: event.id.clone(),
            run_id: context.capture.run_id.clone(),
            is_test: context.capture.is_test,
            state: HookInvocationState::Pending,
            original_outcome: event.original_outcome,
            started_at: crate::storage::unix_timestamp()? as i64,
            duration_ms: None,
            summary: "Invocation claimed before effect.".into(),
            stdout: None,
            stderr: None,
            output_withheld: true,
        };
        if metadata_and_fingerprint.is_none() {
            let bytes: Arc<[u8]> = metadata(&event, &context.capture)?.into();
            let fingerprint: Arc<str> = data_encoding::HEXLOWER
                .encode(&sha2::Sha256::digest(bytes.as_ref()))
                .into();
            metadata_and_fingerprint = Some((bytes, fingerprint));
        }
        let (stdin_metadata, fingerprint) = metadata_and_fingerprint
            .as_ref()
            .expect("hook metadata prepared above");
        // Register before claiming so a dropped waiter cannot strand a Pending row.
        let task = context
            .resources
            .handles
            .lifecycle
            .spawn(
                OwnedWork::Effect,
                context.capture.run_id.clone(),
                invoke(
                    context.clone(),
                    hook.clone(),
                    event.clone(),
                    view,
                    installation.clone(),
                    Arc::clone(stdin_metadata),
                    Arc::clone(fingerprint),
                ),
            )
            .ok_or_else(|| anyhow::anyhow!("Runtime stopped before hook claim."))?;
        let (view, changed) = task.await.map_err(|_| {
            anyhow::anyhow!("Hook owner interrupted; outcome unknown. No replay.")
        })??;
        skip_formatters |= formatter
            && (changed
                || matches!(
                    view.state,
                    HookInvocationState::Pending | HookInvocationState::Running
                ));
        let required = hook.definition.draft.failure_policy == HookFailurePolicy::Required
            && event.kind.is_gate();
        if required {
            if view.state == HookInvocationState::Passed && current(context, hook).await.is_ok() {
                required_hooks.push(hook.clone());
            } else {
                allowed = false;
            }
        }
        invocations.push(view);
        if !allowed {
            break;
        }
    }
    Ok((
        HookGateView {
            allowed,
            invocations,
            explanation: if allowed {
                "Applicable hooks observed. Original effect outcome is unchanged."
            } else {
                "Required check did not pass. Protected dispatch/success finalization must not proceed."
            }
            .into(),
        },
        required_hooks,
    ))
}
pub async fn recover(database: &Database) -> Result<u64> {
    q::mark_unsettled_unknown(database).await
}

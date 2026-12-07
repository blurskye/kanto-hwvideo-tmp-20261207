//! Workflow worker callbacks and interpreter result conversion.
use crate::{
    runs::{
        children::{launch, AdmittedLaunchFailure, Delegate, JoinedChild},
        coordinator::RunContext,
        events, lifecycle, service,
    },
    storage::db::queries::runs as repository,
};
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};

/// Scripts use ordinary foreground workers.
pub(crate) fn workflow_worker<'a, 'db: 'a>(
    context: &'a RunContext<'db>,
    parent: &'a str,
    chat: i64,
    depth: i64,
    agent: &'a str,
    prompt: &'a str,
    isolation: bool,
    label: Option<&'a str>,
    phase: Option<&'a str>,
    preview_limit: usize,
) -> futures_util::future::BoxFuture<'a, anyhow::Result<serde_json::Value>> {
    Box::pin(async move {
        let (_, request, _, _, _) = service::load_execution(context.database, parent)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Workflow caller is unavailable."))?;
        let mut arguments = serde_json::json!({"agent_id":agent,"task":prompt,"background":false});
        if isolation {
            arguments["isolation"] = serde_json::json!("worktree");
        }
        let call = kanto_contracts::providers::wire::ToolCall {
            id: service::new_run_id(),
            name: "subagent_start".into(),
            arguments,
        };
        service::require_current_authority(context.database, parent).await?;
        let hooks =
            crate::hooks::native::captured(context.database, &context.handles, &request, parent)
                .await?;
        let permit =
            crate::tools::invocation::before_tool_permit(hooks.as_ref(), parent, &call).await?;
        let result = crate::hooks::native::scope_effect(
            permit,
            Box::pin(async {
                let gate = crate::tools::dispatch::late_effect_authority(
                    context.database,
                    &context.handles,
                    &request,
                    parent,
                    chat,
                    &call,
                );
                crate::tools::dispatch::scope_effect(
                    gate.clone(),
                    Box::pin(async {
                        crate::policy::access::require_tool(&request, &call)?;
                        crate::tasks::limits::reserve_tool(context.database, parent).await?;
                        gate().await?;
                        Box::pin(workflow_worker_admitted(
                            context,
                            parent,
                            chat,
                            depth,
                            agent,
                            prompt,
                            isolation,
                            label,
                            phase,
                            preview_limit,
                        ))
                        .await
                    }),
                )
                .await
            }),
        )
        .await;
        if let Some(hooks) = hooks.filter(|h| h.observes_tool(&call.name)) {
            let outcome = match &result {
                Ok(value) if value["ok"] == true => kanto_contracts::runs::ToolOutcome::Success,
                Ok(_) => kanto_contracts::runs::ToolOutcome::Failure,
                Err(error) if error.is::<crate::workflows::UnsettledWorker>() => {
                    kanto_contracts::runs::ToolOutcome::Unknown
                }
                Err(_) => kanto_contracts::runs::ToolOutcome::Failure,
            };
            if let Err(error) = Box::pin(hooks.observe(crate::hooks::native::after_tool_event(
                parent, &call, outcome,
            )))
            .await
            {
                tracing::warn!(run_id = parent, %error, "After-tool observation failed; retained worker outcome is unchanged");
            }
        }
        result
    })
}

async fn workflow_worker_admitted(
    context: &RunContext<'_>,
    parent: &str,
    chat: i64,
    depth: i64,
    agent: &str,
    prompt: &str,
    isolation: bool,
    label: Option<&str>,
    phase: Option<&str>,
    preview_limit: usize,
) -> anyhow::Result<serde_json::Value> {
    let mut launched = match Box::pin(launch(
        context,
        parent,
        chat,
        depth,
        Delegate::Subagent(agent),
        prompt,
        false,
        isolation,
        None,
        None,
    ))
    .await
    {
        Ok(launched) => launched,
        Err(error) => {
            if let Some(failure) = error.downcast_ref::<AdmittedLaunchFailure>() {
                if failure.uncertain {
                    return Err(anyhow::Error::new(crate::workflows::UnsettledWorker)
                        .context(failure.to_string()));
                }
                let state = lifecycle::status(context.database, &failure.run_id)
                    .await
                    .map_err(|_| crate::workflows::UnsettledWorker)?;
                return Ok(
                    serde_json::json!({"run_id":failure.run_id,"agent_id":failure.agent_id,
                    "status":state,"admitted":true,"ok":false,"output":null,
                    "error":super::execution::worker_error(&failure.detail)}),
                );
            }
            if error.chain().any(crate::storage::db::is_driver_fault) {
                return Err(anyhow::Error::new(crate::workflows::UnsettledWorker).context(error));
            }
            return Err(error);
        }
    };
    events::append_event(
        context.database,
        parent,
        &AgentEvent::ChildRunProgress {
            run_id: launched.child_id.clone(),
            agent_id: launched.agent_id.clone(),
            status: "running".into(),
            detail: serde_json::json!({"label":label,"phase":phase}).to_string(),
        },
    )
    .await
    .map_err(|_| crate::workflows::UnsettledWorker)?;
    let JoinedChild {
        run_id,
        agent_id,
        state,
        result,
    } = launched
        .join(context)
        .await
        .map_err(|error| anyhow::Error::new(error).context(crate::workflows::UnsettledWorker))?;
    let (ok, output, error) = match result {
        Ok(output) => (true, output_preview(output, preview_limit)?, None),
        Err(error) => (
            false,
            None,
            Some(super::execution::worker_error(&error.to_string())),
        ),
    };
    anyhow::ensure!(
        !matches!(
            state,
            RunLifecycleState::Interrupted | RunLifecycleState::Cancelled
        ) && !crate::storage::db::queries::workflows::worker_has_unknown_effects(
            context.database,
            &run_id
        )
        .await
        .map_err(|_| crate::workflows::UnsettledWorker)?,
        crate::workflows::UnsettledWorker
    );
    Ok(
        serde_json::json!({"run_id":run_id,"agent_id":agent_id,"status":state,"admitted":true,"ok":ok,"output":output,"error":error,
        "reports":[],"reports_omitted":false}),
    )
}

pub(super) fn output_preview(output: String, limit: usize) -> anyhow::Result<Option<String>> {
    let fits = output.len() <= limit && serde_json::to_vec(&output)?.len() <= limit;
    Ok(fits.then_some(output))
}

pub(super) async fn add_reports(
    context: &RunContext<'_>,
    value: &mut serde_json::Value,
    report_limit: usize,
) -> anyhow::Result<()> {
    let Some(run) = value["run_id"].as_str() else {
        return Ok(());
    };
    let (mut reports, mut reports_omitted) =
        repository::root_reports::owned_reports(context.database, run, report_limit)
            .await
            .map_err(|_| crate::workflows::UnsettledWorker)?;
    // Redaction can expand text, so account for the public size before returning it.
    let mut remaining = report_limit;
    let mut keep = 0;
    for report in &mut reports {
        report.content = crate::runs::root_reports::redact_report(
            context.database,
            Some(&context.credentials),
            report.job_id.as_deref(),
            report.run_id.as_deref(),
            &report.content,
        )
        .await;
        let size = serde_json::to_vec(report)?.len() + 1;
        if size > remaining {
            reports_omitted = true;
            break;
        }
        remaining -= size;
        keep += 1;
    }
    reports.truncate(keep);
    value["reports"] = serde_json::json!(reports);
    value["reports_omitted"] = serde_json::json!(reports_omitted);
    Ok(())
}

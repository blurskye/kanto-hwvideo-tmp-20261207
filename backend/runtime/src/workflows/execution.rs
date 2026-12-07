//! Bounded JavaScript callbacks coordinate the ordinary child owner.
//! Script variables retain intermediate values; only final output reaches the lead.
use crate::runs::{context::AdmittedRunRequest, coordinator::RunContext};

use {
    anyhow::ensure,
    kanto_contracts::runs::AgentEvent,
    serde::Deserialize,
    serde_json::{json, Value},
    std::sync::Mutex,
};

pub(super) const MAX_BATCH_WORKERS: usize = 64;
pub(super) const MAX_TOTAL_WORKERS: usize = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentSpec {
    agent_id: String,
    prompt: String,
    schema: Option<Value>,
    label: Option<String>,
    isolation: Option<String>,
}

fn validate_spec(spec: &AgentSpec) -> anyhow::Result<()> {
    ensure!(
        !spec.agent_id.is_empty()
            && spec.agent_id.len() <= 256
            && !spec.prompt.trim().is_empty()
            && spec.prompt.len() <= 48 * 1024,
        "agent requires agent_id and a prompt of 1–49152 bytes."
    );
    ensure!(
        spec.label
            .as_ref()
            .is_none_or(|s| !s.is_empty() && s.len() <= 256),
        "Agent label must contain 1–256 bytes."
    );
    ensure!(
        spec.isolation.as_deref().is_none_or(|s| s == "worktree"),
        "isolation must be worktree or omitted."
    );
    if let Some(schema) = &spec.schema {
        ensure!(
            serde_json::to_vec(schema)?.len() <= 16 * 1024,
            "Worker schema exceeds 16 KiB."
        );
        jsonschema::validator_for(schema).map_err(|_| {
            anyhow::anyhow!("Worker schema is invalid or requires unsupported external references.")
        })?;
    }
    Ok(())
}

const FINAL_RESULT_LIMIT: usize = 1024 * 1024;
pub(super) const CALLBACK_RESULT_LIMIT: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    specs: Vec<AgentSpec>,
}

enum Callback {
    Phase(String),
    Log(String),
    Agent(AgentSpec),
    Agents(Vec<AgentSpec>),
}

impl Callback {
    fn decode(name: &str, arguments: Value, worker_limit: Option<i64>) -> anyhow::Result<Self> {
        Ok(match name {
            "phase" => Self::Phase(progress_text(arguments, "title", 256)?),
            "log" => Self::Log(progress_text(arguments, "message", 4096)?),
            "agent" => {
                ensure!(
                    worker_limit.is_none_or(|limit| limit >= 1),
                    "Use an agent within accepted parallel_workers."
                );
                let spec = serde_json::from_value(arguments)?;
                validate_spec(&spec)?;
                Self::Agent(spec)
            }
            "agents" | "parallel" => {
                let Batch { specs } = serde_json::from_value(arguments)?;
                ensure!(
                    specs.len() <= 64
                        && worker_limit.is_none_or(|limit| specs.len() as i64 <= limit),
                    "Use a batch within accepted parallel_workers and the 64-job resource ceiling."
                );
                for spec in &specs {
                    validate_spec(spec)?;
                }
                Self::Agents(specs)
            }
            _ => anyhow::bail!("Unknown workflow function."),
        })
    }

    fn presentation(&self) -> Value {
        fn worker(spec: &AgentSpec) -> Value {
            json!({"agent_id": spec.agent_id, "label": spec.label})
        }
        match self {
            Self::Phase(title) => json!({"title": title}),
            Self::Log(message) => json!({"message": message}),
            Self::Agent(spec) => worker(spec),
            Self::Agents(specs) => json!({"specs": specs.iter().map(worker).collect::<Vec<_>>()}),
        }
    }

    fn specs(&self) -> &[AgentSpec] {
        match self {
            Self::Agent(spec) => std::slice::from_ref(spec),
            Self::Agents(specs) => specs,
            _ => &[],
        }
    }
}

fn progress_text(mut arguments: Value, key: &str, max_bytes: usize) -> anyhow::Result<String> {
    let object = arguments
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Expected keyword arguments."))?;
    ensure!(object.len() == 1, "Use exactly {key}=text.");
    match object.remove(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => {
            ensure!(
                text.len() <= max_bytes,
                "Workflow progress message is too long."
            );
            Ok(text)
        }
        _ => anyhow::bail!("Use {key}=text."),
    }
}

pub(crate) async fn run(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    depth: i64,
) -> anyhow::Result<String> {
    let capture = request
        .workflow
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Workflow capture is missing."))?
        .get()?;
    let limits =
        crate::storage::db::queries::tasks::accepted_work_limits(context.database, run).await?;
    ensure!(
        limits.worker_limit == capture.worker_limit,
        "Captured workflow worker cap differs from its accepted ledger."
    );
    let remaining = limits
        .deadline
        .saturating_sub(crate::storage::unix_timestamp()? as i64);
    ensure!(remaining > 0, "Workflow deadline expired.");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(remaining as u64);
    let phase = Mutex::new(None::<String>);
    let workers = Mutex::new(0_usize);
    let names = ["agent", "agents", "parallel", "phase", "log"].map(String::from);
    let script = crate::codemode::Script::parse(&capture.definition.code)?;
    let result = crate::codemode::run_values(
        script,
        &names,
        vec![("args".into(), capture.args.clone())],
        deadline,
        |name, arguments| {
            let current_phase = &phase;
            let workers = &workers;
            async move {
                let callback = Callback::decode(&name, arguments, capture.worker_limit)?;
                let phase = current_phase
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Workflow state unavailable."))?
                    .clone();
                let call_id = crate::runs::service::new_run_id();
                let presentation =
                    serde_json::to_string(&kanto_contracts::tools::ToolPresentation {
                        title: format!("Workflow · {name}"),
                        arguments: callback.presentation(),
                        ..Default::default()
                    })?;
                let name = format!("workflow_{name}");
                let progress = matches!(&callback, Callback::Phase(_) | Callback::Log(_));
                start_callback(
                    context,
                    request,
                    run,
                    progress,
                    AgentEvent::ToolStarted {
                        call_id: call_id.clone(),
                        name: name.clone(),
                        target: phase.clone(),
                        presentation_json: Some(presentation),
                    },
                )
                .await?;
                let result = match &callback {
                    Callback::Phase(title) => current_phase
                        .lock()
                        .map(|mut phase| {
                            *phase = Some(title.clone());
                            Value::Null
                        })
                        .map_err(|_| anyhow::anyhow!("Workflow state unavailable.")),
                    Callback::Log(_) => Ok(Value::Null),
                    Callback::Agent(_) | Callback::Agents(_) => {
                        run_workers(
                            context,
                            request,
                            run,
                            depth,
                            &callback,
                            phase.as_deref(),
                            workers,
                        )
                        .await
                    }
                };
                let outcome = match &result {
                    Ok(_) => kanto_contracts::runs::ToolOutcome::Success,
                    Err(error) if error.is::<crate::codemode::Unsettled>() => {
                        kanto_contracts::runs::ToolOutcome::Unknown
                    }
                    Err(_) => kanto_contracts::runs::ToolOutcome::Failure,
                };
                let (ok, output) = match &result {
                    Ok(value) => (true, serde_json::to_string(value)?),
                    Err(error) => (false, error.to_string()),
                };
                crate::runs::events::append_event(
                    context.database,
                    run,
                    &AgentEvent::ToolResult {
                        call_id,
                        name,
                        target: phase,
                        presentation_json: None,
                        output,
                        ok,
                        outcome: Some(outcome),
                        duration_ms: None,
                    },
                )
                .await
                .map_err(|_| crate::codemode::Unsettled)?;
                result
            }
        },
        crate::runs::cancellation::wait_for_cancellation(
            context.database,
            run,
            &context.handles.lifecycle,
        ),
        true,
    )
    .await;
    // Preserve typed cancellation/shutdown across the script's bounded text error.
    crate::runs::cancellation::ensure_not_cancelled(
        context.database,
        run,
        &context.handles.lifecycle,
    )
    .await?;
    let output = serialize_result(result?)?;
    super::runs::settle_owned(context, run).await?;
    crate::storage::db::queries::workflows::finish_script(
        context.database,
        run,
        request.chat_id,
        &output,
    )
    .await?;
    Ok(output)
}

fn serialize_result(output: crate::codemode::Output) -> anyhow::Result<String> {
    let output = serde_json::to_string(&json!({"result":output.result,"stdout":output.stdout}))?;
    // The event quotes this JSON again. Leave room for its escaping and for
    // the workflow definition and arguments returned alongside it by inspect.
    ensure!(
        output.len() <= FINAL_RESULT_LIMIT,
        "Workflow result exceeds 1 MiB; inspect the retained worker runs."
    );
    Ok(output)
}

async fn start_callback(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    progress: bool,
    event: AgentEvent,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::{runs, tasks, workflows};

    loop {
        check_dispatch(context, request, run).await?;
        let mut tx = context.database.write_transaction().await?;
        ensure!(
            runs::original_authority::current_in(&mut tx, run, request).await?,
            "Workflow authority changed; no new callback was started."
        );
        if workflows::run_paused_in(&mut tx, run).await? {
            tx.rollback().await?;
            continue;
        }
        ensure!(
            !context.handles.lifecycle.is_stopping(),
            crate::runs::cancellation::RuntimeStopping
        );
        if progress {
            let reserved = tasks::reserve_shared_effect_in(&mut tx, run, false, true).await?;
            if reserved != Some(true) {
                tx.commit().await?;
                return crate::tasks::limits::reservation_failed(context.database, run, reserved)
                    .await;
            }
        } else {
            tasks::require_dispatch_in(&mut tx, run, false).await?;
        }
        runs::events::append_in(&mut tx, run, event)
            .await
            .map_err(|_| crate::codemode::Unsettled)?;
        tx.commit().await.map_err(|_| crate::codemode::Unsettled)?;
        return Ok(());
    }
}

async fn run_workers(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    depth: i64,
    callback: &Callback,
    phase: Option<&str>,
    workers: &Mutex<usize>,
) -> anyhow::Result<Value> {
    use futures_util::future::join_all;

    let specs = callback.specs();
    count_workers(
        &mut *workers
            .lock()
            .map_err(|_| anyhow::anyhow!("Workflow state unavailable."))?,
        specs.len(),
    )?;
    let preview_limit = worker_preview_limit(specs.len());
    let settled = join_all(specs.iter().map(|spec| async {
        let result = async {
            check_dispatch(context, request, run).await?;
            let prompt = if let Some(schema) = &spec.schema {
                format!(
                    "{}\n\nReturn only a JSON value matching this schema (no Markdown fences):\n{}",
                    spec.prompt, schema
                )
            } else {
                spec.prompt.clone()
            };
            let mut value = super::workers::workflow_worker(
                context,
                run,
                request.chat_id,
                depth,
                &spec.agent_id,
                &prompt,
                spec.isolation.is_some(),
                spec.label.as_deref(),
                phase,
                output_limit(spec.schema.is_some(), preview_limit),
            )
            .await?;
            value["label"] = json!(spec.label);
            let converted = worker_result(context, spec, &value, preview_limit).await;
            match converted {
                Ok(result) => value["result"] = result,
                Err(error) => {
                    value["ok"] = json!(false);
                    value["error"] = json!(worker_error(&error.to_string()));
                    value["result"] = Value::Null;
                }
            }
            let remaining = fit_previews(&mut value, preview_limit)?;
            if value.get("reports").is_some() {
                super::workers::add_reports(context, &mut value, remaining).await?;
            }
            anyhow::Ok(value)
        }
        .await;
        match result {
            Err(error)
                if error.is::<super::UnsettledWorker>()
                    || error.is::<crate::codemode::Unsettled>() =>
            {
                Err(crate::codemode::Unsettled)
            }
            Err(error) => Ok(json!({
                "run_id": null,
                "agent_id": spec.agent_id,
                "label": spec.label,
                "status": null,
                "admitted": false,
                "ok": false,
                "error": worker_error(&error.to_string()),
                "result": null,
                "output": null
            })),
            Ok(value) => Ok(value),
        }
    }))
    .await;
    let values = settled.into_iter().collect::<Result<Vec<_>, _>>()?;
    Ok(if matches!(callback, Callback::Agent(_)) {
        values.into_iter().next().expect("one specification")
    } else {
        Value::Array(values)
    })
}

async fn worker_result(
    context: &RunContext<'_>,
    spec: &AgentSpec,
    value: &Value,
    limit: usize,
) -> anyhow::Result<Value> {
    if value["ok"] != true {
        return Ok(Value::Null);
    }
    let Some(schema) = &spec.schema else {
        return Ok(value["output"].clone());
    };
    let run = value["run_id"].as_str().unwrap_or_default();
    let answer = crate::storage::db::queries::workflows::worker_answer(context.database, run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Worker answer is unavailable."))?;
    let structured: Value = serde_json::from_str(&answer)?;
    ensure!(
        jsonschema::validator_for(schema)?.is_valid(&structured),
        "Worker output did not match schema; retained without retry."
    );
    if preview_size(&structured)? > limit {
        return Ok(Value::Null);
    }
    Ok(structured)
}

fn worker_preview_limit(count: usize) -> usize {
    // Leave room for the array delimiters, commas and bounded worker metadata.
    // Divide up the previews before launching so join_all never holds an
    // unbounded batch of completed payloads waiting on the last worker.
    let delimiters = count + 1;
    (CALLBACK_RESULT_LIMIT - delimiters) / count.max(1) - 4096
}

fn output_limit(structured: bool, preview_limit: usize) -> usize {
    // Plain output is also returned as result. Structured values are budgeted
    // once their encoded size is known.
    if structured {
        preview_limit
    } else {
        preview_limit / 2
    }
}

fn fit_previews(value: &mut Value, budget: usize) -> anyhow::Result<usize> {
    let remaining = budget - preview_size(&value["result"])?;
    let output_size = preview_size(&value["output"])?;
    if output_size > remaining {
        value["output"] = Value::Null;
        Ok(remaining)
    } else {
        Ok(remaining - output_size)
    }
}

fn preview_size(value: &Value) -> anyhow::Result<usize> {
    // Nulls, array brackets and field names are part of the reserved metadata.
    if value.is_null() {
        Ok(0)
    } else {
        Ok(serde_json::to_vec(value)?.len())
    }
}

// Error text is a preview; precise worker errors remain in the child's run.
pub(super) fn worker_error(error: &str) -> String {
    crate::runs::coordinator::utf8_prefix(error, 128)
}

fn count_workers(used: &mut usize, batch: usize) -> anyhow::Result<()> {
    ensure!(
        batch <= MAX_TOTAL_WORKERS.saturating_sub(*used),
        "Workflow worker limit reached ({MAX_TOTAL_WORKERS} total workers); completed work was retained."
    );
    *used += batch;
    Ok(())
}

#[cfg(test)]
#[test]
fn final_result_bound_counts_serialized_bytes() {
    let output = |length| crate::codemode::Output {
        result: Value::String("\"".repeat(length)),
        stdout: String::new(),
        stdout_clipped: false,
        result_clipped: false,
    };
    assert!(serialize_result(output(FINAL_RESULT_LIMIT / 2 - 64)).is_ok());
    let error = serialize_result(output(FINAL_RESULT_LIMIT / 2)).unwrap_err();
    assert!(error
        .to_string()
        .contains("inspect the retained worker runs"));
}

#[cfg(test)]
#[test]
fn fitting_worker_batch_keeps_each_output_and_result() {
    let count = 64;
    let budget = worker_preview_limit(count);
    let payload = "x".repeat(4 * 1024);
    let values: Vec<_> = (0..count)
        .map(|index| {
            let output =
                super::workers::output_preview(payload.clone(), output_limit(false, budget))
                    .unwrap();
            let mut value = json!({
                "run_id": index.to_string(),
                "ok": true,
                "output": output,
                "result": output,
                "reports": [],
            });
            fit_previews(&mut value, budget).unwrap();
            assert_eq!(value["output"].as_str(), Some(payload.as_str()));
            assert_eq!(value["result"].as_str(), Some(payload.as_str()));
            value
        })
        .collect();
    assert!(serde_json::to_vec(&values).unwrap().len() <= CALLBACK_RESULT_LIMIT);
}

#[cfg(test)]
#[test]
fn batches_share_the_total_worker_limit() {
    let mut used = 0;
    for _ in 0..8 {
        count_workers(&mut used, 64).unwrap();
    }
    assert_eq!(used, 512);
    assert!(count_workers(&mut used, 64).is_err());
    assert!(count_workers(&mut used, 1).is_err());
    assert_eq!(used, 512);
}

/// Gates each new worker dispatch. A paused script waits here, while cancellation,
/// authority and the accepted limits (the shared deadline included) still end the
/// wait. The launcher reuses this gate before retrying a paused child admission.
pub(crate) async fn check_dispatch(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<()> {
    loop {
        let changed = super::CHANGED.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        for deadline in crate::codemode::script_deadlines() {
            ensure!(
                !deadline.expired(),
                "Script stopped; no new operation started."
            );
        }
        crate::runs::cancellation::ensure_not_cancelled(
            context.database,
            run,
            &context.handles.lifecycle,
        )
        .await?;
        crate::runs::service::require_current_authority(context.database, run).await?;
        crate::policy::access::require_bound(context.database, request, run, request.chat_id)
            .await?;
        crate::storage::db::queries::tasks::require_dispatch(context.database, run).await?;
        if !crate::storage::db::queries::workflows::run_paused(context.database, run).await? {
            return Ok(());
        }
        #[cfg(test)]
        super::execution_tests::paused_dispatch(run);
        // The timeout also rechecks cancellation, permissions and the deadline.
        tokio::select! {
            _ = changed => {},
            _ = tokio::time::sleep(std::time::Duration::from_millis(75)) => {},
        }
    }
}

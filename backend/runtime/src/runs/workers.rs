//! Read a bounded tree from canonical runs, never from a UI's event cache.
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::{queries::runs as run_queries, Database};
use kanto_contracts::{
    configuration::StoredAgent,
    runs::workers::{Worker, WorkerTree},
};
use serde::Deserialize;

pub fn list_definition() -> kanto_contracts::providers::wire::ToolDefinition {
    crate::tools::registry::tool(
        "subagent_list",
        "List your delegated workers and their descendants, active workers first. Use next_offset to inspect older workers. Background results arrive automatically; use this for inspection, not polling.",
        serde_json::json!({"type":"object","properties":{"offset":{"type":"integer","minimum":0}},"additionalProperties":false}),
    )
}

pub fn stop_definition() -> kanto_contracts::providers::wire::ToolDefinition {
    crate::tools::registry::tool(
        "subagent_stop",
        "Stop one of your workers and all of its children. Waits for their final status. You cannot stop yourself, your parent or another agent's workers.",
        serde_json::json!({"type":"object","properties":{"run_id":{"type":"string"}},"required":["run_id"],"additionalProperties":false}),
    )
}

pub fn message_definition() -> kanto_contracts::providers::wire::ToolDefinition {
    crate::tools::registry::tool(
        "subagent_message",
        "Send instructions to one of your workers. A running worker reads them at its next safe boundary. A finished worker continues with its own history in a new linked attempt; wait for its result, or set background to receive a handle and an automatic report later.",
        serde_json::json!({"type":"object","properties":{"run_id":{"type":"string"},"message":{"type":"string","minLength":1,"maxLength":8192},"background":{"type":"boolean"}},"required":["run_id","message"],"additionalProperties":false}),
    )
}

pub(crate) async fn require_descendant(
    database: &Database,
    caller: &str,
    worker: &str,
) -> anyhow::Result<AdmittedRunRequest> {
    let (_, parent, _, _, _) = super::service::load_execution(database, caller)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Calling run is unavailable."))?;
    crate::tools::dispatch::authorize(database, &parent, parent.chat_id).await?;
    crate::policy::access::require_bound(database, &parent, caller, parent.chat_id).await?;
    anyhow::ensure!(
        run_queries::workers::is_descendant(database, caller, worker).await?,
        "Worker is not a descendant of this caller."
    );
    let (_, target, _, _, _) = super::service::load_execution(database, worker)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Worker is unavailable."))?;
    anyhow::ensure!(
        target.execution_principal == parent.execution_principal,
        "Worker access is not authorized."
    );
    crate::tools::dispatch::authorize(database, &target, target.chat_id).await?;
    Ok(target)
}

/// Most workers one listing shows. Rows are bounded too, so the answer stays valid
/// JSON inside the tool output limit; `omitted` says how many were left out.
const LIST_LIMIT: usize = 32;

pub(crate) async fn list(
    database: &Database,
    caller: &str,
    arguments: &serde_json::Value,
) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        #[serde(default)]
        offset: i64,
    }

    anyhow::ensure!(
        arguments.is_object(),
        "Worker list arguments must be an object."
    );
    let Arguments { offset } = Arguments::deserialize(arguments)
        .map_err(|error| anyhow::anyhow!("Invalid worker list arguments: {error}"))?;
    anyhow::ensure!(offset >= 0, "Worker offset must be nonnegative.");
    let rows =
        run_queries::workers::descendants(database, caller, LIST_LIMIT as i64, offset).await?;
    let total = rows.first().map_or(0, |row| row.total);
    let mut workers = Vec::new();
    for row in rows.into_iter().take(LIST_LIMIT) {
        let request = require_descendant(database, caller, &row.run_id).await?;
        workers.push(serde_json::json!({
            "run_id": row.run_id, "agent_id": request.agent_id,
            "task": one_line(&request.prompt, 160), "status": row.status,
            "started_at": row.started_at, "last_activity": row.last_activity,
            "result": row.summary.as_deref().map(|summary| one_line(summary, 240)),
        }));
    }
    encode_list(workers, total, offset)
}

fn encode_list(
    mut workers: Vec<serde_json::Value>,
    total: i64,
    offset: i64,
) -> anyhow::Result<String> {
    loop {
        let next = offset + workers.len() as i64;
        let omitted = total.saturating_sub(next);
        let encoded = serde_json::to_string(&serde_json::json!({
            "workers": workers, "omitted": omitted,
            "next_offset": (omitted > 0).then_some(next),
        }))?;
        if encoded.chars().count() <= 24_000 {
            return Ok(encoded);
        }
        anyhow::ensure!(
            workers.pop().is_some(),
            "Worker listing metadata exceeds output limit."
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn worker_uses_its_profile_then_the_main_agent_but_memory_has_its_own_name() {
        let configuration = serde_json::from_value(serde_json::json!({
            "revision": 1, "machine_name": null,
            "preferences": kanto_contracts::configuration::AppPreferences::default(),
            "agents": [
                {"id": "coding", "name": "Lead", "is_main_agent": true, "description": "",
                 "icon": "", "provider": "", "model": "", "default_thinking_variant": "", "prompt": ""},
                {"id": "reviewer", "name": "Vega", "is_main_agent": false, "is_subagent": true,
                 "description": "", "icon": "", "provider": "", "model": "",
                 "default_thinking_variant": "", "prompt": ""}
            ]
        })).unwrap();
        let intent = serde_json::from_value(
            serde_json::json!({"prompt": "Check the sources", "access_scope": "read_only"}),
        )
        .unwrap();
        let mut worker = super::AdmittedRunRequest::from_intent(intent);
        worker.configuration = Some(Box::new(configuration));
        worker.agent_id = Some("reviewer".into());
        assert_eq!(super::name(&worker), "Vega");
        worker.agent_id = None;
        assert_eq!(super::name(&worker), "Lead");
        worker.agent_id = Some("reviewer".into());
        worker.memory_worker = true;
        assert_eq!(super::name(&worker), "Memory agent");
    }

    #[test]
    fn quoted_worker_previews_remain_complete_json_with_accurate_pagination() {
        let workers = (0..32)
            .map(|n| {
                serde_json::json!({
                    "run_id":format!("worker-{n}"), "task":"\"".repeat(160),
                    "result":"\"".repeat(240),
                })
            })
            .collect();
        let encoded = super::encode_list(workers, 40, 3).unwrap();
        assert!(encoded.chars().count() <= 24_000);
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        let retained = value["workers"].as_array().unwrap().len() as i64;
        assert!(retained < 32);
        assert_eq!(value["omitted"], 40 - 3 - retained);
        assert_eq!(value["next_offset"], 3 + retained);
        assert_eq!(crate::runs::coordinator::bounded(&encoded), encoded);
    }
}

fn one_line(text: &str, max_chars: usize) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .chars()
        .take(max_chars)
        .collect()
}

pub(crate) async fn stop(
    context: &super::coordinator::RunContext<'_>,
    caller: &str,
    worker: &str,
) -> anyhow::Result<String> {
    require_descendant(context.database, caller, worker).await?;
    super::cancellation::request_cancellation(context.database, worker).await?;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            crate::execution::settle_command_jobs(context.database, &context.handles, worker, true).await?;
            let runs = run_queries::cancellation::linked_agent_runs(context.database, worker).await?;
            let mut finished = true;
            for run in runs {
                if super::coordinator::try_acquire_run_owner(&context.data_dir, &run)?.is_none() {
                    finished = false;
                }
                if super::lifecycle::status(context.database, &run).await?.is_some_and(|state| !super::lifecycle::is_terminal(state)) {
                    finished = false;
                }
            }
            if finished {
                return Ok::<_, anyhow::Error>(serde_json::to_string(&serde_json::json!({"run_id":worker,"status": super::lifecycle::status(context.database, worker).await?}))?);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }).await.map_err(|_| anyhow::anyhow!("Stop requested; the worker is still settling. Inspect it with subagent_list."))?
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn message(
    context: &super::coordinator::RunContext<'_>,
    caller: &str,
    chat: i64,
    depth: i64,
    worker: &str,
    message: &str,
    background: bool,
) -> anyhow::Result<String> {
    let target = require_descendant(context.database, caller, worker).await?;
    anyhow::ensure!(
        target.workflow.is_none(),
        "Workflow scripts cannot consume worker messages or resume. Use stop and inspect retained results."
    );
    anyhow::ensure!(
        !message.trim().is_empty() && message.len() <= 8192,
        "A worker message requires 1–8192 bytes."
    );
    let state = super::lifecycle::status(context.database, worker)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Worker is unavailable."))?;
    if !super::lifecycle::is_terminal(state) {
        crate::tasks::steering::submit_to_run(
            context.database,
            target.execution_principal.as_deref().unwrap_or_default(),
            worker,
            &super::service::new_run_id(),
            message,
        )
        .await?;
        return Ok(serde_json::json!({"run_id":worker,"status":"message_queued","delivery":"Applied at the next safe boundary."}).to_string());
    }
    super::children::continue_worker(context, caller, chat, depth, worker, message, background)
        .await
}

pub(super) fn name(request: &AdmittedRunRequest) -> &str {
    if request.memory_worker {
        return "Memory agent";
    }
    request
        .configuration
        .as_ref()
        .and_then(|configuration| profile_name(&configuration.agents, request.agent_id()))
        .unwrap_or("Agent")
}

pub(crate) fn profile_name<'a>(
    agents: &'a [StoredAgent],
    agent_id: Option<&str>,
) -> Option<&'a str> {
    let profile = agent_id.and_then(|id| agents.iter().find(|agent| agent.id == id));
    profile
        .or_else(|| {
            let id = kanto_contracts::configuration::default_main_agent_id(
                agents
                    .iter()
                    .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
            )?;
            agents.iter().find(|agent| agent.id == id)
        })
        .map(|agent| agent.name.as_str())
}

#[derive(Debug)]
pub enum InspectError {
    InvalidChat,
    Forbidden,
    Unavailable,
}

pub async fn inspect(
    database: &Database,
    principal: &str,
    chat: i64,
) -> Result<WorkerTree, InspectError> {
    if chat <= 0 {
        return Err(InspectError::InvalidChat);
    }
    let unavailable = |_: anyhow::Error| InspectError::Unavailable;
    let Some(root) = run_queries::latest_root_run(database, chat)
        .await
        .map_err(unavailable)?
    else {
        return Ok(WorkerTree::default());
    };
    let (_, owner, _, _, _) = super::service::load_execution(database, &root)
        .await
        .map_err(unavailable)?
        .ok_or(InspectError::Unavailable)?;
    if owner.execution_principal.as_deref() != Some(principal) {
        return Err(InspectError::Forbidden);
    }
    let authorization_error = |error: anyhow::Error| {
        if error.chain().any(crate::storage::db::is_driver_fault) {
            InspectError::Unavailable
        } else {
            InspectError::Forbidden
        }
    };
    crate::tools::dispatch::authorize(database, &owner, owner.chat_id)
        .await
        .map_err(authorization_error)?;
    let (rows, more) = run_queries::worker_rows(database, &root)
        .await
        .map_err(unavailable)?;
    let mut workers = Vec::with_capacity(rows.len());
    // A current root does not confer access to any other attempt.
    // Check each historical root once before including any of its workers.
    let mut allowed_roots = std::collections::HashMap::from([(root.clone(), true)]);
    for (
        run_id,
        chat_id,
        parent_run_id,
        depth,
        json,
        status,
        phase,
        error,
        created_at,
        started_at,
        ended_at,
        root_run_id,
    ) in rows
    {
        if !allowed_roots.contains_key(&root_run_id) {
            let allowed = match super::service::load_execution(database, &root_run_id)
                .await
                .map_err(unavailable)?
            {
                Some((_, owner, _, _, _))
                    if owner.execution_principal.as_deref() == Some(principal) =>
                {
                    match crate::tools::dispatch::authorize(database, &owner, owner.chat_id)
                        .await
                        .map_err(authorization_error)
                    {
                        Ok(_) => true,
                        Err(InspectError::Forbidden) => false,
                        Err(error) => return Err(error),
                    }
                }
                _ => false,
            };
            allowed_roots.insert(root_run_id.clone(), allowed);
        }
        if !allowed_roots[&root_run_id] {
            continue;
        }
        let request = AdmittedRunRequest::decode_stored_snapshot(&json).map_err(unavailable)?;
        if request.execution_principal.as_deref() != Some(principal) {
            return Err(InspectError::Forbidden);
        }
        let status = super::lifecycle::parse_status(&status).map_err(unavailable)?;
        let phase = phase.parse().map_err(|_| InspectError::Unavailable)?;
        let name = name(&request).to_owned();
        workers.push(Worker {
            run_id,
            root_run_id,
            chat_id,
            parent_run_id,
            depth,
            name,
            agent_id: request.agent_id,
            bot_id: request.bot_id,
            provider_id: request.preferred_provider_id,
            model_id: request.preferred_model_id,
            assignment: super::coordinator::utf8_prefix(&request.prompt, 1024),
            assignment_truncated: request.prompt.len() > 1024,
            status,
            phase,
            created_at,
            started_at,
            ended_at,
            error: error.map(|value| {
                if value.len() > 512 {
                    format!(
                        "{}\n[More error details are retained in the conversation.]",
                        super::coordinator::utf8_prefix(&value, 512)
                    )
                } else {
                    value
                }
            }),
        });
    }
    Ok(WorkerTree {
        root_run_id: Some(root),
        root_chat_id: Some(owner.chat_id),
        workers,
        more,
    })
}

pub fn delegation_tool(
    subagents: &[kanto_contracts::configuration::StoredAgent],
) -> Option<kanto_contracts::providers::wire::ToolDefinition> {
    // A profile with no model runs on the chat's own model. Account authority is
    // still checked at execution.
    let subagents = subagents
        .iter()
        .filter(|agent| agent.is_subagent)
        .collect::<Vec<_>>();
    if subagents.is_empty() {
        return None;
    }
    let choices = subagents
        .iter()
        .map(|agent| agent.id.clone())
        .collect::<Vec<_>>();
    let guidance = subagents
        .iter()
        .map(|agent| format!("{}: {}", agent.id, agent.description))
        .collect::<Vec<_>>()
        .join("; ");
    Some(crate::tools::registry::tool(
        "subagent_start",
        &format!(
            "Delegate focused work to a configured subagent and wait for its result. Set background to start long, independent work instead: the call returns a worker handle at once, the worker keeps running if you finish your turn, and its final report reaches you automatically as a later message, so never poll for it. Use subagent_list to inspect your workers, subagent_message to redirect or continue one, and subagent_stop to stop its subtree. Set isolation to worktree to work in a separate Git checkout inside the project; unchanged checkouts are removed, while changes or commits keep the checkout and branch in the result. {guidance}"
        ),
        serde_json::json!({
            "type": "object",
            "properties": {
                "agent_id": {"type": "string", "enum": choices},
                "task": {"type": "string"},
                "background": {"type": "boolean", "description": "Return a handle immediately and receive the worker's report later."},
                "isolation": {"type": "string", "enum": ["worktree"]}
            },
            "required": ["agent_id", "task"]
        }),
    ))
}

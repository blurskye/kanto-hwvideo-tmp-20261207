//! Background command inspection and stop tools. A command is visible only to
//! the principal that started it, in the chat where it runs.
use crate::{
    execution::command::jobs,
    resources::RuntimeHandles,
    runs::context::AdmittedRunRequest,
    storage::db::{
        queries::background_jobs::{self, ListCursor},
        Database,
    },
};
use kanto_contracts::providers::wire::{ToolCall, ToolDefinition};
use serde::Deserialize;
use serde_json::json;

pub fn output_definition() -> ToolDefinition {
    super::registry::tool(
        "command_output",
        "Read background command output in this chat, up to the newest 64 KiB. Reads do not consume output. Pass the returned next_offset as offset to read subsequent bytes. Optionally wait up to 600 seconds for new output or exit. Exit and monitor messages arrive automatically: do not poll in a loop.",
        json!({"type":"object","additionalProperties":false,"properties":{"job_id":{"type":"string","minLength":1},"offset":{"type":"integer","minimum":0},"wait_seconds":{"type":"integer","minimum":0,"maximum":600,"default":0}},"required":["job_id"]}),
    )
}
pub fn stop_definition() -> ToolDefinition {
    super::registry::tool(
        "command_stop",
        "Stop a background command in this chat, including its process tree. Returns final status, exit code and the last output. Stopping an agent run does not stop its chat's commands.",
        json!({"type":"object","additionalProperties":false,"properties":{"job_id":{"type":"string","minLength":1}},"required":["job_id"]}),
    )
}
pub fn list_definition() -> ToolDefinition {
    super::registry::tool(
        "command_list",
        "List this chat's newest background commands: id, command preview, status, exit code and age. Pass next_before as before to see older commands.",
        json!({"type":"object","additionalProperties":false,"properties":{
            "before":{"type":"object","additionalProperties":false,"required":["started_at","id"],
                      "properties":{"started_at":{"type":"integer"},"id":{"type":"string"}}}
        }}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    before: Option<ListCursor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    job_id: String,
    offset: Option<i64>,
    #[serde(default)]
    wait_seconds: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    job_id: String,
}

pub(crate) async fn execute(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat: i64,
    run: &str,
    call: &ToolCall,
) -> anyhow::Result<String> {
    crate::policy::access::require_tool(request, call)?;
    crate::policy::access::require_bound(database, request, run, chat).await?;
    let principal = super::dispatch::authorize(database, request, chat).await?;
    let principal = crate::identity::Principal::verified(principal.to_owned(), "admin".into());
    let authority = super::dispatch::current_effect_authority()
        .ok_or_else(|| anyhow::anyhow!("Background command tool requires live authority."))?;
    if call.name == "command_list" {
        anyhow::ensure!(
            call.arguments.is_object(),
            "Background command list arguments must be an object."
        );
        let arguments = List::deserialize(&call.arguments)?;
        let output = list(database, &principal, chat, arguments).await?;
        authority().await?;
        return Ok(output);
    }
    let result = if call.name == "command_stop" {
        let arguments: Stop = serde_json::from_value(call.arguments.clone())?;
        let authority = super::dispatch::current_effect_authority()
            .ok_or_else(|| anyhow::anyhow!("Background command stop lacks a live tool grant."))?;
        jobs::stop_in_chat(
            database,
            handles,
            &principal,
            chat,
            &arguments.job_id,
            authority(),
        )
        .await?
    } else {
        let arguments: Read = serde_json::from_value(call.arguments.clone())?;
        jobs::authorize_job(database, &principal, chat, &arguments.job_id).await?;
        jobs::read(
            database,
            handles,
            chat,
            &arguments.job_id,
            arguments.wait_seconds,
            arguments.offset,
        )
        .await?
    };
    crate::policy::access::require_bound(database, request, run, chat).await?;
    jobs::authorize(database, &principal, chat).await?;
    authority().await?;
    Ok(serde_json::to_string(&result)?)
}

async fn list(
    database: &Database,
    principal: &crate::identity::Principal,
    chat: i64,
    arguments: List,
) -> anyhow::Result<String> {
    const LIMIT: usize = 16;
    jobs::authorize(database, principal, chat).await?;
    let mut commands = background_jobs::list_previews(
        database,
        chat,
        principal.user_id(),
        arguments.before.as_ref(),
        LIMIT as i64 + 1,
    )
    .await?;
    let has_more = commands.len() > LIMIT;
    commands.truncate(LIMIT);
    let next_before = commands.last().filter(|_| has_more).map(|job| ListCursor {
        started_at: job.started_at,
        id: job.id.clone(),
    });
    let now = crate::storage::unix_timestamp()? as i64;
    let rows = commands
        .into_iter()
        .map(|job| {
            json!({
                "id": job.id,
                "command": job.command,
                "status": job.status,
                "exit_code": job.exit_code,
                "age_seconds": now.saturating_sub(job.started_at)
            })
        })
        .collect::<Vec<_>>();
    Ok(serde_json::to_string(
        &json!({"jobs": rows, "next_before": next_before}),
    )?)
}

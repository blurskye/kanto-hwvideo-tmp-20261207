//! Upgrade saved tool cards without rewriting the model's protected replay.
use crate::storage::db::Database;
use kanto_contracts::tools::project::{CommandOutcome, ProjectToolDetails};
use serde_json::Value;

pub(super) const VERSION: i64 = 71121173;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;

    let mut after = 0;
    loop {
        let rows: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
            "select id,tool_name,content,tool_presentation_json from messages
             where id>$1 and role='tool'
                 and ((tool_name in ('run_command','command_run')
                       and instr(content,'\"output_lossy\":true')>0)
                 or (tool_success=1 and (
                     (tool_name='read_file' and content like 'Read file,%More content: read_file%')
                     or (tool_name='subagent_start' and instr(content,'\"run_id\"')>0))))
             order by id limit 100",
        )
        .bind(after)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        if rows.is_empty() {
            break;
        }
        for (id, name, content, presentation) in rows {
            after = id;
            let (output, presentation) = card_changes(&name, &content, presentation.as_deref());
            if output.is_some() || presentation.is_some() {
                sqlx::query(
                    "update messages set content=coalesce($1,content),
                     tool_presentation_json=coalesce($2,tool_presentation_json) where id=$3",
                )
                .bind(output)
                .bind(presentation)
                .bind(id)
                .execute(&mut **tx.transaction_mut())
                .await?;
            }
        }
    }

    let (mut run, mut sequence) = (String::new(), 0_i64);
    loop {
        let rows: Vec<(String, i64, String)> = sqlx::query_as(
            "select run_id,sequence,event_json from agent_run_events
             where (run_id,sequence)>($1,$2)
                 and case when json_valid(event_json) then
                     json_extract(event_json,'$.type')='tool_result'
                     and ((json_extract(event_json,'$.name') in ('run_command','command_run')
                           and instr(json_extract(event_json,'$.output'),'\"output_lossy\":true')>0)
                       or (json_extract(event_json,'$.ok')=1
                           and json_extract(event_json,'$.name') in ('read_file','subagent_start')))
                 end
             order by run_id,sequence limit 100",
        )
        .bind(&run)
        .bind(sequence)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        if rows.is_empty() {
            break;
        }
        for (id, seq, raw) in rows {
            run = id;
            sequence = seq;
            let Ok(mut event) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let (Some(name), Some(output)) = (event["name"].as_str(), event["output"].as_str())
            else {
                continue;
            };
            let (output, presentation) =
                card_changes(name, output, event["presentation_json"].as_str());
            if output.is_some() || presentation.is_some() {
                if let Some(output) = output {
                    event["output"] = Value::String(output);
                }
                if let Some(presentation) = presentation {
                    event["presentation_json"] = Value::String(presentation);
                }
                sqlx::query(
                    "update agent_run_events set event_json=$1 where run_id=$2 and sequence=$3",
                )
                .bind(serde_json::to_string(&event)?)
                .bind(&run)
                .bind(sequence)
                .execute(&mut **tx.transaction_mut())
                .await?;
            }
        }
    }
    for (old, new) in [("run_command", "command_run"), ("read_file", "file_read")] {
        sqlx::query("update messages set tool_name=$1 where role='tool' and tool_name=$2")
            .bind(new)
            .bind(old)
            .execute(&mut **tx.transaction_mut())
            .await?;
        sqlx::query(
            "update agent_run_events set event_json=json_set(event_json,'$.name',$1)
             where case when json_valid(event_json) then
                 json_extract(event_json,'$.type') in ('tool_started','tool_result')
                 and json_extract(event_json,'$.name')=$2
             end",
        )
        .bind(new)
        .bind(old)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    super::record_in(&mut tx, VERSION, "transcript_tools").await?;
    tx.commit().await
}

fn card_changes(
    name: &str,
    output: &str,
    presentation: Option<&str>,
) -> (Option<String>, Option<String>) {
    match name {
        "read_file" => (read_output(output), None),
        "subagent_start" => (None, worker_presentation(output, presentation)),
        "run_command" | "command_run" => command_output(output, presentation)
            .map_or((None, None), |(output, presentation)| {
                (Some(output), Some(presentation))
            }),
        _ => (None, None),
    }
}

/// Old lossily decoded streams used the retained byte lengths before decoding.
fn command_output(output: &str, presentation: Option<&str>) -> Option<(String, String)> {
    let (header, body) = output.split_once('\n')?;
    let mut outcome: CommandOutcome = serde_json::from_str(header).ok()?;
    if !outcome.output_lossy {
        return None;
    }
    let mut presentation: Value = serde_json::from_str(presentation?).ok()?;
    let details: ProjectToolDetails =
        serde_json::from_value(presentation["project_details"].clone()).ok()?;
    if presentation["version"] != 1
        || presentation["kind"] != "command"
        || details != ProjectToolDetails::Command(outcome.clone())
    {
        return None;
    }
    let (_, streams) = body.split_once("\nstdout:\n")?;
    let marker = "\nstderr:\n";
    let split = streams.find(marker)?;
    // Even adjacent marker lines can share a newline.
    if streams[split + 1..].contains(marker) {
        return None;
    }
    let stdout = &streams[..split];
    let stderr = &streams[split + marker.len()..];
    // Lossy decoding cannot shrink a stream. Any growth must be accounted
    // for by replacement characters (at most two added bytes each).
    let growth = |stream: &str, old: u64| {
        let extra = (stream.len() as u64).checked_sub(old)?;
        let max_extra = old.min(stream.matches('�').count() as u64) * 2;
        (extra <= max_extra).then_some(extra)
    };
    let stdout_growth = growth(stdout, outcome.stdout_bytes)?;
    let stderr_growth = growth(stderr, outcome.stderr_bytes)?;
    if stdout_growth == 0 && stderr_growth == 0 {
        return None;
    }
    outcome.stdout_bytes = stdout.len() as u64;
    outcome.stderr_bytes = stderr.len() as u64;
    let header = serde_json::to_string(&outcome).ok()?;
    presentation["project_details"] =
        serde_json::to_value(ProjectToolDetails::Command(outcome)).ok()?;
    Some((
        format!("{header}\n{body}"),
        serde_json::to_string(&presentation).ok()?,
    ))
}

/// The legacy renderer named the read tool only in the first-line continuation.
fn read_output(output: &str) -> Option<String> {
    let (header, source) = output.split_once('\n')?;
    let (range, offset) = header
        .strip_prefix("Read file, lines ")?
        .split_once(". More content: read_file with the same path and offset=")?;
    let (first, last) = range.split_once('-')?;
    let offset = offset.strip_suffix('.')?;
    if ![first, last, offset]
        .iter()
        .all(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    Some(format!(
        "Read file, lines {range}. More content: file_read with the same path and offset={offset}.\n{source}"
    ))
}

/// Only a background start returned a handle; a foreground answer is arbitrary text.
fn worker_presentation(output: &str, presentation: Option<&str>) -> Option<String> {
    let mut presentation: Value = serde_json::from_str(presentation?).ok()?;
    if presentation["version"] != 1
        || presentation["kind"] != "delegate"
        || presentation["arguments"]["background"] != true
        || !presentation["project_details"].is_null()
    {
        return None;
    }
    let handle: Value = serde_json::from_str(output).ok()?;
    let run_id = handle["run_id"].as_str().filter(|id| !id.is_empty())?;
    presentation["project_details"] = serde_json::to_value(ProjectToolDetails::StartedWorker {
        run_id: run_id.to_owned(),
    })
    .ok()?;
    serde_json::to_string(&presentation).ok()
}

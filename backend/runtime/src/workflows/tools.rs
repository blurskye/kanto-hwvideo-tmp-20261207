//! Normal Kanto tool surface; execution remains with task/run owners.
use super::execution::{MAX_BATCH_WORKERS, MAX_TOTAL_WORKERS};
use crate::{
    credentials::scrub::Scrubber,
    runs::{
        context::AdmittedRunRequest,
        coordinator::{RunContext, MAX_TOOL_CONTEXT_CHARS},
    },
    tools::{
        invocation::WITHHELD_RESULT,
        presentation::{failed, ok},
    },
};
use kanto_contracts::{
    providers::wire::{ToolCall, ToolDefinition},
    tools::ProjectToolResult,
    workflows::{Reference, WorkflowPage, WorkflowView},
};
use serde::Deserialize;
use serde_json::{json, Value};

pub(crate) fn definitions() -> Vec<ToolDefinition> {
    let reference = json!({"type":"object","properties":{"id":{"type":"string","maxLength":128},"revision":{"type":"integer","minimum":1}},"required":["id","revision"],"additionalProperties":false});
    vec![
        crate::tools::registry::tool("list_workflows", "List saved orchestration script references and titles. Pass next_after as after to continue. Use load_workflow to inspect an exact version before running or editing it.", json!({"type":"object","properties":{"after":{"type":"string"}},"additionalProperties":false})),
        crate::tools::registry::tool("load_workflow", "Read a saved JavaScript workflow version in pages. Read code (the default) or description, passing next_offset as offset with the same reference and field until it is null. Saving and loading never starts workers.", json!({"type":"object","properties":{"reference":reference,"field":{"type":"string","enum":["code","description"]},"offset":{"type":"integer","minimum":0,"description":"UTF-8 byte offset in the saved field, returned by the previous page; omit to start at zero."}},"required":["reference"],"additionalProperties":false})),
        crate::tools::registry::tool("save_workflow", "Save a reusable JavaScript subagent workflow. Use await agent({agent_id, prompt, schema?, label?, isolation:'worktree'}), await agents({specs:[...]}), await phase({title}), await log({message}), and global args. Worker calls return objects with run_id, ok, result, output and error. The final expression is the consolidated result. No imports, files, shell, network or provider access from the script. Intermediate results stay in script variables. Saving is revision-checked: expected_revision=0 creates; edits use the revision read. After a lost reply, load the saved version before editing again.", json!({"type":"object","properties":{
            "id":{"type":"string","maxLength":128},"expected_revision":{"type":"integer","minimum":0},
            "definition":{"type":"object","properties":{"title":{"type":"string","maxLength":256},"description":{"type":"string","maxLength":8192},"code":{"type":"string","minLength":1,"description":format!("JavaScript source, up to {} bytes.", crate::codemode::MAX_CODE)}},"required":["title","description","code"],"additionalProperties":false}
        },"required":["id","expected_revision","definition"],"additionalProperties":false})),
        crate::tools::registry::tool("start_workflow", "Start an exact saved JavaScript workflow in the background and return an ordinary worker handle. Launch from an ordinary chat or task root; the script and all workers share that root's original accepted model/tool/deadline budget and authority. Any accepted worker cap also applies. Resource ceilings are 64 workers/batch and 512 script callbacks; workers share the accepted task budget. Worker dictionaries include nested reports and reports_omitted. Large output or result previews can be null; inspect the worker run for the full result. Only the final consolidated script result reports back automatically, even after your turn ends. Use subagent_list and subagent_stop to inspect and stop, including owned background commands. Nested scripts, steering and replay are unsupported. Users can pause new workers, resume or stop the workflow. Connector sender-scoped launch is unavailable.", json!({"type":"object","properties":{"reference":reference,"args":{"type":"object"}},"required":["reference","args"],"additionalProperties":false})),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Load {
    reference: Reference,
    #[serde(default)]
    field: LoadField,
    #[serde(default)]
    offset: usize,
}

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum LoadField {
    #[default]
    Code,
    Description,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    after: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    reference: Reference,
    args: Value,
}

fn visible_reference<'a>(reference: &'a Reference, secrets: &Scrubber) -> Option<&'a Reference> {
    (super::valid_id(&reference.id) && secrets.redact_named_output(&reference.id) == reference.id)
        .then_some(reference)
}

fn list_output(page: &WorkflowPage, secrets: &Scrubber) -> anyhow::Result<Option<String>> {
    let mut summaries: Vec<_> = page
        .workflows
        .iter()
        .filter_map(|row| {
            let reference = visible_reference(&row.reference, secrets)?;
            Some(json!({
                "reference": reference,
                "title": secrets.redact_named_output(&row.definition.title),
                "retired": row.retired,
            }))
        })
        .collect();
    let mut more = page.next_after.is_some();
    if summaries.is_empty() && more {
        return Ok(None);
    }
    loop {
        let next_after = if more {
            summaries
                .last()
                .and_then(|row| row["reference"]["id"].as_str())
        } else {
            None
        };
        let output = serde_json::to_string(&json!({
            "workflows": summaries,
            "next_after": next_after,
        }))?;
        if output.len() <= MAX_TOOL_CONTEXT_CHARS {
            return Ok(Some(output));
        }
        anyhow::ensure!(
            summaries.len() > 1,
            "Workflow summary exceeds the tool output limit."
        );
        summaries.pop();
        more = true;
    }
}

fn load_output(
    saved: &WorkflowView,
    field: LoadField,
    offset: usize,
    secrets: &Scrubber,
) -> anyhow::Result<String> {
    let text = match field {
        LoadField::Code => &saved.definition.code,
        LoadField::Description => &saved.definition.description,
    };
    anyhow::ensure!(
        text.is_char_boundary(offset),
        "Invalid workflow text offset."
    );
    let reference = visible_reference(&saved.reference, secrets);
    let title = secrets.redact_named_output(&saved.definition.title);
    // Match the entire field, using source offsets so a secret rotation cannot move a cursor.
    let redactions: Vec<_> = secrets.named_redactions(text).collect();
    let first = redactions.partition_point(|(range, _)| range.end <= offset);
    let mut chunk_bytes = MAX_TOOL_CONTEXT_CHARS;
    loop {
        let mut end = text.len().min(offset + chunk_bytes);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let mut chunk = String::new();
        let mut cursor = offset;
        for (range, marker) in &redactions[first..] {
            if range.start >= end {
                break;
            }
            if range.end > end && range.start > offset {
                end = range.start;
                break;
            }
            if range.start > cursor {
                chunk.push_str(&text[cursor..range.start]);
            }
            // If a new match crosses the offset, mask its unread portion too.
            chunk.push_str(marker);
            cursor = range.end;
            end = end.max(cursor);
        }
        chunk.push_str(&text[cursor..end]);
        let output = serde_json::to_string(&json!({
            "reference": reference,
            "title": title,
            "retired": saved.retired,
            "field": field,
            "offset": offset,
            "text": chunk,
            "next_offset": (end < text.len()).then_some(end),
        }))?;
        if output.len() <= MAX_TOOL_CONTEXT_CHARS {
            return Ok(output);
        }
        // Size the final JSON, including escaping, redaction markers and cursor.
        anyhow::ensure!(
            chunk_bytes > 4,
            "Workflow metadata exceeds the tool output limit."
        );
        chunk_bytes /= 2;
    }
}

pub(crate) async fn execute(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
) -> ProjectToolResult {
    let result: anyhow::Result<String> = async {
        crate::runs::service::require_current_authority(context.database, run).await?;
        let principal_id = request
            .execution_principal
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Workflow caller unavailable."))?;
        let role = crate::identity::IdentityService::new(context.database.clone())
            .user_role(principal_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Workflow caller unavailable."))?;
        let principal = crate::identity::Principal::verified(principal_id.into(), role);
        match call.name.as_str() {
            "list_workflows" => {
                let input: List = serde_json::from_value(call.arguments.clone())?;
                let mut page = super::list(context.database, &principal, input.after).await?;
                let secrets = Scrubber::load(context.database)
                    .await
                    .map_err(|_| anyhow::anyhow!(WITHHELD_RESULT))?;
                loop {
                    if let Some(output) = list_output(&page, &secrets)? {
                        break Ok(output);
                    }
                    // No safe cursor to return yet; use the hidden cursor only here.
                    page = super::list(context.database, &principal, page.next_after).await?;
                }
            }
            "load_workflow" => {
                let input: Load = serde_json::from_value(call.arguments.clone())?;
                let saved = super::load(context.database, &principal, input.reference).await?;
                let secrets = Scrubber::load(context.database)
                    .await
                    .map_err(|_| anyhow::anyhow!(WITHHELD_RESULT))?;
                load_output(&saved, input.field, input.offset, &secrets)
            }
            "save_workflow" => {
                let input = serde_json::from_value(call.arguments.clone())?;
                Ok(serde_json::to_string(
                    &super::save_definition(
                        context.database,
                        super::SaveCaller::Run {
                            principal: &principal,
                            lifecycle: &context.handles.lifecycle,
                            run,
                        },
                        input,
                    )
                    .await?,
                )?)
            }
            "start_workflow" => {
                let input: Start = serde_json::from_value(call.arguments.clone())?;
                super::launch_from_tool(context, run, input.reference, input.args).await
            }
            _ => anyhow::bail!("Unknown workflow tool."),
        }
    }
    .await;
    match result {
        Ok(output) => ok(output),
        Err(error) => failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_pages_mask_whole_secrets_and_fit_after_expansion() {
        const SECRET: &str = "fixture-secret";
        const NAME: &str = "A_LONG_FIXTURE_SECRET_NAME";
        let secrets = Scrubber::new([(NAME, SECRET)]);
        let marker = format!("[secret {NAME}]");
        // Place a secret across the first half-size candidate's boundary.
        // Repeated secrets also make the redacted response larger than the input.
        let padding = "a".repeat(MAX_TOOL_CONTEXT_CHARS / 2 - 4 - SECRET.len());
        let prefix = format!("{SECRET}{padding}");
        let copies = 800;
        let saved = WorkflowView {
            reference: Reference {
                id: "example".into(),
                revision: 1,
            },
            definition: kanto_contracts::workflows::Definition {
                title: "Example".into(),
                description: String::new(),
                code: format!("{prefix}{}", SECRET.repeat(copies)),
            },
            retired: false,
        };

        let mut offset = 0;
        let mut recovered = String::new();
        loop {
            let output = load_output(&saved, LoadField::Code, offset, &secrets).unwrap();
            assert!(output.len() <= MAX_TOOL_CONTEXT_CHARS);
            let page: Value = serde_json::from_str(&output).unwrap();
            recovered.push_str(page["text"].as_str().unwrap());
            let Some(next) = page["next_offset"].as_u64() else {
                assert!(page["next_offset"].is_null());
                break;
            };
            let next = usize::try_from(next).unwrap();
            assert!(next > offset);
            if offset == 0 {
                assert_eq!(next, prefix.len());
                let rotated = Scrubber::new([(NAME, "rotated-secret")]);
                let resumed = load_output(&saved, LoadField::Code, next, &rotated).unwrap();
                let page: Value = serde_json::from_str(&resumed).unwrap();
                assert_eq!(page["text"].as_str().unwrap(), SECRET.repeat(copies));
            }
            offset = next;
        }
        assert_eq!(
            recovered,
            format!("{marker}{padding}{}", marker.repeat(copies))
        );
    }

    #[test]
    fn workflow_list_keeps_a_cursor_when_redaction_expands_the_titles() {
        const SECRET: &str = "fixture-secret";
        const NAME: &str = "A_LONG_FIXTURE_SECRET_NAME_FOR_CHECKING_WORKFLOW_PAGE_EXPANSION";
        let secrets = Scrubber::new([(NAME, SECRET)]);
        let workflows = (0..crate::workflows::PAGE_SIZE)
            .map(|i| WorkflowView {
                reference: Reference {
                    id: if i == 1 {
                        format!("example-{i:02}-{SECRET}")
                    } else {
                        format!("example-{i:02}")
                    },
                    revision: 1,
                },
                definition: kanto_contracts::workflows::Definition {
                    title: SECRET.repeat(18),
                    description: String::new(),
                    code: "1".into(),
                },
                retired: false,
            })
            .collect();
        let page = WorkflowPage {
            workflows,
            next_after: None,
        };

        let output = list_output(&page, &secrets).unwrap().unwrap();
        assert!(output.len() <= MAX_TOOL_CONTEXT_CHARS);
        assert!(!output.contains(SECRET));
        let decoded: Value = serde_json::from_str(&output).unwrap();
        let rows = decoded["workflows"].as_array().unwrap();
        assert!(rows.len() + 1 < page.workflows.len());
        assert_eq!(rows[1]["reference"]["id"].as_str(), Some("example-02"));
        assert!(rows.iter().all(|row| {
            let id = row["reference"]["id"].as_str().unwrap();
            crate::workflows::valid_id(id)
        }));
        assert_eq!(
            decoded["next_after"].as_str().unwrap(),
            rows.last().unwrap()["reference"]["id"].as_str().unwrap()
        );
    }
}

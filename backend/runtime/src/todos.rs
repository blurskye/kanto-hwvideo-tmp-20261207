//! The `todo_write` tool: the agent sends its whole todo list and Kanto saves it for the chat.
//! The goal loop in `runs::coordinator::goal` reads the saved list.

use crate::storage::db::{queries, Database};
use kanto_contracts::todos::{Todo, TodoStatus, MAX_TEXT_BYTES, MAX_TODOS};
use serde_json::{json, Value};

pub const DESCRIPTION: &str = "Keep a todo list for larger work with three or more distinct steps. Send the whole list every time. Each item has `content`, a `status` (pending, in_progress, completed or blocked) and optionally `activeForm`, the present-tense wording shown while you work on it. Keep one item in_progress at a time and mark it completed as soon as it is done. Mark an item blocked only when you cannot continue without the user, and give a one-sentence `reason`. Skip it for small tasks, quick fixes and questions.";

pub fn schema() -> Value {
    let text = json!({
        "type":"string","minLength":1,"maxLength":MAX_TEXT_BYTES,"pattern":r"\S",
        "description":format!("Nonblank text of at most {MAX_TEXT_BYTES} UTF-8 bytes.")
    });
    json!({"type":"object","additionalProperties":false,"required":["todos"],"properties":{
        "todos":{"type":"array","maxItems":MAX_TODOS,"items":{
            "type":"object","additionalProperties":false,"required":["content","status"],"properties":{
                "content":text,
                "status":{"type":"string","enum":["pending","in_progress","completed","blocked"]},
                "activeForm":text,
                "reason":text
            },
            "if":{"properties":{"status":{"const":"blocked"}}},
            "then":{"required":["reason"]}
        }}
    }})
}

/// Validate the list and prepare its result. The result writer commits the list.
pub fn validated_output(arguments: &Value) -> anyhow::Result<String> {
    let todos = kanto_contracts::todos::parse(arguments).map_err(anyhow::Error::msg)?;
    Ok(serde_json::to_string(&todos)?)
}

/// Clean the validated list before it is shown or saved.
pub(crate) fn redact_output(
    values: &crate::credentials::scrub::Scrubber,
    output: &str,
) -> anyhow::Result<String> {
    let mut todos: Vec<Todo> = serde_json::from_str(output)?;
    for todo in &mut todos {
        todo.content = values.redact_named_output(&todo.content);
        for text in [&mut todo.active_form, &mut todo.reason]
            .into_iter()
            .flatten()
        {
            *text = values.redact_named_output(text);
        }
    }
    Ok(serde_json::to_string(&todos)?)
}

/// A plan fills an empty or finished list; an unfinished list stays unchanged.
pub(crate) async fn save_plan(
    database: &Database,
    lifecycle: &crate::resources::RuntimeLifecycle,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    todos: &[Todo],
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let chat = request.chat_id();
    if queries::todos::load_todos_in(&mut tx, chat)
        .await?
        .iter()
        .any(Todo::is_open)
    {
        return Ok(false);
    }
    crate::tools::dispatch::require_app_write(&mut tx, lifecycle, request, run).await?;
    queries::todos::require_run_in(&mut tx, run, chat).await?;
    queries::todos::save_todos_in(&mut tx, chat, todos).await?;
    tx.commit().await?;
    Ok(true)
}

/// What the model reads back instead of the whole list it just sent.
pub fn acknowledgment(todos: &[Todo]) -> String {
    let done = todos
        .iter()
        .filter(|todo| todo.status == TodoStatus::Completed)
        .count();
    format!("Todo list saved: {done} of {} done.", todos.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::{queries, test_support::Fixture, Database};
    use kanto_contracts::{providers::wire::ToolCall, runs::ToolOutcome};

    async fn write(database: &Database, id: &str, arguments: Value) -> anyhow::Result<String> {
        let result = crate::tools::presentation::ok(validated_output(&arguments)?);
        let call = ToolCall {
            id: id.into(),
            name: "todo_write".into(),
            arguments,
        };
        let presentation = crate::tools::presentation::presentation(&call).await;
        crate::runs::events::record_tool_result(
            database,
            "todo-run",
            1,
            &call,
            &result,
            &result.output,
            &presentation,
            ToolOutcome::Success,
            0,
        )
        .await?;
        Ok(result.output)
    }

    #[tokio::test]
    async fn the_tool_saves_the_whole_list_and_rejects_bad_lists_without_changing_it() {
        let fixture = Fixture::sqlite().await;
        let database = &fixture.database;
        let caller = crate::storage::db::test_support::owner_caller(database, &fixture.root).await;
        let request = crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(
            r#"{"chat_id":1,"prompt":"Keep the list","execution_principal":"owner"}"#,
        )
        .unwrap();
        queries::runs::submissions::fixture::insert_agent_run(
            database,
            "todo-run",
            1,
            &request.encode_snapshot().unwrap(),
        )
        .await
        .unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        let capture = caller.capture_original_in(&mut tx).await.unwrap();
        queries::runs::original_authority::freeze_root_in(&mut tx, "todo-run", &request, &capture)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(
            queries::runs::update_agent_run_status(
                database,
                "todo-run",
                crate::runs::lifecycle::ActiveStatus::Running,
                None,
            )
            .await
            .unwrap(),
            1
        );
        let first = json!({"todos":[
            {"content":"Read the code","status":"completed"},
            {"content":"Fix it","status":"in_progress","activeForm":"Fixing it"}
        ]});
        let output = write(database, "first", first).await.unwrap();
        let saved = queries::todos::load_todos(database, 1).await.unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(serde_json::from_str::<Vec<Todo>>(&output).unwrap(), saved);
        assert_eq!(acknowledgment(&saved), "Todo list saved: 1 of 2 done.");

        let blocked_without_reason = json!({"todos":[{"content":"Deploy","status":"blocked"}]});
        assert!(write(database, "blocked", blocked_without_reason)
            .await
            .is_err());
        assert_eq!(
            queries::todos::load_todos(database, 1).await.unwrap(),
            saved
        );

        write(database, "clear", json!({"todos":[]})).await.unwrap();
        assert!(queries::todos::load_todos(database, 1)
            .await
            .unwrap()
            .is_empty());
    }
}

//! A chat's todo list, in Claude Code's shape: the agent sends the whole list each time.

use serde::{Deserialize, Serialize};

pub const MAX_TODOS: usize = 100;
pub const MAX_TEXT_BYTES: usize = 500;
/// Transcripts keep a tool call's arguments whole only up to 16 KiB; a longer list would
/// be saved but could not be shown again, so it is refused.
pub const MAX_LIST_BYTES: usize = 16_000;
/// A plan's saved preview carries its text twice (arguments and markdown), so a plan this
/// large is not turned into a list: the transcript could not show that list again.
pub const MAX_PLAN_BYTES: usize = 6_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Todo {
    pub content: String,
    pub status: TodoStatus,
    /// Present-tense wording shown while the item is in progress.
    #[serde(
        default,
        rename = "activeForm",
        skip_serializing_if = "Option::is_none"
    )]
    pub active_form: Option<String>,
    /// One sentence saying why a blocked item cannot continue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Todo {
    pub fn is_open(&self) -> bool {
        matches!(self.status, TodoStatus::Pending | TodoStatus::InProgress)
    }
}

/// Parse and check the list the agent sent.
pub fn parse(value: &serde_json::Value) -> Result<Vec<Todo>, String> {
    let todos = parse_saved(value)?;
    for item in value["todos"].as_array().into_iter().flatten() {
        for field in ["activeForm", "reason"] {
            if item.get(field).is_some_and(serde_json::Value::is_null) {
                return Err(format!("Todo {field} must be text when supplied."));
            }
        }
    }
    for todo in &todos {
        for (field, text) in [
            ("activeForm", todo.active_form.as_deref()),
            ("reason", todo.reason.as_deref()),
        ] {
            if text.is_some_and(invalid_text) {
                return Err(format!(
                    "Todo {field} must contain nonblank text of at most {MAX_TEXT_BYTES} UTF-8 bytes."
                ));
            }
        }
    }
    Ok(todos)
}

fn invalid_text(text: &str) -> bool {
    text.trim().is_empty() || text.len() > MAX_TEXT_BYTES
}

// Replay retains the validation that applied when older lists were saved.
fn parse_saved(value: &serde_json::Value) -> Result<Vec<Todo>, String> {
    let list = value
        .get("todos")
        .ok_or_else(|| "Send the complete list as `todos`.".to_owned())?;
    if value.as_object().is_some_and(|o| o.len() > 1) {
        return Err("Send only `todos`.".to_owned());
    }
    if value.to_string().len() > MAX_LIST_BYTES {
        return Err(format!(
            "A todo list holds at most {MAX_LIST_BYTES} bytes; shorten the items."
        ));
    }
    let todos: Vec<Todo> = serde_json::from_value(list.clone()).map_err(|e| e.to_string())?;
    if todos.len() > MAX_TODOS {
        return Err(format!("A todo list holds at most {MAX_TODOS} items."));
    }
    for todo in &todos {
        if invalid_text(&todo.content) {
            return Err(format!("Each todo needs 1-{MAX_TEXT_BYTES} bytes of text."));
        }
        if todo.status == TodoStatus::Blocked && todo.reason.as_deref().is_none_or(invalid_text) {
            return Err(format!("Blocked todo \"{}\" needs a reason.", todo.content));
        }
    }
    Ok(todos)
}

/// The plan's steps as a pending todo list, if all presented actions fit.
pub fn from_plan(arguments: &serde_json::Value) -> Option<Vec<Todo>> {
    if arguments.to_string().len() > MAX_PLAN_BYTES {
        return None;
    }
    arguments
        .get("objective")
        .and_then(serde_json::Value::as_str)?;
    let mut todos = Vec::new();
    let steps = arguments
        .get("steps")
        .and_then(serde_json::Value::as_array)?;
    for action in steps
        .iter()
        .filter_map(|step| step.get("action")?.as_str())
        .map(str::trim)
        .filter(|action| !action.is_empty())
    {
        if todos.len() == MAX_TODOS || action.len() > MAX_TEXT_BYTES {
            return None;
        }
        todos.push(Todo {
            content: action.to_owned(),
            status: TodoStatus::Pending,
            active_form: None,
            reason: None,
        });
    }
    (!todos.is_empty()).then_some(todos)
}

/// Replay the saved tool calls in order, the way the server did: each `todo_write`
/// replaces the list, and `propose_plan` fills it only when nothing is still open.
/// Give each succeeded call as its tool name and its arguments JSON.
pub fn current<'a>(calls: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Todo> {
    let mut list = Vec::new();
    for (name, arguments) in calls {
        apply(&mut list, name, arguments);
    }
    list
}

/// Apply one successful tool call, returning whether it wrote a list.
pub fn apply(list: &mut Vec<Todo>, name: &str, arguments: &str) -> bool {
    if !matches!(name, "todo_write" | "propose_plan") {
        return false;
    }
    let Ok(arguments) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return false;
    };
    let todos = match name {
        "todo_write" => parse_saved(&arguments).ok(),
        _ if !list.iter().any(Todo::is_open) => from_plan(&arguments),
        _ => None,
    };
    let Some(todos) = todos else {
        return false;
    };
    *list = todos;
    true
}

/// "2 todos are still open: a; b." for the line sent back to the agent.
pub fn open_summary(todos: &[Todo]) -> Option<String> {
    let open: Vec<_> = todos.iter().filter(|t| t.is_open()).collect();
    (!open.is_empty()).then(|| {
        let names = open.iter().map(|t| t.content.as_str()).collect::<Vec<_>>();
        format!(
            "{} todo{} still open: {}",
            open.len(),
            if open.len() == 1 { " is" } else { "s are" },
            names.join("; ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_claude_code_shape_and_requires_a_reason_for_blocked() {
        let list = parse(&json!({"todos":[
            {"content":"Write tests","status":"in_progress","activeForm":"Writing tests"},
            {"content":"Ship","status":"pending"},
            {"content":"Deploy","status":"blocked","reason":"Needs the key"}
        ]}))
        .unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].active_form.as_deref(), Some("Writing tests"));
        assert!(parse(&json!({"todos":[{"content":"x","status":"blocked"}]})).is_err());
        assert!(parse(&json!({"todos":[{"content":" ","status":"pending"}]})).is_err());
        assert!(parse(&json!({"todos":[{"content":"x","status":"done"}]})).is_err());
        assert!(parse(&json!({})).is_err());
    }

    #[test]
    fn a_list_too_large_to_show_again_is_refused() {
        let item = json!({"content": "x".repeat(400), "status": "pending"});
        assert!(parse(&json!({"todos": vec![item.clone(); 30]})).is_ok());
        assert!(parse(&json!({"todos": vec![item; 50]})).is_err());
        // Other fields count toward the size and are not accepted.
        let note =
            json!({"todos": [{"content": "a", "status": "pending"}], "note": "x".repeat(20_000)});
        assert!(parse(&note).is_err());
    }

    #[test]
    fn summarizes_only_open_items() {
        let list = parse(&json!({"todos":[
            {"content":"a","status":"completed"},
            {"content":"b","status":"pending"},
            {"content":"c","status":"in_progress"},
            {"content":"d","status":"blocked","reason":"r"}
        ]}))
        .unwrap();
        assert_eq!(open_summary(&list).unwrap(), "2 todos are still open: b; c");
        assert!(open_summary(&list[..1]).is_none());
    }

    #[test]
    fn plan_steps_become_pending_items() {
        let todos = from_plan(&json!({
            "objective": "Add retry to the uploader",
            "steps": [{"action": "Wrap the upload call", "files": ["src/upload.rs"]}, {"action": "Handle cancellation"}]
        }))
        .unwrap();
        assert_eq!(todos.len(), 2);
        assert_eq!(todos[0].content, "Wrap the upload call");
        assert!(todos.iter().all(|todo| todo.status == TodoStatus::Pending));
        assert!(from_plan(&json!({"objective": "x", "steps": []})).is_none());
        let wide = json!({"objective": "x", "steps": [{"action": "界".repeat(200)}]});
        assert!(from_plan(&wide).is_none());
        let many = json!({"objective": "x", "steps": vec![json!({"action": "a"}); MAX_TODOS + 1]});
        assert!(from_plan(&many).is_none());
        let huge = json!({"objective": "x".repeat(MAX_PLAN_BYTES), "steps": [{"action": "a"}]});
        assert!(from_plan(&huge).is_none());
    }
}

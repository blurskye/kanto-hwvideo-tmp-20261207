//! The `show` tool: a table, card, progress bar or chart is drawn in the chat and
//! the run continues; choices and forms wait for the person's answer like `ask_user`.
use crate::resources::RuntimeHandles;
use crate::storage::db::Database;
use crate::tools::presentation::{failed, ok};
use kanto_contracts::providers::wire::ToolDefinition;
use kanto_contracts::runs::pieces::Piece;
use kanto_contracts::tools::ProjectToolResult;
use serde_json::{json, Value};

const DESCRIPTION: &str = "Show the user a small piece of UI in the chat when it reads better than prose. Set `kind` and that kind's fields.\n\
- table: `columns` (names) and `rows` (one array of cells per row, as many cells as columns), optional `title`. Up to 12 columns and 100 rows.\n\
- chart: `type` \"bar\" or \"line\", `labels`, and one or two `series` of {name, values} with one value per label, optional `title`. Up to 50 labels.\n\
- card: `title`, optional plain-text `body`, optional `link` {url, label} (http or https).\n\
- progress: `label`, `value` and `max` (default 100).\n\
- choices: `question` and 2 to 8 `options` {label, description}. Set `multi_select` to allow several; set `allow_typed_answer` to let the user write their own answer.\n\
- form: optional `title` and 1 to 8 `fields` {label, type, options}. `type` is text, number, select or checkbox; only select takes `options` (2 to 8 strings).\n\
Tables, charts, cards and progress are only shown, and the run continues. Choices and forms wait for the user and return their answers, one line per question (a checkbox answers yes or no). Use choices or a form only for decisions or input that are the user's to give; do not show a piece the user has to ask for again.";

pub(crate) fn definition() -> ToolDefinition {
    let text = json!({"type": "string"});
    let numbers = json!({"type": "array", "items": {"type": "number"}});
    super::registry::tool(
        "show",
        DESCRIPTION,
        json!({"type": "object", "additionalProperties": false, "required": ["kind"], "properties": {
            "kind": {"type": "string", "enum": ["table", "chart", "card", "progress", "choices", "form"]},
            "title": text,
            "columns": {"type": "array", "items": text},
            "rows": {"type": "array", "items": {"type": "array", "items": {"type": ["string", "number", "boolean", "null"]}}},
            "type": {"type": "string", "enum": ["bar", "line"]},
            "labels": {"type": "array", "items": text},
            "series": {"type": "array", "items": {"type": "object", "additionalProperties": false,
                "required": ["name", "values"], "properties": {"name": text, "values": numbers}}},
            "body": text,
            "link": {"type": "object", "additionalProperties": false, "required": ["url"],
                "properties": {"url": text, "label": text}},
            "label": text,
            "value": {"type": "number"},
            "max": {"type": "number"},
            "question": text,
            "options": {"type": "array", "items": {"type": "object", "additionalProperties": false,
                "required": ["label"], "properties": {"label": text, "description": text}}},
            "multi_select": {"type": "boolean"},
            "allow_typed_answer": {"type": "boolean"},
            "fields": {"type": "array", "items": {"type": "object", "additionalProperties": false,
                "required": ["label", "type"], "properties": {
                    "label": text,
                    "type": {"type": "string", "enum": ["text", "number", "select", "checkbox"]},
                    "options": {"type": "array", "items": text}}}}
        }}),
    )
}

/// The piece a call describes, checked for shape and size.
pub(crate) fn parse(arguments: &Value) -> Result<Piece, String> {
    let piece: Piece = serde_json::from_value(arguments.clone())
        .map_err(|error| format!("Invalid piece: {error}"))?;
    piece.validate()?;
    Ok(piece)
}

/// Display pieces return at once. Choices and forms wait for the answer.
pub(crate) async fn run(
    database: &Database,
    handles: &RuntimeHandles,
    run_id: &str,
    chat_id: i64,
    call_id: &str,
    arguments: &Value,
) -> ProjectToolResult {
    let piece = match parse(arguments) {
        Ok(piece) => piece,
        Err(message) => return failed(message),
    };
    let Some(questions) = piece.questions() else {
        return ok("Shown to the user.");
    };
    match crate::runs::questions::ask(database, handles, run_id, chat_id, call_id, questions, None)
        .await
    {
        Ok(output) => ok(output),
        Err(error) => failed(error.to_string()),
    }
}

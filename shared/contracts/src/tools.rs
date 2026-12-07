//! Tool contracts. Display data never determines execution permissions or cancellation.

use serde::{de::Error, Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub mod policy;
pub mod project;

/// Backend-owned cancellation semantics, independent of labels and display categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCancellation {
    DropReadOnly,
    Settle,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolPresentationKind {
    Read,
    List,
    Search,
    Fetch,
    Command,
    Delegate,
    Memory,
    Todo,
    Edit,
    Write,
    #[default]
    Other,
}

/// The current event contract. Obsolete development formats are not supported.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolPresentation {
    #[serde(deserialize_with = "supported_version")]
    pub version: u8,
    pub kind: ToolPresentationKind,
    pub title: String,
    pub target: Option<String>,
    /// The enclosing tool call, when this call was made by a script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_call_id: Option<String>,
    /// The script's own name for this call, such as `shell.execute`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_method: Option<String>,
    /// A short, safe result line for a completed call made by a script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_result: Option<String>,
    pub arguments: Value,
    pub before: Option<String>,
    pub after: Option<String>,
    pub preview_omitted: Option<String>,
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<ToolSources>,
    /// Exact submitted search query; None means no full capture is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_details: Option<project::ProjectToolDetails>,
    /// Where the run applied its file edits, when the editor can address that checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_checkout: Option<project::EditCheckout>,
    #[serde(
        default,
        deserialize_with = "checked_question",
        skip_serializing_if = "Option::is_none"
    )]
    pub question: Option<crate::runs::questions::PendingQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_asks: Vec<crate::bots::BotAsk>,
    /// The `show` tool's piece of UI. An interactive piece also carries its `question`.
    #[serde(
        default,
        deserialize_with = "checked_piece",
        skip_serializing_if = "Option::is_none"
    )]
    pub piece: Option<crate::runs::pieces::Piece>,
}

/// Returned source records, never evidence that a page was visited.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ToolSources {
    pub links: Vec<ToolSource>,
    pub more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolSource {
    pub title: String,
    pub url: String,
    pub excerpt: Option<String>,
}

fn checked_question<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::runs::questions::PendingQuestion>, D::Error> {
    Ok(
        Option::<crate::runs::questions::PendingQuestion>::deserialize(deserializer)?
            .filter(|question| question.validate_definition().is_ok()),
    )
}

fn checked_piece<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::runs::pieces::Piece>, D::Error> {
    Ok(
        Option::<crate::runs::pieces::Piece>::deserialize(deserializer)?
            .filter(|piece| piece.validate().is_ok()),
    )
}

fn supported_version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    match u8::deserialize(deserializer)? {
        1 => Ok(1),
        _ => Err(D::Error::custom("unsupported tool presentation version")),
    }
}

impl Default for ToolPresentation {
    fn default() -> Self {
        Self {
            version: 1,
            kind: ToolPresentationKind::Other,
            title: String::new(),
            target: None,
            parent_call_id: None,
            script_method: None,
            script_result: None,
            arguments: Value::Null,
            before: None,
            after: None,
            preview_omitted: None,
            duration_ms: None,
            sources: None,
            search_query: None,
            project_details: None,
            edit_checkout: None,
            question: None,
            bot_asks: Vec::new(),
            piece: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trips_the_current_event_contract() {
        let wire = json!({
            "version": 1, "kind": "write", "title": "Write file",
            "target": "src/main.rs", "arguments": {"path": "src/main.rs"},
            "before": "old\n", "after": "new\n", "preview_omitted": null,
            "duration_ms": 240
        });
        let value: ToolPresentation = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(value.kind, ToolPresentationKind::Write);
        assert_eq!(value.duration_ms, Some(240));
        assert_eq!(serde_json::to_value(value).unwrap(), wire);
    }

    #[test]
    fn rejects_incompatible_and_obsolete_formats() {
        for wire in [
            json!({}),
            json!({"kind":"file_write", "path":"file", "before":"old", "after":"new"}),
            json!({"version": 2, "kind":"write", "title":"Write", "arguments":{}}),
            json!({"version": 1, "kind":"unrecognized", "title":"Tool", "arguments":{}}),
        ] {
            assert!(serde_json::from_value::<ToolPresentation>(wire).is_err());
        }
    }

    #[test]
    fn serializes_semantic_kind_names() {
        for name in [
            "read", "list", "search", "fetch", "command", "delegate", "memory", "todo", "edit",
            "write", "other",
        ] {
            let value: ToolPresentationKind = serde_json::from_value(json!(name)).unwrap();
            assert_eq!(serde_json::to_value(value).unwrap(), json!(name));
        }
    }
}

/// The bounded result envelope every tool returns to the run loop.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectToolResult {
    pub ok: bool,
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<ToolSources>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_details: Option<project::ProjectToolDetails>,
}

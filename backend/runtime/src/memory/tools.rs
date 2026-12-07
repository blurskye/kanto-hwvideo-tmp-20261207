//! Tool definitions owned by durable memory.
use crate::tools::registry::tool;
use kanto_contracts::{
    memory::{MemoryKind, MemoryLayers, MemoryScope},
    providers::wire::ToolDefinition,
};
use serde::Serialize;
use serde_json::{json, Value};

/// File operations and memory agent delegation can coexist in one run.
pub fn memory_tools(layers: MemoryLayers) -> Vec<ToolDefinition> {
    let mut tools = Vec::new();
    if layers.file {
        tools.push(memory_file_tool());
    }
    if layers.agent {
        tools.extend([
            tool(
                "ask_memory",
                "Ask the memory agent what is saved about the user, and wait for its short answer, which cites memory IDs. Ask before a personal recommendation, and before anything that depends on the user's preferences, history, people or plans that is not already in the profile.",
                json!({"type":"object","properties":{"question":{"type":"string","minLength":1,"maxLength":2000}},"required":["question"]}),
            ),
            tool(
                "tell_memory",
                "Tell the memory agent a lasting fact or preference the user stated, or a correction to something saved. It queues a background worker and confirms that it started. Continue without waiting; the worker's result will arrive separately.",
                json!({"type":"object","properties":{"note":{"type":"string","minLength":1,"maxLength":4000}},"required":["note"]}),
            ),
        ]);
    }
    tools
}

/// The `memory` tool in File mode: exact-match edits of the user's memory file,
/// which every chat has in its prompt up to its context budget.
pub fn memory_file_tool() -> ToolDefinition {
    tool(
        "memory",
        "Search or edit your memory file: short facts, preferences, lessons and decisions that stay true across chats. The main note of each accessible memory folder is included in your prompt when it fits. search finds lines or excerpts anywhere in the file that contain the exact query text. save appends one line. update replaces one exact piece of text that appears once in the file. forget removes the one line that contains exact text. Use this when the user states a lasting fact or preference, or corrects one; update an existing line instead of adding a copy. Never save credentials, tool output or unverified guesses.",
        json!({
            "type": "object",
            "properties": {
                "operation": {"type":"string","enum":["search","save","update","forget"]},
                "folder": {"type":"string","enum":["global","bot","project"],"description":"Defaults to your bot folder if present, or the global folder otherwise. Bots can only read the global folder."},
                "query": {"type":"string","minLength":1,"maxLength":2000,"description":"search: exact text to find in the file. Use a specific phrase to narrow the results."},
                "text": {"type":"string","description":"save: the line to add, as one short sentence. forget: exact text from the line to remove."},
                "old_text": {"type":"string","description":"update: exact text to replace. It must appear exactly once in the file."},
                "new_text": {"type":"string","description":"update: the replacement text."}
            },
            "required": ["operation"]
        }),
    )
}

/// The File-mode tool for read-only runs.
pub fn memory_file_search_tool() -> ToolDefinition {
    tool(
        "memory",
        "Search your memory file for lines or excerpts containing the exact query text, including parts omitted from your prompt.",
        json!({
            "type": "object",
            "properties": {
                "operation": {"type":"string","enum":["search"]},
                "folder": {"type":"string","enum":["global","bot","project"]},
                "query": {"type":"string","minLength":1,"maxLength":2000}
            },
            "required": ["operation", "query"]
        }),
    )
}

/// The memory worker tool for searching and updating records.
pub fn memory_record_tool() -> ToolDefinition {
    tool(
        "memory",
        "Search, view, save, update or forget durable memory: facts, preferences, lessons and decisions kept across chats. Use it when the user states a lasting fact or preference, corrects one, or asks what you know. Search first and update an existing memory instead of saving a copy. File each memory in a folder from the profile when one fits. Never save credentials, tool output or unverified guesses.",
        json!({
            "type": "object",
            "properties": {
                "operation": {"type":"string","enum":["search","view","save","update","forget"]},
                "id": {"type":"string","description":"view, update and forget: the memory ID, as shown in the profile or returned by search."},
                "query": {"type":"string","description":"search: words to match in title, folder, when or content."},
                "folder": {"type":"string","description":"search: only this folder and below. view: the folder to list (empty is the top level). save and update: lowercase path such as personal/health or prefs/coding/rust; empty is the top level."},
                "after": {"type":"string","description":"view with folder: continue listing subfolders after this child name, as given by the previous page."},
                "limit": {"type":"integer","minimum":1,"maximum":25,"description":"search: most results, default 10."},
                "expected_version": {"type":"integer","minimum":1,"description":"Required for update and forget: the version you read. A different current version is refused."},
                "title": {"type":"string"},
                "content": {"type":"string"},
                "kind": {"type":"string","enum":["fact","preference","lesson","decision"]},
                "when": {"type":"string","description":"save and update: one plain sentence saying when a preference or lesson applies. Empty clears it on update."},
                "pinned": {"type":"boolean","description":"Pinned memories are in every run's profile. Pin only identity, health and safety, and standing preferences that shape most replies."},
                "scope": {"type":"string","enum":["user","workspace","session","bot"],"description":"save: user (every chat of this user), workspace (the current project), session (this chat only) or bot (this bot across its chats). Defaults to bot in a bot chat or user otherwise."}
            },
            "required": ["operation"],
            "allOf": [{
                "if": {"properties": {"operation": {"enum": ["update", "forget"]}}},
                "then": {"required": ["expected_version"]}
            }]
        }),
    )
}

/// The `memory` tool for a read-only run or memory worker. It has search and view
/// only; save, update and forget need write access and are not declared.
pub fn memory_read_tool() -> ToolDefinition {
    let mut definition = memory_record_tool();
    definition.description = "Search or view durable memory: facts, preferences, lessons and decisions kept across chats. Use it when the user asks what you know. Search first, then view a memory by its ID.".into();
    if let Some(schema) = definition.parameters.as_object_mut() {
        schema.remove("allOf");
    }
    let properties = definition.parameters["properties"].as_object_mut().unwrap();
    properties.retain(|key, _| {
        matches!(
            key.as_str(),
            "operation" | "id" | "query" | "folder" | "after" | "limit"
        )
    });
    properties.insert(
        "operation".into(),
        json!({"type":"string","enum":["search","view"]}),
    );
    properties["id"]["description"] =
        json!("view: the memory ID, as shown in the profile or returned by search.");
    properties["folder"]["description"] = json!(
        "search: only this folder and below. view: the folder to list (empty is the top level)."
    );
    definition
}

#[derive(Clone, Copy)]
pub(super) enum FileFolder {
    Own,
    Global,
    Bot,
    Project,
}

impl FileFolder {
    pub(super) fn decode(arguments: &Value) -> anyhow::Result<Self> {
        Ok(match arguments.get("folder") {
            None => Self::Own,
            Some(value) if value == "global" => Self::Global,
            Some(value) if value == "bot" => Self::Bot,
            Some(value) if value == "project" => Self::Project,
            _ => anyhow::bail!("Unknown memory folder."),
        })
    }
}

pub(super) enum FileOperation {
    Search(String),
    Save(String),
    Update { old_text: String, new_text: String },
    Forget(String),
}

impl FileOperation {
    pub(super) fn decode(arguments: &Value) -> anyhow::Result<Self> {
        match required_argument(arguments, "operation")?.as_str() {
            "search" => Ok(Self::Search(required_argument(arguments, "query")?)),
            "save" => Ok(Self::Save(required_argument(arguments, "text")?)),
            "update" => Ok(Self::Update {
                old_text: required_argument(arguments, "old_text")?,
                new_text: required_argument(arguments, "new_text")?,
            }),
            "forget" => Ok(Self::Forget(required_argument(arguments, "text")?)),
            _ => anyhow::bail!("The memory file supports search, save, update and forget."),
        }
    }
}

#[derive(Serialize)]
pub(super) struct MemoryPatch {
    pub title: Option<String>,
    pub folder: Option<String>,
    pub kind: Option<MemoryKind>,
    pub when: Option<String>,
    pub content: Option<String>,
    pub pinned: Option<bool>,
}

pub(super) enum RecordOperation {
    Search {
        query: String,
        folder: Option<String>,
        limit: usize,
    },
    View(String),
    ViewFolder {
        folder: String,
        after: Option<String>,
    },
    Save {
        title: String,
        folder: String,
        kind: MemoryKind,
        when: Option<String>,
        content: String,
        pinned: bool,
        scope: Option<MemoryScope>,
    },
    Update {
        id: String,
        expected_version: u64,
        patch: MemoryPatch,
    },
    Forget {
        id: String,
        expected_version: u64,
    },
}

impl RecordOperation {
    pub(super) fn decode(arguments: &Value) -> anyhow::Result<Self> {
        match required_argument(arguments, "operation")?.as_str() {
            "search" => Ok(Self::Search {
                query: optional_argument(arguments, "query")?
                    .filter(|query| !query.trim().is_empty())
                    .unwrap_or_default(),
                folder: optional_argument(arguments, "folder")?,
                limit: optional_usize(arguments, "limit")?.unwrap_or(10),
            }),
            "view" => match (
                optional_nonempty(arguments, "id")?,
                optional_argument(arguments, "folder")?,
            ) {
                (Some(id), None) => Ok(Self::View(id)),
                (None, Some(folder)) => Ok(Self::ViewFolder {
                    folder,
                    after: optional_argument(arguments, "after")?,
                }),
                _ => anyhow::bail!("View needs exactly one of id or folder."),
            },
            "save" => Ok(Self::Save {
                title: required_argument(arguments, "title")?,
                folder: optional_argument(arguments, "folder")?
                    .ok_or_else(|| anyhow::anyhow!("Memory argument folder is required."))?,
                kind: super::parse_memory_kind(&required_argument(arguments, "kind")?)?,
                when: optional_argument(arguments, "when")?.filter(|when| !when.trim().is_empty()),
                content: required_argument(arguments, "content")?,
                pinned: optional_bool(arguments, "pinned")?.unwrap_or(false),
                scope: optional_nonempty(arguments, "scope")?
                    .as_deref()
                    .map(super::parse_memory_scope)
                    .transpose()?,
            }),
            "update" => Ok(Self::Update {
                id: required_argument(arguments, "id")?,
                expected_version: expected_version(arguments)?,
                patch: MemoryPatch {
                    title: optional_nonempty(arguments, "title")?,
                    folder: optional_argument(arguments, "folder")?,
                    kind: optional_nonempty(arguments, "kind")?
                        .as_deref()
                        .map(super::parse_memory_kind)
                        .transpose()?,
                    when: optional_argument(arguments, "when")?,
                    content: optional_nonempty(arguments, "content")?,
                    pinned: optional_bool(arguments, "pinned")?,
                },
            }),
            "forget" => Ok(Self::Forget {
                id: required_argument(arguments, "id")?,
                expected_version: expected_version(arguments)?,
            }),
            operation => anyhow::bail!("Unknown memory operation: {operation}"),
        }
    }
}

fn required_argument(arguments: &Value, key: &str) -> anyhow::Result<String> {
    optional_nonempty(arguments, key)?
        .ok_or_else(|| anyhow::anyhow!("Memory argument {key} is required."))
}

fn optional_nonempty(arguments: &Value, key: &str) -> anyhow::Result<Option<String>> {
    let value = optional_argument(arguments, key)?;
    anyhow::ensure!(
        value.as_ref().is_none_or(|text| !text.trim().is_empty()),
        "Memory argument {key} must not be empty."
    );
    Ok(value)
}

fn optional_argument(arguments: &Value, key: &str) -> anyhow::Result<Option<String>> {
    arguments
        .get(key)
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow::anyhow!("Memory argument {key} must be a string."))
        })
        .transpose()
}

fn optional_bool(arguments: &Value, key: &str) -> anyhow::Result<Option<bool>> {
    match arguments.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("Memory argument {key} must be true or false.")),
    }
}

fn optional_usize(arguments: &Value, key: &str) -> anyhow::Result<Option<usize>> {
    match arguments.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("Memory argument {key} must be a whole number.")),
    }
}

fn expected_version(arguments: &Value) -> anyhow::Result<u64> {
    arguments
        .get("expected_version")
        .and_then(Value::as_u64)
        .filter(|version| *version > 0 && *version < i64::MAX as u64)
        .ok_or_else(|| anyhow::anyhow!("Memory argument expected_version must be a valid version."))
}

//! The one-line summary of a tool call, as the transcript shows it: the action, the target and
//! the result. Every frontend reads the same rules.

use crate::conversations::run_projection::{ToolCall, ToolStatus};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};

pub fn tool_summary(
    tool: &ToolCall,
    presentation: Option<&ToolPresentation>,
    kind: ToolPresentationKind,
) -> String {
    let target = presentation
        .and_then(|value| value.target.as_deref())
        .or(tool.target.as_deref())
        .filter(|value| !value.trim().is_empty());
    if kind != ToolPresentationKind::Search
        && matches!(
            tool.status,
            ToolStatus::Failed
                | ToolStatus::Interrupted
                | ToolStatus::Cancelled
                | ToolStatus::Unknown
        )
    {
        let title = presentation
            .map(|p| p.title.as_str())
            .filter(|title| !title.is_empty())
            .unwrap_or(&tool.title);
        return target.map_or_else(|| title.to_owned(), |target| format!("{title} {target}"));
    }
    let running = matches!(tool.status, ToolStatus::Pending | ToolStatus::Running);
    let action = match (kind, running) {
        (ToolPresentationKind::Read, true) => "Reading",
        (ToolPresentationKind::Read, false) => "Read",
        (ToolPresentationKind::List, true) => "Listing",
        (ToolPresentationKind::List, false) => "Listed",
        (ToolPresentationKind::Edit, true) => "Editing",
        (ToolPresentationKind::Edit, false) => "Edited",
        (ToolPresentationKind::Write, true) => "Writing",
        (ToolPresentationKind::Write, false) => "Wrote",
        (ToolPresentationKind::Command, _) => match (tool.name.as_str(), running) {
            ("command_run", true) => "Running",
            ("command_run", false) => "Ran",
            ("command_list", true) => "Listing background commands",
            ("command_list", false) => "Listed background commands",
            ("command_output", true) => "Reading background output",
            ("command_output", false) => "Read background output",
            ("command_stop", true) => "Stopping background command",
            ("command_stop", false) => "Stopped background command",
            _ => presentation
                .map(|p| p.title.as_str())
                .filter(|title| !title.is_empty())
                .unwrap_or(&tool.title),
        },
        (ToolPresentationKind::Search, _) => "Search",
        (ToolPresentationKind::Fetch, true) => "Fetching",
        (ToolPresentationKind::Fetch, false) => "Fetched",
        (ToolPresentationKind::Delegate, _) => {
            let action = match (tool.name.as_str(), running) {
                ("subagent_message", true) => "Messaging agent",
                ("subagent_message", false) => "Messaged agent",
                ("subagent_stop", true) => "Stopping agent",
                ("subagent_stop", false) => "Stopped agent",
                ("subagent_list", true) => "Listing agents",
                ("subagent_list", false) => "Listed agents",
                (_, true) => "Spawning agent",
                (_, false) => "Spawned agent",
            };
            return target.map_or_else(
                || action.to_owned(),
                |target| format!("{action} · {target}"),
            );
        }
        // Historical read/search evidence is not a write. Memory remains
        // disabled; use the captured operation title, never invent an update.
        (ToolPresentationKind::Memory, _) => {
            return presentation
                .map(|p| p.title.as_str())
                .filter(|title| !title.is_empty())
                .unwrap_or(&tool.title)
                .to_owned()
        }
        (ToolPresentationKind::Todo, _) => match (tool.name.as_str(), running) {
            ("todo_list", true) => "Reading todo list",
            ("todo_list", false) => "Read todo list",
            (_, true) => "Updating todo list",
            (_, false) => "Updated todo list",
        },
        (ToolPresentationKind::Other, _) => {
            return presentation
                .map(|value| value.title.as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| sentence_case_tool_name(&tool.title));
        }
    };
    if tool.name == "glob" && (running || tool.status == ToolStatus::Succeeded) {
        return glob_summary(tool, target, running);
    }
    if kind == ToolPresentationKind::Search {
        let query = presentation
            .and_then(|p| p.search_query.as_deref())
            .or_else(|| {
                presentation
                    .and_then(|p| p.arguments.get("query").and_then(serde_json::Value::as_str))
                    .filter(|value| !(value.starts_with('<') && value.ends_with(" bytes>")))
            })
            // File search (grep) sends its query as `pattern`, shown as the target.
            .or(target);
        return query.map_or_else(
            || format!("{action} · full query unavailable"),
            |query| format!("{action} “{query}”"),
        );
    }
    target.map_or_else(|| action.to_owned(), |target| format!("{action} {target}"))
}
/// "Found 12 files · **/*.rs", counted from the glob's one-path-per-line output.
fn glob_summary(tool: &ToolCall, pattern: Option<&str>, running: bool) -> String {
    let pattern = pattern.unwrap_or("files");
    if running {
        return format!("Finding {pattern}");
    }
    let output = tool.details.trim();
    if output.is_empty() {
        return format!("Found {pattern}");
    }
    if output.starts_with("No files matched") {
        return format!("Found no files · {pattern}");
    }
    let truncated = output.ends_with("narrow path or pattern.]");
    let count = output
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with("[Results truncated"))
        .count();
    let more = if truncated { "+" } else { "" };
    let noun = if count == 1 && !truncated {
        "file"
    } else {
        "files"
    };
    format!("Found {count}{more} {noun} · {pattern}")
}
pub fn sentence_case_tool_name(value: &str) -> String {
    let mut chars = value.replace(['_', '-'], " ").chars().collect::<Vec<_>>();
    if let Some(first) = chars.first_mut() {
        first.make_ascii_uppercase();
    }
    chars.into_iter().collect()
}

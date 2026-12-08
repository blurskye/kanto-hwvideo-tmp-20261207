//! Durable tool messages as tool calls. Graphical and terminal clients show the
//! same recorded outcome, so the mapping lives here once.

use super::run_projection::{presentation_title, ToolCall, ToolStatus};
use crate::presentation::tools::{decode_presentation, project_tool_outcome};
use kanto_contracts::conversations::transcript::TranscriptMessage;

/// The tool call a stored tool message recorded.
pub fn stored_tool_call(message: &TranscriptMessage, tool_call_id: Option<String>) -> ToolCall {
    let presentation = message
        .tool_presentation_json
        .as_deref()
        .and_then(|raw| decode_presentation(raw).ok());
    let name = message.tool_name.as_deref().unwrap_or("tool");
    let status = ToolStatus::from_result(
        name,
        message.tool_success,
        &message.content,
        presentation
            .as_ref()
            .and_then(|p| p.project_details.as_ref()),
        None,
    );
    let arguments_json = presentation
        .as_ref()
        .filter(|p| !p.arguments.is_null())
        .and_then(|p| serde_json::to_string_pretty(&p.arguments).ok())
        .unwrap_or_default();
    ToolCall {
        id: tool_call_id.unwrap_or_else(|| message.id.to_string()),
        name: name.to_owned(),
        title: presentation
            .as_ref()
            .map(presentation_title)
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| message.tool_title.clone())
            .unwrap_or_else(|| "Tool result".to_owned()),
        target: message.tool_target.clone(),
        presentation_json: message.tool_presentation_json.clone(),
        arguments_json,
        details: message.content.clone(),
        status,
        duration_ms: presentation.and_then(|p| p.duration_ms),
    }
}

/// Settlement of a stored result. Only the recorded output and success flag are known.
pub fn stored_tool_status(success: bool, output: &str) -> ToolStatus {
    ToolStatus::from(project_tool_outcome(success, output, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_filenames_are_failures_after_reload() {
        for name in ["cancel.rs", "interrupt.rs"] {
            assert_eq!(
                stored_tool_status(false, &format!("File not found: {name}.")),
                ToolStatus::Failed
            );
        }
    }
}

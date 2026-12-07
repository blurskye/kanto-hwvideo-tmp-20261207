use super::*;
use crate::conversations::StoredMessage;
use kanto_contracts::{
    providers::wire::{ChatMessage, ChatRole, ToolCall},
    tools::ToolPresentation,
};

pub(super) fn assert_receipt(
    events: &[(i64, AgentEvent)],
    rows: &[StoredMessage],
    call: &ToolCall,
    expected: ToolOutcome,
) -> (String, ToolPresentation) {
    let starts = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolStarted { call_id, name, .. } => Some((call_id, name)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(starts, vec![(&call.id, &call.name)]);
    let arguments = serde_json::to_string(&call.arguments).unwrap();
    let deltas = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolArgumentsDelta { call_id, delta } => Some((call_id, delta)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(deltas, vec![(&call.id, &arguments)]);
    let results = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolResult {
                call_id,
                name,
                target,
                presentation_json,
                output,
                ok,
                outcome,
                duration_ms,
            } => Some((
                call_id,
                name,
                target,
                presentation_json,
                output,
                ok,
                outcome,
                duration_ms,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 1);
    let (id, name, target, presentation, output, ok, outcome, duration) = results[0];
    assert_eq!(id, &call.id);
    assert_eq!(name, &call.name);
    assert_eq!(*outcome, Some(expected));
    assert_eq!(*ok, expected == ToolOutcome::Success);
    let receipts = rows
        .iter()
        .filter(|row| row.role == "tool")
        .collect::<Vec<_>>();
    assert_eq!(receipts.len(), 1);
    let receipt = receipts[0];
    assert_eq!(&receipt.content, output);
    assert_eq!(receipt.tool_name.as_deref(), Some(call.name.as_str()));
    assert_eq!(
        receipt.tool_success,
        if expected == ToolOutcome::Unknown {
            None
        } else {
            Some(*ok)
        }
    );
    assert_eq!(&receipt.tool_target, target);
    assert_eq!(&receipt.tool_presentation_json, presentation);
    assert!(receipt.attachments.is_empty());
    let replay: ChatMessage =
        serde_json::from_str(receipt.provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(replay.role, ChatRole::Tool);
    assert_eq!(replay.tool_call_id.as_deref(), Some(call.id.as_str()));
    assert_eq!(replay.tool_name.as_deref(), Some(call.name.as_str()));
    assert_eq!(&replay.content, output);
    assert!(!replay.injected);
    assert!(replay.content_parts.is_empty());
    assert!(replay.tool_calls.is_empty());
    assert!(replay.native.is_none());
    let presentation: ToolPresentation =
        serde_json::from_str(presentation.as_deref().unwrap()).unwrap();
    assert_eq!(presentation.duration_ms, *duration);
    assert_eq!(
        receipt.tool_title.as_deref(),
        Some(presentation.title.as_str())
    );
    assert!(!events
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::Done | AgentEvent::RunCompleted)));
    (output.clone(), presentation)
}

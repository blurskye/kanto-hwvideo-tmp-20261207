//! Model-facing output limits, repeated tool-cycle detection and answer promotion.

use super::AgentTurn;

pub(crate) const MAX_TOOL_CONTEXT_CHARS: usize = 24_000;

/// Bound the model-facing tool output without cutting a UTF-8 boundary.
pub fn bounded(output: &str) -> String {
    let mut chars = output.chars();
    let value = chars
        .by_ref()
        .take(MAX_TOOL_CONTEXT_CHARS)
        .collect::<String>();
    if chars.next().is_some() {
        format!(
            "{value}
[Output truncated]"
        )
    } else {
        value
    }
}

pub fn bounded_error(message: &str) -> String {
    message.chars().take(4000).collect()
}

pub fn bounded_summary(message: &str) -> String {
    message.chars().take(400).collect()
}

pub fn utf8_prefix(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let end = value
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= max_bytes)
        .last()
        .unwrap_or_default();
    value[..end].to_owned()
}

pub fn batch_fingerprint(calls: &[kanto_contracts::providers::wire::ToolCall]) -> String {
    calls
        .iter()
        .map(|call| format!("{}:{}", call.name, call.arguments))
        .collect::<Vec<_>>()
        .join(
            "
",
        )
}

pub fn repeated_tool_cycle(history: &[String]) -> Option<usize> {
    (1..=3).find(|period| {
        let repeated = period * 3;
        history.len() >= repeated
            && history[history.len() - repeated..]
                .iter()
                .enumerate()
                .all(|(index, batch)| batch == &history[history.len() - repeated + index % period])
    })
}

pub fn loop_recovery_prompt(period: usize) -> String {
    let batches = period * 3;
    format!("Looping behavior detected: the last {batches} tool-call batches repeat the same tool names and arguments in a cycle of length {period}. Do not repeat this cycle. Review the tool results already available, then choose a materially different action, finish with the evidence you have, or report a concrete blocker. A bookkeeping-only change is not progress.")
}

pub fn promote_orphaned_thinking(turn: &mut AgentTurn) -> bool {
    if !turn.response.text.trim().is_empty()
        || !turn.response.tool_calls.is_empty()
        || turn.thinking.trim().is_empty()
        || !matches!(
            turn.finish_reason,
            Some(kanto_contracts::providers::wire::FinishReason::Stop)
        )
    {
        return false;
    }
    turn.replay = None;
    turn.response.text = std::mem::take(&mut turn.thinking);
    true
}

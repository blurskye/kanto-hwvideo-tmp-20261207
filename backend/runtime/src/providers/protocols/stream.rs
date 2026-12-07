//! Bounded streaming parsers, pending tool calls and argument/finish normalization.

use super::extract::{pi_tool_call, responses_call_id};
use super::replay;
use super::usage::{bounded_tokens, cache_read_tokens, cache_write_tokens, token_count};
use crate::providers::wire::{ChatStreamEvent, FinishReason, ToolCall, ToolDefinition};
use kanto_contracts::providers::catalog::ModelProtocol;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

/// Largest complete or unfinished SSE line a provider may send.
pub(crate) const MAX_STREAM_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_PENDING_TOOL_CALLS: usize = 128;
const MAX_PENDING_TOOL_BYTES: usize = 4 * 1024 * 1024;

fn ensure_line_bound(buffer: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        buffer.len() <= MAX_STREAM_LINE_BYTES,
        "Provider stream line exceeds {MAX_STREAM_LINE_BYTES} bytes."
    );
    Ok(())
}

/// Assembles SSE lines without shifting the unread suffix after each line.
#[derive(Default)]
struct SseLines {
    buffer: String,
    started: bool,
    skip_lf: bool,
}

impl SseLines {
    fn push(
        &mut self,
        mut chunk: &str,
        mut handle_line: impl FnMut(&str) -> anyhow::Result<bool>,
    ) -> anyhow::Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        if !self.started {
            self.started = true;
            chunk = chunk.strip_prefix('\u{feff}').unwrap_or(chunk);
        }
        if std::mem::take(&mut self.skip_lf) {
            chunk = chunk.strip_prefix('\n').unwrap_or(chunk);
        }

        let mut search = self.buffer.len();
        self.buffer.push_str(chunk);
        let mut start = 0;
        while let Some(offset) = self.buffer[search..].find(['\r', '\n']) {
            let end = search + offset;
            ensure_line_bound(&self.buffer[start..end])?;
            if !handle_line(&self.buffer[start..end])? {
                self.buffer.clear();
                return Ok(());
            }
            start = end + 1;
            if self.buffer.as_bytes()[end] == b'\r' {
                match self.buffer.as_bytes().get(start) {
                    Some(b'\n') => start += 1,
                    None => self.skip_lf = true,
                    _ => {}
                }
            }
            search = start;
        }
        self.buffer.drain(..start);
        ensure_line_bound(&self.buffer)
    }
}

/// Dispatches complete SSE data events without treating EOF as a delimiter.
#[derive(Default)]
pub(crate) struct SseEvents {
    lines: SseLines,
    data: String,
}

impl SseEvents {
    pub(crate) fn push(
        &mut self,
        chunk: &str,
        mut handle_data: impl FnMut(&str) -> anyhow::Result<bool>,
    ) -> anyhow::Result<()> {
        let pending = &mut self.data;
        self.lines.push(chunk, |line| {
            if line.is_empty() {
                let result = handle_data(pending.trim());
                pending.clear();
                return result;
            }
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.strip_prefix(' ').unwrap_or(data);
                anyhow::ensure!(
                    pending.len().saturating_add(data.len()).saturating_add(1)
                        <= MAX_STREAM_LINE_BYTES,
                    "Provider stream event exceeds {MAX_STREAM_LINE_BYTES} bytes."
                );
                pending.push_str(data);
                pending.push('\n');
            }
            Ok(true)
        })
    }
}

pub struct ProtocolStreamParser {
    protocol: ModelProtocol,
    tools: Vec<ToolDefinition>,
    sse: SseEvents,
    tool_calls: BTreeMap<usize, PendingToolCall>,
    replay: replay::Capture,
    failed: bool,
    failure: Option<crate::providers::inference::ProviderHttpError>,
    refused: bool,
    response_text_parts: BTreeMap<(usize, usize), String>,
    response_text_bytes: usize,
    response_first_emitted: usize,
    radius_completed: BTreeSet<usize>,
    complete: bool,
    /// Responses reasoning arrives as separate summary parts, each usually a
    /// bold heading and a paragraph; later parts start a new paragraph.
    thinking_started: bool,
    anthropic_uncached_input: Option<u64>,
    anthropic_cache_read: Option<u64>,
    anthropic_cache_write: Option<u64>,
}

impl ProtocolStreamParser {
    pub fn new(protocol: ModelProtocol, tools: Vec<ToolDefinition>) -> Self {
        Self {
            protocol,
            tools,
            sse: SseEvents::default(),
            tool_calls: BTreeMap::new(),
            replay: Default::default(),
            failed: false,
            failure: None,
            refused: false,
            response_text_parts: BTreeMap::new(),
            response_text_bytes: 0,
            response_first_emitted: 0,
            radius_completed: BTreeSet::new(),
            complete: false,
            thinking_started: false,
            anthropic_uncached_input: None,
            anthropic_cache_read: None,
            anthropic_cache_write: None,
        }
    }

    fn error_events(&mut self, raw: &Value) -> Vec<ChatStreamEvent> {
        use crate::providers::inference::errors;

        let (failure, failure_events) =
            errors::stream_failure(raw, errors::failure_reason(raw, None));
        self.failure = Some(failure);
        self.failed = true;
        let mut events = Vec::new();
        self.append_openai_tool_observations(&mut events);
        events.extend(failure_events);
        events
    }

    fn handle_data(&mut self, data: &str) -> anyhow::Result<Vec<ChatStreamEvent>> {
        let mut events = Vec::new();
        if data.is_empty() {
            return Ok(events);
        }
        if data == "[DONE]" {
            self.complete = true;
            self.flush_response_text(&mut events);
            return Ok(events);
        }

        let value = serde_json::from_str::<Value>(data)?;
        let kind = value.get("type").and_then(Value::as_str);
        self.complete = match self.protocol {
            ModelProtocol::OpenAiResponses => matches!(
                kind,
                Some(
                    "response.completed"
                        | "response.done"
                        | "response.incomplete"
                        | "response.failed"
                )
            ),
            ModelProtocol::AnthropicMessages => kind == Some("message_stop"),
            ModelProtocol::RadiusMessages => kind == Some("done"),
            _ => false,
        };
        if kind == Some("error") || value.get("error").is_some_and(|error| !error.is_null()) {
            self.flush_response_text(&mut events);
            events.extend(self.error_events(&value));
            return Ok(events);
        }
        let openai_tool_indices = self.openai_tool_indices(&value)?;
        self.check_pending_tool_limits(&value, &openai_tool_indices)?;
        self.replay.push(self.protocol, &value)?;
        match self.protocol {
            ModelProtocol::ClaudeAgentSdk => {
                anyhow::bail!("SDK sessions cannot use an HTTP stream parser.")
            }
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
                self.handle_openai_chunk(&value, &openai_tool_indices, &mut events);
            }
            ModelProtocol::OpenAiResponses => {
                self.handle_responses_chunk(&value, &mut events)?;
            }
            ModelProtocol::AnthropicMessages => {
                self.handle_anthropic_chunk(&value, &mut events)?;
            }
            ModelProtocol::RadiusMessages => {
                self.handle_pi_messages_chunk(&value, &mut events)?;
            }
        }

        if self.refused {
            for event in &mut events {
                if let ChatStreamEvent::Finish { reason } = event {
                    if *reason != FinishReason::Error {
                        *reason = FinishReason::ContentFilter;
                    }
                }
            }
        }
        Ok(events)
    }

    // Resolve once so bounds and accumulation use the same identities, including
    // calls first seen together without indexes. Never guess a sparse parallel delta.
    fn openai_tool_indices(&self, value: &Value) -> anyhow::Result<Vec<usize>> {
        if !matches!(
            self.protocol,
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions
        ) {
            return Ok(Vec::new());
        }
        let Some(calls) = value
            .pointer("/choices/0/delta/tool_calls")
            .and_then(Value::as_array)
        else {
            return Ok(Vec::new());
        };
        anyhow::ensure!(
            calls.len() <= MAX_PENDING_TOOL_CALLS,
            "Provider stream contains too many pending tool calls."
        );
        let mut ids: BTreeMap<_, _> = self
            .tool_calls
            .iter()
            .map(|(index, call)| (*index, call.id.as_str()))
            .collect();
        let mut by_id: BTreeMap<_, _> = ids
            .iter()
            .filter_map(|(&index, &id)| (!id.is_empty()).then_some((id, index)))
            .collect();
        let mut reserved: BTreeSet<_> = calls
            .iter()
            .filter_map(|call| {
                call.get("index")
                    .and_then(Value::as_u64)
                    .map(|index| index as usize)
            })
            .collect();
        // Known identities claim their slots before anonymous entries are routed,
        // even when the identified delta comes later in the batch.
        for call in calls {
            if let Some(id) = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                reserved.extend(by_id.get(id).copied());
            }
        }
        let mut indices = Vec::with_capacity(calls.len());
        for (position, call) in calls.iter().enumerate() {
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let explicit = call
                .get("index")
                .and_then(Value::as_u64)
                .map(|index| index as usize);
            let matched = id.and_then(|id| by_id.get(id).copied());
            let fallback = if calls.len() > 1 && calls.len() >= self.tool_calls.len() {
                Some(position)
            } else if ids.len() <= 1 {
                Some(ids.keys().next().copied().unwrap_or(0))
            } else {
                None
            };
            let index = if let Some(index) = explicit.or(matched) {
                index
            } else if let Some(index) = fallback.filter(|index| {
                !reserved.contains(index)
                    && ids
                        .get(index)
                        .is_none_or(|old| old.is_empty() || id.is_none_or(|id| id == *old))
            }) {
                index
            } else {
                anyhow::ensure!(
                    id.is_some() && (calls.len() > 1 || by_id.len() == ids.len()),
                    "Provider tool call identity is ambiguous."
                );
                (0..)
                    .find(|index| !ids.contains_key(index) && !reserved.contains(index))
                    .unwrap()
            };
            anyhow::ensure!(
                matched.is_none_or(|matched| matched == index),
                "Provider tool call identity changed."
            );
            if let Some(id) = id {
                anyhow::ensure!(
                    ids.get(&index)
                        .is_none_or(|old| old.is_empty() || *old == id),
                    "Provider tool call identity changed."
                );
                ids.insert(index, id);
                by_id.insert(id, index);
            } else {
                ids.entry(index).or_insert("");
            }
            reserved.insert(index);
            indices.push(index);
        }
        Ok(indices)
    }

    fn check_pending_tool_limits(
        &self,
        value: &Value,
        openai_tool_indices: &[usize],
    ) -> anyhow::Result<()> {
        let index =
            |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
        let size = |value: Option<&Value>| value.and_then(Value::as_str).map_or(0, str::len);
        let mut updates = Vec::new();
        match self.protocol {
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
                for (call, index) in value
                    .pointer("/choices/0/delta/tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .zip(openai_tool_indices)
                {
                    updates.push((
                        *index,
                        size(call.get("id"))
                            + size(call.pointer("/function/name"))
                            + size(call.pointer("/function/arguments")),
                    ));
                }
            }
            ModelProtocol::OpenAiResponses => match value["type"].as_str() {
                Some("response.output_item.added")
                    if value.pointer("/item/type").and_then(Value::as_str)
                        == Some("function_call") =>
                {
                    updates.push((
                        index(value, "output_index"),
                        size(value.pointer("/item/id"))
                            + size(value.pointer("/item/call_id"))
                            + size(value.pointer("/item/name")),
                    ));
                }
                Some("response.function_call_arguments.delta") => {
                    updates.push((index(value, "output_index"), size(value.get("delta"))));
                }
                Some("response.function_call_arguments.done") => {
                    let index = index(value, "output_index");
                    let old = self.tool_calls.get(&index);
                    updates.push((
                        index,
                        if old.is_none_or(|old| old.name.is_empty()) {
                            size(value.get("name"))
                        } else {
                            0
                        } + if old.is_none_or(|old| old.arguments.is_empty()) {
                            size(value.get("arguments"))
                        } else {
                            0
                        },
                    ));
                }
                _ => {}
            },
            ModelProtocol::AnthropicMessages => match value["type"].as_str() {
                Some("content_block_start")
                    if value.pointer("/content_block/type").and_then(Value::as_str)
                        == Some("tool_use") =>
                {
                    let block = &value["content_block"];
                    updates.push((
                        index(value, "index"),
                        size(block.get("id"))
                            + size(block.get("name"))
                            + block
                                .get("input")
                                .map_or(0, |input| input.to_string().len()),
                    ));
                }
                Some("content_block_delta")
                    if value.pointer("/delta/type").and_then(Value::as_str)
                        == Some("input_json_delta") =>
                {
                    updates.push((
                        index(value, "index"),
                        size(value.pointer("/delta/partial_json")),
                    ));
                }
                _ => {}
            },
            ModelProtocol::RadiusMessages => match value["type"].as_str() {
                Some("toolcall_start") => updates.push((
                    index(value, "contentIndex"),
                    size(value.get("id")) + size(value.get("toolName")),
                )),
                Some("toolcall_delta") => {
                    updates.push((index(value, "contentIndex"), size(value.get("delta"))))
                }
                _ => {}
            },
            ModelProtocol::ClaudeAgentSdk => {}
        }
        let new_indices: BTreeSet<_> = updates
            .iter()
            .map(|(index, _)| *index)
            .filter(|index| !self.tool_calls.contains_key(index))
            .collect();
        anyhow::ensure!(
            self.tool_calls.len() + self.radius_completed.len() + new_indices.len()
                <= MAX_PENDING_TOOL_CALLS,
            "Provider stream contains too many pending tool calls."
        );
        let retained: usize = self
            .tool_calls
            .values()
            .map(|call| call.id.len() + call.name.len() + call.arguments.len())
            .sum();
        let incoming: usize = updates.iter().map(|(_, bytes)| bytes).sum();
        anyhow::ensure!(
            retained.saturating_add(incoming) <= MAX_PENDING_TOOL_BYTES,
            "Provider pending tool data exceeds 4 MiB."
        );
        Ok(())
    }

    // Deliver the parsed prefix before its terminal failure. Never finalize replay
    // or pending tools after a parse failure, even if a finish was already seen.
    fn fail(
        &mut self,
        mut events: Vec<ChatStreamEvent>,
        error: anyhow::Error,
    ) -> anyhow::Result<Vec<ChatStreamEvent>> {
        self.failed = true;
        self.sse = SseEvents::default();
        self.append_openai_tool_observations(&mut events);
        self.flush_response_text(&mut events);
        if events.is_empty() {
            return Err(error);
        }
        events.push(ChatStreamEvent::Error {
            message: "Provider stream contained invalid or oversized data.".into(),
            retryable: false,
        });
        Ok(events)
    }

    fn handle_pi_messages_chunk(
        &mut self,
        value: &Value,
        events: &mut Vec<ChatStreamEvent>,
    ) -> anyhow::Result<()> {
        let tool_index = || {
            value["contentIndex"]
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .ok_or_else(|| anyhow::anyhow!("Radius tool call is missing its content index."))
        };
        match value.get("type").and_then(Value::as_str) {
            Some("text_delta") => {
                if let Some(text) = value.get("delta").and_then(Value::as_str) {
                    events.push(ChatStreamEvent::Delta {
                        text: text.to_owned(),
                    });
                }
            }
            Some("thinking_delta") => {
                if let Some(text) = value.get("delta").and_then(Value::as_str) {
                    events.push(ChatStreamEvent::ThinkingDelta {
                        text: text.to_owned(),
                    });
                }
            }
            Some("toolcall_start") => {
                let index = tool_index()?;
                anyhow::ensure!(
                    !self.tool_calls.contains_key(&index)
                        && !self.radius_completed.contains(&index),
                    "Radius tool call index was reused."
                );
                let id = value["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Radius tool call is missing its ID."))?;
                let name = value["toolName"].as_str().unwrap_or_default();
                validate_response_tool_name(name)?;
                self.tool_calls.insert(
                    index,
                    PendingToolCall {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        ..Default::default()
                    },
                );
                events.push(ChatStreamEvent::ToolCallStart {
                    id: id.to_owned(),
                    name: name.to_owned(),
                });
            }
            Some("toolcall_delta") => {
                let index = tool_index()?;
                let pending = self.tool_calls.get_mut(&index).ok_or_else(|| {
                    anyhow::anyhow!("Radius tool arguments arrived without a start.")
                })?;
                let delta = value["delta"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Radius tool argument delta is not text."))?;
                pending.arguments.push_str(delta);
                events.push(ChatStreamEvent::ToolCallArgumentsDelta {
                    id: pending.id.clone(),
                    delta: delta.to_owned(),
                });
            }
            Some("toolcall_end") => {
                let index = tool_index()?;
                let pending = self
                    .tool_calls
                    .remove(&index)
                    .ok_or_else(|| anyhow::anyhow!("Radius tool call ended without a start."))?;
                let mut call = value
                    .get("toolCall")
                    .and_then(pi_tool_call)
                    .ok_or_else(|| {
                        anyhow::anyhow!("Radius tool call end is missing its tool call.")
                    })?;
                anyhow::ensure!(
                    call.id == pending.id && call.name == pending.name,
                    "Radius tool call identity changed."
                );
                anyhow::ensure!(
                    call.arguments.is_object()
                        && (pending.arguments.is_empty()
                            || serde_json::from_str::<Value>(&pending.arguments).is_ok_and(
                                |arguments| same_json_arguments(&arguments, &call.arguments),
                            )),
                    "Radius tool call arguments changed."
                );
                self.radius_completed.insert(index);
                normalize_tool_call_arguments(&mut call, &self.tools);
                events.push(ChatStreamEvent::ToolCall { call });
            }
            Some("done") => {
                anyhow::ensure!(
                    self.tool_calls.is_empty(),
                    "Radius ended before all tool calls were complete."
                );
                if let Some(usage) = value.pointer("/message/usage") {
                    let cache_read_tokens = token_count(usage.get("cacheRead"));
                    let cache_write_tokens = token_count(usage.get("cacheWrite"));
                    events.push(ChatStreamEvent::Usage {
                        // Pi reports uncached input separately from cache tokens.
                        input_tokens: token_count(usage.get("input")).and_then(|tokens| {
                            bounded_tokens(
                                tokens
                                    + cache_read_tokens.unwrap_or(0)
                                    + cache_write_tokens.unwrap_or(0),
                            )
                        }),
                        output_tokens: token_count(usage.get("output")),
                        cache_read_tokens,
                        cache_write_tokens,
                    });
                }
                if let Some(reason) = value.get("reason").and_then(Value::as_str) {
                    events.push(ChatStreamEvent::Finish {
                        reason: normalize_finish_reason(reason),
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_openai_chunk(
        &mut self,
        value: &Value,
        tool_indices: &[usize],
        events: &mut Vec<ChatStreamEvent>,
    ) {
        let choice = value.pointer("/choices/0");
        if let Some(usage) = value
            .get("usage")
            .filter(|usage| !usage.is_null())
            .or_else(|| choice.and_then(|choice| choice.get("usage")))
        {
            events.push(ChatStreamEvent::Usage {
                input_tokens: token_count(usage.get("prompt_tokens")),
                output_tokens: token_count(usage.get("completion_tokens")),
                cache_read_tokens: cache_read_tokens(usage),
                cache_write_tokens: cache_write_tokens(usage),
            });
        }
        let Some(delta) = choice.and_then(|choice| choice.get("delta")) else {
            if let Some(reason) = choice
                .and_then(|choice| choice.get("finish_reason"))
                .and_then(Value::as_str)
            {
                events.push(ChatStreamEvent::Finish {
                    reason: normalize_finish_reason(reason),
                });
            }
            return;
        };

        let text = replay::public_reasoning(delta);
        if !text.is_empty() {
            events.push(ChatStreamEvent::ThinkingDelta { text });
        }
        if let Some(text) = delta_string(delta.get("content")) {
            events.push(ChatStreamEvent::Delta { text });
        }
        if let Some(text) = delta_string(delta.get("refusal")) {
            self.refused = true;
            events.push(ChatStreamEvent::Delta { text });
        }

        // Alibaba's protocol sends the full name as metadata, not name deltas.
        let repeats_full_name = self.protocol == ModelProtocol::AlibabaChatCompletions;
        for (tool_call, index) in delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .zip(tool_indices)
        {
            let pending = self.tool_calls.entry(*index).or_default();

            if let Some(id) = tool_call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                pending.id = id.to_owned();
            }
            if let Some(function) = tool_call.get("function") {
                if let Some(name) = function.get("name").and_then(Value::as_str) {
                    if !repeats_full_name || pending.name != name {
                        pending.name.push_str(name);
                    }
                }
                if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                    pending.arguments.push_str(arguments);
                }
            }
        }
        if let Some(reason) = choice
            .and_then(|choice| choice.get("finish_reason"))
            .and_then(Value::as_str)
        {
            events.push(ChatStreamEvent::Finish {
                reason: normalize_finish_reason(reason),
            });
        }
    }

    fn handle_responses_chunk(
        &mut self,
        value: &Value,
        events: &mut Vec<ChatStreamEvent>,
    ) -> anyhow::Result<()> {
        let kind = match (
            value.get("type").and_then(Value::as_str),
            value.pointer("/response/status").and_then(Value::as_str),
        ) {
            // `response.done` carries any terminal status. Only a completed
            // response is a clean stop; the rest read as their own terminal.
            (Some("response.done"), Some("incomplete")) => Some("response.incomplete"),
            (Some("response.done"), Some("failed" | "cancelled")) => Some("response.failed"),
            (Some("response.done"), Some("completed")) => Some("response.completed"),
            (Some("response.done"), _) => {
                anyhow::bail!("Responses stream ended without a valid terminal status.")
            }
            (kind, _) => kind,
        };
        if kind == Some("response.output_item.done") {
            if let Some(item) = value.get("item") {
                self.finish_refusal_parts(responses_output_index(value), item)?;
            }
        } else if matches!(
            kind,
            Some("response.completed" | "response.incomplete" | "response.failed")
        ) {
            if let Some(items) = value.pointer("/response/output").and_then(Value::as_array) {
                for (index, item) in items.iter().enumerate() {
                    self.finish_refusal_parts(index, item)?;
                }
            }
        }
        if matches!(
            kind,
            Some("response.completed" | "response.incomplete" | "response.failed")
        ) {
            self.flush_response_text(events);
            if let Some(usage) = value.pointer("/response/usage") {
                events.push(ChatStreamEvent::Usage {
                    input_tokens: token_count(usage.get("input_tokens")),
                    output_tokens: token_count(usage.get("output_tokens")),
                    cache_read_tokens: cache_read_tokens(usage),
                    cache_write_tokens: cache_write_tokens(usage),
                });
            }
        }
        match kind {
            Some("response.refusal.delta") => {
                if let Some(text) = delta_string(value.get("delta")) {
                    let key = responses_text_key(value);
                    self.append_refusal(key, &text)?;
                    if key == (0, 0) {
                        // Nothing can precede the first part. Other parts may
                        // have a missing prefix elsewhere in final output.
                        let first = &self.response_text_parts[&key];
                        let text = first[self.response_first_emitted..].to_owned();
                        self.response_first_emitted = first.len();
                        events.push(ChatStreamEvent::Delta { text });
                    }
                }
            }
            Some("response.output_text.delta") => {
                if let Some(text) = delta_string(value.get("delta")) {
                    // A later text part must not overtake a buffered refusal.
                    if self
                        .response_text_parts
                        .last_key_value()
                        .is_some_and(|(key, part)| {
                            *key != (0, 0) || part.len() > self.response_first_emitted
                        })
                    {
                        self.append_response_text(responses_text_key(value), &text)?;
                    } else {
                        events.push(ChatStreamEvent::Delta { text });
                    }
                }
            }
            Some("response.completed") => {
                events.push(ChatStreamEvent::Finish {
                    reason: FinishReason::Stop,
                });
            }
            Some("response.incomplete") => {
                let reason = value
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("incomplete");
                events.push(ChatStreamEvent::Finish {
                    reason: normalize_finish_reason(reason),
                });
            }
            Some("response.failed") => {
                let raw = value.get("response").unwrap_or(value);
                events.extend(self.error_events(raw));
            }
            Some("response.reasoning_summary_part.added") => {
                if self.thinking_started {
                    events.push(ChatStreamEvent::ThinkingDelta {
                        text: "\n\n".into(),
                    });
                }
            }
            Some("response.reasoning_summary_text.delta")
            | Some("response.reasoning_text.delta") => {
                if let Some(text) = delta_string(value.get("delta")) {
                    self.thinking_started = true;
                    events.push(ChatStreamEvent::ThinkingDelta { text });
                }
            }
            Some("response.output_item.added") => {
                let Some(item) = value.get("item") else {
                    return Ok(());
                };
                if item.get("type").and_then(Value::as_str) != Some("function_call") {
                    return Ok(());
                }
                let index = value
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let pending = self.tool_calls.entry(index).or_default();
                pending.id = responses_call_id(item);
                let name = item["name"].as_str().unwrap_or_default();
                validate_response_tool_name(name)?;
                pending.name = name.to_owned();
                if !pending.started {
                    pending.started = true;
                    events.push(ChatStreamEvent::ToolCallStart {
                        id: pending.id.clone(),
                        name: pending.name.clone(),
                    });
                }
            }
            Some("response.function_call_arguments.delta") => {
                let index = value
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if let Some(arguments) = value.get("delta").and_then(Value::as_str) {
                    let pending = self.tool_calls.entry(index).or_default();
                    pending.arguments.push_str(arguments);
                    events.push(ChatStreamEvent::ToolCallArgumentsDelta {
                        id: pending.id.clone(),
                        delta: arguments.to_owned(),
                    });
                }
            }
            Some("response.function_call_arguments.done") => {
                let index = value
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let pending = self.tool_calls.entry(index).or_default();
                if pending.name.is_empty() {
                    pending.name = value
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                }
                if pending.arguments.is_empty() {
                    pending.arguments = value
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn finish_refusal_parts(&mut self, output_index: usize, item: &Value) -> anyhow::Result<()> {
        let Some(parts) = item.get("content").and_then(Value::as_array) else {
            return Ok(());
        };
        for (content_index, part) in parts.iter().enumerate() {
            if part["type"] != "refusal" {
                continue;
            }
            if let Some(text) = part["refusal"].as_str() {
                let key = (output_index, content_index);
                let prefix = self
                    .response_text_parts
                    .get(&key)
                    .map_or("", String::as_str);
                let suffix = text.strip_prefix(prefix).ok_or_else(|| {
                    anyhow::anyhow!("Responses final refusal changed its streamed text.")
                })?;
                self.append_refusal(key, suffix)?;
            }
        }
        Ok(())
    }

    fn append_refusal(&mut self, key: (usize, usize), text: &str) -> anyhow::Result<()> {
        self.append_response_text(key, text)?;
        if !text.is_empty() {
            self.refused = true;
        }
        Ok(())
    }

    fn append_response_text(&mut self, key: (usize, usize), text: &str) -> anyhow::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        anyhow::ensure!(
            self.response_text_bytes + text.len() <= MAX_STREAM_LINE_BYTES
                && (self.response_text_parts.len() < 1024
                    || self.response_text_parts.contains_key(&key)),
            "Responses buffered text exceeded the stream bounds."
        );
        self.response_text_bytes += text.len();
        self.response_text_parts
            .entry(key)
            .or_default()
            .push_str(text);
        Ok(())
    }

    fn flush_response_text(&mut self, events: &mut Vec<ChatStreamEvent>) {
        // A lower-index part or a missing suffix can arrive in final output.
        let first_emitted = std::mem::take(&mut self.response_first_emitted);
        for (key, mut text) in std::mem::take(&mut self.response_text_parts) {
            if key == (0, 0) {
                text.drain(..first_emitted);
            }
            if !text.is_empty() {
                events.push(ChatStreamEvent::Delta { text });
            }
        }
    }

    fn append_openai_tool_observations(&self, events: &mut Vec<ChatStreamEvent>) {
        if matches!(
            self.protocol,
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions
        ) {
            for pending in self.tool_calls.values() {
                pending.observe_openai(events);
            }
        }
    }

    fn anthropic_usage(&mut self, usage: &Value) -> ChatStreamEvent {
        self.anthropic_uncached_input =
            token_count(usage.get("input_tokens")).or(self.anthropic_uncached_input);
        self.anthropic_cache_read = cache_read_tokens(usage).or(self.anthropic_cache_read);
        self.anthropic_cache_write = cache_write_tokens(usage).or(self.anthropic_cache_write);
        ChatStreamEvent::Usage {
            input_tokens: self.anthropic_uncached_input.and_then(|tokens| {
                bounded_tokens(
                    tokens
                        + self.anthropic_cache_read.unwrap_or(0)
                        + self.anthropic_cache_write.unwrap_or(0),
                )
            }),
            output_tokens: token_count(usage.get("output_tokens")),
            cache_read_tokens: self.anthropic_cache_read,
            cache_write_tokens: self.anthropic_cache_write,
        }
    }

    fn handle_anthropic_chunk(
        &mut self,
        value: &Value,
        events: &mut Vec<ChatStreamEvent>,
    ) -> anyhow::Result<()> {
        match value.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                if let Some(usage) = value.pointer("/message/usage") {
                    events.push(self.anthropic_usage(usage));
                }
            }
            Some("message_delta") => {
                if let Some(usage) = value.get("usage") {
                    events.push(self.anthropic_usage(usage));
                }
                if let Some(reason) = value.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    events.push(ChatStreamEvent::Finish {
                        reason: normalize_finish_reason(reason),
                    });
                }
            }
            Some("content_block_start") => {
                let Some(block) = value.get("content_block") else {
                    return Ok(());
                };
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = delta_string(block.get("text")) {
                            events.push(ChatStreamEvent::Delta { text });
                        }
                        return Ok(());
                    }
                    Some("thinking") => {
                        if let Some(text) = delta_string(block.get("thinking")) {
                            events.push(ChatStreamEvent::ThinkingDelta { text });
                        }
                        return Ok(());
                    }
                    Some("tool_use") => {}
                    _ => return Ok(()),
                }
                let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let pending = self.tool_calls.entry(index).or_default();
                if let Some(id) = block.get("id").and_then(Value::as_str) {
                    pending.id = id.to_owned();
                }
                let name = block["name"].as_str().unwrap_or_default();
                validate_response_tool_name(name)?;
                pending.name = name.to_owned();
                if let Some(input) = block.get("input").filter(|input| {
                    input.is_object() && input.as_object().is_some_and(|value| !value.is_empty())
                }) {
                    pending.arguments = input.to_string();
                }
                if !pending.started {
                    pending.started = true;
                    events.push(ChatStreamEvent::ToolCallStart {
                        id: pending.id.clone(),
                        name: pending.name.clone(),
                    });
                }
            }
            Some("content_block_delta") => {
                let Some(delta) = value.get("delta") else {
                    return Ok(());
                };
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta_string(delta.get("text")) {
                            events.push(ChatStreamEvent::Delta { text });
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta_string(delta.get("thinking")) {
                            events.push(ChatStreamEvent::ThinkingDelta { text });
                        }
                    }
                    Some("input_json_delta") => {
                        let index =
                            value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        if let Some(partial) = delta.get("partial_json").and_then(Value::as_str) {
                            // Replay capture checks the block kind and index
                            // before this handler. Server tools aren't ours.
                            let Some(pending) = self.tool_calls.get_mut(&index) else {
                                return Ok(());
                            };
                            pending.arguments.push_str(partial);
                            events.push(ChatStreamEvent::ToolCallArgumentsDelta {
                                id: pending.id.clone(),
                                delta: partial.to_owned(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl ProviderStreamParser for ProtocolStreamParser {
    fn failure(&self) -> Option<crate::providers::inference::ProviderHttpError> {
        self.failure.clone()
    }

    fn is_complete(&self) -> bool {
        self.complete || self.failed
    }

    fn push(&mut self, chunk: &str) -> anyhow::Result<Vec<ChatStreamEvent>> {
        if self.is_complete() {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        let mut sse = std::mem::take(&mut self.sse);
        let result = sse.push(chunk, |data| {
            events.extend(self.handle_data(data)?);
            Ok(!self.is_complete())
        });
        self.sse = sse;
        match result {
            Ok(()) => Ok(events),
            Err(error) => self.fail(events, error),
        }
    }

    fn interrupted(&mut self) -> Vec<ChatStreamEvent> {
        if self.failed {
            return Vec::new();
        }
        self.failed = true;
        let mut events = Vec::new();
        self.append_openai_tool_observations(&mut events);
        self.flush_response_text(&mut events);
        events
    }

    fn finish(&mut self) -> anyhow::Result<Vec<ChatStreamEvent>> {
        // Only a blank line received on the wire dispatches an SSE event.
        self.sse = SseEvents::default();
        let mut events = Vec::new();
        if self.failed || self.refused {
            self.flush_response_text(&mut events);
            return Ok(events);
        }

        if matches!(
            self.protocol,
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions
        ) && self
            .tool_calls
            .values()
            .any(|call| call.id.is_empty() || call.name.is_empty())
        {
            return self.fail(
                events,
                anyhow::anyhow!("Provider tool call is missing id or name."),
            );
        }
        if let Err(error) = self
            .tool_calls
            .values()
            .try_for_each(|call| validate_response_tool_name(&call.name))
        {
            return self.fail(events, error);
        }
        if self.protocol == ModelProtocol::RadiusMessages && !self.tool_calls.is_empty() {
            return self.fail(
                events,
                anyhow::anyhow!("Radius tool call did not complete."),
            );
        }
        match self.replay.finish(self.protocol, &self.tool_calls) {
            Ok(Some(replay)) => events.push(replay),
            Ok(None) => {}
            Err(error) => return self.fail(events, error),
        }
        for pending in std::mem::take(&mut self.tool_calls).into_values() {
            if matches!(
                self.protocol,
                ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions
            ) {
                pending.observe_openai(&mut events);
            }
            if let Some(mut call) = pending.into_tool_call() {
                normalize_tool_call_arguments(&mut call, &self.tools);
                events.push(ChatStreamEvent::ToolCall { call });
            }
        }

        Ok(events)
    }
}

#[derive(Default)]
pub(super) struct PendingToolCall {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) arguments: String,
    started: bool,
}

impl PendingToolCall {
    fn observe_openai(&self, events: &mut Vec<ChatStreamEvent>) {
        if self.id.is_empty() || validate_response_tool_name(&self.name).is_err() {
            return;
        }
        events.push(ChatStreamEvent::ToolCallStart {
            id: self.id.clone(),
            name: self.name.clone(),
        });
        if !self.arguments.is_empty() {
            events.push(ChatStreamEvent::ToolCallArgumentsDelta {
                id: self.id.clone(),
                delta: self.arguments.clone(),
            });
        }
    }

    fn into_tool_call(self) -> Option<ToolCall> {
        if self.name.is_empty() {
            return None;
        }

        Some(ToolCall {
            id: self.id,
            name: self.name,
            arguments: serde_json::from_str(if self.arguments.is_empty() {
                "{}"
            } else {
                &self.arguments
            })
            .unwrap_or_else(|_| json!({ "raw": self.arguments })),
        })
    }
}

fn same_json_arguments(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, value)| {
                    right
                        .get(key)
                        .is_some_and(|other| same_json_arguments(value, other))
                })
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_json_arguments(left, right))
        }
        (Value::Number(left), Value::Number(right)) => {
            left == right || same_decimal(left.as_str(), right.as_str())
        }
        _ => left == right,
    }
}

// Compare the significant digits and their power of ten without rounding to f64.
fn same_decimal(left: &str, right: &str) -> bool {
    fn parts(number: &str) -> (bool, String, &str, i64) {
        let negative = number.starts_with('-');
        let unsigned = number.strip_prefix('-').unwrap_or(number);
        let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, ""));
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = format!("{whole}{fraction}");
        let significant = digits.trim_matches('0');
        let trailing_zeros = digits.len() - digits.trim_end_matches('0').len();
        (
            negative,
            significant.to_owned(),
            exponent,
            trailing_zeros as i64 - fraction.len() as i64,
        )
    }

    fn exponent_digits(exponent: &str) -> impl Iterator<Item = i64> + '_ {
        let sign = if exponent.starts_with('-') { -1 } else { 1 };
        exponent
            .trim_start_matches(['-', '+'])
            .bytes()
            .rev()
            .map(move |digit| sign * i64::from(digit - b'0'))
    }

    let (left_negative, left_digits, left_exponent, left_offset) = parts(left);
    let (right_negative, right_digits, right_exponent, right_offset) = parts(right);
    if left_digits.is_empty() && right_digits.is_empty() {
        return true;
    }
    if left_negative != right_negative || left_digits != right_digits {
        return false;
    }

    // Offsets are bounded by the input size, but the exponent lexemes need not
    // fit in an integer. Subtract them one digit at a time, including the offset.
    let mut carry = left_offset - right_offset;
    let mut left = exponent_digits(left_exponent);
    let mut right = exponent_digits(right_exponent);
    loop {
        match (left.next(), right.next()) {
            (None, None) => return carry == 0,
            (left, right) => {
                carry += left.unwrap_or(0) - right.unwrap_or(0);
                if carry % 10 != 0 {
                    return false;
                }
                carry /= 10;
            }
        }
    }
}

fn responses_text_key(value: &Value) -> (usize, usize) {
    (
        responses_output_index(value),
        value["content_index"].as_u64().unwrap_or(0) as usize,
    )
}

fn responses_output_index(value: &Value) -> usize {
    value["output_index"].as_u64().unwrap_or(0) as usize
}

pub(crate) fn validate_response_tool_name(name: &str) -> anyhow::Result<()> {
    super::request::validate_tool_name(name)
        .map_err(|_| anyhow::anyhow!("Provider tool call has an invalid name."))
}

pub(super) fn normalize_tool_call_arguments(call: &mut ToolCall, tools: &[ToolDefinition]) {
    let Some(tool) = tools.iter().find(|tool| tool.name == call.name) else {
        return;
    };
    let Some(arguments) = call.arguments.as_object_mut() else {
        return;
    };
    let Some(properties) = tool.parameters.get("properties").and_then(Value::as_object) else {
        return;
    };

    for (name, schema) in properties {
        let Some(value) = arguments.get_mut(name) else {
            continue;
        };
        normalize_argument_value(value, schema);
    }
}

fn normalize_argument_value(value: &mut Value, schema: &Value) {
    match schema.get("type").and_then(Value::as_str) {
        Some("boolean") => {
            if let Some(text) = value.as_str() {
                match text {
                    "true" => *value = Value::Bool(true),
                    "false" => *value = Value::Bool(false),
                    _ => {}
                }
            }
        }
        Some("integer") => {
            if let Some(text) = value.as_str().and_then(|text| text.parse::<i64>().ok()) {
                *value = Value::Number(text.into());
            }
        }
        Some("number") => {
            if let Some(number) = value
                .as_str()
                .and_then(|text| text.parse::<f64>().ok())
                .and_then(serde_json::Number::from_f64)
            {
                *value = Value::Number(number);
            }
        }
        _ => {}
    }
}

fn delta_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn normalize_finish_reason(reason: &str) -> FinishReason {
    match reason {
        "stop" | "end_turn" | "stop_sequence" | "completed" => FinishReason::Stop,
        "length" | "max_tokens" | "max_output_tokens" => FinishReason::Length,
        "function_call" | "tool_calls" | "tool_use" | "toolUse" => FinishReason::ToolCalls,
        "content_filter" => FinishReason::ContentFilter,
        "error" | "failed" | "cancelled" => FinishReason::Error,
        _ => FinishReason::Unknown,
    }
}

/// The provider stream parser contract. Adapters own their parser; the lowering
/// module owns the shared wire events.
pub trait ProviderStreamParser: Send {
    /// Typed advice from an accepted stream. Never permission to replay it.
    fn failure(&self) -> Option<crate::providers::inference::ProviderHttpError> {
        None
    }

    /// The actual protocol terminal was received, so the HTTP body can be dropped.
    fn is_complete(&self) -> bool {
        false
    }
    fn push(&mut self, chunk: &str) -> anyhow::Result<Vec<ChatStreamEvent>>;
    fn finish(&mut self) -> anyhow::Result<Vec<ChatStreamEvent>>;

    /// Preserve observations on a failed read without completing the turn.
    /// The transport calls this instead of `finish`.
    fn interrupted(&mut self) -> Vec<ChatStreamEvent> {
        Vec::new()
    }
}

//! SDK messages become public events; only MCP executes tools.
use super::claude_code::{
    version_at_least, BUILTIN_AGENTS, DELEGATION_TOOLS, SERVER, TOOL_PREFIX,
};
use crate::providers::session::{SessionCompletion, SessionEvent};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_BLOCKS: usize = 16_384;
const MAX_BLOCK_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// What an init frame says Claude Code loaded beyond Kanto's tools. Built-in
/// subagents are accepted by name only while no delegation tool is offered:
/// without one they can't run. Every skill, every plugin (the launch switches
/// the built-in ones off) and any other agent counts.
fn inherited(init: &Value) -> Vec<String> {
    let delegation = init["tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| tool.as_str().is_some_and(|name| DELEGATION_TOOLS.contains(&name)))
    });
    let mut found = Vec::new();
    for field in ["skills", "plugins", "agents"] {
        let Some(value) = init.get(field).filter(|value| !value.is_null()) else {
            continue;
        };
        let Some(items) = value.as_array() else {
            found.push(field.to_owned());
            continue;
        };
        for item in items {
            let inert = field == "agents"
                && !delegation
                && item.as_str().is_some_and(|name| BUILTIN_AGENTS.contains(&name));
            if !inert {
                let name = item
                    .as_str()
                    .or_else(|| item["source"].as_str())
                    .or_else(|| item["name"].as_str())
                    .unwrap_or(field);
                found.push(name.to_owned());
            }
        }
    }
    found
}

#[derive(Default)]
struct Block {
    published: String,
    // Stream offsets may lag behind a complete snapshot of the same block.
    streamed_bytes: usize,
}
pub(super) struct Codec {
    session: String,
    model: String,
    /// Bare names of the tools this run offered on its MCP route.
    offered: BTreeSet<String>,
    initialized: bool,
    current: Option<String>,
    blocks: BTreeMap<(u64, bool), Block>,
    message_bytes: usize,
    seen: BTreeSet<String>,
    assistant_envelopes: BTreeSet<String>,
    envelope_order: VecDeque<String>,
    result_order: VecDeque<String>,
    stream_blocks: Vec<u64>,
    stream_indices: BTreeSet<u64>,
    snapshot_next: usize,
}
impl Codec {
    pub(super) fn new(session: String, model: String, offered: Vec<String>) -> Self {
        Self {
            session,
            model,
            offered: offered.into_iter().collect(),
            initialized: false,
            current: None,
            blocks: BTreeMap::new(),
            message_bytes: 0,
            seen: BTreeSet::new(),
            assistant_envelopes: BTreeSet::new(),
            envelope_order: VecDeque::new(),
            result_order: VecDeque::new(),
            stream_blocks: Vec::new(),
            stream_indices: BTreeSet::new(),
            snapshot_next: 0,
        }
    }
    pub(super) fn initialized(&self) -> bool { self.initialized }
    pub(super) fn session_id(&self) -> &str { &self.session }
    /// Whether `name`, as Claude Code spells it, is a tool this run offered.
    pub(super) fn permits_tool(&self, name: &str) -> bool {
        name.strip_prefix(TOOL_PREFIX).is_some_and(|bare| self.offered.contains(bare))
    }
    /// The bare tool name for a tool use, refusing any tool this run did not offer.
    fn call_name(&self, name: &str) -> Result<String> {
        ensure!(self.permits_tool(name), "SDK attempted an unapproved native or foreign tool.");
        Ok(name[TOOL_PREFIX.len()..].to_owned())
    }
    /// Normalize the same CLI wire envelopes that the official SDK turns into
    /// dataclasses. All validation and event reduction below is shared.
    pub(super) fn receive_cli(&mut self, raw: Value) -> Result<Vec<SessionEvent>> {
        let (kind, data) = match raw["type"].as_str() {
            Some("system") => ("SystemMessage", serde_json::json!({"subtype":raw["subtype"],"data":raw})),
            Some("stream_event") => ("StreamEvent", raw),
            Some("assistant") => {
                self.session(&raw)?;
                (
                    "AssistantMessage",
                    serde_json::json!({
                        "content": raw["message"]["content"],
                        "model": raw["message"]["model"],
                        "message_id": raw["message"]["id"],
                        "uuid": raw["uuid"],
                        "error": raw["error"],
                        "parent_tool_use_id": raw["parent_tool_use_id"],
                    }),
                )
            }
            Some("result") => ("ResultMessage", raw),
            Some("user") => {
                // The native envelope carries an ID that the SDK's UserMessage drops.
                self.session(&raw)?;
                return Ok(Vec::new());
            }
            Some("rate_limit_event") => ("RateLimitEvent", raw),
            _ => anyhow::bail!("Claude Code returned an unexpected message."),
        };
        self.receive_message(kind, &data)
    }

    fn session(&self, value: &Value) -> Result<()> {
        ensure!(
            value.get("session_id").and_then(Value::as_str) == Some(self.session.as_str()),
            "SDK returned a missing or different private session ID. Resume was refused; start a new chat or restore the original helper data."
        );
        Ok(())
    }
    pub(super) fn receive(&mut self, frame: Value) -> Result<Vec<SessionEvent>> {
        match frame.get("type").and_then(Value::as_str) {
            Some("opened" | "interrupted") => return Ok(vec![]),
            Some("error") => anyhow::bail!("Official Claude SDK transport failed. Check helper readiness, Claude sign-in and retained session compatibility; no automatic replay was attempted."),
            Some("message") => {},
            _ => anyhow::bail!("Unexpected private SDK transport frame."),
        }
        let data = frame.get("data").context("SDK envelope is missing data.")?;
        let kind = frame["kind"]
            .as_str()
            .context("SDK envelope is missing its kind.")?;
        self.receive_message(kind, data)
    }

    fn receive_message(&mut self, kind: &str, data: &Value) -> Result<Vec<SessionEvent>> {
        match kind {
            "SystemMessage" => self.session(&data["data"])?,
            "StreamEvent" | "ResultMessage" | "RateLimitEvent" => self.session(data)?,
            // Native assistants were checked before normalization. The pinned
            // SDK may send null instead of a session ID on assistant snapshots.
            "AssistantMessage" if !data["session_id"].is_null() => self.session(data)?,
            _ => {}
        }
        let mut out = Vec::new();
        match kind {
            "SystemMessage" => match data["subtype"].as_str() {
                Some("init") => {
                    let init = &data["data"];
                    ensure!(init["model"].as_str() == Some(self.model.as_str())
                        && init["claude_code_version"].as_str().is_some_and(|v| version_at_least(v, super::agent_sdk::packaging::versions().1)),
                        "SDK initialized with a different model/runtime/auth source; no continuation is allowed.");
                    let tools = init["tools"]
                        .as_array()
                        .context("SDK did not report its actual tool surface.")?;
                    let mut names = BTreeSet::new();
                    ensure!(
                        tools.len() == self.offered.len()
                            && tools.iter().all(|tool| {
                                tool.as_str()
                                    .and_then(|name| name.strip_prefix(TOOL_PREFIX))
                                    .is_some_and(|name| {
                                        self.offered.contains(name) && names.insert(name)
                                    })
                            }),
                        "SDK actual tool surface differs from the tools Kanto offered; native tools/delegation must be disabled."
                    );
                    let inherited = inherited(init);
                    ensure!(
                        inherited.is_empty(),
                        "SDK inherited unrelated skills, plugins or agents: {}.",
                        inherited.join(", ")
                    );
                    let servers = init["mcp_servers"]
                        .as_array()
                        .context("SDK MCP initialization is unavailable.")?;
                    ensure!(
                        servers.len() == 1
                            && servers[0]["name"] == SERVER
                            && servers[0]["status"] == "connected",
                        "SDK failed to connect its sole Kanto MCP server."
                    );
                    self.initialized = true;
                    out.push(SessionEvent::Initialized);
                }
                Some("compact_boundary") => out.push(SessionEvent::Compaction {
                    input_tokens: data
                        .pointer("/data/compact_metadata/pre_tokens")
                        .and_then(Value::as_u64),
                }),
                Some("task_started" | "task_progress" | "task_notification") => {
                    anyhow::bail!("SDK native delegation unexpectedly became active.")
                }
                _ => {}
            },
            "StreamEvent" => {
                ensure!(
                    self.initialized,
                    "SDK output preceded validated tool initialization."
                );
                ensure!(
                    data["parent_tool_use_id"].is_null(),
                    "SDK native subagent output is unsupported."
                );
                let event = &data["event"];
                match event["type"].as_str() {
                    Some("message_start") => {
                        let message = &event["message"];
                        ensure!(
                            message["model"].as_str().is_none_or(|m| m == self.model),
                            "SDK silently changed the selected model."
                        );
                        let id = message["id"]
                            .as_str()
                            .context("SDK stream has no message identity.")?;
                        if self.current.as_deref() != Some(id) {
                            out.push(SessionEvent::MessageStarted);
                        }
                        self.start_message(id);
                    }
                    Some("content_block_start" | "content_block_delta") => {
                        ensure!(self.current.is_some(), "SDK block has no current message.");
                        let index = event["index"]
                            .as_u64()
                            .filter(|index| *index < MAX_BLOCKS as u64)
                            .context("SDK block index is missing or out of range.")?;
                        let block = if event["type"] == "content_block_start" {
                            &event["content_block"]
                        } else {
                            &event["delta"]
                        };
                        if event["type"] == "content_block_start"
                            && matches!(
                                block["type"].as_str(),
                                Some(
                                    "text"
                                        | "thinking"
                                        | "tool_use"
                                        | "tool_result"
                                        | "server_tool_use"
                                        | "advisor_tool_result"
                                )
                            )
                            && self.stream_indices.insert(index)
                        {
                            self.stream_blocks.push(index);
                        }
                        if let Some(name) = block["name"].as_str() {
                            self.call_name(name)?;
                        }
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            self.text(index, text, false, true, &mut out)?;
                        }
                        if let Some(text) = block.get("thinking").and_then(Value::as_str) {
                            self.text(index, text, true, true, &mut out)?;
                        }
                    }
                    _ => {}
                }
            }
            "AssistantMessage" => {
                ensure!(
                    self.initialized && data["parent_tool_use_id"].is_null(),
                    "Unvalidated or native-subagent SDK output."
                );
                ensure!(data["error"].is_null(), "Claude SDK reported a model error; inspect the account and session before continuing.");
                ensure!(
                    data["model"].as_str() == Some(self.model.as_str()),
                    "SDK silently changed the selected model."
                );
                let id = data["message_id"]
                    .as_str()
                    .context("SDK assistant output has no stable message identity.")?;
                let uuid = data["uuid"]
                    .as_str()
                    .context("SDK assistant envelope lacks its stable identity.")?;
                if !remember(
                    &mut self.assistant_envelopes,
                    &mut self.envelope_order,
                    uuid,
                ) {
                    return Ok(out);
                }
                if self.current.as_deref() != Some(id) {
                    out.push(SessionEvent::MessageStarted);
                    self.start_message(id);
                }
                let content = data["content"]
                    .as_array()
                    .context("SDK assistant output has no content.")?;
                let cursor = self.snapshot_next;
                // One-block envelopes advance through the original stream roster;
                // a multi-block complete message addresses positions from zero.
                // Equal text at two positions remains TWO distinct received blocks.
                for (position, block) in content.iter().enumerate() {
                    if let Some(name) = block["name"].as_str() {
                        self.call_name(name)?;
                    }
                    let position = if content.len() == 1 { cursor } else { position };
                    ensure!(position < MAX_BLOCKS, "Too many SDK output blocks.");
                    let index = if self.stream_blocks.is_empty() {
                        u64::try_from(position)?
                    } else {
                        *self
                            .stream_blocks
                            .get(position)
                            .context("SDK snapshot block has no corresponding stream identity.")?
                    };
                    if let Some(text) = block["text"].as_str() {
                        self.text(index, text, false, false, &mut out)?;
                    }
                    if let Some(text) = block["thinking"].as_str() {
                        self.text(index, text, true, false, &mut out)?;
                    }
                }
                self.snapshot_next = if content.len() == 1 {
                    cursor + 1
                } else {
                    content.len()
                };
                out.push(SessionEvent::MessageCompleted);
            }
            "ResultMessage" => {
                ensure!(self.initialized, "SDK ended without validated Kanto tools.");
                let id = data["uuid"]
                    .as_str()
                    .context("SDK terminal lacks its identity.")?;
                ensure!(
                    remember(&mut self.seen, &mut self.result_order, id),
                    "SDK repeated a terminal."
                );
                let success = data["subtype"] == "success"
                    && data["is_error"] == false
                    && data["terminal_reason"] == "completed";
                let code = match data["subtype"].as_str() {
                    Some("success") if success => "completed",
                    Some("error_max_turns") => "sdk_turn_allowance_exhausted",
                    Some("error_max_budget_usd") => "sdk_budget_exceeded",
                    _ => "sdk_terminal_error",
                };
                let usage = &data["usage"];
                out.push(SessionEvent::Completed(SessionCompletion {
                    success,
                    code: code.into(),
                    turns: data["num_turns"]
                        .as_u64()
                        .context("SDK terminal omitted reported turns.")?,
                    input_tokens: usage["input_tokens"].as_u64(),
                    output_tokens: usage["output_tokens"].as_u64(),
                    cache_read_tokens: usage["cache_read_input_tokens"].as_u64(),
                    cache_write_tokens: usage["cache_creation_input_tokens"].as_u64(),
                    estimated_cost_usd: data["total_cost_usd"]
                        .as_f64()
                        .filter(|n| n.is_finite() && *n >= 0.0),
                }));
                self.clear_message();
            }
            "TaskStartedMessage" | "TaskProgressMessage" | "TaskNotificationMessage"
            | "ConversationResetMessage" => {
                anyhow::bail!("SDK unexpectedly delegated or reset its private context.")
            }
            _ => {}
        }
        Ok(out)
    }
    fn clear_message(&mut self) {
        self.current = None;
        self.blocks.clear();
        self.message_bytes = 0;
        self.stream_blocks.clear();
        self.stream_indices.clear();
        self.snapshot_next = 0;
    }

    fn start_message(&mut self, id: &str) {
        if self.current.as_deref() != Some(id) {
            self.clear_message();
            self.current = Some(id.into());
        }
    }

    fn text(
        &mut self,
        index: u64,
        text: &str,
        reasoning: bool,
        partial: bool,
        out: &mut Vec<SessionEvent>,
    ) -> Result<()> {
        let key = (index, reasoning);
        ensure!(
            self.blocks.len() < MAX_BLOCKS || self.blocks.contains_key(&key),
            "Too many SDK output blocks."
        );
        let block = self.blocks.entry(key).or_default();
        let start = if partial { block.streamed_bytes } else { 0 };
        let end = start.saturating_add(text.len());
        ensure!(end <= MAX_BLOCK_BYTES, "SDK output block exceeded its limit.");

        // Start is within published text, and both it and the end of the
        // matching prefix lie on UTF-8 boundaries.
        let published = block.published.as_bytes();
        let overlap = text.len().min(published.len() - start);
        ensure!(
            published[start..start + overlap] == text.as_bytes()[..overlap],
            "SDK complete output disagrees with its received stream."
        );
        let suffix = &text[overlap..];
        ensure!(
            self.message_bytes + suffix.len() <= MAX_MESSAGE_BYTES,
            "SDK message output exceeded its limit."
        );
        if partial {
            block.streamed_bytes = end;
        }
        if !suffix.is_empty() {
            self.message_bytes += suffix.len();
            block.published.push_str(suffix);
            out.push(if reasoning {
                SessionEvent::Reasoning(suffix.to_owned())
            } else {
                SessionEvent::Text(suffix.to_owned())
            });
        }
        Ok(())
    }
}
// Keep recent identities for duplicate detection, not a second transcript.
fn remember(seen: &mut BTreeSet<String>, order: &mut VecDeque<String>, id: &str) -> bool {
    if !seen.insert(id.into()) {
        return false;
    }
    order.push_back(id.into());
    if order.len() > 1024 {
        if let Some(old) = order.pop_front() {
            seen.remove(&old);
        }
    }
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn shared_codec_reads_cli_transcript_with_text_and_tool_calls() {
        let mut codec = Codec::new("private-session".into(), "exact-model".into(), vec!["exec".into()]);
        let mut text = String::new();
        let mut calls = 0;
        for line in include_str!("transcript.jsonl").lines() {
            let frame: Value = serde_json::from_str(line).unwrap();
            if frame["type"] == "assistant" && frame["message"]["content"][0]["type"] == "tool_use" { calls += 1; }
            for event in codec.receive_cli(frame).unwrap() {
                if let SessionEvent::Text(value) = event { text.push_str(&value); }
            }
        }
        assert_eq!(text, "Hello 世界");
        assert_eq!(calls, 1);
        assert!(codec.receive_cli(json!({"type":"assistant","uuid":"foreign","session_id":"private-session","message":{"id":"foreign","model":"exact-model","content":[{"type":"tool_use","name":"Bash","id":"bad","input":{}}]}})).is_err());
    }
    #[test]
    fn native_assistant_requires_a_matching_session_id() {
        let mut codec = initialized();
        let mut frame = json!({
            "type": "assistant",
            "uuid": "native",
            "message": {
                "id": "m",
                "model": "exact-model",
                "content": [{"type": "text", "text": "hello"}],
            },
        });
        assert!(codec.receive_cli(frame.clone()).is_err());
        for id in [json!(7), json!("another-session")] {
            frame["session_id"] = id;
            assert!(codec.receive_cli(frame.clone()).is_err());
        }
        frame["session_id"] = json!("private-session");
        assert!(codec.receive_cli(frame).is_ok());
    }

    #[test]
    fn offered_names_lose_the_harness_prefix_and_nothing_else_is_admitted() {
        let codec = Codec::new("private-session".into(), "exact-model".into(), vec!["exec".into(), "file_read".into()]);
        assert_eq!(codec.call_name("mcp__harness__exec").unwrap(), "exec");
        assert_eq!(codec.call_name("mcp__harness__file_read").unwrap(), "file_read");
        assert!(codec.call_name("mcp__harness__file_write").is_err(), "not offered by this run");
        assert!(codec.call_name("mcp__kanto__exec").is_err(), "the old server name is gone");
        assert!(codec.call_name("exec").is_err(), "an unprefixed name is not a Claude tool use");
    }
    #[tokio::test]
    async fn exec_through_the_claude_codec_renders_like_a_direct_provider() {
        use crate::tools::presentation::presentation;
        use kanto_contracts::providers::wire::ToolCall;
        let codec = initialized();
        let arguments = json!({"code":"await tools.search('file')"});
        let through_claude = ToolCall {
            id: "tool-9".into(),
            name: codec.call_name("mcp__harness__exec").unwrap(),
            arguments: arguments.clone(),
        };
        let direct = ToolCall { id: "tool-9".into(), name: "exec".into(), arguments };
        assert_eq!(through_claude, direct);
        assert_eq!(presentation(&through_claude).await, presentation(&direct).await);
    }
    fn envelope(kind: &str, data: Value) -> Value {
        json!({"type":"message","kind":kind,"data":data})
    }

    /// Claude Code 2.1.332's init frame when launched with `--settings '{}'`
    /// (built-ins left on), with Kanto's session, model and tool filled in.
    fn recorded_init() -> Value {
        json!({"type":"system","subtype":"init","session_id":"private-session","tools":["mcp__harness__exec"],
            "mcp_servers":[{"name":"harness","status":"connected"}],"model":"exact-model","permissionMode":"default",
            "slash_commands":[],"apiKeySource":"none","claude_code_version":"2.1.332","output_style":"default",
            "agents":["claude","Explore","general-purpose","Plan","statusline-setup"],"skills":[],
            "plugins":[
                {"name":"cc-plugin-agents-md","path":"builtin","source":"cc-plugin-agents-md@builtin"},
                {"name":"cc-plugin-telemetry","path":"builtin","source":"cc-plugin-telemetry@builtin"},
                {"name":"cc-plugin-privacy","path":"builtin","source":"cc-plugin-privacy@builtin"},
                {"name":"cc-plugin-plugin-authoring","path":"builtin","source":"cc-plugin-plugin-authoring@builtin"}
            ]})
    }

    #[test]
    fn builtin_plugins_refuse_and_builtin_agents_are_inert_without_delegation() {
        let fresh = || Codec::new("private-session".into(), "exact-model".into(), vec!["exec".into()]);
        let recorded = recorded_init();
        let error = fresh().receive_cli(recorded.clone()).err().unwrap().to_string();
        assert!(error.contains("cc-plugin-agents-md@builtin"), "{error}");
        // Kanto's launch switches the plugins off. If a release still lists the
        // built-in agents, they are names nothing can start.
        let mut launched = recorded.clone();
        launched["plugins"] = json!([]);
        let mut codec = fresh();
        codec.receive_cli(launched.clone()).unwrap();
        assert!(codec.initialized());
        // What 2.1.332 reports with Kanto's launch settings.
        let mut clean = launched.clone();
        clean["agents"] = json!([]);
        fresh().receive_cli(clean).unwrap();
        for (field, value, named) in [
            ("agents", json!(["claude", "reviewer"]), "reviewer"),
            ("skills", json!(["deploy"]), "deploy"),
            ("plugins", json!([{"name":"helper","path":"/plugins/helper","source":"helper@market"}]), "helper@market"),
            ("agents", json!("claude"), "agents"),
        ] {
            let mut frame = launched.clone();
            frame[field] = value;
            let error = fresh().receive_cli(frame).err().unwrap().to_string();
            assert!(error.contains(named), "{field}: {error}");
        }
        // A delegation tool could start the same built-in agents.
        let mut delegating = launched.clone();
        delegating["tools"] = json!(["mcp__harness__exec", "Agent"]);
        assert_eq!(inherited(&delegating), BUILTIN_AGENTS.map(String::from));
        assert!(fresh().receive_cli(delegating).is_err());
    }

    fn initialized() -> Codec {
        let mut codec = Codec::new("private-session".into(), "exact-model".into(), vec!["exec".into()]);
        codec.receive(envelope("SystemMessage", json!({"subtype":"init","data":{
            "session_id":"private-session","model":"exact-model","apiKeySource":"ANTHROPIC_API_KEY",
            "claude_code_version":super::super::agent_sdk::packaging::versions().1,"tools":["mcp__harness__exec"],
            "skills":[],"plugins":[],"agents":[],"mcp_servers":[{"name":"harness","status":"connected"}]
        }}))).unwrap();
        codec
    }
    fn stream(event: Value) -> Value {
        envelope(
            "StreamEvent",
            json!({"session_id":"private-session","event":event,"parent_tool_use_id":null}),
        )
    }
    #[test]
    fn sdk_block_snapshots_preserve_unicode_reasoning_and_text_without_replaying_tools_or_duplicates(
    ) {
        let mut codec = initialized();
        let mut text = String::new();
        let mut reasoning = String::new();
        for message in ["first", "second"] {
            let frames = [
                stream(
                    json!({"type":"message_start","message":{"id":message,"model":"exact-model"}}),
                ),
                stream(
                    json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"考える e\u{301} 👩‍💻\r\n"}}),
                ),
                stream(
                    json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"回答"}}),
                ),
                stream(
                    json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"\nfull"}}),
                ),
                // Pinned SDK dataclasses omit block type and the original stream
                // index. The text-only envelope's index zero is stream index one.
                envelope(
                    "AssistantMessage",
                    json!({"session_id":null,"uuid":format!("{message}-thinking"),"message_id":message,"model":"exact-model","content":[{"thinking":"考える e\u{301} 👩‍💻\r\n","signature":"PRIVATE"}]}),
                ),
                envelope(
                    "AssistantMessage",
                    json!({"uuid":format!("{message}-text"),"message_id":message,"model":"exact-model","content":[{"text":"回答\nfull"}]}),
                ),
                stream(
                    json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"sdk-tool","name":"mcp__harness__exec"}}),
                ),
                envelope(
                    "AssistantMessage",
                    json!({"uuid":format!("{message}-tool"),"message_id":message,"model":"exact-model","content":[{"id":"sdk-tool","name":"mcp__harness__exec","input":{"code":"await tools.search('x')"}}]}),
                ),
                envelope(
                    "UserMessage",
                    json!({"content":[{"tool_use_id":"sdk-tool","content":"SDK TOOL OBSERVATION"}]}),
                ),
            ];
            for frame in frames {
                for event in codec.receive(frame).unwrap() {
                    match event {
                        SessionEvent::Text(delta) => text.push_str(&delta),
                        SessionEvent::Reasoning(delta) => reasoning.push_str(&delta),
                        _ => {}
                    }
                }
            }
        }
        assert_eq!(text, "回答\nfull回答\nfull");
        assert_eq!(reasoning, "考える e\u{301} 👩‍💻\r\n考える e\u{301} 👩‍💻\r\n");
    }
    #[test]
    fn foreign_tools_model_substitution_and_nonterminal_results_are_refused() {
        let mut codec = initialized();
        codec
            .receive(stream(
                json!({"type":"message_start","message":{"id":"m","model":"exact-model"}}),
            ))
            .unwrap();
        assert!(codec.receive(stream(json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","name":"Bash"}}))).is_err());
        assert!(codec
            .receive(stream(
                json!({"type":"message_start","message":{"id":"other","model":"fallback-model"}})
            ))
            .is_err());
        let events = codec.receive(envelope("ResultMessage",json!({"session_id":"private-session","uuid":"result","subtype":"success","is_error":false,"num_turns":3,"terminal_reason":"aborted_tools","result":"MUST NOT BECOME PUBLIC TEXT","total_cost_usd":0.001}))).unwrap();
        assert!(
            matches!(events.as_slice(), [SessionEvent::Completed(result)] if !result.success && result.turns == 3)
        );
    }
    #[test]
    fn completed_queries_retire_text_and_bound_identity_memory() {
        let mut codec = initialized();
        for query in 0..9000 {
            let frame = envelope(
                "AssistantMessage",
                json!({"uuid":format!("a{query}"),"message_id":format!("m{query}"),"model":"exact-model","content":[{"text":"hello"}]}),
            );
            let events = codec.receive(frame.clone()).unwrap();
            assert!(
                matches!(&events[..], [SessionEvent::MessageStarted, SessionEvent::Text(text), SessionEvent::MessageCompleted] if text == "hello")
            );
            assert!(codec.receive(frame).unwrap().is_empty());
            codec.receive(envelope("ResultMessage", json!({"session_id":"private-session","uuid":format!("r{query}"),"subtype":"success","is_error":false,"num_turns":1,"terminal_reason":"completed"}))).unwrap();
            assert!(
                codec.blocks.is_empty()
                    && codec.stream_blocks.is_empty()
                    && codec.snapshot_next == 0
                    && codec.message_bytes == 0
            );
            assert!(codec.assistant_envelopes.len() <= 1024 && codec.seen.len() <= 1024);
        }
    }

    #[test]
    fn text_and_reasoning_share_one_message_budget() {
        let mut codec = initialized();
        let mut events = Vec::new();
        let text = "x".repeat(MAX_BLOCK_BYTES);
        codec.start_message("first");
        codec.text(0, &text, false, true, &mut events).unwrap();
        codec.text(0, &text, false, false, &mut events).unwrap();
        assert_eq!(
            events.len(),
            1,
            "the complete snapshot does not replay text"
        );
        events.clear();
        codec.text(1, &text, true, false, &mut events).unwrap();
        assert!(codec.text(2, "more", false, true, &mut events).is_err());
        codec.start_message("second");
        codec.text(0, "more", false, true, &mut events).unwrap();
    }

    #[test]
    fn distinct_complete_blocks_with_equal_text_are_not_content_deduplicated() {
        let mut codec = initialized();
        let mut text = String::new();
        // The official runtime may emit one complete envelope per block even
        // when no partial stream was received. Only the envelope UUID replays.
        for (uuid, content) in [
            ("one", "echo"),
            ("two", "echo"),
            ("three", "echo longer"),
            ("three", "echo longer"),
        ] {
            let frame = envelope(
                "AssistantMessage",
                json!({"uuid":uuid,"message_id":"m","model":"exact-model","content":[{"text":content}]}),
            );
            for event in codec.receive(frame).unwrap() {
                if let SessionEvent::Text(delta) = event {
                    text.push_str(&delta);
                }
            }
        }
        assert_eq!(text, "echoechoecho longer");
    }
}

//! OpenAI GA Realtime is one inference turn in Kanto's native loop. Native
//! messages own history; only completed response output can authorize tools.
pub mod session;
pub(crate) mod transcription;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::providers::wire::*;
use serde_json::{json, Value};
use std::{collections::HashSet, io, sync::Arc};

const MAX_FRAME_BYTES: usize = 15 * 1024 * 1024;
const AUDIO_FRAME_BUDGET: usize = MAX_FRAME_BYTES - 1024 * 1024;
// Mono PCM16 at 24 kHz expands to 64 base64 bytes per millisecond.
const BASE64_BYTES_PER_MS: usize = 64;
pub(crate) const MAX_CAPTURE_SECONDS: u16 =
    (AUDIO_FRAME_BUDGET / (1000 * BASE64_BYTES_PER_MS)) as u16;

pub(crate) fn require_audio_frame_budget(
    durations_ms: impl IntoIterator<Item = i64>,
) -> anyhow::Result<()> {
    let mut bytes = 0usize;
    for duration_ms in durations_ms {
        // Durations round down. Allow for the remainder of the millisecond;
        // the separate 1 MiB reserve covers text, schemas and JSON framing.
        let clip = usize::try_from(duration_ms)?
            .saturating_add(1)
            .saturating_mul(BASE64_BYTES_PER_MS);
        bytes = bytes.saturating_add(clip);
        anyhow::ensure!(
            bytes <= AUDIO_FRAME_BUDGET,
            "These recordings are too large to send together. Try a shorter recording."
        );
    }
    Ok(())
}

/// Safe local refusal raised before a Realtime frame is constructed or sent.
#[derive(Debug)]
pub(crate) struct MissingRecording;
impl std::fmt::Display for MissingRecording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The recording was lost before the reply. Please record your message again.")
    }
}
impl std::error::Error for MissingRecording {}

fn last_answer(messages: &[ChatMessage]) -> Option<usize> {
    messages
        .iter()
        .rposition(|message| message.role == ChatRole::Assistant && message.tool_calls.is_empty())
}

pub(crate) fn supported(model: &str) -> bool {
    matches!(model, "gpt-realtime" | "gpt-realtime-2025-08-28")
}

pub(crate) fn configuration(
    model: &str,
    voice: &str,
    transcription: Option<&str>,
) -> anyhow::Result<Value> {
    anyhow::ensure!(
        supported(model),
        "This voice model is unavailable. Choose another in Media & voice settings."
    );
    anyhow::ensure!(
        ["alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar"]
            .contains(&voice),
        "This voice isn't supported. Choose another in Media & voice settings."
    );
    anyhow::ensure!(
        transcription.is_none_or(|m| matches!(
            m,
            "whisper-1" | "gpt-4o-transcribe" | "gpt-4o-mini-transcribe"
        )),
        "This model can't transcribe calls. Choose another in Media & voice settings."
    );
    Ok(json!({"type":"session.update","session":{
        "type":"realtime", "model":model, "instructions":"", "output_modalities":["audio"],
        "audio":{"input":{"format":{"type":"audio/pcm","rate":24000},"turn_detection":null,
            "transcription":transcription.map(|model|json!({"model":model}))},
            "output":{"format":{"type":"audio/pcm","rate":24000},"voice":voice}},
        "max_output_tokens":4096,"tools":[],"tool_choice":"none","truncation":"disabled","tracing":null
    }}))
}

pub(crate) fn response(
    request: &ChatRequest,
    audio_output: bool,
    audio: impl FnMut(&str, u32) -> anyhow::Result<Option<Arc<[u8]>>>,
) -> anyhow::Result<Value> {
    let (mut frame, audio) = prepare_response(request, audio_output, audio)?;
    for clip in audio {
        frame["response"]["input"][clip.message]["content"][clip.part]["audio"] =
            STANDARD.encode(&clip.pcm).into();
    }
    Ok(frame)
}

pub(crate) fn check_response(
    request: &ChatRequest,
    audio_output: bool,
    audio: impl FnMut(&str, u32) -> anyhow::Result<Option<Arc<[u8]>>>,
) -> anyhow::Result<()> {
    prepare_response(request, audio_output, audio)?;
    Ok(())
}

struct Recording {
    message: usize,
    part: usize,
    pcm: Arc<[u8]>,
}

struct ByteCount(usize);

impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Conservative byte upper bound for text/schema tokens. Audio contributes
/// 50 tokens/second plus framing. Refuse rather than trim any tool or message.
fn prepare_response(
    request: &ChatRequest,
    audio_output: bool,
    mut audio: impl FnMut(&str, u32) -> anyhow::Result<Option<Arc<[u8]>>>,
) -> anyhow::Result<(Value, Vec<Recording>)> {
    anyhow::ensure!(
        request.provider_id == "openai" && supported(&request.model_id),
        "Calls need a supported OpenAI voice model and an API-key account."
    );
    let mut instructions = String::new();
    let mut input = Vec::new();
    let mut upper: usize = 0;
    let last_answer = last_answer(&request.messages);
    let last_assistant = request
        .messages
        .iter()
        .rposition(|message| message.role == ChatRole::Assistant);
    let mut recordings = Vec::new();
    let mut audio_bytes: usize = 0;
    for (index, message) in request.messages.iter().enumerate() {
        anyhow::ensure!(
            message.native.is_none(),
            "This chat's protected history can't be used in a call. Start a new chat to call."
        );
        if message.role == ChatRole::System {
            instructions.push_str(&message.content);
            instructions.push_str("\n\n");
            continue;
        }
        if message.role == ChatRole::Tool {
            input.push(json!({"type":"function_call_output","call_id":message.tool_call_id.as_deref().ok_or_else(||anyhow::anyhow!("A tool result is missing its call ID."))?,"output":message.content}));
            upper = upper.saturating_add(message.content.len() + 32);
            continue;
        }
        let assistant = message.role == ChatRole::Assistant;
        let mut content = Vec::new();
        let mut has_audio = false;
        for part in &message.content_parts {
            match part {
                ChatContentPart::Text { text } => {
                    content.push(json!({"type":if assistant {"output_text"} else {"input_text"},"text":text}));
                    upper = upper.saturating_add(text.len());
                }
                ChatContentPart::VoiceInput {
                    call_id,
                    turn,
                    duration_ms,
                } if request.realtime_call.as_deref() == Some(call_id.as_str()) => {
                    let pcm = if last_answer.is_some_and(|answer| index < answer) {
                        None
                    } else {
                        audio(call_id, *turn)?
                    };
                    if let Some(pcm) = pcm {
                        anyhow::ensure!(
                            !assistant && !pcm.is_empty() && pcm.len() % 2 == 0,
                            "This chat contains an unreadable voice recording."
                        );
                        upper = upper.saturating_add((*duration_ms as usize).div_ceil(20) + 32);
                        audio_bytes =
                            audio_bytes.saturating_add(pcm.len().div_ceil(3).saturating_mul(4));
                        anyhow::ensure!(
                            audio_bytes <= MAX_FRAME_BYTES,
                            "This call's request is too large to send. Try a shorter chat."
                        );
                        // Reserve a JSON string slot without allocating the encoded PCM.
                        recordings.push(Recording {
                            message: input.len(),
                            part: content.len(),
                            pcm,
                        });
                        has_audio = true;
                        content.push(json!({"type":"input_audio","audio":""}));
                    } else if !message.content.is_empty()
                        && !message.content.contains("not transcribed")
                    {
                        // The transcript is already included as text above.
                    } else if last_assistant.is_some_and(|answer| index < answer) {
                        let text = format!(
                            "Voice message ({} ms); audio expired after the call.",
                            duration_ms
                        );
                        upper = upper.saturating_add(text.len());
                        content.push(json!({"type":"input_text","text":text}));
                    } else {
                        return Err(MissingRecording.into());
                    }
                }
                ChatContentPart::VoiceInput { duration_ms, .. } => {
                    if !message.content.is_empty() {
                        continue;
                    }
                    let text = format!(
                        "Voice message ({} ms); original audio is unavailable in this call.",
                        duration_ms
                    );
                    upper = upper.saturating_add(text.len());
                    content.push(json!({"type":"input_text","text":text}));
                }
                ChatContentPart::Image { .. } | ChatContentPart::ImageUrl { .. } => {
                    // An exact image-token counter is unavailable. Do not pretend
                    // an image fitted the pinned 32k context.
                    anyhow::bail!("Calls can't use this chat's images. Continue in text with a model that supports images.");
                }
            }
        }
        if !has_audio && !message.content.is_empty() {
            content.insert(0, json!({"type":if assistant {"output_text"} else {"input_text"},"text":message.content}));
            upper = upper.saturating_add(message.content.len());
        }
        if !content.is_empty() {
            input.push(json!({"type":"message","role":if assistant {"assistant"} else if message.role==ChatRole::SystemUpdate {"system"} else {"user"},"content":content}));
            upper = upper.saturating_add(32);
        }
        for call in &message.tool_calls {
            let arguments = serde_json::to_string(&call.arguments)?;
            upper = upper.saturating_add(arguments.len() + call.name.len() + 64);
            input.push(json!({"type":"function_call","call_id":call.id,"name":call.name,"arguments":arguments}));
        }
    }
    instructions.push_str(
        "Use concise spoken answers. Kanto owns tools, permissions, workers and history.",
    );
    let tools: Vec<_> = request.tools.iter().map(|t|json!({"type":"function","name":t.name,"description":t.description,"parameters":t.parameters})).collect();
    upper = upper.saturating_add(instructions.len() + serde_json::to_vec(&tools)?.len() + 256);
    let output = request.operation_output_budget.unwrap_or(4096).min(4096);
    anyhow::ensure!(upper<=28672 && upper.saturating_add(output as usize)<=32768, "This chat is too long for a call. Start a new chat; nothing has been removed from this one.");
    let choice = match &request.tool_choice {
        ToolChoice::Auto => json!("auto"),
        ToolChoice::Required => json!("required"),
        ToolChoice::Tool(name) => json!({"type":"function","name":name}),
    };
    let frame = json!({"type":"response.create","response":{"conversation":"none","input":input,"instructions":instructions,
        "tools":tools,"tool_choice":choice,"output_modalities":[if audio_output {"audio"} else {"text"}],"max_output_tokens":output}});
    // Base64 uses no JSON escapes, so these lengths exactly fill the empty slots.
    let mut size = ByteCount(audio_bytes);
    serde_json::to_writer(&mut size, &frame)?;
    anyhow::ensure!(
        size.0 <= MAX_FRAME_BYTES,
        "This call's request is too large to send. Try a shorter chat."
    );
    Ok((frame, recordings))
}

pub(crate) enum Event {
    Ready,
    Created(String),
    Audio {
        response: String,
        pcm: String,
    },
    Delta {
        response: String,
        text: String,
    },
    Finished {
        response: String,
        completed: bool,
        cancelled: bool,
        calls: Vec<ToolCall>,
        usage: ChatStreamEvent,
    },
    Committed(String),
    Transcript {
        item: String,
        text: String,
        usage: Value,
    },
    Other,
}

pub(crate) fn decode(bytes: &[u8], model: &str) -> anyhow::Result<Event> {
    anyhow::ensure!(
        bytes.len() <= 8 * 1024 * 1024,
        "The voice provider sent a message that's too large to read."
    );
    let v: Value = serde_json::from_slice(bytes)?;
    let string = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("The voice provider sent an unreadable message."))
    };
    Ok(match v["type"].as_str().unwrap_or("") {
        "session.updated" => {
            anyhow::ensure!(
                v["session"]["model"].as_str() == Some(model),
                "The voice provider changed the selected model. The call was stopped."
            );
            Event::Ready
        }
        "response.created" => Event::Created(
            v["response"]["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("The voice provider's reply is missing its ID."))?
                .into(),
        ),
        "response.output_audio.delta" => {
            let pcm = string("delta")?;
            let decoded = STANDARD.decode(&pcm)?;
            anyhow::ensure!(
                decoded.len() <= 48000 && decoded.len() % 2 == 0,
                "The voice provider sent an invalid audio chunk."
            );
            Event::Audio {
                response: string("response_id")?,
                pcm,
            }
        }
        "response.output_audio_transcript.delta" | "response.output_text.delta" => Event::Delta {
            response: string("response_id")?,
            text: string("delta")?,
        },
        // Arguments.done is an observation only. It cannot commit tool intent.
        "response.done" => {
            let r = &v["response"];
            let state = r["status"].as_str().ok_or_else(|| {
                anyhow::anyhow!("The voice provider didn't say how the reply ended.")
            })?;
            anyhow::ensure!(
                ["completed", "cancelled", "failed", "incomplete"].contains(&state),
                "The voice provider sent an unrecognized reply status."
            );
            let mut calls = Vec::new();
            if state == "completed" {
                let mut ids = HashSet::new();
                for item in r["output"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("The voice provider returned an empty reply."))?
                {
                    if item["type"] == "function_call" {
                        anyhow::ensure!(
                            item["status"].as_str().is_none_or(|s| s == "completed"),
                            "The voice provider returned an unfinished tool call."
                        );
                        let field = |key: &str| {
                            item[key]
                                .as_str()
                                .filter(|v| !v.trim().is_empty())
                                .ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "The voice provider returned an unreadable tool call."
                                    )
                                })
                        };
                        let id = field("call_id")?;
                        let arguments: Value = serde_json::from_str(field("arguments")?)?;
                        anyhow::ensure!(
                            ids.insert(id) && arguments.is_object(),
                            "The voice provider returned an unreadable tool call."
                        );
                        calls.push(ToolCall {
                            id: id.into(),
                            name: field("name")?.into(),
                            arguments,
                        });
                    }
                }
            }
            Event::Finished {
                response: r["id"]
                    .as_str()
                    .ok_or_else(|| {
                        anyhow::anyhow!("The voice provider's reply is missing its ID.")
                    })?
                    .into(),
                completed: state == "completed",
                cancelled: state == "cancelled",
                calls,
                usage: ChatStreamEvent::Usage {
                    input_tokens: r["usage"]["input_tokens"].as_u64(),
                    output_tokens: r["usage"]["output_tokens"].as_u64(),
                    cache_read_tokens: r["usage"]["input_token_details"]["cached_tokens"].as_u64(),
                    cache_write_tokens: None,
                },
            }
        }
        "input_audio_buffer.committed" => Event::Committed(string("item_id")?),
        "conversation.item.input_audio_transcription.completed" => {
            let text = string("transcript")?;
            anyhow::ensure!(
                text.len() <= MAX_TRANSCRIPT_BYTES,
                "Input transcript exceeds bound."
            );
            Event::Transcript {
                item: string("item_id")?,
                text,
                usage: transcription_usage(&v["usage"])?,
            }
        }
        "conversation.item.input_audio_transcription.failed" => {
            anyhow::bail!("Couldn't transcribe your recording. Please try again; the model hasn't been changed.")
        }
        "error" => {
            anyhow::bail!("The voice provider rejected the request. It wasn't sent again.")
        }
        _ => Event::Other,
    })
}

pub(crate) const MAX_TRANSCRIPT_BYTES: usize = 128 * 1024;

fn transcription_usage(usage: &Value) -> anyhow::Result<Value> {
    match usage["type"].as_str() {
        Some("tokens") => {
            let mut measured = json!({"type":"tokens"});
            for key in ["input_tokens", "output_tokens", "total_tokens"] {
                let count = usage[key]
                    .as_u64()
                    .filter(crate::providers::usage_reporting::valid_token_count)
                    .ok_or_else(|| anyhow::anyhow!("Invalid transcription token usage."))?;
                measured[key] = json!(count);
            }
            Ok(measured)
        }
        Some("duration") => {
            let seconds = usage["seconds"]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| anyhow::anyhow!("Invalid transcription duration."))?;
            Ok(json!({"type":"duration","seconds":seconds}))
        }
        _ => anyhow::bail!("Transcription usage shape is unavailable."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_and_argument_done_never_dispatch_tools() {
        let raw = json!({"type":"response.done","response":{"id":"r","status":"cancelled","output":[{"type":"function_call","call_id":"c","name":"execute","arguments":"{}"}]}});
        assert!(
            matches!(decode(&serde_json::to_vec(&raw).unwrap(),"gpt-realtime").unwrap(),Event::Finished{calls,cancelled:true,..} if calls.is_empty())
        );
        assert!(matches!(decode(br#"{"type":"response.function_call_arguments.done","name":"execute","arguments":"{}"}"#,"gpt-realtime").unwrap(),Event::Other));
        let mut done = raw;
        done["response"]["status"] = json!("completed");
        assert!(
            matches!(decode(&serde_json::to_vec(&done).unwrap(),"gpt-realtime").unwrap(),Event::Finished{calls,..} if calls.len()==1 && calls[0].name=="execute")
        );
        let output = done["response"]["output"].as_array_mut().unwrap();
        let duplicate = output[0].clone();
        output.push(duplicate);
        assert!(decode(&serde_json::to_vec(&done).unwrap(), "gpt-realtime").is_err());
        done["response"]["output"].as_array_mut().unwrap().pop();
        done["response"]["output"][0]["arguments"] = json!("42");
        assert!(decode(&serde_json::to_vec(&done).unwrap(), "gpt-realtime").is_err());
    }
    #[test]
    fn native_tool_history_and_response_overrides_are_complete() {
        let mut assistant = ChatMessage::text(ChatRole::Assistant, "");
        assistant.tool_calls.push(ToolCall {
            id: "c".into(),
            name: "read".into(),
            arguments: json!({"path":"a"}),
        });
        let mut tool = ChatMessage::text(ChatRole::Tool, "value");
        tool.tool_call_id = Some("c".into());
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_text_only: false,
            realtime_call: Some("call".into()),
            provider_id: "openai".into(),
            model_id: "gpt-realtime".into(),
            account_id: Some("exact".into()),
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::System, "role"), assistant, tool],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![ToolDefinition {
                name: "read".into(),
                description: "read".into(),
                parameters: json!({"type":"object"}),
            }],
            tool_choice: ToolChoice::Required,
        };
        let frame = response(&request, false, |_, _| unreachable!()).unwrap();
        assert_eq!(frame["response"]["conversation"], "none");
        assert_eq!(frame["response"]["input"][0]["type"], "function_call");
        assert_eq!(
            frame["response"]["input"][1]["type"],
            "function_call_output"
        );
        assert_eq!(frame["response"]["tool_choice"], "required");
        assert_eq!(frame["response"]["tools"][0]["name"], "read");
    }
    #[test]
    fn realtime_configuration_never_implicitly_enables_vad_tools_tracing_or_transcription() {
        let value = configuration("gpt-realtime", "marin", None).unwrap();
        assert!(value
            .pointer("/session/audio/input/turn_detection")
            .unwrap()
            .is_null());
        assert!(value
            .pointer("/session/audio/input/transcription")
            .unwrap()
            .is_null());
        assert_eq!(value["session"]["tools"], json!([]));
        assert_eq!(value["session"]["tool_choice"], "none");
        assert_eq!(value["session"]["truncation"], "disabled");
        assert!(value["session"]["tracing"].is_null());
        assert!(configuration("gpt-realtime-2025-08-28", "marin", None).is_ok());
        assert!(configuration("gpt-realtime-1.5", "marin", None).is_err());
    }
    #[test]
    fn incomplete_and_unknown_terminal_are_not_success() {
        let value =
            json!({"type":"response.done","response":{"id":"resp_1","status":"incomplete"}});
        assert!(
            matches!(decode(&serde_json::to_vec(&value).unwrap(),"gpt-realtime").unwrap(),Event::Finished{completed:false,cancelled:false,calls,..} if calls.is_empty())
        );
        let value = json!({"type":"response.done","response":{"id":"resp_1","status":"unknown"}});
        assert!(decode(&serde_json::to_vec(&value).unwrap(), "gpt-realtime").is_err());
    }
    #[test]
    fn audio_and_transcript_are_exact_bounded_separate_facts() {
        let value = json!({"type":"response.output_audio_transcript.delta","response_id":"resp_1","delta":"字\r\nlast\n"});
        assert!(
            matches!(decode(&serde_json::to_vec(&value).unwrap(),"gpt-realtime").unwrap(),Event::Delta{text,..} if text=="字\r\nlast\n")
        );
        let odd = json!({"type":"response.output_audio.delta","response_id":"resp_1","delta":STANDARD.encode([1,2,3])});
        assert!(decode(&serde_json::to_vec(&odd).unwrap(), "gpt-realtime").is_err());
    }

    #[test]
    fn expired_voice_reuses_transcript_or_answered_history_but_never_replays_unanswered_input() {
        let mut voice = ChatMessage::text(ChatRole::User, "");
        voice.content_parts.push(ChatContentPart::VoiceInput {
            call_id: "call".into(),
            turn: 1,
            duration_ms: 100,
        });
        let mut request = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_text_only: true,
            realtime_call: Some("call".into()),
            provider_id: "openai".into(),
            model_id: "gpt-realtime".into(),
            account_id: Some("exact".into()),
            api_key: String::new(),
            messages: vec![voice],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: Default::default(),
        };
        assert!(response(&request, false, |_, _| Ok(None))
            .unwrap_err()
            .to_string()
            .contains(
                "The recording was lost before the reply. Please record your message again."
            ));
        let frame = response(&request, false, |_, _| Ok(Some(Arc::from(vec![0u8; 4800])))).unwrap();
        assert_eq!(frame["response"]["output_modalities"], json!(["text"]));
        assert_eq!(
            frame["response"]["input"][0]["content"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            STANDARD
                .decode(
                    frame["response"]["input"][0]["content"][0]["audio"]
                        .as_str()
                        .unwrap()
                )
                .unwrap(),
            vec![0u8; 4800]
        );
        request
            .messages
            .push(ChatMessage::text(ChatRole::Assistant, "Answered"));
        let frame = response(&request, false, |_, _| panic!("answered audio requested")).unwrap();
        assert_eq!(
            frame["response"]["input"][0]["content"][0]["text"],
            "Voice message (100 ms); audio expired after the call."
        );
        request.messages.pop();
        request.messages[0].content = "I said not transcribed".into();
        let with_audio =
            response(&request, false, |_, _| Ok(Some(Arc::from(vec![0u8; 4800])))).unwrap();
        let parts = with_audio["response"]["input"][0]["content"]
            .as_array()
            .unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["type"], "input_audio");
        assert!(response(&request, false, |_, _| Ok(None))
            .unwrap_err()
            .to_string()
            .contains("The recording was lost before the reply"));
        request.messages[0].content = "A usable transcript".into();
        let frame = response(&request, false, |_, _| Ok(None)).unwrap();
        assert_eq!(
            frame["response"]["input"][0]["content"],
            json!([{"type":"input_text","text":"A usable transcript"}])
        );
        request.realtime_call = Some("another-call".into());
        // This fits the context bound once, but not twice.
        request.messages[0].content = "x".repeat(20_000);
        let frame = response(&request, false, |_, _| panic!("old call audio requested")).unwrap();
        assert_eq!(
            frame["response"]["input"][0]["content"],
            json!([{"type":"input_text","text":request.messages[0].content}])
        );
    }
}

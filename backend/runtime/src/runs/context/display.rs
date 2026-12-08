//! Allowlisted continuation display, never serialized private replay or image URLs.
use super::*;
use serde_json::json;
use std::io::Cursor;

/// Bounded continuation preview. Summary reasoning is stored separately so
/// clipping this preview cannot discard any received reasoning.
pub(super) fn capture(messages: &[ChatMessage]) -> anyhow::Result<String> {
    let mut view = Vec::new();
    for message in messages {
        if let Some(preview) = message.native.as_ref().and_then(|n| n.checkpoint.as_ref()) {
            view.extend(preview.iter().map(|part| json!(part)));
        } else {
            view.push(json!({
                "role":message.role,"injected":message.injected,"text":message.content,
                "content_parts":message.content_parts.iter().map(|part|match part {
                    ChatContentPart::VoiceInput{duration_ms,..} => json!({"type":"voice","duration_ms":duration_ms,"display":"Transient voice input; PCM omitted"}),
                    ChatContentPart::Text{text} => json!({"type":"text","text":text}),
                    _ => json!({"type":"image","display":"Image payload/URL omitted"}),
                }).collect::<Vec<_>>(),
                "tool_calls":message.tool_calls,"tool_call_id":message.tool_call_id,"tool_name":message.tool_name,
            }));
        }
    }
    let mut display = json!({
        "capture":"Logical continuation context prepared after compaction, in message order. Not a claim that the provider accepted a subsequent request.",
        "omissions":"Tools/settings are separate request configuration. Provider-side instructions, private reasoning, encrypted checkpoints and image payloads/URLs are not exposed.",
    });
    display["messages"] = view.into();
    // A fixed writer caps serialization too. UTF-8 clipping is disclosed, never
    // mistaken for truncation of the actual inference checkpoint.
    let mut buffer = vec![0; 512 * 1024 - 512];
    let mut writer = Cursor::new(buffer.as_mut_slice());
    let result = serde_json::to_writer_pretty(&mut writer, &display);
    let len = writer.position() as usize;
    let truncated = match result {
        Ok(()) => false,
        Err(error) if error.io_error_kind() == Some(std::io::ErrorKind::WriteZero) => true,
        Err(error) => return Err(error.into()),
    };
    let end = std::str::from_utf8(&buffer[..len]).map_or_else(|e| e.valid_up_to(), str::len);
    let text = std::str::from_utf8(&buffer[..end])?;
    Ok(if truncated {
        format!(
            "DISPLAY TRUNCATED at 512 KiB; the actual continuation input was not truncated. The JSON preview below is incomplete.\n\n{text}\n\n[Remaining display omitted]"
        )
    } else {
        text.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn continuation_display_preserves_text_order_without_private_payloads() {
        let mut input = ChatMessage::text(ChatRole::User, "actual\ntext\0");
        input.content_parts.push(ChatContentPart::ImageUrl {
            url: "https://secret:credential@host/image".into(),
        });
        let mut window = ChatMessage::text(ChatRole::Assistant, "");
        window.native = Some(crate::providers::NativeReplay {
            checkpoint: Some(vec![
                crate::providers::CompactionPart::Text {
                    role: "user".into(),
                    text: "retained task".into(),
                },
                crate::providers::CompactionPart::Omitted {
                    description: "Opaque provider checkpoint".into(),
                },
            ]),
            scope: "private-scope".into(),
            model_id: "model".into(),
            endpoint: "private-endpoint".into(),
            protocol: crate::providers::ModelProtocol::OpenAiResponses,
            items: vec![json!({"arbitrary_vendor_state":"private-ciphertext"})],
        });
        let text = capture(&[input, window]).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["messages"][0]["text"], "actual\ntext\0");
        assert_eq!(value["messages"][1]["text"], "retained task");
        assert_eq!(value["messages"][2]["kind"], "omitted");
        for secret in [
            "private-scope",
            "private-endpoint",
            "private-ciphertext",
            "credential@host",
        ] {
            assert!(!text.contains(secret));
        }
    }
    #[test]
    fn continuation_display_cap_is_utf8_safe_and_explicit() {
        let text = capture(&[ChatMessage::text(ChatRole::User, "界".repeat(300_000))]).unwrap();
        assert!(text.starts_with("DISPLAY TRUNCATED"));
        assert!(text.len() <= 512 * 1024);
        assert!(text.ends_with("[Remaining display omitted]"));
    }
}

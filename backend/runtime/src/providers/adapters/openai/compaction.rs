//! Standalone Responses compaction. Preserve the returned window, never just its checkpoint.
use crate::providers::{
    ChatMessage, ChatRequest, ChatRole, CompactionPart, Model, ModelProtocol, NativeReplay,
    PreparedRequest,
};
use serde_json::Value;

// The window predicates are protocol lowering, owned by the runtime.
pub(crate) use super::super::protocols::{is_window, validate};

pub(crate) static API_KEY: crate::providers::api_key::NativeCompaction =
    crate::providers::api_key::NativeCompaction {
        prepare: |adapter, model, request| {
            use crate::providers::ProviderAdapter;
            if !supported(model) {
                return Ok(None);
            }
            prepare(adapter.prepare_request(model, request, false)?, model).map(Some)
        },
        parse,
    };

pub(crate) fn supported(model: &Model) -> bool {
    model.protocol == ModelProtocol::OpenAiResponses
        && !crate::providers::operations::realtime::supported(&model.id)
        && url::Url::parse(&model.endpoint)
            .is_ok_and(|url| url.path().trim_end_matches('/').ends_with("/responses"))
}

pub(crate) fn prepare(
    mut request: PreparedRequest,
    model: &Model,
) -> anyhow::Result<PreparedRequest> {
    anyhow::ensure!(
        supported(model),
        "Native compaction requires an OpenAI Responses model. Select Harness in Settings."
    );
    let mut endpoint = url::Url::parse(&request.endpoint)?;
    anyhow::ensure!(
        endpoint
            .path()
            .trim_end_matches('/')
            .ends_with("/responses"),
        "Native compaction endpoint unavailable."
    );
    endpoint.set_path(&format!(
        "{}/compact",
        endpoint.path().trim_end_matches('/')
    ));
    request.endpoint = endpoint.into();
    // Generation-only controls (including stream/tools/reasoning/store) do not
    // belong to the standalone compact endpoint. Input retains tool interactions.
    request
        .body
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Invalid compaction request."))?
        .retain(|key, _| {
            matches!(
                key.as_str(),
                "model"
                    | "input"
                    | "instructions"
                    | "service_tier"
                    | "prompt_cache_key"
                    | "prompt_cache_retention"
            )
        });
    Ok(request)
}

pub(crate) fn parse(
    model: &Model,
    request: &ChatRequest,
    raw: &Value,
) -> anyhow::Result<crate::providers::CompactionResponse> {
    anyhow::ensure!(
        model.protocol == ModelProtocol::OpenAiResponses && raw["object"] == "response.compaction",
        "Invalid native compaction response; original history was retained."
    );
    let items = raw["output"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing native compaction window."))?;
    validate(items)?;
    let mut continuation: Vec<_> = request
        .messages
        .iter()
        .filter(|m| m.role == ChatRole::System)
        .cloned()
        .collect();
    let mut window = ChatMessage::text(ChatRole::Assistant, "");
    window.injected = true;
    window.native = Some(NativeReplay {
        checkpoint: Some(preview(items)),
        scope: request
            .cache_key
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Native compaction has no frozen scope."))?,
        model_id: request.model_id.clone(),
        endpoint: model.endpoint.clone(),
        protocol: model.protocol,
        items: items.clone(),
    });
    continuation.push(window);
    let usage = &raw["usage"];
    Ok(crate::providers::CompactionResponse {
        continuation,
        input_tokens: usage["input_tokens"].as_u64(),
        output_tokens: usage["output_tokens"].as_u64(),
        cache_read_tokens: crate::providers::protocols::cache_read_tokens(usage),
        cache_write_tokens: crate::providers::protocols::cache_write_tokens(usage),
    })
}

fn preview(items: &[Value]) -> Vec<CompactionPart> {
    let mut parts = Vec::new();
    for item in items {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    parts.push(
                        if matches!(part["type"].as_str(), Some("input_text" | "output_text")) {
                            CompactionPart::Text {
                                role: item["role"].as_str().unwrap_or_default().into(),
                                text: part["text"].as_str().unwrap_or_default().into(),
                            }
                        } else {
                            CompactionPart::Omitted {
                                description: "Media payload/URL omitted".into(),
                            }
                        },
                    );
                }
            }
            Some("compaction") => parts.push(CompactionPart::Omitted {
                description: "Opaque encrypted provider checkpoint; contents cannot be inspected"
                    .into(),
            }),
            _ => parts.push(CompactionPart::Omitted {
                description: "Provider-private reasoning omitted".into(),
            }),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn complete_native_window_is_validated_without_pruning_or_executing_tools() {
        let window = vec![
            json!({"type":"message","role":"user","content":[{"type":"input_text","text":"Exact task"}]}),
            json!({"type":"compaction","encrypted_content":"opaque"}),
        ];
        assert!(validate(&window).is_ok());
        assert!(validate(&window[..1]).is_err());
        let mut invalid = window.clone();
        invalid[0]["role"] = "system".into();
        assert!(validate(&invalid).is_err());
        invalid = window.clone();
        invalid.push(json!({"type":"function_call","name":"write"}));
        assert!(validate(&invalid).is_err());
        invalid = window;
        invalid[1]["encrypted_content"] = "".into();
        assert!(validate(&invalid).is_err());
    }
}

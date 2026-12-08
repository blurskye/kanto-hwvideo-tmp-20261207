//! Mistral adapter.

use super::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter =
    ApiKeyProtocolAdapter::new(&CONFIG).with_model_operations(model_operations);

fn model_operations(model: &super::Model) -> Vec<super::ProviderOperation> {
    if model
        .metadata
        .pointer("/capabilities/completion_chat")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        vec![super::ProviderOperation::Conversation]
    } else {
        Vec::new()
    }
}

/// Mistral's call IDs are wire-local; portable history keeps its original IDs.
pub(crate) fn lower_tool_history(
    request: &super::ChatRequest,
    body: &mut serde_json::Value,
) -> anyhow::Result<()> {
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet, VecDeque};

    let mut names = BTreeMap::new();
    let mut result_names = VecDeque::new();
    for message in &request.messages {
        for call in &message.tool_calls {
            names.insert(call.id.as_str(), call.name.as_str());
        }
        if message.role == super::ChatRole::Tool {
            let id = message
                .tool_call_id
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Tool result is missing its call ID."))?;
            let name = message
                .tool_name
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Tool result is missing its tool name."))?;
            anyhow::ensure!(
                names.get(id).copied() == Some(name),
                "Tool result does not match its call."
            );
            result_names.push_back(name);
        }
    }
    let valid = |id: &str| id.len() == 9 && id.bytes().all(|byte| byte.is_ascii_alphanumeric());
    let mut used: BTreeSet<String> = request
        .messages
        .iter()
        .flat_map(|message| {
            message
                .tool_calls
                .iter()
                .map(|call| call.id.as_str())
                .chain(message.tool_call_id.as_deref())
        })
        .filter(|id| valid(id))
        .map(str::to_owned)
        .collect();
    let mut mapped = BTreeMap::<String, String>::new();
    let mut next = 0_u64;
    let mut normalize = |id: &str| -> anyhow::Result<String> {
        if valid(id) {
            return Ok(id.to_owned());
        }
        if let Some(id) = mapped.get(id) {
            return Ok(id.clone());
        }
        loop {
            let candidate = format!("{next:09x}");
            next += 1;
            anyhow::ensure!(candidate.len() == 9, "Too many tool call IDs.");
            if used.insert(candidate.clone()) {
                mapped.insert(id.to_owned(), candidate.clone());
                return Ok(candidate);
            }
        }
    };
    for message in body["messages"].as_array_mut().into_iter().flatten() {
        if message["role"] == "tool" {
            message["name"] = json!(result_names
                .pop_front()
                .ok_or_else(|| anyhow::anyhow!("Tool result does not match its call."))?);
            let id = message["tool_call_id"].as_str().unwrap();
            message["tool_call_id"] = json!(normalize(id)?);
        }
        for call in message
            .get_mut("tool_calls")
            .and_then(serde_json::Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let id = call["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Tool call is missing its ID."))?;
            call["id"] = json!(normalize(id)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_advertised_chat_models_support_conversation() {
        let models = crate::providers::discovery::parse_openai_catalog(
            &serde_json::json!({"data":[
                {"id":"mistral-large-latest","capabilities":{"completion_chat":true}},
                {"id":"mistral-embed","capabilities":{"completion_chat":false}},
                {"id":"voxtral-mini-transcribe","capabilities":{"completion_chat":false}},
                {"id":"unknown"}
            ]}),
            "https://api.mistral.ai/v1/chat/completions",
            super::super::ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        assert_eq!(
            model_operations(&models[0]),
            [super::super::ProviderOperation::Conversation]
        );
        assert!(models[1..]
            .iter()
            .all(|model| model_operations(model).is_empty()));
    }
}
pub use kanto_contracts::providers::inventory::MISTRAL as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

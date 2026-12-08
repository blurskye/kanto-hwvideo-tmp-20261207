//! LM Studio's native /api/v1/models records, not its OpenAI-compatible list.

use serde_json::{json, Value};

pub(super) fn model_metadata(entry: &Value) -> Option<Value> {
    let id = entry.get("key")?.as_str()?;
    let mut metadata = entry.clone();
    metadata["id"] = json!(id);
    let context = entry
        .get("loaded_instances")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|instance| {
            instance
                .pointer("/config/context_length")
                .and_then(Value::as_u64)
        })
        .filter(|value| *value > 0)
        .min()
        .or_else(|| {
            entry
                .get("max_context_length")
                .and_then(Value::as_u64)
                .filter(|value| *value > 0)
        });
    if let Some(context) = context {
        metadata["context_window"] = json!(context);
    }
    if metadata.get("tool_call").is_none() {
        if let Some(tools) = entry
            .pointer("/capabilities/trained_for_tool_use")
            .and_then(Value::as_bool)
        {
            metadata["tool_call"] = json!(tools);
        }
    }
    if metadata.get("modalities").is_none() {
        if let Some(vision) = entry
            .pointer("/capabilities/vision")
            .and_then(Value::as_bool)
            .or_else(|| entry.get("has_vision_adapter").and_then(Value::as_bool))
        {
            metadata["modalities"] = json!({"input": if vision { vec!["text", "image"] } else { vec!["text"] }, "output":["text"]});
        }
    }
    Some(metadata)
}

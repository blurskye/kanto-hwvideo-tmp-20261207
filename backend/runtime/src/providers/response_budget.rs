//! Server-owned response budgets and provider protocol requirements.
use crate::providers::{Model, ModelProtocol};
use serde_json::Value;

/// Fields implemented by the shared direct HTTP protocols, not SDK sessions.
pub(crate) fn protocol_output_field(
    provider: &str,
    protocol: ModelProtocol,
) -> Option<&'static str> {
    match protocol {
        ModelProtocol::OpenAiResponses => Some("max_output_tokens"),
        ModelProtocol::AnthropicMessages | ModelProtocol::AlibabaChatCompletions => {
            Some("max_tokens")
        }
        ModelProtocol::OpenAiCompatible if provider == "openai" => Some("max_completion_tokens"),
        ModelProtocol::OpenAiCompatible => Some("max_tokens"),
        _ => None,
    }
}

pub(crate) fn output_field(provider: &str, method: &str, model: &Model) -> Option<&'static str> {
    crate::providers::adapters::find_adapter(provider, method)?.output_limit_field(model)
}

/// Estimate semantic prompt content, never encoded images or replay secrets.
/// Pi budgets 4,800 characters per image; no image dimensions are available here.
fn prompt_chars(value: &Value) -> u64 {
    match value {
        Value::String(text) => text.len() as u64,
        Value::Array(items) => items.iter().map(prompt_chars).sum(),
        Value::Object(fields) => {
            match value["type"].as_str() {
                Some("image" | "image_url" | "input_image") => return 4_800,
                Some("redacted_thinking" | "compaction") => return 0,
                _ => {}
            }
            if fields.contains_key("inlineData") || fields.contains_key("fileData") {
                return 4_800;
            }
            fields
                .iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_str(),
                        "encrypted_content" | "signature" | "thoughtSignature"
                    )
                })
                .map(|(key, value)| key.len() as u64 + prompt_chars(value))
                .sum()
        }
        _ => 0,
    }
}

/// Fit only the wire cap. Retained history and discovered limits stay unchanged.
/// Like Pi's request fitting, this is a planning estimate plus a safety margin,
/// not billed usage.
pub(crate) fn fit_output_limit(
    provider: &str,
    method: &str,
    model: &Model,
    operation_output_budget: Option<u64>,
    body: &mut Value,
) -> anyhow::Result<()> {
    let Some(field) = output_field(provider, method, model) else {
        anyhow::ensure!(
            operation_output_budget.is_none(),
            "This route cannot enforce the operation output budget."
        );
        return Ok(());
    };
    let value = if field == "maxOutputTokens" {
        &body["generationConfig"][field]
    } else {
        &body[field]
    };
    let Some(mut limit) = operation_output_budget.or_else(|| value.as_u64()) else {
        return Ok(());
    };
    if let Some(context) = model
        .capabilities
        .context_window
        .value()
        .copied()
        .filter(|n| *n > 0)
    {
        // Pi estimates 3.5 characters per token; UTF-8 bytes are more conservative.
        let input = prompt_chars(body).saturating_mul(2).div_ceil(7);
        // Keep the safety reserve from consuming a small model's whole window.
        let reserve = 4_096.min(context / 4);
        let margin = reserve.max(input.saturating_mul(15).div_ceil(100));
        let mut room = context.saturating_sub(input).saturating_sub(margin);
        if room < 32_768 {
            room = 32_768.min(context.saturating_sub(input).saturating_sub(reserve));
        }
        limit = limit.min(room.max(1));
    }
    if let Some(maximum) = model.capabilities.max_output_tokens.value() {
        limit = limit.min(*maximum);
    }
    if model.protocol == ModelProtocol::AnthropicMessages && body["thinking"]["type"] == "enabled" {
        if let Some(budget) = body
            .pointer("/thinking/budget_tokens")
            .and_then(Value::as_u64)
        {
            let budget = budget.min(limit.saturating_sub(1));
            anyhow::ensure!(budget >= 1024, "Output limit is too small for thinking.");
            body["thinking"]["budget_tokens"] = budget.into();
        }
    }
    if field == "maxOutputTokens" {
        body["generationConfig"][field] = limit.into();
    } else {
        body[field] = limit.into();
    }
    Ok(())
}

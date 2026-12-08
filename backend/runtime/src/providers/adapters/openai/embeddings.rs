//! OpenAI text-embedding-3 wire contract (official create/embeddings and guide,
//! reviewed 2026-10-20). Exact model IDs only; never a conversation fallback.
use crate::providers::{
    adapter::{EmbeddingOutput, MediaCall, MediaFuture},
    api_key::ApiKeyProtocolAdapter,
    operations::media::{authorized_request, json_response, Failure},
};
use serde::Deserialize;
use serde_json::json;

pub(crate) fn capabilities(models: &mut [kanto_contracts::providers::metadata::Model]) {
    use kanto_contracts::providers::catalog::CapabilityStatus;
    for model in models.iter_mut().filter(|m| max_dimensions(&m.id).is_some()) {
        model.capabilities.context_window = CapabilityStatus::available(8192);
        model.capabilities.max_input_tokens = CapabilityStatus::available(8192);
    }
}

pub(crate) fn max_dimensions(model: &str) -> Option<usize> {
    match model {
        "text-embedding-3-small" => Some(1536),
        "text-embedding-3-large" => Some(3072),
        _ => None,
    }
}

/// Maximum UTF-8 bytes per input; 32 inputs also fit the request token limit.
pub(crate) const MAX_INPUT_BYTES: usize = 8192;

/// Inputs accepted by the embedding route before usage is reserved.
pub struct EmbeddingInput<'a> {
    model: &'a str,
    texts: &'a [String],
    dimensions: usize,
}

/// These models use byte-level BPE. UTF-8 byte length is a conservative upper
/// bound, not the context owner's rough bytes/4 estimate or an exact tokenizer.
/// This deliberately refuses some valid long inputs instead of silently cutting
/// memory text. 32 * 8192 also stays below the 300,000-token request maximum.
pub(crate) fn preflight<'a>(
    model: &'a str,
    texts: &'a [String],
    dimensions: usize,
) -> Result<EmbeddingInput<'a>, Failure> {
    let max = max_dimensions(model).ok_or(Failure::Unsupported)?;
    if dimensions == 0
        || dimensions > max
        || texts.is_empty()
        || texts.len() > 32
        || texts
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > MAX_INPUT_BYTES || s.contains('\0'))
    {
        return Err(Failure::Invalid);
    }
    Ok(EmbeddingInput {
        model,
        texts,
        dimensions,
    })
}

pub(crate) fn embed<'a>(
    adapter: &'a ApiKeyProtocolAdapter,
    call: MediaCall<'a>,
    input: EmbeddingInput<'a>,
) -> MediaFuture<'a, EmbeddingOutput> {
    // Fixed official origin. A catalog chat endpoint cannot reroute memory.
    Box::pin(send(
        adapter,
        call,
        input,
        "https://api.openai.com/v1/embeddings",
    ))
}

async fn send(
    adapter: &ApiKeyProtocolAdapter,
    call: MediaCall<'_>,
    input: EmbeddingInput<'_>,
    endpoint: &str,
) -> Result<EmbeddingOutput, Failure> {
    let EmbeddingInput {
        model,
        texts,
        dimensions,
    } = input;
    if call.model.id.as_str() != model
        || !call
            .model
            .supports(kanto_contracts::providers::operations::ProviderOperation::Embeddings)
    {
        return Err(Failure::Unsupported);
    }
    let request = authorized_request(adapter, call, endpoint).await?.json(&json!({
        "model": model,
        "input": texts,
        "dimensions": dimensions,
        "encoding_format": "float",
    }));
    let raw = json_response(request, 8 * 1024 * 1024).await?;
    decode(raw, model, texts.len(), dimensions)
}

fn decode(raw: serde_json::Value, model: &str, count: usize, dimensions: usize) -> Result<EmbeddingOutput, Failure> {
    #[derive(Deserialize)]
    struct Item { object: String, index: usize, embedding: Vec<f32> }
    #[derive(Deserialize)]
    struct Usage { prompt_tokens: u64, total_tokens: u64 }
    #[derive(Deserialize)]
    struct Response { object: String, model: String, data: Vec<Item>, usage: Usage }
    let response: Response = serde_json::from_value(raw).map_err(|_| Failure::Unknown)?;
    if response.object != "list" || response.model != model || response.data.len() != count
        || response.usage.total_tokens < response.usage.prompt_tokens
        || response.usage.prompt_tokens==0 || response.usage.total_tokens > 300_000
    {
        return Err(Failure::Unknown);
    }
    let mut ordered: Vec<Option<Vec<f32>>> = vec![None; count];
    for item in response.data {
        if item.object != "embedding" || item.index >= count || ordered[item.index].is_some()
            || item.embedding.len() != dimensions || item.embedding.iter().any(|v| !v.is_finite())
        {
            return Err(Failure::Unknown);
        }
        ordered[item.index] = Some(item.embedding);
    }
    Ok(EmbeddingOutput {
        vectors: ordered.into_iter().collect::<Option<Vec<_>>>().ok_or(Failure::Unknown)?,
        prompt_tokens: response.usage.prompt_tokens,
        total_tokens: response.usage.total_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reorders_exact_indexes_and_refuses_wrong_space_or_partial_response() {
        let valid = json!({"object":"list","model":"text-embedding-3-small","data":[
            {"object":"embedding","index":1,"embedding":[0.0,1.0]},
            {"object":"embedding","index":0,"embedding":[1.0,0.0]}],
            "usage":{"prompt_tokens":7,"total_tokens":7}});
        let output = decode(valid.clone(), "text-embedding-3-small", 2, 2).unwrap();
        assert_eq!(output.vectors, vec![vec![1.0,0.0],vec![0.0,1.0]]);
        assert_eq!(output.prompt_tokens, 7);
        assert!(decode(valid.clone(), "text-embedding-3-large", 2, 2).is_err());
        assert!(decode(valid.clone(), "text-embedding-3-small", 1, 2).is_err());
        assert!(decode(valid.clone(), "text-embedding-3-small", 2, 3).is_err());
        let mut duplicate = valid.clone(); duplicate["data"][1]["index"] = json!(1);
        assert!(decode(duplicate, "text-embedding-3-small", 2, 2).is_err());
        let mut overflow = valid; overflow["data"][0]["embedding"][0] = json!(1e100);
        assert!(decode(overflow, "text-embedding-3-small", 2, 2).is_err());
    }
    #[test]
    fn preflight_preserves_unicode_and_has_honest_conservative_bounds() {
        assert!(preflight("text-embedding-3-small", &["日本語\r\n🙂".into()], 1).is_ok());
        assert!(preflight("text-embedding-3-small", &["x".repeat(8193)], 1).is_err());
        assert!(preflight("text-embedding-3-small", &["x".into()], 1537).is_err());
        assert!(preflight("text-embedding-3-small", &["x".into()], 0).is_err());
        assert!(preflight("text-embedding-ada-002", &["x".into()], 1).is_err());
    }
}

#[cfg(test)]
mod wire_tests;

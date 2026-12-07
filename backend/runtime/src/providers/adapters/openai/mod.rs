//! OpenAI adapter.
pub(super) use crate::providers::adapters::*;

pub mod codex_signin;
pub(crate) mod compaction;
pub(crate) mod embeddings;
mod images;
mod speech;
mod transcription;

use super::api_key::{ApiKeyProtocolAdapter, MediaHooks};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG)
    .with_cache_policy(cache_policy)
    .with_session_websocket()
    .with_compaction(&compaction::API_KEY)
    .with_model_operations(model_operations)
    .with_capability_override(capabilities)
    .with_media(&MEDIA);

static MEDIA: MediaHooks = MediaHooks {
    embed: Some(embeddings::embed),
    generate_image: Some(images::generate),
    edit_image: Some(images::edit),
    transcribe: Some(transcription::transcribe),
    speak: Some(speech::speak),
};

pub(super) fn cache_policy(request: &super::ChatRequest, body: &mut serde_json::Value) {
    if let Some(key) = &request.cache_key {
        body["prompt_cache_key"] = key.clone().into();
    }
    // Responses summaries are public output, not the protected reasoning trace.
    if body.pointer("/reasoning/effort").and_then(serde_json::Value::as_str)
        .is_some_and(|effort| effort != "none")
    {
        body["reasoning"]["summary"] = "auto".into();
    }
}

/// Declares what each discovered OpenAI model can run. Id families name the
/// media models Kanto runs. A model whose models.dev output has no text (image
/// or audio generators) is never a chat model.
pub(super) fn model_operations(model: &super::Model) -> Vec<super::ProviderOperation> {
    use super::ProviderOperation;
    let id = model.id.as_str();
    if crate::providers::operations::realtime::supported(id) {
        return vec![ProviderOperation::Conversation, ProviderOperation::Realtime];
    }
    if embeddings::max_dimensions(id).is_some() {
        return vec![ProviderOperation::Embeddings];
    }
    if id.starts_with("gpt-image-") {
        return vec![ProviderOperation::ImageGeneration];
    }
    if id.contains("tts") {
        return vec![ProviderOperation::Speech];
    }
    if id.starts_with("whisper") || id.contains("transcribe") {
        return vec![ProviderOperation::Transcription];
    }
    // Kanto does not run these through providers yet, so they declare nothing.
    if ["embedding", "realtime", "moderation", "dall-e"]
        .iter()
        .any(|family| id.contains(family))
    {
        return vec![];
    }
    let text_output = model
        .metadata
        .pointer("/models_dev/modalities/output")
        .and_then(serde_json::Value::as_array)
        .is_none_or(|outputs| {
            outputs
                .iter()
                .any(|modality| modality.as_str() == Some("text"))
        });
    if text_output {
        vec![ProviderOperation::Conversation]
    } else {
        vec![]
    }
}

fn capabilities(models: &mut [kanto_contracts::providers::metadata::Model]) {
    use kanto_contracts::providers::catalog::CapabilityStatus;
    embeddings::capabilities(models);
    for model in models
        .iter_mut()
        .filter(|m| crate::providers::operations::realtime::supported(&m.id))
    {
        model.capabilities.context_window = CapabilityStatus::available(32768);
        model.capabilities.max_input_tokens = CapabilityStatus::available(28672);
        model.capabilities.max_output_tokens = CapabilityStatus::available(4096);
        model.capabilities.input_modalities =
            CapabilityStatus::available(vec!["text".into(), "audio".into()]);
        model.capabilities.output_modalities =
            CapabilityStatus::available(vec!["text".into(), "audio".into()]);
        model.supports_forced_tool_choice = true;
    }
}
pub use kanto_contracts::providers::inventory::OPENAI as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 2] = [&ADAPTER, &codex_signin::ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::discovery::parse_openai_catalog;
    use kanto_contracts::providers::catalog::ModelProtocol;

    #[test]
    fn discovered_ids_declare_exactly_the_operations_kanto_runs() {
        let raw = serde_json::json!({"data": [
            {"id": "gpt-image-2"},
            {"id": "gpt-image-2.5-flare"},
            {"id": "gpt-4o-mini-tts"},
            {"id": "gpt-4o-transcribe"},
            {"id": "whisper-1"},
            {"id": "text-embedding-3-small"},
            {"id": "text-embedding-3-large"},
            {"id": "text-embedding-future"},
            {"id": "gpt-realtime"},
            {"id": "gpt-4.1"},
            {"id": "dall-e-3"},
        ]});
        let models = parse_openai_catalog(
            &raw,
            "https://api.openai.com/v1/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        let declared: Vec<(&str, Vec<super::super::ProviderOperation>)> = models
            .iter()
            .map(|model| (model.id.as_str(), model_operations(model)))
            .collect();
        use super::super::ProviderOperation::*;
        assert_eq!(
            declared,
            vec![
                ("gpt-image-2", vec![ImageGeneration]),
                ("gpt-image-2.5-flare", vec![ImageGeneration]),
                ("gpt-4o-mini-tts", vec![Speech]),
                ("gpt-4o-transcribe", vec![Transcription]),
                ("whisper-1", vec![Transcription]),
                ("text-embedding-3-small", vec![Embeddings]),
                ("text-embedding-3-large", vec![Embeddings]),
                ("text-embedding-future", vec![]),
                (
                    "gpt-realtime",
                    vec![
                        super::super::ProviderOperation::Conversation,
                        super::super::ProviderOperation::Realtime
                    ]
                ),
                ("gpt-4.1", vec![Conversation]),
                ("dall-e-3", vec![]),
            ]
        );
    }

    #[test]
    fn models_dev_output_without_text_is_never_a_chat_model() {
        let raw = serde_json::json!({"data": [{"id": "chatgpt-image-latest"}, {"id": "audio-generator"}]});
        let mut models = parse_openai_catalog(
            &raw,
            "https://api.openai.com/v1/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        models[0].metadata["models_dev"] =
            serde_json::json!({"modalities": {"input": ["text"], "output": ["image"]}});
        models[1].metadata["models_dev"] =
            serde_json::json!({"modalities": {"input": ["text"], "output": ["audio"]}});
        assert!(models
            .iter()
            .all(|model| model_operations(model).is_empty()));
    }
}

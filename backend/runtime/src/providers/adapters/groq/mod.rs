//! Groq adapter.

use super::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG)
    .with_model_operations(model_operations);

fn model_operations(model: &super::Model) -> Vec<super::ProviderOperation> {
    // Groq's list does not expose an operation flag for its speech models.
    let id = model.id.as_str();
    if id.starts_with("whisper-") || id.contains("tts") || id.contains("orpheus") {
        Vec::new()
    } else {
        vec![super::ProviderOperation::Conversation]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_models_are_not_conversation_models() {
        let models = crate::providers::discovery::parse_openai_catalog(
            &serde_json::json!({"data":[{"id":"llama-3.3-70b-versatile"},
                {"id":"whisper-large-v3"},{"id":"whisper-large-v3-turbo"},
                {"id":"playai-tts"},{"id":"canopylabs/orpheus-v1-english"}]}),
            "https://api.groq.com/openai/v1/chat/completions", super::super::ModelProtocol::OpenAiCompatible,
        ).unwrap();
        assert_eq!(model_operations(&models[0]), [super::super::ProviderOperation::Conversation]);
        assert!(models[1..].iter().all(|model| model_operations(model).is_empty()));
    }
}
pub use kanto_contracts::providers::inventory::GROQ as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

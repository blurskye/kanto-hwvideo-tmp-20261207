use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static META_AI: Provider = provider! {
    id: "meta_ai",
    label: "Meta AI",
    logo_svg: include_str!("../assets/meta_ai.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://llama.developer.meta.com/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.llama.com/compat/v1/models",
        inference_endpoint: "https://api.llama.com/compat/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static OPENROUTER: Provider = provider! {
    id: "openrouter",
    label: "OpenRouter",
    logo_svg: include_str!("../assets/openrouter.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://openrouter.ai/keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://openrouter.ai/api/v1/models/user",
        inference_endpoint: "https://openrouter.ai/api/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

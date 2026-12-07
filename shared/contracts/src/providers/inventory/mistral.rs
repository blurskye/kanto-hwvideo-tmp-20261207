use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static MISTRAL: Provider = provider! {
    id: "mistral",
    label: "Mistral",
    logo_svg: include_str!("../assets/mistral.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://console.mistral.ai/api-keys/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.mistral.ai/v1/models",
        inference_endpoint: "https://api.mistral.ai/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

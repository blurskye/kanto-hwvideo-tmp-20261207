use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static FIREWORKS: Provider = provider! {
    id: "fireworks",
    label: "Fireworks AI",
    logo_svg: include_str!("../assets/fireworks.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://fireworks.ai/account/api-keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.fireworks.ai/inference/v1/models",
        inference_endpoint: "https://api.fireworks.ai/inference/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

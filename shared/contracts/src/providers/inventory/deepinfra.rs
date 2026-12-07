use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static DEEPINFRA: Provider = provider! {
    id: "deepinfra",
    label: "DeepInfra",
    logo_svg: include_str!("../assets/deepinfra.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://deepinfra.com/dash/api_keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.deepinfra.com/v1/openai/models",
        inference_endpoint: "https://api.deepinfra.com/v1/openai/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

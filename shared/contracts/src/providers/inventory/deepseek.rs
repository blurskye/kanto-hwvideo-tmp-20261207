use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static DEEPSEEK: Provider = provider! {
    id: "deepseek",
    label: "DeepSeek",
    logo_svg: include_str!("../assets/deepseek.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://platform.deepseek.com/api_keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.deepseek.com/v1/models",
        inference_endpoint: "https://api.deepseek.com/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static TOGETHER: Provider = provider! {
    id: "together",
    label: "Together AI",
    logo_svg: include_str!("../assets/together.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://api.together.ai/settings/api-keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.together.xyz/v1/models",
        inference_endpoint: "https://api.together.xyz/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static CEREBRAS: Provider = provider! {
    id: "cerebras",
    label: "Cerebras",
    logo_svg: include_str!("../assets/cerebras.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://cloud.cerebras.ai/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.cerebras.ai/v1/models",
        inference_endpoint: "https://api.cerebras.ai/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

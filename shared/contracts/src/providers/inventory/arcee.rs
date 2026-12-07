use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static ARCEE: Provider = provider! {
    id: "arcee",
    label: "Arcee AI",
    logo_svg: include_str!("../assets/arcee.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://arcee.ai/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.arcee.ai/api/v1/models",
        inference_endpoint: "https://api.arcee.ai/api/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

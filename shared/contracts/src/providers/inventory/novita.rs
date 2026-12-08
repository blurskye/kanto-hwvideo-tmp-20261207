use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static NOVITA: Provider = provider! {
    id: "novita",
    label: "Novita AI",
    logo_svg: include_str!("../assets/novita.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://novita.ai/settings/key-management"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.novita.ai/openai/v1/models",
        inference_endpoint: "https://api.novita.ai/openai/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

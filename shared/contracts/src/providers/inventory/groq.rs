use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static GROQ: Provider = provider! {
    id: "groq",
    label: "Groq",
    logo_svg: include_str!("../assets/groq.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://console.groq.com/keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.groq.com/openai/v1/models",
        inference_endpoint: "https://api.groq.com/openai/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

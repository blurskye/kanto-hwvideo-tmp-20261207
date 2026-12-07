use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static OLLAMA_CLOUD: Provider = provider! {
    id: "ollama_cloud",
    label: "Ollama Cloud",
    logo_svg: include_str!("../assets/ollama_cloud.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://ollama.com/settings/keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://ollama.com/v1/models",
        inference_endpoint: "https://ollama.com/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

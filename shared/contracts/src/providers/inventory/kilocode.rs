use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static KILOCODE: Provider = provider! {
    id: "kilocode",
    label: "Kilo Code",
    logo_svg: include_str!("../assets/kilocode.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://kilo.ai/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.kilo.ai/api/gateway/models",
        inference_endpoint: "https://api.kilo.ai/api/gateway/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

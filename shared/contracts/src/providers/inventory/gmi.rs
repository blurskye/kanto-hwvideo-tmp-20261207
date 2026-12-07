use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static GMI: Provider = provider! {
    id: "gmi",
    label: "GMI Cloud",
    logo_svg: include_str!("../assets/gmi.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://console.gmicloud.ai/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.gmi-serving.com/v1/models",
        inference_endpoint: "https://api.gmi-serving.com/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

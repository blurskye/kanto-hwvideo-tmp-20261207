use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static UPSTAGE: Provider = provider! {
    id: "upstage",
    label: "Upstage",
    logo_svg: include_str!("../assets/upstage.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://console.upstage.ai/api-keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.upstage.ai/v1/models",
        inference_endpoint: "https://api.upstage.ai/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

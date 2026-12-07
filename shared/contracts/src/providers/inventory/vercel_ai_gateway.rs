use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static VERCEL_AI_GATEWAY: Provider = provider! {
    id: "vercel_ai_gateway",
    label: "Vercel AI Gateway",
    logo_svg: include_str!("../assets/vercel_ai_gateway.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://vercel.com/docs/ai-gateway"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://ai-gateway.vercel.sh/v1/models",
        inference_endpoint: "https://ai-gateway.vercel.sh/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

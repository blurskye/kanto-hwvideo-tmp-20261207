use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static CLOUDFLARE_WORKERS_AI: Provider = provider! {
    id: "cloudflare_workers_ai",
    label: "Cloudflare Workers AI",
    logo_svg: include_str!("../assets/cloudflare_workers_ai.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Cloudflare JSON: {api_key, account_id}",
        key_url: None,
    },
    requires_credential: true,
    catalog: ModelCatalog::Adapter,
};

pub static CLOUDFLARE_AI_GATEWAY: Provider = provider! {
    id: "cloudflare_ai_gateway",
    label: "Cloudflare AI Gateway",
    logo_svg: include_str!("../assets/cloudflare_ai_gateway.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Gateway JSON: {api_key, models_url, inference_url[, protocol]}",
        key_url: None,
    },
    requires_credential: true,
    catalog: ModelCatalog::Adapter,
};

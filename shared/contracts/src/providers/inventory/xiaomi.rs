use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, Provider, Region,
};

pub static XIAOMI: Provider = Provider {
    id: "xiaomi",
    label: "Xiaomi MiMo",
    logo_svg: include_str!("../assets/xiaomi.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses your API key",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-...",
                key_url: Some("https://platform.xiaomimimo.com/"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://api.xiaomimimo.com/v1/models",
                inference_endpoint: "https://api.xiaomimimo.com/v1/chat/completions",
                protocol: ModelProtocol::OpenAiCompatible,
            },
            regions: &[],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "token_plan",
            label: "Token Plan",
            hint: "Choose a region. Terms for other apps were not confirmed.",
            support: MethodSupport::Unofficial { warning: "Xiaomi's token plan terms were not confirmed for other apps. Check them before use." },
            auth: AuthType::ApiKey {
                placeholder: "API key",
                key_url: Some("https://platform.xiaomimimo.com/"),
            },
            catalog: ModelCatalog::Adapter,
            regions: &[
                Region {
                    id: "ams",
                    label: "Amsterdam",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://token-plan-ams.xiaomimimo.com/v1/models",
                        inference_endpoint: "https://token-plan-ams.xiaomimimo.com/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://platform.xiaomimimo.com/"),
                    models_dev: Some("xiaomi-token-plan-ams"),
                    usage_url: None,
                },
                Region {
                    id: "cn",
                    label: "China",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://token-plan-cn.xiaomimimo.com/v1/models",
                        inference_endpoint: "https://token-plan-cn.xiaomimimo.com/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://platform.xiaomimimo.com/"),
                    models_dev: Some("xiaomi-token-plan-cn"),
                    usage_url: None,
                },
                Region {
                    id: "sgp",
                    label: "Singapore",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://token-plan-sgp.xiaomimimo.com/v1/models",
                        inference_endpoint: "https://token-plan-sgp.xiaomimimo.com/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://platform.xiaomimimo.com/"),
                    models_dev: Some("xiaomi-token-plan-sgp"),
                    usage_url: None,
                },
            ],
            adapter: "token_plan",
        },
    ],
};

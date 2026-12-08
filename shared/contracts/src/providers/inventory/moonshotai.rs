use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider, Region,
};

pub static MOONSHOTAI: Provider = Provider {
    id: "moonshotai",
    label: "Moonshot AI",
    logo_svg: include_str!("../assets/moonshotai.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Choose a region.",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "API key",
                key_url: Some("https://platform.moonshot.ai/console/api-keys"),
            },
            catalog: ModelCatalog::Adapter,
            regions: &[
                Region {
                    id: "global",
                    label: "Global",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://api.moonshot.ai/v1/models",
                        inference_endpoint: "https://api.moonshot.ai/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://platform.moonshot.ai/console/api-keys"),
                    models_dev: None,
                    usage_url: Some("https://api.moonshot.ai/v1/users/me/balance"),
                },
                Region {
                    id: "cn",
                    label: "China",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://api.moonshot.cn/v1/models",
                        inference_endpoint: "https://api.moonshot.cn/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://platform.moonshot.cn/console/api-keys"),
                    models_dev: Some("moonshotai-cn"),
                    usage_url: Some("https://api.moonshot.cn/v1/users/me/balance"),
                },
            ],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "kimi_coding",
            label: "Kimi Coding sign-in",
            hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
            support: MethodSupport::Unofficial { warning: "Kimi asks product integrations to use its pay-as-you-go platform. The account may be blocked." },
            auth: AuthType::OAuth {
                provider: "kimi-coding",
                flows: OAuthFlowSupport::DeviceCode,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "kimi_coding",
        },
    ],
};

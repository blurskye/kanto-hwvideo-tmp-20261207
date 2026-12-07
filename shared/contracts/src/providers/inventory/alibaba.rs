use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider, Region,
};

pub static ALIBABA: Provider = Provider {
    id: "alibaba",
    label: "Alibaba Cloud",
    logo_svg: include_str!("../assets/alibaba.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses your API key",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-...",
                key_url: Some("https://dashscope.console.aliyun.com/"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/models",
                inference_endpoint:
                    "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/chat/completions",
                protocol: ModelProtocol::AlibabaChatCompletions,
            },
            regions: &[],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "coding_plan",
            label: "Coding Plan",
            hint: "For interactive coding tools only.",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-...",
                key_url: Some("https://dashscope.console.aliyun.com/"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://coding-intl.dashscope.aliyuncs.com/v1/models",
                inference_endpoint: "https://coding-intl.dashscope.aliyuncs.com/v1/chat/completions",
                protocol: ModelProtocol::AlibabaChatCompletions,
            },
            regions: &[],
            adapter: "coding_plan",
        },
        ConnectionMethod {
            id: "qwen_signin",
            label: "Qwen sign-in",
            hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
            support: MethodSupport::Unofficial { warning: "Qwen has not approved this sign-in for other apps. Its free sign-in tier ended in April 2026." },
            auth: AuthType::OAuth {
                provider: "qwen-oauth",
                flows: OAuthFlowSupport::DeviceCode,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "qwen_signin",
        },
        ConnectionMethod {
            id: "token_plan",
            label: "Token Plan",
            hint: "Choose a region. Terms for other apps were not checked.",
            support: MethodSupport::Unofficial { warning: "Alibaba's token plan terms were not checked for other apps. Check them before use." },
            auth: AuthType::ApiKey {
                placeholder: "API key",
                key_url: Some("https://bailian.console.aliyun.com/"),
            },
            catalog: ModelCatalog::Adapter,
            regions: &[
                Region {
                    id: "intl",
                    label: "International",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1/models",
                        inference_endpoint: "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://bailian.console.aliyun.com/"),
                    models_dev: Some("alibaba-token-plan"),
                    usage_url: None,
                },
                Region {
                    id: "cn",
                    label: "China",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint:
                            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1/models",
                        inference_endpoint:
                            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://bailian.console.aliyun.com/"),
                    models_dev: Some("alibaba-token-plan-cn"),
                    usage_url: None,
                },
            ],
            adapter: "token_plan",
        },
    ],
};

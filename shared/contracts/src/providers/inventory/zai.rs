use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, Provider, Region,
};

pub static ZAI: Provider = Provider {
    id: "zai",
    label: "Z.AI",
    logo_svg: include_str!("../assets/zai.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses your API key",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-...",
                key_url: Some("https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://api.z.ai/api/paas/v4/models",
                inference_endpoint: "https://api.z.ai/api/paas/v4/chat/completions",
                protocol: ModelProtocol::OpenAiCompatible,
            },
            regions: &[],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "coding_plan",
            label: "Coding Plan",
            hint: "Works only in Z.ai's supported tools.",
            support: MethodSupport::Unofficial { warning: "Z.ai's coding plan works only in its supported tools. Kanto is not one of them." },
            auth: AuthType::ApiKey {
                placeholder: "API key",
                key_url: Some("https://z.ai/manage-apikey/apikey-list"),
            },
            catalog: ModelCatalog::Adapter,
            regions: &[
                Region {
                    id: "global",
                    label: "Global",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://api.z.ai/api/coding/paas/v4/models",
                        inference_endpoint: "https://api.z.ai/api/coding/paas/v4/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://z.ai/manage-apikey/apikey-list"),
                    models_dev: Some("zai-coding-plan"),
                    usage_url: Some("https://api.z.ai/api/monitor/usage/quota/limit"),
                },
                Region {
                    id: "cn",
                    label: "China",
                    catalog: ModelCatalog::OpenAi {
                        models_endpoint: "https://open.bigmodel.cn/api/coding/paas/v4/models",
                        inference_endpoint: "https://open.bigmodel.cn/api/coding/paas/v4/chat/completions",
                        protocol: ModelProtocol::OpenAiCompatible,
                    },
                    key_url: Some("https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys"),
                    models_dev: None,
                    usage_url: Some("https://open.bigmodel.cn/api/monitor/usage/quota/limit"),
                },
            ],
            adapter: "coding_plan",
        },
    ],
};

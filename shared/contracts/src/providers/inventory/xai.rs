use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider,
};

pub static XAI: Provider = Provider {
    id: "xai",
    label: "xAI",
    logo_svg: include_str!("../assets/xai.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses your API key",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-...",
                key_url: Some("https://console.x.ai/"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://api.x.ai/v1/models",
                inference_endpoint: "https://api.x.ai/v1/responses",
                protocol: ModelProtocol::OpenAiResponses,
            },
            regions: &[],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "subscription",
            label: "Grok subscription",
            hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
            support: MethodSupport::Unofficial {
                warning:
                    "xAI approves plan use only in the tools it names. Kanto is not one of them.",
            },
            auth: AuthType::OAuth {
                provider: "xai",
                flows: OAuthFlowSupport::DeviceCode,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "subscription",
        },
    ],
};

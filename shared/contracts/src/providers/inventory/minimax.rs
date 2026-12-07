use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, Provider, Region,
};

pub static MINIMAX: Provider = Provider {
    id: "minimax",
    label: "MiniMax",
    logo_svg: include_str!("../assets/minimax.svg"),
    requires_credential: true,
    methods: &[ConnectionMethod {
        id: "api_key",
        label: "API key",
        hint: "Choose a region.",
        support: MethodSupport::Official,
        auth: AuthType::ApiKey {
            placeholder: "API key",
            key_url: Some("https://platform.minimax.io/"),
        },
        catalog: ModelCatalog::Adapter,
        regions: &[
            Region {
                id: "global",
                label: "Global",
                catalog: ModelCatalog::OpenAi {
                    models_endpoint: "https://api.minimax.io/anthropic/v1/models",
                    inference_endpoint: "https://api.minimax.io/anthropic/v1/messages",
                    protocol: ModelProtocol::AnthropicMessages,
                },
                key_url: Some("https://platform.minimax.io/"),
                models_dev: None,
                usage_url: None,
            },
            Region {
                id: "cn",
                label: "China",
                catalog: ModelCatalog::OpenAi {
                    models_endpoint: "https://api.minimaxi.com/anthropic/v1/models",
                    inference_endpoint: "https://api.minimaxi.com/anthropic/v1/messages",
                    protocol: ModelProtocol::AnthropicMessages,
                },
                key_url: Some("https://platform.minimaxi.com/"),
                models_dev: Some("minimax-cn"),
                usage_url: Some("https://www.minimaxi.com/v1/token_plan/remains"),
            },
        ],
        adapter: "api_key",
    }],
};

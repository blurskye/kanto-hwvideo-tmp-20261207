use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider,
};

pub static CLAUDE: Provider = Provider {
    id: "claude",
    label: "Claude",
    logo_svg: include_str!("../assets/anthropic_subscription.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "claude_code",
            label: "Claude Code (default)",
            hint: "Uses your Claude sign-in",
            support: MethodSupport::Official,
            auth: AuthType::OAuth {
                provider: "anthropic",
                flows: OAuthFlowSupport::Browser,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "claude_code",
        },
        ConnectionMethod {
            id: "agent_sdk",
            label: "Claude Agent SDK",
            hint: "Uses your Claude sign-in",
            support: MethodSupport::Official,
            auth: AuthType::OAuth {
                provider: "anthropic",
                flows: OAuthFlowSupport::Browser,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "agent_sdk",
        },
        ConnectionMethod {
            id: "direct",
            label: "Direct",
            hint: "Faster, but may break Anthropic's terms",
            support: MethodSupport::Unofficial {
                warning: "This uses your Claude sign-in directly. Anthropic has not approved it for other apps, and the account may be blocked.",
            },
            auth: AuthType::OAuth {
                provider: "anthropic",
                flows: OAuthFlowSupport::Browser,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "direct",
        },
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses the Anthropic Messages API",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-ant-...",
                key_url: Some("https://console.anthropic.com/settings/keys"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://api.anthropic.com/v1/models",
                inference_endpoint: "https://api.anthropic.com/v1/messages",
                protocol: ModelProtocol::AnthropicMessages,
            },
            regions: &[],
            adapter: "api_key",
        },
    ],
};

use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider,
};

pub static OPENAI: Provider = Provider {
    id: "openai",
    label: "OpenAI",
    logo_svg: include_str!("../assets/openai.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses your API key",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "sk-...",
                key_url: Some("https://platform.openai.com/api-keys"),
            },
            catalog: ModelCatalog::OpenAi {
                models_endpoint: "https://api.openai.com/v1/models",
                inference_endpoint: "https://api.openai.com/v1/responses",
                protocol: ModelProtocol::OpenAiResponses,
            },
            regions: &[],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "codex_signin",
            label: "Codex sign-in",
            hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
            support: MethodSupport::Unofficial { warning: "Codex's own sign-in is not approved for other apps. The account may be blocked." },
            auth: AuthType::OAuth {
                provider: "openai-codex",
                flows: OAuthFlowSupport::BrowserAndDeviceCode,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "codex_signin",
        },
    ],
};

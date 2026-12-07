use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider,
};

pub static GITHUB_COPILOT: Provider = Provider {
    id: "github_copilot",
    label: "GitHub Copilot",
    logo_svg: include_str!("../assets/github_copilot.svg"),
    requires_credential: true,
    methods: &[ConnectionMethod {
        id: "signin",
        label: "GitHub sign-in",
        hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
        support: MethodSupport::Unofficial {
            warning:
                "GitHub has not confirmed this sign-in for other apps. The account may be blocked.",
        },
        auth: AuthType::OAuth {
            provider: "github-copilot",
            flows: OAuthFlowSupport::DeviceCode,
        },
        catalog: ModelCatalog::Adapter,
        regions: &[],
        adapter: "default",
    }],
};

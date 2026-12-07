use crate::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, ModelCatalog, OAuthFlowSupport, Provider,
};

pub static GOOGLE: Provider = Provider {
    id: "google",
    label: "Google Gemini",
    logo_svg: include_str!("../assets/google.svg"),
    requires_credential: true,
    methods: &[
        ConnectionMethod {
            id: "api_key",
            label: "API key",
            hint: "Uses your API key",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "AIza...",
                key_url: Some("https://aistudio.google.com/app/apikey"),
            },
            catalog: ModelCatalog::Google {
                models_endpoint: "https://generativelanguage.googleapis.com/v1beta/models",
            },
            regions: &[],
            adapter: "api_key",
        },
        ConnectionMethod {
            id: "vertex",
            label: "Vertex AI",
            hint: "Uses your Google Cloud project",
            support: MethodSupport::Official,
            auth: AuthType::ApiKey {
                placeholder: "Vertex JSON: {access_token, project_id, location}",
                key_url: Some("https://cloud.google.com/docs/authentication/provide-credentials-adc"),
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "vertex",
        },
        ConnectionMethod {
            id: "gemini_signin",
            label: "Gemini CLI sign-in",
            hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
            support: MethodSupport::Unofficial { warning: "Google's terms forbid this sign-in in other apps. Accounts have been suspended." },
            auth: AuthType::OAuth {
                provider: "google",
                flows: OAuthFlowSupport::Browser,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "gemini_signin",
        },
        ConnectionMethod {
            id: "antigravity_signin",
            label: "Antigravity sign-in",
            hint: "Uses your plan through an unofficial sign-in; the account may be blocked.",
            support: MethodSupport::Unofficial { warning: "Google's terms forbid this sign-in in other apps. Accounts have been suspended." },
            auth: AuthType::OAuth {
                provider: "google",
                flows: OAuthFlowSupport::Browser,
            },
            catalog: ModelCatalog::Adapter,
            regions: &[],
            adapter: "antigravity_signin",
        },
    ],
};

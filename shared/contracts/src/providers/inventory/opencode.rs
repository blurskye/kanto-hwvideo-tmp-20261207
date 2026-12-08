use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

const ZEN_MODELS_ENDPOINT: &str = "https://opencode.ai/zen/v1/models";
const ZEN_INFERENCE_ENDPOINT: &str = "https://opencode.ai/zen/v1/chat/completions";

pub static OPENCODE_FREE: Provider = provider! {
    id: "opencode-free",
    label: "OpenCode Free",
    logo_svg: include_str!("../assets/opencode.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://opencode.ai/auth"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAiIdSuffix {
        models_endpoint: ZEN_MODELS_ENDPOINT,
        inference_endpoint: ZEN_INFERENCE_ENDPOINT,
        protocol: ModelProtocol::OpenAiCompatible,
        suffix: "-free",
    },
};

pub static OPENCODE_ZEN: Provider = provider! {
    id: "opencode-zen",
    label: "OpenCode Zen",
    logo_svg: include_str!("../assets/opencode.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://opencode.ai/auth"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: ZEN_MODELS_ENDPOINT,
        inference_endpoint: ZEN_INFERENCE_ENDPOINT,
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

pub static OPENCODE_GO: Provider = provider! {
    id: "opencode-go",
    label: "OpenCode Go",
    logo_svg: include_str!("../assets/opencode.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://opencode.ai/auth"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://opencode.ai/zen/go/v1/models",
        inference_endpoint: "https://opencode.ai/zen/go/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static HUGGINGFACE: Provider = provider! {
    id: "huggingface",
    label: "Hugging Face",
    logo_svg: include_str!("../assets/huggingface.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://huggingface.co/settings/tokens"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://router.huggingface.co/v1/models",
        inference_endpoint: "https://router.huggingface.co/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

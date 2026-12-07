use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static NVIDIA: Provider = provider! {
    id: "nvidia",
    label: "NVIDIA",
    logo_svg: include_str!("../assets/nvidia.svg"),
    auth: AuthType::ApiKey {
        placeholder: "sk-...",
        key_url: Some("https://build.nvidia.com/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://integrate.api.nvidia.com/v1/models",
        inference_endpoint: "https://integrate.api.nvidia.com/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

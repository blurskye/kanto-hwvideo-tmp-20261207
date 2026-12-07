use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static CUSTOM: Provider = provider! {
    id: "custom",
    label: "Custom Provider",
    logo_svg: include_str!("../assets/custom.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Provider JSON: {api_key, models_url, inference_url[, protocol]}",
        key_url: None,
    },
    requires_credential: true,
    catalog: ModelCatalog::Adapter,
};

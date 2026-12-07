use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static AZURE_OPENAI_RESPONSES: Provider = provider! {
    id: "azure_openai_responses",
    label: "Azure OpenAI Responses",
    logo_svg: include_str!("../assets/azure_openai_responses.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Azure JSON: {api_key, endpoint[, models_url, inference_url]}",
        key_url: None,
    },
    requires_credential: true,
    catalog: ModelCatalog::Adapter,
};

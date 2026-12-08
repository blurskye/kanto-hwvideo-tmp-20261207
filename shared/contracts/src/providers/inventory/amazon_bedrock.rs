use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static AMAZON_BEDROCK: Provider = provider! {
    id: "amazon_bedrock",
    label: "Amazon Bedrock",
    logo_svg: include_str!("../assets/amazon_bedrock.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Bedrock JSON: {api_key, region[, endpoint]}",
        key_url: Some("https://console.aws.amazon.com/bedrock/home#/api-keys"),
    },
    requires_credential: true,
    catalog: ModelCatalog::Adapter,
};

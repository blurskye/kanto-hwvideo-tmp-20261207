use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static RADIUS: Provider = provider! {
    id: "radius",
    label: "Radius",
    logo_svg: include_str!("../assets/radius.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Radius API key",
        key_url: Some("https://radius.pi.dev"),
    },
    requires_credential: true,
    catalog: ModelCatalog::Adapter,
};

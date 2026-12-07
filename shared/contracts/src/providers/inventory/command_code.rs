use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static COMMAND_CODE: Provider = provider! {
    id: "command_code",
    label: "Command Code",
    logo_svg: include_str!("../assets/command_code.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Command Code API key",
        key_url: None,
    },
    requires_credential: true,
    catalog: ModelCatalog::Routed {
        models_endpoint: "https://api.commandcode.ai/provider/v1/models",
        base_url: "https://api.commandcode.ai/provider/v1",
    },
};

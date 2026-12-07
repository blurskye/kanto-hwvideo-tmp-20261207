use crate::providers::catalog::ModelProtocol;
use crate::providers::metadata::{AuthType, ModelCatalog, Provider};

pub static STEPFUN_PLAN: Provider = provider! {
    id: "stepfun_plan",
    label: "StepFun Plan",
    logo_svg: include_str!("../assets/stepfun.svg"),
    auth: AuthType::ApiKey {
        placeholder: "Step Plan API key",
        key_url: Some("https://platform.stepfun.ai/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.stepfun.ai/step_plan/v1/models",
        inference_endpoint: "https://api.stepfun.ai/step_plan/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

pub static STEPFUN_PAYG_CN: Provider = provider! {
    id: "stepfun_payg_cn",
    label: "StepFun PAYG CN",
    logo_svg: include_str!("../assets/stepfun.svg"),
    auth: AuthType::ApiKey {
        placeholder: "PAYG API key",
        key_url: Some("https://platform.stepfun.com/"),
    },
    requires_credential: true,
    catalog: ModelCatalog::OpenAi {
        models_endpoint: "https://api.stepfun.com/v1/models",
        inference_endpoint: "https://api.stepfun.com/v1/chat/completions",
        protocol: ModelProtocol::OpenAiCompatible,
    },
};

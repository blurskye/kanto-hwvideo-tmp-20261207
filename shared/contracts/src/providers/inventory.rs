//! Registry of built-in providers. Each definition owns its display, connection
//! methods, and endpoints; adapters own the protocol and auth behavior.
use crate::providers::metadata::Provider;

// A company with one way to connect: its method comes from the auth and catalog.
macro_rules! provider {
    (id: $id:expr, label: $label:expr, logo_svg: $logo:expr, auth: $auth:expr, requires_credential: $required:expr, catalog: $catalog:expr $(,)?) => {
        Provider {
            id: $id,
            label: $label,
            logo_svg: $logo,
            requires_credential: $required,
            methods: &[crate::providers::metadata::single_method($auth, $catalog)],
        }
    };
}

mod alibaba;
mod amazon_bedrock;
mod arcee;
mod azure_openai_responses;
mod cerebras;
mod claude;
mod cloudflare;
mod command_code;
mod custom;
mod deepinfra;
mod deepseek;
mod fireworks;
mod github_copilot;
mod gmi;
mod google;
mod groq;
mod huggingface;
mod kilocode;
mod meta_ai;
mod minimax;
mod mistral;
mod moonshotai;
mod novita;
mod nvidia;
mod ollama_cloud;
mod openai;
mod opencode;
mod openrouter;
mod radius;
mod stepfun;
mod together;
mod upstage;
mod vercel_ai_gateway;
mod xai;
mod xiaomi;
mod zai;

pub use alibaba::ALIBABA;
pub use amazon_bedrock::AMAZON_BEDROCK;
pub use arcee::ARCEE;
pub use azure_openai_responses::AZURE_OPENAI_RESPONSES;
pub use cerebras::CEREBRAS;
pub use claude::CLAUDE;
pub use cloudflare::{CLOUDFLARE_AI_GATEWAY, CLOUDFLARE_WORKERS_AI};
pub use command_code::COMMAND_CODE;
pub use custom::CUSTOM;
pub use deepinfra::DEEPINFRA;
pub use deepseek::DEEPSEEK;
pub use fireworks::FIREWORKS;
pub use github_copilot::GITHUB_COPILOT;
pub use gmi::GMI;
pub use google::GOOGLE;
pub use groq::GROQ;
pub use huggingface::HUGGINGFACE;
pub use kilocode::KILOCODE;
pub use meta_ai::META_AI;
pub use minimax::MINIMAX;
pub use mistral::MISTRAL;
pub use moonshotai::MOONSHOTAI;
pub use novita::NOVITA;
pub use nvidia::NVIDIA;
pub use ollama_cloud::OLLAMA_CLOUD;
pub use openai::OPENAI;
pub use opencode::{OPENCODE_FREE, OPENCODE_GO, OPENCODE_ZEN};
pub use openrouter::OPENROUTER;
pub use radius::RADIUS;
pub use stepfun::{STEPFUN_PAYG_CN, STEPFUN_PLAN};
pub use together::TOGETHER;
pub use upstage::UPSTAGE;
pub use vercel_ai_gateway::VERCEL_AI_GATEWAY;
pub use xai::XAI;
pub use xiaomi::XIAOMI;
pub use zai::ZAI;

/// Every built-in provider in registry order.
pub static PROVIDERS: &[&Provider] = &[
    &COMMAND_CODE,
    &OPENCODE_FREE,
    &OPENCODE_ZEN,
    &OPENCODE_GO,
    &GOOGLE,
    &AMAZON_BEDROCK,
    &AZURE_OPENAI_RESPONSES,
    &CLOUDFLARE_WORKERS_AI,
    &GITHUB_COPILOT,
    &MINIMAX,
    &MOONSHOTAI,
    &CUSTOM,
    &ALIBABA,
    &ARCEE,
    &CEREBRAS,
    &CLOUDFLARE_AI_GATEWAY,
    &DEEPINFRA,
    &GMI,
    &KILOCODE,
    &META_AI,
    &MISTRAL,
    &NOVITA,
    &OLLAMA_CLOUD,
    &RADIUS,
    &STEPFUN_PLAN,
    &STEPFUN_PAYG_CN,
    &UPSTAGE,
    &VERCEL_AI_GATEWAY,
    &XIAOMI,
    &ZAI,
    &OPENAI,
    &CLAUDE,
    &DEEPSEEK,
    &OPENROUTER,
    &FIREWORKS,
    &GROQ,
    &TOGETHER,
    &HUGGINGFACE,
    &NVIDIA,
    &XAI,
];

pub fn all_providers() -> Vec<&'static Provider> {
    PROVIDERS.to_vec()
}

pub fn find_provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().copied().find(|provider| provider.id == id)
}

pub fn default_provider() -> &'static Provider {
    find_provider("opencode-zen").expect("OpenCode Zen provider must be registered")
}

#[cfg(test)]
mod tests;

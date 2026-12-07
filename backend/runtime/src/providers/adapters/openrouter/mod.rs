//! OpenRouter adapter.

mod payg;
pub(crate) mod reasoning;

use super::api_key::{ApiKeyProtocolAdapter, PaygProbe};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &CONFIG,
    PaygProbe::bearer("https://openrouter.ai/api/v1/key", payg::parse),
).with_reasoning_wire_format(super::ReasoningWireFormat::OpenRouterEffort);
pub use kanto_contracts::providers::inventory::OPENROUTER as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

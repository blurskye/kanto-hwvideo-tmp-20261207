//! Azure OpenAI Responses runtime-configured adapter.

use super::{
    configured::{ConfiguredEndpointAdapter, ConfiguredKind}, ProviderAdapter,
};

pub use kanto_contracts::providers::inventory::AZURE_OPENAI_RESPONSES as CONFIG;
pub static ADAPTER: ConfiguredEndpointAdapter =
    ConfiguredEndpointAdapter::new(&CONFIG, ConfiguredKind::AzureOpenAi);
static ADAPTERS: [&'static dyn ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

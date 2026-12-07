//! Amazon Bedrock Mantle adapter using its OpenAI-compatible `/v1/models` and
//! Responses endpoints. Credential JSON: `{ "api_key": "...", "region": "us-east-1" }`.

use super::{
    configured::{ConfiguredEndpointAdapter, ConfiguredKind}, ProviderAdapter,
};

pub use kanto_contracts::providers::inventory::AMAZON_BEDROCK as CONFIG;
pub static ADAPTER: ConfiguredEndpointAdapter =
    ConfiguredEndpointAdapter::new(&CONFIG, ConfiguredKind::Bedrock);
static ADAPTERS: [&'static dyn ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

//! Cloudflare AI Gateway runtime-configured adapter.

use super::{
    configured::{ConfiguredEndpointAdapter, ConfiguredKind}, ProviderAdapter,
};

pub use kanto_contracts::providers::inventory::CLOUDFLARE_AI_GATEWAY as CONFIG;
pub static ADAPTER: ConfiguredEndpointAdapter =
    ConfiguredEndpointAdapter::new(&CONFIG, ConfiguredKind::CloudflareGateway);
static ADAPTERS: [&'static dyn ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

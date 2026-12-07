//! Xiaomi MiMo adapter.

pub mod token_plan;

use super::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG);
pub use kanto_contracts::providers::inventory::XIAOMI as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 2] = [&ADAPTER, &token_plan::ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

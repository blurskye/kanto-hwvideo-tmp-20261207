//! Together AI adapter.

use super::api_key::{ApiKeyProtocolAdapter, ModelMetadataSource};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG)
    .with_model_metadata(ModelMetadataSource::new(
        "https://models.dev/api.json",
        "togetherai",
    ));
pub use kanto_contracts::providers::inventory::TOGETHER as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

//! Kilo Code adapter.

mod payg;

use super::api_key::{ApiKeyProtocolAdapter, ModelMetadataSource, PaygProbe};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &CONFIG,
    PaygProbe::bearer("https://api.kilo.ai/api/profile/balance", payg::parse),
)
.with_model_metadata(ModelMetadataSource::new(
    "https://models.dev/api.json",
    "kilo",
));
pub use kanto_contracts::providers::inventory::KILOCODE as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

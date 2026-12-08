//! Novita AI adapter.

mod payg;

use super::api_key::{ApiKeyProtocolAdapter, ModelMetadataSource, PaygProbe};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &CONFIG,
    PaygProbe::bearer(
        "https://api.novita.ai/openapi/v1/billing/balance/detail",
        payg::parse,
    ),
)
.with_model_metadata(ModelMetadataSource::new(
    "https://models.dev/api.json",
    "novita-ai",
));
pub use kanto_contracts::providers::inventory::NOVITA as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

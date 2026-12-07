//! DeepSeek adapter.

mod payg;

use super::api_key::{ApiKeyProtocolAdapter, PaygProbe};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &CONFIG,
    PaygProbe::bearer("https://api.deepseek.com/user/balance", payg::parse),
);
pub use kanto_contracts::providers::inventory::DEEPSEEK as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

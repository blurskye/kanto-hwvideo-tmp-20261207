//! Moonshot AI adapter with authenticated runtime model discovery.
pub(super) use crate::providers::adapters::*;

pub mod kimi_coding;

pub(crate) mod payg;

use super::{
    api_key::{ApiKeyProtocolAdapter, PaygProbe},
    ProviderAdapter,
};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &CONFIG,
    PaygProbe::bearer("https://api.moonshot.ai/v1/users/me/balance", payg::parse_usd)
        .with_region_parser("cn", payg::parse_cny),
);
pub use kanto_contracts::providers::inventory::MOONSHOTAI as CONFIG;

static ADAPTERS: [&'static dyn ProviderAdapter; 2] = [&ADAPTER, &kimi_coding::ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

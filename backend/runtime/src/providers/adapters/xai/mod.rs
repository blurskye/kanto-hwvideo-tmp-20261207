//! xAI adapter.
pub(super) use crate::providers::adapters::*;

pub mod subscription;

mod payg;

use super::api_key::{ApiKeyProtocolAdapter, PaygProbe};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &CONFIG,
    PaygProbe::bearer("https://api.x.ai/v1/billing/credits", payg::parse),
);
pub use kanto_contracts::providers::inventory::XAI as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 2] = [&ADAPTER, &subscription::ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

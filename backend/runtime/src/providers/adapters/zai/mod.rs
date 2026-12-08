//! Z.AI adapter.
pub(super) use crate::providers::adapters::*;

pub mod coding_plan;

use super::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG);
pub use kanto_contracts::providers::inventory::ZAI as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 2] = [&ADAPTER, &coding_plan::ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

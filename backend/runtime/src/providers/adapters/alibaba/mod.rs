//! Alibaba Cloud adapter.
pub(super) use crate::providers::adapters::*;

pub mod coding_plan;
pub mod qwen_signin;
pub mod token_plan;

use super::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG);
pub use kanto_contracts::providers::inventory::ALIBABA as CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 4] = [
    &ADAPTER,
    &coding_plan::ADAPTER,
    &qwen_signin::ADAPTER,
    &token_plan::ADAPTER,
];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

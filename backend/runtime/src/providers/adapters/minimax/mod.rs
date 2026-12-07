//! MiniMax adapter with authenticated runtime model discovery.

pub(crate) mod quota;

use super::{
    api_key::{ApiKeyProtocolAdapter, SubscriptionQuotaProbe}, ProviderAdapter,
};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_subscription_quota(
    &CONFIG,
    SubscriptionQuotaProbe::bearer("https://www.minimax.io/v1/token_plan/remains", quota::parse),
);
pub use kanto_contracts::providers::inventory::MINIMAX as CONFIG;

static ADAPTERS: [&'static dyn ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

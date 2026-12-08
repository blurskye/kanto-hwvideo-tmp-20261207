//! StepFun product adapters.
//!
//! Step Plan and the open PAYG platform use different inference routes and
//! accounting pools, so they are separate provider identities.

mod payg;

use super::api_key::{ApiKeyProtocolAdapter, ModelMetadataSource, PaygProbe};

pub static PLAN_ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&PLAN_CONFIG)
    .with_model_metadata(ModelMetadataSource::new(
        "https://models.dev/api.json",
        "stepfun",
    ));
pub use kanto_contracts::providers::inventory::STEPFUN_PLAN as PLAN_CONFIG;

pub static PAYG_CN_ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_payg(
    &PAYG_CN_CONFIG,
    PaygProbe::bearer("https://api.stepfun.com/v1/accounts", payg::parse),
)
.with_model_metadata(ModelMetadataSource::new(
    "https://models.dev/api.json",
    "stepfun",
));
pub use kanto_contracts::providers::inventory::STEPFUN_PAYG_CN as PAYG_CN_CONFIG;

static ADAPTERS: [&'static dyn super::ProviderAdapter; 2] = [&PLAN_ADAPTER, &PAYG_CN_ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

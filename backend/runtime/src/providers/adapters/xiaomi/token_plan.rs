//! Xiaomi Token Plan: an API key with a region (Amsterdam, China or Singapore). Each
//! region's catalog and models.dev id live in the inventory entry.

use crate::providers::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter =
    ApiKeyProtocolAdapter::new(&super::CONFIG).for_method("token_plan");

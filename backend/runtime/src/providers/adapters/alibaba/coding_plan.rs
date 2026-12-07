//! Alibaba Coding Plan: a key for interactive coding tools, with its own catalog.

use crate::providers::api_key::{ApiKeyProtocolAdapter, ModelMetadataSource};

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&super::CONFIG)
    .for_method("coding_plan")
    .with_model_metadata(ModelMetadataSource::new(
        "https://models.dev/api.json",
        "alibaba-coding-plan",
    ));

//! NVIDIA adapter.

use super::api_key::ApiKeyProtocolAdapter;

pub static ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG);
pub use kanto_contracts::providers::inventory::NVIDIA as CONFIG;

/// NIM spells some catalog IDs with underscores and different case. This key
/// is only for supplemental details; selection and inference keep the live ID.
pub(crate) fn model_metadata<'a>(
    models: &'a serde_json::Map<String, serde_json::Value>,
    wire_id: &str,
) -> Option<&'a serde_json::Value> {
    if let Some(exact) = models.get(wire_id) {
        return Some(exact);
    }
    let normalize = |id: &str| id.to_ascii_lowercase().replace('_', ".");
    let key = normalize(wire_id);
    let mut matches = models.iter().filter(|(id, _)| normalize(id) == key);
    let (_, metadata) = matches.next()?;
    matches.next().is_none().then_some(metadata)
}

static ADAPTERS: [&'static dyn super::ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn super::ProviderAdapter] {
    &ADAPTERS
}

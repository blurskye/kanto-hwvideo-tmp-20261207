//! Stateless validation for authenticated account model snapshots.
use kanto_contracts::providers::metadata::Model;
use std::collections::BTreeSet;

pub(super) fn usable_model_id(id: &str) -> bool {
    !id.trim().is_empty() && super::usage_reporting::bounded(id).is_ok()
}

/// Stateless shape validation for any authenticated remote snapshot.
pub fn validate_provider_models(provider_id: &str, models: &[Model]) -> anyhow::Result<()> {
    anyhow::ensure!(
        crate::providers::adapters::find_adapter(provider_id, "").is_some(),
        "unknown provider '{provider_id}'"
    );
    let mut seen = BTreeSet::new();
    for model in models {
        anyhow::ensure!(
            usable_model_id(&model.id) && !model.endpoint.trim().is_empty(),
            "remote catalog returned an invalid model descriptor"
        );
        anyhow::ensure!(
            seen.insert(&model.id),
            "remote catalog returned duplicate model '{}'",
            model.id
        );
    }
    Ok(())
}

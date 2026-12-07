//! Safe catalog views; discovery and extension installation remain daemon-owned.
use crate::connection::ClientError;
use crate::service::{ServiceConnection, Transport};
use kanto_contracts::providers::{
    catalog::{AccountCatalog, CapabilityStatus},
    ThinkingVariant,
};
use serde_json::json;
impl<T: Transport> crate::providers::ProviderCatalogConnection for ServiceConnection<T> {
    async fn list_provider_models(
        &self,
        provider_id: String,
        account_id: String,
    ) -> Result<AccountCatalog, ClientError> {
        if provider_id.is_empty() || account_id.is_empty() {
            return Err(ClientError::InvalidRequest);
        }
        let catalog: AccountCatalog = self
            .json(
                "/api/provider/models",
                json!({"provider_id":provider_id,"account_id":account_id}),
            )
            .await?;
        validate_catalog(&provider_id, &account_id, catalog)
    }
}

fn validate_catalog(
    provider_id: &str,
    account_id: &str,
    mut catalog: AccountCatalog,
) -> Result<AccountCatalog, ClientError> {
    let mut ids = std::collections::BTreeSet::new();
    if catalog.provider_id != provider_id
        || catalog.account_id != account_id
        || catalog.revision < 1
        || catalog
            .usage
            .as_ref()
            .is_some_and(|u| u.provider_id != provider_id || u.account_id != account_id)
        || catalog
            .models
            .iter()
            .any(|m| m.id.is_empty() || !ids.insert(m.id.as_str()))
    {
        return Err(ClientError::InvalidResponse);
    }
    drop(ids);
    for model in &mut catalog.models {
        if let CapabilityStatus::Available { value } = &mut model.capabilities.reasoning {
            unique_variants(&mut value.variants);
        }
    }
    Ok(catalog)
}

fn unique_variants(variants: &mut Vec<ThinkingVariant>) {
    let mut seen = Vec::new();
    variants.retain(|variant| {
        if seen.contains(variant) {
            return false;
        }
        seen.push(*variant);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_reasoning_variants_keep_only_the_first_of_each() {
        let high = ThinkingVariant::High;
        let low = ThinkingVariant::Low;
        let mut variants = vec![high; 10_000];
        variants.extend(std::iter::repeat_n(low, 10_000));
        variants.push(high);
        use kanto_contracts::providers::catalog::{
            CatalogModelView, ModelCapabilities, ModelProtocol, ReasoningCapabilities,
        };
        let catalog = AccountCatalog {
            provider_id: "provider".into(),
            account_id: "account".into(),
            revision: 1,
            models: vec![CatalogModelView {
                family: None,
                id: "model".into(),
                label: "Model".into(),
                protocol: ModelProtocol::OpenAiResponses,
                speed_variants: Vec::new(),
                supports_forced_tool_choice: false,
                operations: Vec::new(),
                capabilities: ModelCapabilities {
                    reasoning: CapabilityStatus::available(ReasoningCapabilities {
                        supported: true,
                        variants,
                        wire_format: CapabilityStatus::Unavailable,
                    }),
                    ..Default::default()
                },
                selection_notice: None,
                cached_at: 0,
            }],
            usage: None,
        };
        assert_eq!(
            validate_catalog("provider", "other-account", catalog.clone()),
            Err(ClientError::InvalidResponse)
        );
        let validated = validate_catalog("provider", "account", catalog).unwrap();
        let reasoning = validated.models[0].capabilities.reasoning.value().unwrap();
        assert_eq!(reasoning.variants, [high, low]);
    }
}

impl<T: Transport> ServiceConnection<T> {
    pub async fn list_installed_extensions(
        &self,
    ) -> Result<Vec<kanto_contracts::extensions::InstalledExtensionSummary>, ClientError> {
        self.json("/api/extensions/list", json!({})).await
    }
}

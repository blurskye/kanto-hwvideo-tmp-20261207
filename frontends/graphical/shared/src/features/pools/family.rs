//! Pools hold one model across accounts. "One model" is the family the
//! provider inventory names (CatalogModelView.family): a model without one
//! never groups with another, and nothing guesses a family from the id.
use kanto_contracts::providers::{
    catalog::{AccountCatalog, ModelProtocol},
    pools::PoolDraft,
};
use std::collections::BTreeSet;

/// An account: (provider id, account id).
pub(super) type Account = (String, String);

/// The family of a model on an account, from that account's catalog.
pub(super) fn family_of<'a>(
    catalog: Option<&'a AccountCatalog>,
    model_id: &str,
) -> Option<&'a str> {
    catalog?
        .models
        .iter()
        .find(|model| model.id == model_id)?
        .family
        .as_deref()
}

/// The pool's family, read from its routes other than "skip" (the one being
/// picked for); none while no other route's model names one.
pub(super) fn pool_family<'a>(
    draft: &PoolDraft,
    skip: Option<(usize, usize)>,
    catalog: impl Fn(&Account) -> Option<&'a AccountCatalog>,
) -> Option<String> {
    draft
        .aliases
        .iter()
        .enumerate()
        .find_map(|(alias_index, alias)| {
            alias
                .targets
                .iter()
                .enumerate()
                .filter(|(index, target)| {
                    skip != Some((alias_index, *index)) && !target.model_id.is_empty()
                })
                .find_map(|(_, target)| {
                    let key = (target.provider_id.clone(), target.account_id.clone());
                    family_of(catalog(&key), &target.model_id).map(str::to_owned)
                })
        })
}

/// The account's model for a family: the same id when it has it, else its
/// first chat model of that family.
pub(super) fn model_in<'a>(
    catalog: &'a AccountCatalog,
    family: &str,
    prefer: Option<&str>,
) -> Option<&'a kanto_contracts::providers::catalog::CatalogModelView> {
    let mut models = catalog
        .models
        .iter()
        .filter(|model| model.is_conversation() && model.family.as_deref() == Some(family));
    let first = models.clone().next();
    prefer
        .and_then(|id| models.find(|model| model.id == id))
        .or(first)
}

/// A pool worth making: one model on more than one account.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Suggestion {
    pub label: String,
    pub family: String,
    /// (provider, account, model id, protocol), one per account.
    pub routes: Vec<(String, String, String, ModelProtocol)>,
}

/// Every family that more than one account offers and no pool covers yet, in
/// the order the accounts list them. Each account gives the lead model when it
/// has that exact one.
pub(super) fn suggestions<'a>(
    catalogs: impl IntoIterator<Item = &'a AccountCatalog>,
    covered: &BTreeSet<String>,
) -> Vec<Suggestion> {
    let catalogs: Vec<&AccountCatalog> = catalogs.into_iter().collect();
    let mut found: Vec<Suggestion> = Vec::new();
    for catalog in &catalogs {
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            let Some(family) = model.family.as_deref() else {
                continue;
            };
            if covered.contains(family) || found.iter().any(|group| group.family == family) {
                continue;
            }
            let routes = catalogs
                .iter()
                .filter_map(|other| {
                    let chosen = model_in(other, family, Some(&model.id))?;
                    Some((
                        other.provider_id.clone(),
                        other.account_id.clone(),
                        chosen.id.clone(),
                        chosen.protocol,
                    ))
                })
                .collect::<Vec<_>>();
            found.push(Suggestion {
                label: model.label.clone(),
                family: family.to_owned(),
                routes,
            });
        }
    }
    found.retain(|group| {
        group
            .routes
            .iter()
            .map(|(provider, account, ..)| (provider, account))
            .collect::<BTreeSet<_>>()
            .len()
            > 1
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::{catalog::CatalogModelView, operations::ProviderOperation};

    fn model(id: &str, family: Option<&str>) -> CatalogModelView {
        CatalogModelView {
            family: family.map(str::to_owned),
            id: id.into(),
            label: id.replace('-', " "),
            protocol: ModelProtocol::AnthropicMessages,
            speed_variants: vec![],
            supports_forced_tool_choice: true,
            operations: vec![ProviderOperation::Conversation],
            capabilities: Default::default(),
            selection_notice: None,
            cached_at: 0,
        }
    }

    fn catalog(account: &str, models: Vec<CatalogModelView>) -> AccountCatalog {
        AccountCatalog {
            provider_id: "anthropic".into(),
            account_id: account.into(),
            revision: 1,
            usage: None,
            models,
        }
    }

    #[test]
    fn one_model_on_two_accounts_is_one_suggestion_until_a_pool_covers_it() {
        let work = catalog(
            "work",
            vec![model("opus-5-5", Some("claude-opus")), model("odd", None)],
        );
        let home = catalog(
            "home",
            vec![
                model("opus-4-1", Some("claude-opus")),
                model("opus-5-5", Some("claude-opus")),
                model("odd", None),
            ],
        );
        let found = suggestions([&work, &home], &BTreeSet::new());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].label, "opus 5 5");
        // Home has the exact lead model, so both route to it.
        assert!(found[0].routes.iter().all(|route| route.2 == "opus-5-5"));
        // A model with no family never groups, even with the same id.
        assert!(found.iter().all(|group| group.family != "odd"));
        let covered = BTreeSet::from(["claude-opus".to_owned()]);
        assert!(suggestions([&work, &home], &covered).is_empty());
        assert!(suggestions([&work], &BTreeSet::new()).is_empty());
    }

    #[test]
    fn the_pool_family_comes_from_the_other_routes() {
        use kanto_contracts::providers::pools::{AliasDraft, TargetDraft};
        let work = catalog("work", vec![model("opus-5-5", Some("claude-opus"))]);
        let target = |account: &str, model: &str| TargetDraft {
            id: None,
            provider_id: "anthropic".into(),
            account_id: account.into(),
            model_id: model.into(),
            protocol: ModelProtocol::AnthropicMessages,
            enabled: true,
            priority: None,
            weight: None,
        };
        let mut draft = PoolDraft::default();
        draft.aliases.push(AliasDraft {
            id: None,
            slug: "opus".into(),
            declared_identity: String::new(),
            label: "Opus".into(),
            requirements: Default::default(),
            targets: vec![target("work", "opus-5-5"), target("home", "")],
        });
        let lookup = |key: &Account| (key.1 == "work").then_some(&work);
        assert_eq!(
            pool_family(&draft, Some((0, 1)), lookup).as_deref(),
            Some("claude-opus")
        );
        assert_eq!(pool_family(&draft, Some((0, 0)), lookup), None);
    }
}

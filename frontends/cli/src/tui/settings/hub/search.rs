//! Search settings. The rows read `preferences.search` from the saved configuration
//! and each change is one configuration write, like the other settings rows.
//! This module only converts between the saved shape and the rows' text.
use super::{Id, ListItem, Modal, Owner, SearchRow};
use kanto_contracts::configuration::{SearchMode, SearchModel, SearchSettings};
use std::collections::BTreeMap;

/// The same bounds `SearchSettings::valid` enforces, so the window refuses before a write.
const PROVIDER_LIMIT: usize = 32;
const OVERRIDE_LIMIT: usize = 128;
// Quotes and backslashes in either ID can double in JSON.
pub(super) const OVERRIDE_TEXT_LIMIT: usize = 4 * SearchSettings::ID_LIMIT + 16;

/// One saved change to `preferences.search`. The window applies it to the latest snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Change {
    Mode(SearchMode),
    Providers(Vec<String>),
    Combine(Option<SearchModel>),
    Overrides(BTreeMap<String, String>),
}

pub(super) fn auto_save(id: &Id) -> bool {
    matches!(id, Id::Search(SearchRow::Providers | SearchRow::Overrides))
}

pub(super) const MODES: [SearchMode; 3] =
    [SearchMode::Single, SearchMode::Combined, SearchMode::Raw];

pub(super) fn mode_key(mode: SearchMode) -> &'static str {
    match mode {
        SearchMode::Single => "single",
        SearchMode::Combined => "combined",
        SearchMode::Raw => "raw",
    }
}

pub(super) fn mode_label(mode: SearchMode) -> &'static str {
    match mode {
        SearchMode::Single => "Single",
        SearchMode::Combined => "Combined",
        SearchMode::Raw => "Raw",
    }
}

pub(super) fn mode_from_key(key: &str) -> Option<SearchMode> {
    MODES.into_iter().find(|mode| mode_key(*mode) == key)
}

/// `provider/model` as the row shows it; empty when no combine model is set.
pub(super) fn combine_text(model: Option<&SearchModel>) -> String {
    model.map_or_else(String::new, |model| {
        format!("{}/{}", model.provider_id, model.model_id)
    })
}

pub(super) fn combine_from_fields(
    provider: &str,
    model: &str,
) -> Result<Option<SearchModel>, String> {
    if provider.is_empty() && model.is_empty() {
        return Ok(None);
    }
    if !SearchSettings::valid_id(provider) || !SearchSettings::valid_id(model) {
        return Err("Enter both IDs, up to 512 bytes each, on one line.".into());
    }
    Ok(Some(SearchModel {
        provider_id: provider.to_owned(),
        model_id: model.to_owned(),
    }))
}

pub(super) fn check_entry(list: &Id, items: &[ListItem], value: &str) -> Result<ListItem, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("Enter a value first".into());
    }
    if *list == Id::Search(SearchRow::Overrides) {
        if items.len() >= OVERRIDE_LIMIT {
            return Err("The list is full".into());
        }
        let [model, provider] = serde_json::from_str::<[String; 2]>(value)
            .map_err(|_| r#"Use ["model", "provider"]."#.to_owned())?;
        if !SearchSettings::valid_id(&model) || !SearchSettings::valid_id(&provider) {
            return Err("Enter both IDs, up to 512 bytes each.".into());
        }
        if items
            .iter()
            .any(|item| matches!(item, ListItem::Override { model: other, .. } if other == &model))
        {
            return Err("Model already has an override.".into());
        }
        Ok(ListItem::Override { model, provider })
    } else {
        if items.len() >= PROVIDER_LIMIT {
            return Err("The list is full".into());
        }
        if items
            .iter()
            .any(|item| matches!(item, ListItem::Text(text) if text == value))
        {
            return Err(format!("{value} is already in the list"));
        }
        Ok(ListItem::Text(value.to_owned()))
    }
}

pub(super) fn text_items(items: Vec<ListItem>) -> Vec<String> {
    items
        .into_iter()
        .filter_map(|item| match item {
            ListItem::Text(text) => Some(text),
            ListItem::Override { .. } => None,
        })
        .collect()
}

pub(super) fn override_items(overrides: &BTreeMap<String, String>) -> Vec<ListItem> {
    overrides
        .iter()
        .map(|(model, provider)| ListItem::Override {
            model: model.clone(),
            provider: provider.clone(),
        })
        .collect()
}

impl Owner {
    pub(super) fn sync_search_list(&mut self, resolved: Option<(&Id, bool)>) {
        let Some(config) = &self.config else {
            return;
        };
        let Some(Modal::List {
            id,
            items,
            cursor,
            adding,
            error,
            pending_edit,
            ..
        }) = self.modal.as_mut()
        else {
            return;
        };
        let saved = &config.preferences.search;
        let next = match id {
            Id::Search(SearchRow::Providers) => saved
                .providers
                .iter()
                .cloned()
                .map(ListItem::Text)
                .collect(),
            Id::Search(SearchRow::Overrides) => override_items(&saved.model_overrides),
            _ => return,
        };
        let edit = match resolved {
            Some((row, acknowledged)) if row == &*id => {
                pending_edit.take().filter(|_| acknowledged)
            }
            _ => None,
        };
        let selection = if let Some(edit) = edit {
            let current_text = adding.as_ref().map(|editor| editor.text());
            if current_text == edit.submitted_text.as_deref() {
                *adding = None;
                *error = None;
            }
            edit.selection
        } else {
            items.get(*cursor).cloned()
        };
        *cursor = selection
            .as_ref()
            .and_then(|selected| next.iter().position(|item| item == selected))
            .unwrap_or_else(|| (*cursor).min(next.len().saturating_sub(1)));
        *items = next;
    }

    pub(super) fn search_list_error(&mut self, row: &Id, mut message: String) {
        if message.is_empty() {
            message = "Reload settings before trying again.".into();
        }
        if let Some(Modal::List { id, error, .. }) = self.modal.as_mut() {
            if &*id == row {
                *error = Some(message.clone());
            }
        }
        self.set_error(row.clone(), message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn providers() -> Id {
        Id::Search(SearchRow::Providers)
    }

    fn overrides() -> Id {
        Id::Search(SearchRow::Overrides)
    }

    #[test]
    fn providers_refuse_blank_and_repeated_names() {
        assert!(check_entry(&providers(), &[], "  ").is_err());
        let entry = check_entry(&providers(), &[], " alpha ").unwrap();
        assert_eq!(entry, ListItem::Text("alpha".into()));
        assert!(check_entry(&providers(), &[entry], "alpha").is_err());
    }

    #[test]
    fn overrides_need_a_model_and_a_provider_once() {
        assert!(check_entry(&overrides(), &[], r#"["model-only"]"#).is_err());
        assert!(check_entry(&overrides(), &[], r#"["", "provider"]"#).is_err());
        let entry = check_entry(&overrides(), &[], r#"["gpt=x", "alpha"]"#).unwrap();
        assert_eq!(
            entry,
            ListItem::Override {
                model: "gpt=x".into(),
                provider: "alpha".into(),
            }
        );
        assert!(check_entry(&overrides(), &[entry], r#"["gpt=x", "beta"]"#).is_err());
    }

    #[test]
    fn full_lists_refuse_more_entries_at_the_saved_bounds() {
        let providers_full: Vec<_> = (0..PROVIDER_LIMIT)
            .map(|n| ListItem::Text(format!("p{n}")))
            .collect();
        assert!(check_entry(&providers(), &providers_full, "extra").is_err());
        let overrides_full: Vec<_> = (0..OVERRIDE_LIMIT)
            .map(|n| ListItem::Override {
                model: format!("m{n}"),
                provider: "p".into(),
            })
            .collect();
        assert!(check_entry(&overrides(), &overrides_full, r#"["extra", "p"]"#).is_err());
    }

    #[test]
    fn combine_model_requires_two_valid_ids_or_two_empty_fields() {
        assert_eq!(combine_from_fields("", "").unwrap(), None);
        assert!(combine_from_fields("a\nb", "model").is_err());
        assert!(combine_from_fields(&"x".repeat(SearchSettings::ID_LIMIT + 1), "model").is_err());
        assert!(combine_from_fields("provider", "").is_err());
        assert!(combine_from_fields("", "model").is_err());
        assert!(combine_from_fields("  ", "model").is_err());
    }

    #[test]
    fn combine_fields_round_trip_through_the_saved_shape() {
        let model = SearchModel {
            provider_id: format!("a/{}", "x".repeat(SearchSettings::ID_LIMIT - 2)),
            model_id: "vendor/model".into(),
        };
        assert_eq!(combine_text(None), "");
        assert_eq!(
            combine_text(Some(&model)),
            format!("{}/{}", model.provider_id, model.model_id)
        );
        assert_eq!(
            combine_from_fields(&model.provider_id, &model.model_id).unwrap(),
            Some(model)
        );
    }

    #[test]
    fn mode_keys_round_trip() {
        for mode in MODES {
            assert_eq!(mode_from_key(mode_key(mode)), Some(mode));
        }
        assert_eq!(mode_from_key("bogus"), None);
    }
}

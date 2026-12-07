//! Saved language choices gate the existing trusted process owner, not installs.
use anyhow::{ensure, Result};
use kanto_contracts::{
    configuration::{same_application_language, EditorPreferences, LanguageServerChoice},
    projects::language::LanguageOperation,
};

fn choices<'a>(
    preferences: &'a EditorPreferences,
    language: &'a str,
) -> impl Iterator<Item = &'a LanguageServerChoice> {
    preferences
        .language_servers
        .iter()
        .filter(move |choice| same_application_language(&choice.language, language))
}

pub(super) fn choice<'a>(
    preferences: &'a EditorPreferences,
    language: &str,
) -> Option<&'a LanguageServerChoice> {
    preferences.language_choice(language)
}

pub(super) fn server_id<'a>(
    preferences: &'a EditorPreferences,
    language: &'a str,
    requested: &'a str,
) -> Result<&'a str> {
    let mut choices = choices(preferences, language);
    let Some(choice) = choices.next() else {
        return Ok(requested);
    };
    ensure!(
        choices.next().is_none(),
        "Multiple language server choices are saved for this language."
    );
    let id = choice.server_id.as_deref().ok_or_else(|| {
        anyhow::anyhow!("Language server is explicitly disabled in Editor & terminal settings.")
    })?;
    ensure!(
        requested.is_empty() || requested == id,
        "Requested server conflicts with the saved language choice."
    );
    Ok(id)
}

pub(super) fn operation_disabled(
    preferences: &EditorPreferences,
    language: &str,
    operation: &LanguageOperation,
) -> Option<&'static str> {
    let choice = choices(preferences, language).next()?;
    match operation {
        LanguageOperation::Formatting { .. } if !choice.formatting => {
            Some("Formatting is disabled for this language in Settings.")
        }
        LanguageOperation::Diagnostics if !choice.diagnostics => {
            Some("Diagnostics are disabled for this language in Settings.")
        }
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn react_aliases_use_the_same_saved_choices() {
        for (saved, wire) in [
            ("tsx", "typescriptreact"),
            ("javascript", "javascriptreact"),
        ] {
            let mut preferences = EditorPreferences::default();
            preferences.language_servers.push(LanguageServerChoice {
                language: saved.into(),
                server_id: None,
                formatting: false,
                diagnostics: false,
            });
            assert!(server_id(&preferences, wire, "").is_err());
            preferences.language_servers[0].server_id = Some("exact".into());
            assert_eq!(server_id(&preferences, wire, "").unwrap(), "exact");
            assert!(
                operation_disabled(&preferences, wire, &LanguageOperation::Diagnostics).is_some()
            );
            assert!(operation_disabled(
                &preferences,
                wire,
                &LanguageOperation::Hover { offset: 0 },
            )
            .is_none());
            preferences.language_servers[0].language = wire.into();
            assert_eq!(server_id(&preferences, saved, "").unwrap(), "exact");
        }
    }
    #[test]
    fn saved_choice_disables_or_selects_exact_registration_without_installing() {
        let mut preferences = EditorPreferences::default();
        preferences.language_servers.push(LanguageServerChoice {
            language: "rust".into(),
            server_id: None,
            formatting: false,
            diagnostics: false,
        });
        assert!(server_id(&preferences, "rust", "rust-analyzer").is_err());
        preferences.language_servers[0].server_id = Some("trusted".into());
        assert_eq!(server_id(&preferences, "rust", "").unwrap(), "trusted");
        assert!(server_id(&preferences, "rust", "another").is_err());
        assert!(
            operation_disabled(&preferences, "rust", &LanguageOperation::Diagnostics).is_some()
        );
        assert!(operation_disabled(
            &preferences,
            "rust",
            &LanguageOperation::Formatting {
                tab_size: 4,
                insert_spaces: true
            }
        )
        .is_some());
    }
}

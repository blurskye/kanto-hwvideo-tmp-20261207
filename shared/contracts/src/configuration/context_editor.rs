//! Saved context/editor intent, not execution authority or installation requests.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ContextPreferences {
    /// Most model turns one run takes while a goal keeps sending the agent back to its todos.
    pub goal_turn_limit: u32,
}
impl Default for ContextPreferences {
    fn default() -> Self {
        Self {
            goal_turn_limit: 200,
        }
    }
}
impl ContextPreferences {
    pub fn valid(&self) -> bool {
        (1..=10_000).contains(&self.goal_turn_limit)
    }
}

/// Bound references are selection intent only. Admission checks enabled/granted
/// exact revisions in its SAME writer before capturing backend-only text.
pub fn valid_instruction_selection(selected: &[crate::extension_settings::ExtensionRef]) -> bool {
    let mut ids = std::collections::BTreeSet::new();
    selected.len() <= 32
        && selected.iter().all(|r| {
            r.revision > 0
                && !r.id.is_empty()
                && r.id.len() <= 256
                && !r.id.chars().any(char::is_control)
                && ids.insert(&r.id)
        })
}

/// No shell parsing/interpolation. Arguments exclude the file; platform appends
/// a captured absolute local path as ONE argument after these arguments.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditorCommand {
    pub executable: String,
    pub arguments: Vec<String>,
}
impl EditorCommand {
    pub fn valid(&self) -> bool {
        !self.executable.is_empty()
            && self.executable.len() <= 4096
            && !self.executable.chars().any(char::is_control)
            && self.arguments.len() <= 32
            && self
                .arguments
                .iter()
                .all(|arg| arg.len() <= 4096 && !arg.contains('\0'))
    }
}
/// The settings key shared by source languages and their editor aliases.
pub fn application_language(language: &str) -> &str {
    if language.eq_ignore_ascii_case("jsx") || language.eq_ignore_ascii_case("javascriptreact") {
        "javascript"
    } else if language.eq_ignore_ascii_case("typescriptreact") {
        "tsx"
    } else {
        language
    }
}

/// Whether two saved editor choices refer to the same language.
pub fn same_application_language(a: &str, b: &str) -> bool {
    application_language(a).eq_ignore_ascii_case(application_language(b))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LanguageServerChoice {
    pub language: String,
    /// None explicitly disables LSP for this language. Missing row inherits registry.
    pub server_id: Option<String>,
    pub formatting: bool,
    pub diagnostics: bool,
}
impl LanguageServerChoice {
    /// Checks the saved language name and optional server ID.
    pub fn valid(&self) -> bool {
        !self.language.is_empty()
            && self.language.len() <= 80
            && !self.language.chars().any(char::is_control)
            && self.server_id.as_ref().is_none_or(|id| {
                !id.is_empty() && id.len() <= 80 && !id.chars().any(char::is_control)
            })
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EditorPreferences {
    pub vim_mode: bool,
    pub external_editor: Option<EditorCommand>,
    pub shell: Option<EditorCommand>,
    pub language_servers: Vec<LanguageServerChoice>,
    /// Lets the agent use the editor's language servers: errors after its edits
    /// and the `lsp` tool. Off by default.
    pub code_tools: bool,
    /// Runs the file type's formatter (rustfmt, prettier, black) on files the agent edits, when
    /// it is installed. Off by default.
    pub format_after_edits: bool,
}
impl EditorPreferences {
    /// Looks up saved choices without using their keys as LSP document IDs.
    pub fn language_choice(&self, language: &str) -> Option<&LanguageServerChoice> {
        let find = |key: &str| {
            self.language_servers
                .iter()
                .find(|choice| choice.language == key)
        };
        find(language).or_else(|| match language {
            "javascriptreact" => find("javascript"),
            "typescriptreact" => find("tsx"),
            _ => None,
        })
    }

    pub fn canonicalize_languages(&mut self) {
        for choice in &mut self.language_servers {
            let language = application_language(&choice.language);
            if language != choice.language.as_str() {
                choice.language = language.to_owned();
            }
        }
    }

    pub fn valid(&self) -> bool {
        let mut languages = std::collections::BTreeSet::new();
        self.external_editor
            .as_ref()
            .is_none_or(EditorCommand::valid)
            && self.shell.as_ref().is_none_or(EditorCommand::valid)
            && self.language_servers.len() <= 32
            && self.language_servers.iter().all(|row| {
                row.valid()
                    && languages.insert(application_language(&row.language).to_ascii_lowercase())
            })
    }
}

/// Settings wins, then KANTO_EDITOR (an executable path, not a shell script),
/// then the built-in editor. Empty environment input means inherit built-in.
pub fn effective_editor(
    saved: &EditorPreferences,
    environment: Option<&str>,
) -> Result<Option<EditorCommand>, &'static str> {
    let value = saved.external_editor.clone().or_else(|| {
        environment
            .filter(|v| !v.is_empty())
            .map(|v| EditorCommand {
                executable: v.into(),
                arguments: Vec::new(),
            })
    });
    if value.as_ref().is_some_and(|v| !v.valid()) {
        return Err("Editor executable/arguments are invalid.");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_editor_precedence_are_deliberate() {
        let mut saved = EditorPreferences::default();
        assert!(!saved.vim_mode);
        assert_eq!(effective_editor(&saved, None).unwrap(), None);
        assert_eq!(
            effective_editor(&saved, Some("/usr/bin/editor with space"))
                .unwrap()
                .unwrap()
                .executable,
            "/usr/bin/editor with space"
        );
        saved.external_editor = Some(EditorCommand {
            executable: "code".into(),
            arguments: vec!["--wait".into()],
        });
        assert_eq!(
            effective_editor(&saved, Some("vim")).unwrap(),
            saved.external_editor
        );
        assert!(effective_editor(&EditorPreferences::default(), Some("bad\0path")).is_err());
    }
    #[test]
    fn explicit_instruction_selection_defaults_empty_and_rejects_duplicate_revisions() {
        let prefs = crate::configuration::AppPreferences::default();
        assert!(prefs.instruction_bundles.is_empty());
        let a = crate::extension_settings::ExtensionRef {
            id: "installed".into(),
            revision: 1,
        };
        assert!(valid_instruction_selection(&[a.clone()]));
        assert!(!valid_instruction_selection(&[
            a.clone(),
            crate::extension_settings::ExtensionRef { revision: 2, ..a }
        ]));
    }
    #[test]
    fn context_defaults_and_bounds() {
        let value = ContextPreferences::default();
        assert!(value.valid());
        let value = ContextPreferences {
            goal_turn_limit: 0,
            ..Default::default()
        };
        assert!(!value.valid());
        assert!(EditorPreferences::default().valid());
    }
}

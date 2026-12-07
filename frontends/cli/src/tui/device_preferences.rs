//! This terminal's display choices and model favorites.
use kanto_contracts::device_preferences::{
    ChatPreferences, DevicePreferences, GeneralPreferences, NotificationPreferences,
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

const PREFERENCES_LIMIT: usize = 1024 * 1024;

/// Terminal protocols don't expose OS motion preferences. System disables animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum MotionChoice {
    #[default]
    System,
    On,
    Off,
}
impl MotionChoice {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct TerminalPreferences {
    revision: u64,
    general: GeneralPreferences,
    chat: TerminalChatPreferences,
    notifications: NotificationPreferences,
    model_favorites: Vec<ModelFavorite>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct TerminalChatPreferences {
    #[serde(flatten)]
    display: ChatPreferences,
    reduce_motion: MotionChoice,
}

impl TerminalPreferences {
    pub(super) fn display(&self) -> DevicePreferences {
        DevicePreferences {
            revision: self.revision,
            general: self.general.clone(),
            chat: self.chat.display,
            notifications: self.notifications.clone(),
        }
    }

    pub(super) fn set_display(&mut self, display: DevicePreferences) {
        self.revision = display.revision;
        self.general = display.general;
        self.chat.display = display.chat;
        self.notifications = display.notifications;
    }

    pub(super) fn motion(&self) -> MotionChoice {
        self.chat.reduce_motion
    }

    pub(super) fn set_motion(&mut self, motion: MotionChoice) {
        self.chat.reduce_motion = motion;
    }

    pub(super) fn write(&self, path: &Path) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        anyhow::ensure!(
            bytes.len() <= PREFERENCES_LIMIT,
            "terminal preferences are too large"
        );
        kanto_platform::private_file::write_private(path, &bytes)
    }
}

pub(super) fn terminal_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    kanto_platform::paths::default_data_dir()
        .ok()
        .map(|dir| dir.join("terminal-preferences.json"))
}

pub(super) fn read_terminal(path: &Path) -> anyhow::Result<TerminalPreferences> {
    match kanto_platform::private_file::read_regular(path, PREFERENCES_LIMIT) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(TerminalPreferences::default())
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) struct TerminalMotion {
    pub(super) path: Option<std::path::PathBuf>,
    pub(super) choice: MotionChoice,
    pub(super) loading: bool,
}

impl Default for TerminalMotion {
    fn default() -> Self {
        let path = (!cfg!(test))
            .then(|| kanto_platform::paths::default_data_dir().ok())
            .flatten()
            .map(|dir| dir.join("terminal-preferences.json"));
        let choice = path
            .as_deref()
            .and_then(|path| read_terminal(path).ok())
            .map(|record| record.motion())
            .unwrap_or_default();
        Self {
            path,
            choice,
            loading: false,
        }
    }
}

impl TerminalMotion {
    pub(super) fn save(&mut self, choice: MotionChoice) -> anyhow::Result<()> {
        if let Some(path) = &self.path {
            std::fs::create_dir_all(
                path.parent()
                    .ok_or_else(|| anyhow::anyhow!("missing preferences folder"))?,
            )?;
            let _lock = kanto_platform::private_file::lock_private(&path.with_extension("lock"))?;
            let mut saved = read_terminal(path)?;
            saved.set_motion(choice);
            saved.write(path)?;
        } else {
            anyhow::ensure!(cfg!(test), "missing preferences folder");
        }
        self.choice = choice;
        Ok(())
    }

    pub(super) fn reduced(&self) -> bool {
        self.choice != MotionChoice::Off
    }
}

#[derive(Default)]
pub(super) struct DeviceSettings {
    pub display: DevicePreferences,
    pub motion: MotionChoice,
    pub path: Option<PathBuf>,
    pub favorites: Rc<RefCell<ModelFavorites>>,
}

impl DeviceSettings {
    pub(super) fn load() -> Self {
        Self::load_path(terminal_path())
    }

    pub(super) fn load_path(path: Option<PathBuf>) -> Self {
        let record = path
            .as_deref()
            .and_then(|path| read_terminal(path).ok())
            .unwrap_or_default();
        Self {
            display: record.display(),
            motion: record.motion(),
            favorites: Rc::new(RefCell::new(ModelFavorites {
                path: path.clone(),
                entries: record.model_favorites,
            })),
            path,
        }
    }
}

/// A display preference, never a saved execution pin or catalog revision.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct ModelFavorite {
    pub machine: String,
    pub provider: String,
    pub account: String,
    pub model: String,
}

#[derive(Default)]
pub(super) struct ModelFavorites {
    path: Option<PathBuf>,
    entries: Vec<ModelFavorite>,
}
impl ModelFavorites {
    pub(super) fn contains(&self, favorite: &ModelFavorite) -> bool {
        self.entries.contains(favorite)
    }

    pub(super) fn toggle(&mut self, favorite: ModelFavorite) -> anyhow::Result<()> {
        let _lock;
        let mut record = if let Some(path) = &self.path {
            let parent = path
                .parent()
                .ok_or_else(|| anyhow::anyhow!("missing folder"))?;
            std::fs::create_dir_all(parent)?;
            _lock = kanto_platform::private_file::lock_private(&path.with_extension("lock"))?;
            read_terminal(path)?
        } else {
            // Tests use isolated in-memory preferences unless given a temporary folder.
            anyhow::ensure!(cfg!(test), "terminal preferences folder is missing");
            TerminalPreferences {
                model_favorites: self.entries.clone(),
                ..Default::default()
            }
        };
        if record.model_favorites.contains(&favorite) {
            record.model_favorites.retain(|entry| entry != &favorite);
        } else {
            record.model_favorites.push(favorite);
        }
        if let Some(path) = &self.path {
            record.write(path)?;
        }
        self.entries = record.model_favorites;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::device_preferences::{ThinkingView, ToolCallView};

    fn read(dir: &Path) -> DevicePreferences {
        read_terminal(&dir.join("terminal-preferences.json"))
            .unwrap_or_default()
            .display()
    }

    fn favorites(dir: &Path) -> ModelFavorites {
        let path = dir.join("terminal-preferences.json");
        let entries = read_terminal(&path).unwrap().model_favorites;
        ModelFavorites {
            path: Some(path),
            entries,
        }
    }

    #[test]
    fn model_favorites_survive_restart_without_changing_display_choices() {
        let dir =
            std::env::temp_dir().join(format!("kanto-terminal-favorites-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("terminal-preferences.json"),
            r#"{"chat":{"thinking":"compact"}}"#,
        )
        .unwrap();
        let favorite = ModelFavorite {
            machine: "machine-a".into(),
            provider: "provider".into(),
            account: "account-a".into(),
            model: "model".into(),
        };
        let mut saved = favorites(&dir);
        saved.toggle(favorite.clone()).unwrap();
        let mut restored = favorites(&dir);
        assert!(restored.contains(&favorite));
        assert!(!restored.contains(&ModelFavorite {
            machine: "machine-b".into(),
            ..favorite.clone()
        }));
        assert!(!restored.contains(&ModelFavorite {
            provider: "other".into(),
            ..favorite.clone()
        }));
        assert!(!restored.contains(&ModelFavorite {
            account: "account-b".into(),
            ..favorite.clone()
        }));
        assert!(!restored.contains(&ModelFavorite {
            model: "other".into(),
            ..favorite.clone()
        }));
        assert_eq!(read(&dir).chat.thinking, ThinkingView::Compact);
        restored.toggle(favorite.clone()).unwrap();
        assert!(!favorites(&dir).contains(&favorite));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_saved_choice_is_read_and_anything_else_is_the_default() {
        let dir = std::env::temp_dir().join(format!("kanto-terminal-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir).chat.thinking, ThinkingView::Full);
        assert_eq!(read(&dir).chat.tool_calls, ToolCallView::Minimal);
        std::fs::write(dir.join("terminal-preferences.json"), "not json").unwrap();
        assert_eq!(read(&dir).chat.thinking, ThinkingView::Full);
        std::fs::write(
            dir.join("terminal-preferences.json"),
            r#"{"chat":{"thinking":"compact","tool_calls":"compressed"}}"#,
        )
        .unwrap();
        assert_eq!(read(&dir).chat.thinking, ThinkingView::Compact);
        assert_eq!(read(&dir).chat.tool_calls, ToolCallView::Compressed);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Settings/configuration feature state owned beside its panels.
//!
//! The root still carries the loaded configuration value used to build feature
//! stores at bootstrap; this store owns the settings interaction facts.
#[derive(Clone, PartialEq, Default)]
pub(crate) struct SettingsState {
    pub(crate) runtime_save_pending: bool,
    /// Immutable original write custody shares the SAME mounted AppState lifetime.
    pub(crate) original: super::operations::State,
    /// Last settings/save error shown to the user. Cleared by an accepted save.
    pub(crate) error: Option<String>,
}

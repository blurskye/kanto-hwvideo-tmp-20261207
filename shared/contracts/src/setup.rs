//! Durable setup outcome and observed progress. Navigation and copy belong to the clients.
use crate::{conversations::sessions::DefaultRuntimeSelection, runs::access::AccessScope};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupOutcome {
    Finished,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupState {
    /// Absent until finished or skipped, or after an explicit reset in Settings.
    pub outcome: Option<SetupOutcome>,
    pub account_connected: bool,
    /// The requesting client's selected-machine context, not device liveness.
    pub machine_paired: bool,
    pub has_project: bool,
    pub defaults_set: bool,
    pub default_model: Option<DefaultRuntimeSelection>,
    pub default_access: Option<AccessScope>,
    /// The machine serving this app: its short name, as in Settings › Machines.
    pub machine_name: String,
    /// Its operating system: "linux", "macos", "windows", …
    pub machine_os: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupDefaults {
    pub model: DefaultRuntimeSelection,
    pub access: AccessScope,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedProjectFolder {
    pub name: String,
    pub path: String,
    pub git: bool,
    /// Last directory modification time, in UTC Unix seconds, if available.
    pub modified_at: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_outcome_and_progress_have_stable_wire_values() {
        let state = SetupState {
            outcome: Some(SetupOutcome::Skipped),
            account_connected: false,
            machine_paired: true,
            has_project: false,
            defaults_set: false,
            default_model: None,
            default_access: None,
            machine_name: "Desk".into(),
            machine_os: "linux".into(),
        };
        let view = serde_json::to_value(&state).unwrap();
        assert_eq!(view["outcome"], "skipped");
        assert_eq!(view["machine_os"], "linux");
        assert_eq!(view["machine_paired"], true);
        assert_eq!(serde_json::from_value::<SetupState>(view).unwrap(), state);
        assert_eq!(
            serde_json::to_value(SetupOutcome::Finished).unwrap(),
            "finished"
        );
    }
}

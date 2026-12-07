//! What a machine pushes to every connected app and device, so none of them poll.
//! An event only says that something changed; the app reads the new state through
//! its own calls. An event never carries a credential value or message text.
use crate::runs::RunLifecycleState;
use serde::{Deserialize, Serialize};

/// The public data an app should read again. No changed values travel here.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChangeDomain {
    All,
    Accounts,
    Catalog,
    Configuration,
    Pools,
    Usage,
    Extensions,
    Hooks,
    Secrets,
    Machines,
    Sidebar,
    Notifications,
    SavedFiles,
    ToolPolicy,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppEvent {
    /// Data in this domain changed; read it through the usual authorized calls.
    DataChanged { domain: ChangeDomain },
    /// The list of things that need the owner changed. `count` is what a badge shows.
    AttentionChanged { count: u32 },
    /// This chat's subagents changed. The ID is for the root run's chat.
    WorkersChanged { chat_id: i64 },
    /// A run moved to another state or step.
    RunChanged {
        run_id: String,
        chat_id: i64,
        status: RunLifecycleState,
        /// The step a running run is in (`provider`, `tool`, `settling`); `None` once it ended.
        step: Option<String>,
    },
    /// A run ended, whether it finished, failed or was stopped.
    RunSettled {
        run_id: String,
        schedule_outcome: Option<crate::schedules::ScheduleOutcome>,
    },
    /// Keeps a quiet stream alive so a client can tell a dead connection from a calm one.
    Heartbeat,
}

/// A stream that is silent for this long is dead; the server sends a heartbeat well inside it.
pub const HEARTBEAT_SECONDS: u64 = 20;
pub const DEAD_AFTER_SECONDS: u64 = 3 * HEARTBEAT_SECONDS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_change_contains_only_its_typed_domain() {
        let event = AppEvent::DataChanged {
            domain: ChangeDomain::Secrets,
        };
        let text = serde_json::to_string(&event).unwrap();
        assert_eq!(text, r#"{"kind":"data_changed","domain":"secrets"}"#);
        assert_eq!(serde_json::from_str::<AppEvent>(&text).unwrap(), event);
    }

    #[test]
    fn a_worker_change_contains_only_the_root_chat() {
        let event = AppEvent::WorkersChanged { chat_id: 3 };
        let text = serde_json::to_string(&event).unwrap();
        assert_eq!(text, r#"{"kind":"workers_changed","chat_id":3}"#);
        assert_eq!(serde_json::from_str::<AppEvent>(&text).unwrap(), event);
    }

    #[test]
    fn events_travel_with_a_kind_tag() {
        let event = AppEvent::RunChanged {
            run_id: "r".into(),
            chat_id: 3,
            status: RunLifecycleState::Running,
            step: Some("tool".into()),
        };
        let text = serde_json::to_string(&event).unwrap();
        assert_eq!(
            text,
            r#"{"kind":"run_changed","run_id":"r","chat_id":3,"status":"running","step":"tool"}"#
        );
        assert_eq!(serde_json::from_str::<AppEvent>(&text).unwrap(), event);
        assert_eq!(
            serde_json::to_string(&AppEvent::AttentionChanged { count: 2 }).unwrap(),
            r#"{"kind":"attention_changed","count":2}"#
        );
    }
}

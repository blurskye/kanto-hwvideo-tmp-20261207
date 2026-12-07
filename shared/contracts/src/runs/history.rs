//! One list of runs across every chat, cut to a time window. Times are unix seconds.
use super::RunLifecycleState;
use serde::{Deserialize, Serialize};

/// Most runs one page returns.
pub const MAX_PAGE: u16 = 200;

/// The live chat list is an exact snapshot, not a truncated list of active chats.
pub const MAX_ACTIVE_CHATS: usize = 4096;

/// Runs that overlap `[from, to)`: created before `to` and not settled before
/// `from`. Runs still going always overlap their window if they began before `to`.
/// `before` continues from a page's `next_before`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunListRequest {
    pub from: i64,
    pub to: i64,
    #[serde(default)]
    pub before: Option<i64>,
    pub limit: u16,
    /// Restrict the window to runs that have not settled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active_only: bool,
}

impl RunListRequest {
    /// The reason this request cannot be answered, if any.
    pub fn invalid(&self) -> Option<&'static str> {
        if self.from < 0 || self.to <= self.from {
            Some("Choose a time window that ends after it starts.")
        } else if self.before.is_some_and(|before| before <= 0) {
            Some("Continue from a time a page returned.")
        } else if self.limit == 0 || self.limit > MAX_PAGE {
            Some("Ask for 1 to 200 runs.")
        } else {
            None
        }
    }
}

/// Newest first. `next_before` is set while older runs remain in the window.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunPage {
    pub runs: Vec<RunRecord>,
    pub next_before: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Chat,
    Subagent,
    Bot,
    Workflow,
}

/// What started the run. Runs a person started in a chat or on a paired device are
/// `Session`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunOrigin {
    Session,
    Schedule { occurrence_id: String },
    Connector { connection_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: String,
    pub chat_id: i64,
    pub parent_run_id: Option<String>,
    pub kind: RunKind,
    /// The chat's title.
    pub title: String,
    pub agent_id: Option<String>,
    /// The worker's name from the configuration captured when the run started.
    pub agent_name: Option<String>,
    /// First line of a subagent's assignment, separate from its chat title.
    pub assignment: Option<String>,
    pub model: Option<String>,
    pub project_id: Option<String>,
    pub bot_id: Option<String>,
    pub origin: RunOrigin,
    pub created_at: i64,
    /// Set once the run ended.
    pub settled_at: Option<i64>,
    pub status: RunLifecycleState,
    /// Subagents this run started, counting the ones that finished.
    pub worker_count: u32,
    /// The latest still-open tool call of a run that is still going.
    pub step: Option<String>,
    /// First line of what a finished run answered. For a failed run, why it
    /// failed: one short line with secret values masked.
    pub report: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_checks_the_window_cursor_and_page_size() {
        let ok = RunListRequest {
            from: 100,
            to: 200,
            before: None,
            limit: 50,
            active_only: false,
        };
        assert_eq!(ok.invalid(), None);
        for bad in [
            RunListRequest {
                to: 100,
                ..ok.clone()
            },
            RunListRequest {
                from: -1,
                ..ok.clone()
            },
            RunListRequest {
                before: Some(0),
                ..ok.clone()
            },
            RunListRequest {
                limit: 0,
                ..ok.clone()
            },
            RunListRequest {
                limit: MAX_PAGE + 1,
                ..ok.clone()
            },
        ] {
            assert!(bad.invalid().is_some(), "{bad:?}");
        }
        assert!(serde_json::from_value::<RunListRequest>(
            serde_json::json!({"from":1,"to":2,"limit":1,"extra":true})
        )
        .is_err());
    }

    #[test]
    fn origin_wire_shape_is_tagged() {
        assert_eq!(
            serde_json::to_value(RunOrigin::Schedule {
                occurrence_id: "o1".into()
            })
            .unwrap(),
            serde_json::json!({"type":"schedule","occurrence_id":"o1"})
        );
        assert_eq!(
            serde_json::to_value(RunOrigin::Session).unwrap(),
            serde_json::json!({"type":"session"})
        );
        assert_eq!(serde_json::to_value(RunKind::Subagent).unwrap(), "subagent");
    }
}

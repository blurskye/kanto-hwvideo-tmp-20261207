//! Human-controlled, chat-scoped desktop. No command lines or display addresses.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopRequest {
    pub chat_id: i64,
    /// A bot must be a member of this chat. Omit for the chat's private desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub action: DesktopAction,
}

/// Subscribe to one already running desktop. The browser's picture transport
/// is shared, but control still goes through DesktopRequest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopStreamRequest {
    pub chat_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopAction {
    Start,
    View,
    Take {
        session_id: String,
    },
    Release {
        session_id: String,
        lease: String,
    },
    Frame {
        session_id: String,
    },
    Click {
        session_id: String,
        lease: String,
        x: u16,
        y: u16,
    },
    Type {
        session_id: String,
        lease: String,
        text: String,
    },
    Press {
        session_id: String,
        lease: String,
        key: DesktopKey,
    },
    Stop {
        session_id: String,
    },
}

/// Non-text keys needed to navigate fields and submit typed input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopKey {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopView {
    pub state: DesktopState,
    pub session_id: Option<String>,
    pub human_holding: bool,
    pub lease: Option<String>,
    #[serde(default)]
    pub agent_busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopReply {
    pub view: DesktopView,
    /// JPEG, base64-encoded; present only for Frame.
    pub jpeg: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn press_accepts_only_named_keys_with_a_lease() {
        let press = json!({"kind":"press", "session_id":"desktop", "lease":"lease", "key":"enter"});
        assert!(matches!(
            serde_json::from_value::<DesktopAction>(press).unwrap(),
            DesktopAction::Press {
                key: DesktopKey::Enter,
                ..
            }
        ));
        let missing_lease = json!({"kind":"press", "session_id":"desktop", "key":"enter"});
        assert!(serde_json::from_value::<DesktopAction>(missing_lease).is_err());
        let unknown_key =
            json!({"kind":"press", "session_id":"desktop", "lease":"lease", "key":"enter+tab"});
        assert!(serde_json::from_value::<DesktopAction>(unknown_key).is_err());
    }

    #[test]
    fn input_is_bound_to_a_session_and_lease() {
        let action = json!({"kind":"click","session_id":"old","x":0,"y":0});
        assert!(serde_json::from_value::<DesktopAction>(action).is_err());
        let action = json!({"kind":"click","session_id":"old","lease":"lease","x":0,"y":0,"command":"ignored?"});
        assert!(serde_json::from_value::<DesktopAction>(action).is_err());
        assert!(matches!(
            serde_json::from_value::<DesktopAction>(json!({"kind":"release","session_id":"current","lease":"lease"})).unwrap(),
            DesktopAction::Release { session_id, lease } if session_id == "current" && lease == "lease"
        ));
    }
}

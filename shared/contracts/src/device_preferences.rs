//! Device-local preferences, not runtime policy, principal identity or execution grants.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupMachine {
    #[default]
    PlatformDefault,
    Pinned(String),
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralPreferences {
    pub startup_machine: StartupMachine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendShortcut {
    #[default]
    Enter,
    ControlEnter,
}
/// How a run of tool calls is shown: everything, one line per call, or one summary per run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallView {
    Full,
    #[default]
    Minimal,
    Compressed,
}
/// How received thinking is shown: a marker, the thought while it streams, or always.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingView {
    Compressed,
    Compact,
    #[default]
    Full,
}
/// How a codemode call is shown: the tools its script called, or the script itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodemodeCallView {
    Tools,
    #[default]
    Script,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
// Not `deny_unknown_fields`: records saved by older versions still hold settings that no longer exist.
#[serde(default)]
pub struct ChatPreferences {
    pub tool_calls: ToolCallView,
    pub thinking: ThinkingView,
    pub codemode_calls: CodemodeCallView,
    pub send_shortcut: SendShortcut,
    pub paste_attachments: bool,
    pub clipboard_copy: bool,
}
impl Default for ChatPreferences {
    fn default() -> Self {
        Self {
            tool_calls: ToolCallView::default(),
            thinking: ThinkingView::default(),
            codemode_calls: CodemodeCallView::default(),
            send_shortcut: SendShortcut::Enter,
            paste_attachments: true,
            clipboard_copy: true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuietHours {
    pub start_minute: u16,
    pub end_minute: u16,
}
impl QuietHours {
    pub fn contains(self, local_minute: u16) -> bool {
        if local_minute >= 1440 || self.start_minute == self.end_minute {
            return false;
        }
        if self.start_minute < self.end_minute {
            local_minute >= self.start_minute && local_minute < self.end_minute
        } else {
            local_minute >= self.start_minute || local_minute < self.end_minute
        }
    }
    pub fn valid(self) -> bool {
        self.start_minute < 1440 && self.end_minute < 1440 && self.start_minute != self.end_minute
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationPreferences {
    pub completion: bool,
    #[serde(default = "on")]
    pub bot_ask: bool,
    pub question: bool,
    pub failure: bool,
    pub schedule: bool,
    pub quota: bool,
    pub reset_expiry: bool,
    pub sound: bool,
    pub quiet_hours: Option<QuietHours>,
}
impl Default for NotificationPreferences {
    // Settings do not request native notification permission.
    fn default() -> Self {
        Self {
            completion: false,
            bot_ask: on(),
            question: false,
            failure: false,
            schedule: false,
            quota: false,
            reset_expiry: false,
            sound: false,
            quiet_hours: None,
        }
    }
}
fn on() -> bool {
    true
}

impl NotificationPreferences {
    pub fn enabled(self, kind: NotificationKind) -> bool {
        match kind {
            NotificationKind::Completion => self.completion,
            NotificationKind::BotAsk => self.bot_ask,
            NotificationKind::Question | NotificationKind::SignIn => self.question,
            NotificationKind::Failure => self.failure,
            NotificationKind::Schedule => self.schedule,
            NotificationKind::LowQuota | NotificationKind::ExhaustedQuota => self.quota,
            NotificationKind::ResetExpiry => self.reset_expiry,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    Completion,
    BotAsk,
    Question,
    SignIn,
    Failure,
    Schedule,
    LowQuota,
    ExhaustedQuota,
    ResetExpiry,
}
impl NotificationKind {
    pub const fn needs_you(self) -> bool {
        matches!(self, Self::BotAsk | Self::Question | Self::SignIn)
    }

    /// No prompt, transcript, credential, external payload or provider-private body.
    pub fn message(self) -> &'static str {
        match self {
            Self::Completion => "A run finished.",
            Self::BotAsk => "A bot needs your OK",
            Self::Question => "Agent has a question",
            Self::SignIn => "An account needs you to sign in.",
            Self::Failure => "A run failed.",
            Self::Schedule => "A scheduled prompt has a new result.",
            Self::LowQuota => "A provider reported low quota.",
            Self::ExhaustedQuota => "A provider reported exhausted quota.",
            Self::ResetExpiry => "A reported reset benefit is nearing expiry.",
        }
    }
}
/// Only the committed, authorized event publisher may construct/feed this fact.
/// A stream EOF, elapsed countdown or assistant prose is not this fact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommittedNotification {
    pub event_id: String,
    pub cursor: u64,
    pub kind: NotificationKind,
}

impl CommittedNotification {
    pub fn enabled(&self, prefs: NotificationPreferences) -> bool {
        prefs.enabled(self.kind)
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DevicePreferences {
    pub revision: u64,
    pub general: GeneralPreferences,
    pub chat: ChatPreferences,
    pub notifications: NotificationPreferences,
}
impl DevicePreferences {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.notifications.quiet_hours.is_some_and(|q| !q.valid()) {
            return Err("Choose distinct quiet-hour times within one day.");
        }
        if let StartupMachine::Pinned(id) = &self.general.startup_machine {
            if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
                return Err("Choose an existing verified machine.");
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quiet_hours_wrap_midnight_and_have_half_open_boundaries() {
        let q = QuietHours {
            start_minute: 1320,
            end_minute: 420,
        };
        assert!(!q.contains(1319));
        assert!(q.contains(1320));
        assert!(q.contains(0));
        assert!(q.contains(419));
        assert!(!q.contains(420));
        assert!(!q.contains(1440));
        assert!(!QuietHours {
            start_minute: 1,
            end_minute: 1
        }
        .valid());
    }
    #[test]
    fn absent_records_use_notification_defaults() {
        let value: DevicePreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(value, DevicePreferences::default());
        assert!(!value.notifications.sound);
        assert!(value.notifications.enabled(NotificationKind::BotAsk));
        for kind in [
            NotificationKind::Completion,
            NotificationKind::Question,
            NotificationKind::Failure,
            NotificationKind::Schedule,
            NotificationKind::LowQuota,
            NotificationKind::ExhaustedQuota,
            NotificationKind::ResetExpiry,
        ] {
            assert!(!value.notifications.enabled(kind));
        }
        assert!(serde_json::from_str::<DevicePreferences>(r#"{"principal_id":"owner"}"#).is_err());
    }
    #[test]
    fn bot_ask_choice_round_trips() {
        for enabled in [true, false] {
            let raw = format!(r#"{{"notifications":{{"bot_ask":{enabled},"question":true}}}}"#);
            let loaded: DevicePreferences = serde_json::from_str(&raw).unwrap();
            assert_eq!(
                loaded.notifications.enabled(NotificationKind::BotAsk),
                enabled
            );
            assert!(loaded.notifications.enabled(NotificationKind::Question));
            let saved = serde_json::to_value(&loaded).unwrap();
            assert_eq!(saved["notifications"]["bot_ask"], enabled);
            assert_eq!(
                serde_json::from_value::<DevicePreferences>(saved).unwrap(),
                loaded
            );
        }
    }

    #[test]
    fn chat_views_default_and_round_trip_in_snake_case() {
        let value: DevicePreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(value.chat.tool_calls, ToolCallView::Minimal);
        assert_eq!(value.chat.thinking, ThinkingView::Full);
        assert_eq!(value.chat.codemode_calls, CodemodeCallView::Script);
        let saved: DevicePreferences = serde_json::from_str(
            r#"{"chat":{"tool_calls":"compressed","thinking":"compact","codemode_calls":"tools"}}"#,
        )
        .unwrap();
        assert_eq!(saved.chat.tool_calls, ToolCallView::Compressed);
        assert_eq!(saved.chat.thinking, ThinkingView::Compact);
        assert_eq!(saved.chat.codemode_calls, CodemodeCallView::Tools);
        assert!(saved.chat.send_shortcut == SendShortcut::Enter && saved.chat.clipboard_copy);
    }
    #[test]
    fn a_record_with_unknown_chat_fields_still_loads() {
        let mut saved = serde_json::to_value(DevicePreferences::default()).unwrap();
        saved["chat"]["setting_from_an_older_version"] = "compact".into();
        saved["chat"]["send_shortcut"] = "control_enter".into();
        let value: DevicePreferences = serde_json::from_str(&saved.to_string()).unwrap();
        assert_eq!(value.chat.send_shortcut, SendShortcut::ControlEnter);
        assert!(value.validate().is_ok());
    }
}

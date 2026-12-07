//! Saved ordinary-chat limits, explicitly chosen by the machine administrator.
//! These values are policy inputs, not caller-supplied execution authority.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryChatBudget {
    /// All physical model attempts in this root, including workers/compaction.
    pub model_attempts: u32,
    /// Tools and hooks share this original root counter. Zero allows no tools.
    pub tool_calls: u32,
    /// Maximum elapsed time from accepted work, never reset by reconnect/retry.
    pub elapsed_seconds: u32,
}
impl OrdinaryChatBudget {
    pub const MINIMUM: Self = Self {
        model_attempts: 1,
        tool_calls: 0,
        elapsed_seconds: 1,
    };

    /// What a chat gets when the user has saved no limits: the largest values the
    /// fields hold, so a fresh install can chat without a setup step.
    pub const UNLIMITED: Self = Self {
        model_attempts: u32::MAX,
        tool_calls: u32::MAX,
        elapsed_seconds: u32::MAX,
    };

    pub fn valid(self) -> bool {
        self.model_attempts >= Self::MINIMUM.model_attempts
            && self.elapsed_seconds >= Self::MINIMUM.elapsed_seconds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_tools_is_explicit_and_no_saved_limits_is_valid_and_unlimited() {
        assert!(OrdinaryChatBudget::UNLIMITED.valid());
        assert!(crate::configuration::AppPreferences::default()
            .chat_budget
            .is_none());
        assert!(OrdinaryChatBudget {
            model_attempts: 1,
            tool_calls: 0,
            elapsed_seconds: 1
        }
        .valid());
        assert!(!OrdinaryChatBudget {
            model_attempts: 0,
            tool_calls: 99,
            elapsed_seconds: 60
        }
        .valid());
        assert!(!OrdinaryChatBudget {
            model_attempts: 1,
            tool_calls: 1,
            elapsed_seconds: 0
        }
        .valid());
    }
}

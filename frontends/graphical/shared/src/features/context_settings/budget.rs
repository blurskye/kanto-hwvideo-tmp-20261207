//! Ordinary-chat limits kept exactly as saved: no page edits them, but a save
//! sends them back unchanged.
use kanto_contracts::configuration::OrdinaryChatBudget;

pub(super) const ATTEMPTS: (u32, u32) = (
    OrdinaryChatBudget::MINIMUM.model_attempts,
    OrdinaryChatBudget::UNLIMITED.model_attempts,
);
pub(super) const TOOL_CALLS: (u32, u32) = (
    OrdinaryChatBudget::MINIMUM.tool_calls,
    OrdinaryChatBudget::UNLIMITED.tool_calls,
);
pub(super) const ELAPSED: (u32, u32) = (
    OrdinaryChatBudget::MINIMUM.elapsed_seconds,
    OrdinaryChatBudget::UNLIMITED.elapsed_seconds,
);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct BudgetDraft {
    pub selected: bool,
    pub model_attempts: String,
    pub tool_calls: String,
    pub elapsed_seconds: String,
}
impl BudgetDraft {
    pub fn new(saved: Option<OrdinaryChatBudget>) -> Self {
        Self {
            selected: saved.is_some(),
            model_attempts: saved
                .map(|v| v.model_attempts.to_string())
                .unwrap_or_default(),
            tool_calls: saved.map(|v| v.tool_calls.to_string()).unwrap_or_default(),
            elapsed_seconds: saved
                .map(|v| v.elapsed_seconds.to_string())
                .unwrap_or_default(),
        }
    }
    pub fn same_choices(&self, other: &Self) -> bool {
        self.selected == other.selected && (!self.selected || self == other)
    }
    pub fn policy(&self) -> Result<Option<OrdinaryChatBudget>, ()> {
        if !self.selected {
            return Ok(None);
        }
        Ok(Some(OrdinaryChatBudget {
            model_attempts: limit(&self.model_attempts, ATTEMPTS).ok_or(())?,
            tool_calls: limit(&self.tool_calls, TOOL_CALLS).ok_or(())?,
            elapsed_seconds: limit(&self.elapsed_seconds, ELAPSED).ok_or(())?,
        }))
    }
}
pub(super) fn limit(raw: &str, (min, max): (u32, u32)) -> Option<u32> {
    // No sign, whitespace, decimal/exponent, Unicode digit conversion or clamp.
    if raw.is_empty() || !raw.bytes().all(|v| v.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok().filter(|value| (min..=max).contains(value))
}

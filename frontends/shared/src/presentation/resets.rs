//! Plain wording for banked-reset operations, shared by the GUI and the CLI.
use kanto_contracts::providers::usage::reporting::ResetState;

/// A finished operation no longer holds the account; any other state does.
pub fn is_final(state: ResetState) -> bool {
    matches!(
        state,
        ResetState::NotConsumed | ResetState::RecoveryVerified
    )
}

/// Plain status for an operation. An unknown outcome stays locked until it is checked.
pub fn label(state: ResetState) -> &'static str {
    match state {
        ResetState::Claimed | ResetState::Dispatching => "Reset in progress.",
        ResetState::CheckingOutcome => {
            "Couldn't confirm the result. The account stays locked until checked."
        }
        ResetState::Confirmed => "Reset used. Allowance not confirmed yet.",
        ResetState::NotConsumed => "No reset was used.",
        ResetState::RecoveryVerified => "Reset used. Allowance recovered.",
    }
}

/// Time until a provider's allowance resets, in the notice's short wording.
pub fn resets_in(reset: i64, now: i64) -> String {
    let seconds = reset.saturating_sub(now);
    match seconds {
        ..=0 => "Reset".into(),
        1..=59 => format!("Resets in {seconds}s"),
        60..=3599 => format!("Resets in {}m {}s", seconds / 60, seconds % 60),
        _ => format!("Resets in {}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowance_reset_uses_the_short_countdown() {
        for (seconds, label) in [
            (0, "Reset"),
            (45, "Resets in 45s"),
            (174, "Resets in 2m 54s"),
            (4320, "Resets in 1h 12m"),
        ] {
            assert_eq!(resets_in(seconds, 0), label);
        }
    }

    #[test]
    fn only_settled_operations_release_the_account() {
        assert!(is_final(ResetState::NotConsumed));
        assert!(is_final(ResetState::RecoveryVerified));
        for state in [
            ResetState::Claimed,
            ResetState::Dispatching,
            ResetState::CheckingOutcome,
            ResetState::Confirmed,
        ] {
            assert!(!is_final(state), "{state:?}");
        }
        assert_eq!(label(ResetState::NotConsumed), "No reset was used.");
    }
}

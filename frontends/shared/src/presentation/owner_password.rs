//! The owner password's rules and the words for its refusals. The graphical
//! settings page and the phone bridge both use these, so they say the same thing.

use kanto_contracts::identity::{valid_password_length, PASSWORD_LENGTH_MESSAGE};

/// Shown when the owner's password status cannot be read.
pub const UNREADABLE: &str = "Couldn't check the password. Open this page again to retry.";

/// Why a new password is refused before anything is sent.
pub fn check_new_password(next: &str, repeat: &str) -> Result<(), &'static str> {
    if next != repeat {
        return Err("The new passwords don't match.");
    }
    if !valid_password_length(next) {
        return Err(PASSWORD_LENGTH_MESSAGE);
    }
    Ok(())
}

/// Why the daemon did not save the password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveFailure {
    /// The current password is wrong, or the session has ended.
    WrongCurrent,
    /// Guessing is limited for a while.
    TooManyAttempts,
    /// Only the owner can set the password here.
    NotOwner,
    Other,
}

pub fn save_failure_message(failure: SaveFailure) -> &'static str {
    match failure {
        SaveFailure::WrongCurrent => "The current password is incorrect, or the session has ended.",
        SaveFailure::TooManyAttempts => "Too many attempts. Try again later.",
        SaveFailure::NotOwner => "Only the owner can set a password here.",
        SaveFailure::Other => "Couldn't save the password.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_password_repeats_and_has_ten_to_1024_bytes() {
        assert_eq!(
            check_new_password("abcdefghij", "abcdefghix"),
            Err("The new passwords don't match.")
        );
        assert_eq!(
            check_new_password("short", "short"),
            Err(PASSWORD_LENGTH_MESSAGE)
        );
        let long = "é".repeat(513);
        assert_eq!(
            check_new_password(&long, &long),
            Err(PASSWORD_LENGTH_MESSAGE)
        );
        let ten = "a".repeat(10);
        assert_eq!(check_new_password(&ten, &ten), Ok(()));
        let max = "a".repeat(1024);
        assert_eq!(check_new_password(&max, &max), Ok(()));
    }
}

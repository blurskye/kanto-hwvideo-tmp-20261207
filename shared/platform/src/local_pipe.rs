//! The daemon's private control pipe on Windows. Its name holds 128 random
//! bits and is kept in an owner-only record in the data folder, so only this
//! user can learn it, open it or create a pipe in its place.

/// The data-folder record that names the running daemon's pipe.
pub const RECORD: &str = "daemon.pipe";

const PREFIX: &str = r"\\.\pipe\kanto-";

/// A pipe name from 128 random bits.
pub fn new_name(random: u128) -> String {
    format!("{PREFIX}{random:032x}")
}

/// Only names `new_name` makes: the local pipe prefix and 32 lowercase hex digits.
pub fn valid_name(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_nothing_else_passes() {
        let name = new_name(0x0123_4567_89ab_cdef_0011_2233_4455_6677);
        assert_eq!(name, r"\\.\pipe\kanto-0123456789abcdef0011223344556677");
        assert!(valid_name(&name));
        assert!(valid_name(&new_name(0)));
        assert!(valid_name(&new_name(u128::MAX)));
        for refused in [
            "",
            r"\\.\pipe\kanto-",
            r"\\.\pipe\kanto-0123456789ABCDEF0011223344556677",
            r"\\.\pipe\kanto-0123456789abcdef001122334455667",
            r"\\.\pipe\kanto-0123456789abcdef00112233445566778",
            r"\\server\pipe\kanto-0123456789abcdef0011223344556677",
            r"\\.\pipe\other-0123456789abcdef0011223344556677",
            "0123456789abcdef0011223344556677",
        ] {
            assert!(!valid_name(refused), "accepted {refused:?}");
        }
    }
}

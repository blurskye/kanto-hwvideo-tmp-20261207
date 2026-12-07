//! Shared grammar for caller-supplied operation IDs.

/// An operation ID is 1–128 ASCII letters, digits, dashes or underscores.
pub fn valid(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

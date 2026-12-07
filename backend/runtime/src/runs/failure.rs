//! Why a failed run failed, as people may see it: the first line of its stored
//! error, every secret value masked, kept short. The stored error stays whole.
use crate::credentials::scrub::Scrubber;
use crate::storage::db::Database;

/// Longest reason, in characters.
pub(crate) const REASON_CHARS: usize = 240;
/// Shown for a blank error, or when secret values cannot be read to mask it.
pub(crate) const FALLBACK: &str = "The run failed.";
/// Characters of a stored error read to find its reason. A line this long is
/// cut, after masking, well before the point where the read stopped.
pub(crate) const READ_CHARS: usize = 4000;

/// The secret values to mask. None when they cannot be read; every reason is then the fallback.
pub(crate) async fn scrubber(database: &Database) -> Option<Scrubber> {
    Scrubber::load(database).await.ok()
}

pub(crate) fn reason(scrubber: Option<&Scrubber>, error: Option<&str>) -> String {
    let (Some(scrubber), Some(error)) = (scrubber, error) else {
        return FALLBACK.into();
    };
    // Mask before cutting, so a secret is never split into an unmatched piece.
    let masked = scrubber.redact_output(error);
    masked
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(REASON_CHARS).collect())
        .unwrap_or_else(|| FALLBACK.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_one_short_line_without_secret_values() {
        let secret = "sk-live-0123456789abcdef";
        let scrubber = Scrubber::new([("OPENAI_KEY", secret)]);
        let error = format!("\n  Provider refused key {secret} for this account.\nstack: {secret}");
        let shown = reason(Some(&scrubber), Some(&error));
        assert!(shown.starts_with("Provider refused key "));
        assert!(shown.ends_with(" for this account."));
        assert!(!shown.contains(secret) && !shown.contains("stack"));
        let long = "x".repeat(REASON_CHARS * 2);
        assert_eq!(
            reason(Some(&scrubber), Some(&long)).chars().count(),
            REASON_CHARS
        );
        assert_eq!(reason(Some(&scrubber), Some(" \n\t")), FALLBACK);
        assert_eq!(reason(Some(&scrubber), None), FALLBACK);
        // Without the values to mask, nothing of the error is shown.
        assert_eq!(reason(None, Some(&error)), FALLBACK);
    }
}

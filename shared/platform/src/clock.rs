//! Wall-clock leaf used by shared transport and native frontends.
//!
//! Callers own the unit and failure policy of their own deadlines. A clock
//! before the Unix epoch reads as zero rather than failing an ordering stamp.

/// Seconds since the Unix epoch using the system clock.
pub fn unix_timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_reads_a_plausible_epoch_second() {
        assert!(unix_timestamp() > 1_700_000_000);
    }
}

//! Provider-neutral quota contract.
//!
//! Provider adapters own wire-format parsing and produce this normalized shape.
//! A successful arbitrary JSON response is not quota data until an adapter has
//! validated and translated it.

pub use kanto_contracts::providers::quota::*;

pub fn reset_from_unix_milliseconds(value: i64) -> Option<String> {
    let nanoseconds = i128::from(value).checked_mul(1_000_000)?;
    time::OffsetDateTime::from_unix_timestamp_nanos(nanoseconds)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

pub fn reset_from_unix_seconds(value: i64) -> Option<String> {
    let timestamp = time::OffsetDateTime::from_unix_timestamp(value).ok()?;
    timestamp
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

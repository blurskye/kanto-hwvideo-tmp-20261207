//! Shared display formatting for token counts and provider costs.
//!
//! One implementation for the desktop, mobile and web surfaces; the previous
//! copies had already drifted in their `None` handling.

use kanto_frontend_shared::presentation::relative_time::civil_from_days;

/// Compact token count, e.g. `1.2M`, `12.3K`, `950`.
pub(crate) fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Provider cost; `None` renders an explicit unknown marker rather than `$0`.
pub(crate) fn format_cost(cost: Option<f64>) -> String {
    match cost {
        Some(0.0) => "$0.00".to_owned(),
        Some(cost) if cost < 0.01 => format!("${cost:.4}"),
        Some(cost) => format!("${cost:.2}"),
        None => "—".to_owned(),
    }
}

/// Time in a fixed UTC offset, to the minute, e.g. `2026-10-08 11:41`.
pub(crate) fn local_datetime(unix: i64, offset_minutes: i32) -> String {
    let (year, month, day, hour, minute, _) = local_parts(unix, offset_minutes);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

pub(crate) fn short_date_time(unix: i64, offset_minutes: i32) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, day, hour, minute, _) = local_parts(unix, offset_minutes);
    format!(
        "{} {day}, {}",
        MONTHS[month as usize - 1],
        short_time(hour as u8, minute as u8)
    )
}

/// The month and day in a fixed UTC offset: "Nov 21".
pub(crate) fn month_day(unix: i64, offset_minutes: i32) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, day, ..) = local_parts(unix, offset_minutes);
    format!("{} {day}", MONTHS[month as usize - 1])
}

/// The year in a fixed UTC offset.
pub(crate) fn year(unix: i64, offset_minutes: i32) -> i64 {
    local_parts(unix, offset_minutes).0
}

/// The weekday's name in a fixed UTC offset: "Monday".
pub(crate) fn weekday(unix: i64, offset_minutes: i32) -> &'static str {
    const DAYS: [&str; 7] = [
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
    ];
    // 1970-01-01 was a Thursday.
    DAYS[(unix + i64::from(offset_minutes) * 60)
        .div_euclid(86_400)
        .rem_euclid(7) as usize]
}

pub(crate) fn short_time(hour: u8, minute: u8) -> String {
    let period = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {period}", (hour + 11) % 12 + 1)
}

/// The value a `datetime-local` input shows. It keeps the seconds so the
/// boundary shown is exactly the boundary queried.
pub(crate) fn local_input_value(unix: i64, offset_minutes: i32) -> String {
    let (year, month, day, hour, minute, second) = local_parts(unix, offset_minutes);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

fn local_parts(unix: i64, offset_minutes: i32) -> (i64, i64, i64, i64, i64, i64) {
    let local_seconds = unix.rem_euclid(86_400) + i64::from(offset_minutes) * 60;
    let days = unix.div_euclid(86_400) + local_seconds.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let seconds = local_seconds.rem_euclid(86_400);
    (
        year,
        month,
        day,
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_frontend_shared::presentation::relative_time::parse_local_datetime;

    #[test]
    fn local_datetime_uses_the_fixed_offset() {
        assert_eq!(local_datetime(1_791_459_672, 0), "2026-10-08 11:41");
        assert_eq!(local_datetime(0, 90), "1970-01-01 01:30");
        assert_eq!(local_datetime(0, -60), "1969-12-31 23:00");
    }

    #[test]
    fn input_value_round_trips_to_the_second() {
        let unix = 1_791_459_672;
        assert_eq!(local_input_value(unix, 0), "2026-10-08T11:41:12");
        for offset in [0, 330, -480] {
            let text = local_input_value(unix, offset);
            assert_eq!(parse_local_datetime(&text, offset), Some(unix));
        }
        assert_eq!(parse_local_datetime("1970-01-01T01:30", 90), Some(0));
        assert_eq!(parse_local_datetime("1970-01-01T01:30:15", 90), Some(15));
        assert_eq!(
            parse_local_datetime("10000-01-01T00:00", 0),
            Some(253_402_300_800)
        );
    }

    #[test]
    fn parse_rejects_impossible_and_partial_values() {
        assert_eq!(parse_local_datetime("2026-02-31T00:00", 0), None);
        assert_eq!(parse_local_datetime("2026-13-01T00:00", 0), None);
        assert_eq!(
            parse_local_datetime("9223372036854775807-01-01T00:00", 0),
            None
        );
        assert_eq!(parse_local_datetime("2026-10-08", 0), None);
        assert_eq!(parse_local_datetime("", 0), None);
    }
}

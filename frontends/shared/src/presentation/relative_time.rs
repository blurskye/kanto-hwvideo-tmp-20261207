//! Short relative times for sidebar rows, shared by the wide and phone layouts:
//! 40s, 12m, 3h, 2d, then the date ("Oct 17").

/// Seconds since the Unix epoch of a stored timestamp. Accepts plain seconds,
/// SQLite timestamps in UTC, and timestamps with a fraction or numeric UTC offset.
pub fn parse_timestamp(value: &str) -> Option<i64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse() {
        return Some(seconds);
    }
    let civil = value.get(..19)?;
    if civil.as_bytes()[4] != b'-' {
        return None;
    }
    let local = parse_civil(civil)?;
    let mut suffix = value.get(19..)?;
    if let Some(fraction) = suffix.strip_prefix('.') {
        suffix = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if suffix.len() == fraction.len() {
            return None;
        }
    }
    let offset = match suffix {
        "" | "Z" | "z" => 0,
        _ => {
            if suffix.len() != 6 || suffix.as_bytes()[3] != b':' {
                return None;
            }
            let sign = match suffix.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (hours, minutes) = (number(suffix.get(1..3)?)?, number(suffix.get(4..)?)?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            sign * (hours * 60 + minutes)
        }
    };
    i64::try_from(local - i128::from(offset) * 60).ok()
}

/// Read a datetime-local field in the view's fixed UTC offset.
pub fn parse_local_datetime(value: &str, offset_minutes: i32) -> Option<i64> {
    let local = parse_civil(value.trim())?;
    i64::try_from(local - i128::from(offset_minutes) * 60).ok()
}

fn number(value: &str) -> Option<i64> {
    if value.bytes().all(|b| b.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}

fn parse_civil(value: &str) -> Option<i128> {
    let (year, rest) = value.split_once('-')?;
    let bytes = rest.as_bytes();
    if year.len() < 4
        || !matches!(bytes.len(), 11 | 14)
        || bytes[2] != b'-'
        || !matches!(bytes[5], b' ' | b'T')
        || bytes[8] != b':'
    {
        return None;
    }
    let year = number(year)?;
    let (month, day) = (number(rest.get(..2)?)?, number(rest.get(3..5)?)?);
    let (hour, minute) = (number(rest.get(6..8)?)?, number(rest.get(9..11)?)?);
    let second = if bytes.len() == 14 {
        if bytes[11] != b':' {
            return None;
        }
        number(rest.get(12..)?)?
    } else {
        0
    };
    if year == 0
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(i128::from(days) * 86_400 + i128::from(hour * 3_600 + minute * 60 + second))
}

/// Short relative time for a sidebar row: now, 12m, 3h, 2d, then the date (the mock's
/// `relativeTime`). `at` and `now` are Unix seconds; dates are UTC and future times read as now.
pub fn relative_time(at: Option<i64>, now: i64) -> String {
    let Some(at) = at.filter(|at| *at > 0) else {
        return String::new();
    };
    let seconds = now.saturating_sub(at).max(0);
    if seconds < 60 {
        "now".to_owned()
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3600)
    } else if seconds < 7 * 86_400 {
        format!("{}d", seconds / 86_400)
    } else {
        let (_, month, day) = civil_from_days(at.div_euclid(86_400));
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        format!("{} {day}", MONTHS[(month - 1) as usize])
    }
}

/// The mock's `relativeTime(at, now, { ago: true })` for a sentence: "4m ago"; "now" and dates
/// stay as they are.
pub fn relative_time_ago(at: Option<i64>, now: i64) -> String {
    let short = relative_time(at, now);
    if short.starts_with(|c: char| c.is_ascii_digit()) {
        format!("{short} ago")
    } else {
        short
    }
}

/// How long a run has gone, as one word: 40s, 4m, 2h (the mock's `shortElapsed`).
pub fn short_elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h", seconds / 3600)
    }
}

// Howard Hinnant's civil-date algorithms (proleptic Gregorian, UTC).
fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let year = i128::from(year) - i128::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + i128::from(doy);
    i64::try_from(era * 146_097 + doe - 719_468).ok()
}

/// Proleptic Gregorian year, month and day from days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = i128::from(days) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i128::from(month <= 2);
    (year as i64, month as i64, day as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-11-14 12:00:00 UTC, as in the mock's time.test.ts.
    const NOW: i64 = 1_794_657_600;

    #[test]
    fn relative_times_are_short_and_stop_at_a_week() {
        assert_eq!(relative_time(None, NOW), "");
        assert_eq!(relative_time(Some(NOW - 29), NOW), "now");
        assert_eq!(relative_time(Some(NOW - 12 * 60), NOW), "12m");
        assert_eq!(relative_time(Some(NOW - 13 * 3600), NOW), "13h");
        assert_eq!(relative_time(Some(NOW - 3 * 86_400), NOW), "3d");
        let month_ago = relative_time(Some(NOW - 30 * 86_400), NOW);
        assert!(!month_ago.ends_with('d'), "{month_ago}");
        assert_eq!(month_ago, "Oct 15");
        assert_eq!(relative_time(Some(NOW + 50), NOW), "now");
        // Same UTC fixtures as the phone sidebar tests.
        let midnight = NOW - 7 * 86_400 - 12 * 3600;
        let cutoff = midnight + 7 * 86_400;
        assert_eq!(relative_time(Some(midnight), cutoff - 1), "6d");
        assert_eq!(relative_time(Some(midnight), cutoff), "Nov 7");
        assert_eq!(relative_time(Some(midnight - 1), cutoff), "Nov 6");
    }

    #[test]
    fn a_sentence_says_ago_and_runs_say_how_long() {
        assert_eq!(relative_time_ago(Some(NOW - 4 * 60), NOW), "4m ago");
        assert_eq!(relative_time_ago(Some(NOW - 2 * 86_400), NOW), "2d ago");
        assert_eq!(relative_time_ago(Some(NOW - 10), NOW), "now");
        assert_eq!(relative_time_ago(Some(NOW - 30 * 86_400), NOW), "Oct 15");
        assert_eq!(relative_time_ago(None, NOW), "");
        assert_eq!(short_elapsed(-5), "0s");
        assert_eq!(short_elapsed(59), "59s");
        assert_eq!(short_elapsed(61), "1m");
        assert_eq!(short_elapsed(7_300), "2h");
    }

    #[test]
    fn stored_timestamps_parse_as_utc_seconds() {
        assert_eq!(parse_timestamp("2026-11-14 12:00:00"), Some(NOW));
        assert_eq!(parse_timestamp("2026-11-14T12:00:00.250Z"), Some(NOW));
        assert_eq!(parse_timestamp("2026-11-14T12:00:00z"), Some(NOW));
        assert_eq!(parse_timestamp("1794657600"), Some(NOW));
        assert_eq!(parse_timestamp("1970-01-01 00:00:00"), Some(0));
        assert_eq!(parse_timestamp("2024-02-29 00:00:00"), Some(1_709_164_800));
        assert_eq!(parse_timestamp("2026-11-14T14:30:00+02:30"), Some(NOW));
        for bad in [
            "",
            "yesterday",
            "2026-13-01 00:00:00",
            "2026-02-29 00:00:00",
            "2026-11-14",
            "2026-11-14T12:00:00junk",
            "2026-11-14T12:00:00.Z",
        ] {
            assert_eq!(parse_timestamp(bad), None, "{bad}");
        }
    }
}

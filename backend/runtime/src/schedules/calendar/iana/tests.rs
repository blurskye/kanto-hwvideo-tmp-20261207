use super::*;
use crate::schedules::calendar::{next, resolve_time, FixedCalendar};
use kanto_contracts::schedules::{AmbiguousTime, GapTime, ResolveScheduleTime, ScheduleTiming};

fn date(year: i32, month: u8, day: u8) -> Date {
    Date::from_calendar_date(year, Month::try_from(month).unwrap(), day).unwrap()
}

fn local(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> PrimitiveDateTime {
    date(year, month, day)
        .with_hms(hour, minute, second)
        .unwrap()
}

fn utc(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> i64 {
    local(year, month, day, hour, minute, second)
        .assume_utc()
        .unix_timestamp()
}

fn daily(
    zone: &str,
    hour: u8,
    minute: u8,
    ambiguous: AmbiguousTime,
    gap: GapTime,
) -> ScheduleTiming {
    ScheduleTiming::Daily {
        timezone: zone.into(),
        hour,
        minute,
        ambiguous,
        gap,
    }
}

fn error(result: anyhow::Result<impl std::fmt::Debug>, expected: CalendarError) {
    assert_eq!(
        result.unwrap_err().downcast_ref::<CalendarError>(),
        Some(&expected)
    );
}

#[test]
fn actual_database_support_is_explicit_and_exact() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<IanaCalendar>();
    let calendar: &dyn Calendar = &IanaCalendar;
    for zone in [
        "America/New_York",
        "Australia/Lord_Howe",
        "Pacific/Apia",
        "US/Eastern",
        "Etc/UTC",
    ] {
        assert!(calendar.supports(zone), "{zone}");
    }
    for zone in [
        "",
        "local",
        "America/Nowhere",
        "america/new_york",
        " America/New_York",
        "America/New_York\r\n",
        "UTC+14:01",
        "UTC+01:60",
        "UTC＋01:00",
    ] {
        assert!(!calendar.supports(zone), "{zone:?}");
        error(calendar.date_at(zone, 0), CalendarError::UnknownTimezone);
        error(
            calendar.resolve(zone, local(2026, 1, 1, 0, 0, 0)),
            CalendarError::UnknownTimezone,
        );
    }
}

#[test]
fn new_york_spring_gap_uses_first_valid_instant_not_an_hour_shift() {
    let calendar = IanaCalendar;
    let zone = "America/New_York";
    let end = utc(2026, 3, 8, 7, 0, 0);
    assert_eq!(
        calendar
            .resolve(zone, local(2026, 3, 8, 1, 59, 59))
            .unwrap(),
        LocalResolution::Unique(end - 1)
    );
    for (minute, second) in [(0, 0), (30, 0), (59, 59)] {
        assert_eq!(
            calendar
                .resolve(zone, local(2026, 3, 8, 2, minute, second))
                .unwrap(),
            LocalResolution::Gap { next_valid: end }
        );
    }
    assert_eq!(
        calendar.resolve(zone, local(2026, 3, 8, 3, 0, 0)).unwrap(),
        LocalResolution::Unique(end)
    );
    assert_eq!(calendar.date_at(zone, end).unwrap(), date(2026, 3, 8));
}

#[test]
fn new_york_fall_fold_is_sorted_and_has_two_real_instants() {
    let calendar = IanaCalendar;
    let zone = "America/New_York";
    let earlier = utc(2026, 11, 1, 5, 30, 0);
    let later = utc(2026, 11, 1, 6, 30, 0);
    assert_eq!(
        calendar
            .resolve(zone, local(2026, 11, 1, 1, 30, 0))
            .unwrap(),
        LocalResolution::Ambiguous { earlier, later }
    );
    assert_eq!(later - earlier, 3600);
    assert_eq!(calendar.date_at(zone, earlier).unwrap(), date(2026, 11, 1));
    assert_eq!(calendar.date_at(zone, later).unwrap(), date(2026, 11, 1));
    assert_eq!(
        calendar.resolve(zone, local(2026, 11, 1, 2, 0, 0)).unwrap(),
        LocalResolution::Unique(utc(2026, 11, 1, 7, 0, 0))
    );
}

#[test]
fn lord_howe_has_half_hour_gap_and_fold_not_one_hour_dst() {
    let calendar = IanaCalendar;
    let zone = "Australia/Lord_Howe";
    let end = utc(2026, 10, 3, 15, 30, 0);
    assert_eq!(
        calendar
            .resolve(zone, local(2026, 10, 4, 1, 59, 59))
            .unwrap(),
        LocalResolution::Unique(end - 1)
    );
    for minute in [0, 15, 29] {
        assert_eq!(
            calendar
                .resolve(zone, local(2026, 10, 4, 2, minute, 0))
                .unwrap(),
            LocalResolution::Gap { next_valid: end }
        );
    }
    assert_eq!(
        calendar
            .resolve(zone, local(2026, 10, 4, 2, 30, 0))
            .unwrap(),
        LocalResolution::Unique(end)
    );
    let earlier = utc(2026, 4, 4, 14, 45, 0);
    let later = utc(2026, 4, 4, 15, 15, 0);
    assert_eq!(
        calendar.resolve(zone, local(2026, 4, 5, 1, 45, 0)).unwrap(),
        LocalResolution::Ambiguous { earlier, later }
    );
    assert_eq!(later - earlier, 1800);
}

#[test]
fn apia_skipped_civil_day_resolves_to_database_gap_end() {
    let calendar = IanaCalendar;
    let zone = "Pacific/Apia";
    let end = utc(2011, 12, 30, 10, 0, 0);
    for (hour, minute, second) in [(0, 0, 0), (12, 0, 0), (23, 59, 59)] {
        assert_eq!(
            calendar
                .resolve(zone, local(2011, 12, 30, hour, minute, second))
                .unwrap(),
            LocalResolution::Gap { next_valid: end }
        );
    }
    assert_eq!(calendar.date_at(zone, end - 1).unwrap(), date(2011, 12, 29));
    assert_eq!(calendar.date_at(zone, end).unwrap(), date(2011, 12, 31));
    assert_eq!(
        calendar
            .resolve(zone, local(2011, 12, 31, 0, 0, 0))
            .unwrap(),
        LocalResolution::Unique(end)
    );
}

#[test]
fn unique_dates_use_local_midnight_and_historical_second_offsets() {
    let calendar = IanaCalendar;
    let instant = utc(2026, 1, 1, 0, 0, 0);
    assert_eq!(
        calendar.date_at("America/New_York", instant).unwrap(),
        date(2025, 12, 31)
    );
    assert_eq!(
        calendar.date_at("Asia/Kathmandu", instant).unwrap(),
        date(2026, 1, 1)
    );
    assert_eq!(
        calendar
            .resolve("Asia/Kathmandu", local(2026, 1, 1, 5, 45, 0))
            .unwrap(),
        LocalResolution::Unique(instant)
    );
    // Upstream database example: the historical offset is -01:14:40.
    assert_eq!(
        calendar
            .resolve("America/Danmarkshavn", local(1900, 1, 1, 10, 45, 20))
            .unwrap(),
        LocalResolution::Unique(utc(1900, 1, 1, 12, 0, 0))
    );
}

#[test]
fn fixed_calendar_fallback_keeps_existing_utc_and_offset_semantics() {
    let calendar = IanaCalendar;
    for zone in [
        "UTC",
        "UTC+00:00",
        "UTC-00:00",
        "UTC+05:45",
        "UTC-03:30",
        "UTC+14:00",
        "UTC-14:00",
    ] {
        assert!(calendar.supports(zone));
        for at in [-1, 0, utc(2026, 1, 1, 0, 0, 0)] {
            assert_eq!(
                calendar.date_at(zone, at).unwrap(),
                FixedCalendar.date_at(zone, at).unwrap()
            );
        }
        let wall = date(1969, 12, 31)
            .with_hms_nano(23, 59, 59, 999_999_999)
            .unwrap();
        assert_eq!(
            calendar.resolve(zone, wall).unwrap(),
            FixedCalendar.resolve(zone, wall).unwrap()
        );
    }
}

#[test]
fn chrono_bridge_preserves_subseconds_negative_epoch_and_calendar_dates() {
    let wall = date(1969, 12, 31)
        .with_hms_nano(23, 59, 59, 999_999_999)
        .unwrap();
    let converted = to_chrono_local(wall).unwrap();
    assert_eq!(converted.and_utc().timestamp(), -1);
    assert_eq!(converted.and_utc().timestamp_subsec_nanos(), 999_999_999);
    assert_eq!(to_time_date(converted.date()).unwrap(), wall.date());
    assert_eq!(
        IanaCalendar.resolve("Etc/UTC", wall).unwrap(),
        LocalResolution::Unique(-1)
    );
    for (year, month, day) in [(-4, 2, 29), (0, 2, 29), (2000, 2, 29), (2026, 12, 31)] {
        let wall = local(year, month, day, 9, 45, 12);
        assert_eq!(
            to_time_date(to_chrono_local(wall).unwrap().date()).unwrap(),
            wall.date()
        );
        assert_eq!(
            IanaCalendar.resolve("Etc/UTC", wall).unwrap(),
            LocalResolution::Unique(wall.assume_utc().unix_timestamp())
        );
    }
}

#[test]
fn integer_and_calendar_range_overflows_are_errors_not_panics_or_gaps() {
    let calendar = IanaCalendar;
    for at in [i64::MIN, i64::MAX] {
        for zone in [
            "UTC",
            "UTC+14:00",
            "UTC-14:00",
            "America/New_York",
            "Pacific/Apia",
        ] {
            error(calendar.date_at(zone, at), CalendarError::OutOfRange);
        }
    }
    let min = Date::MIN.midnight();
    let max = Date::MAX.with_hms(23, 59, 59).unwrap();
    error(
        calendar.date_at("UTC-14:00", min.assume_utc().unix_timestamp()),
        CalendarError::OutOfRange,
    );
    error(
        calendar.date_at("UTC+14:00", max.assume_utc().unix_timestamp()),
        CalendarError::OutOfRange,
    );
    error(
        calendar.resolve("UTC+14:00", min),
        CalendarError::OutOfRange,
    );
    error(
        calendar.resolve("UTC-14:00", max),
        CalendarError::OutOfRange,
    );
    error(
        calendar.resolve("Etc/GMT-14", min),
        CalendarError::OutOfRange,
    );
    error(
        calendar.resolve("Etc/GMT+12", max),
        CalendarError::OutOfRange,
    );
    // Test the intersection even if time's large-dates feature is enabled.
    let lower = min
        .assume_utc()
        .unix_timestamp()
        .max(DateTime::<Utc>::MIN_UTC.timestamp());
    let upper = max
        .assume_utc()
        .unix_timestamp()
        .min(DateTime::<Utc>::MAX_UTC.timestamp());
    error(
        calendar.date_at("Etc/GMT+12", lower),
        CalendarError::OutOfRange,
    );
    error(
        calendar.date_at("Etc/GMT-14", upper),
        CalendarError::OutOfRange,
    );
    assert_eq!(
        calendar
            .date_at("UTC", min.assume_utc().unix_timestamp())
            .unwrap(),
        Date::MIN
    );
    assert_eq!(
        calendar
            .date_at("UTC", max.assume_utc().unix_timestamp())
            .unwrap(),
        Date::MAX
    );
}

#[test]
fn invalid_civil_dates_and_times_fail_at_existing_parse_boundary() {
    for value in [
        "2026-02-30T09:00",
        "2026-02-29T09:00",
        "2026-13-01T09:00",
        "2026-01-01T24:00",
        "2026-01-01T09:60",
        "2026-01-01T9:00",
        "２０２６-01-01T09:00",
        "2026-01-01T09:00\r\n",
    ] {
        let request = ResolveScheduleTime {
            local_datetime: value.into(),
            timezone: "America/New_York".into(),
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        assert!(resolve_time(&IanaCalendar, &request).is_err(), "{value:?}");
    }
}

#[test]
fn existing_local_time_form_applies_explicit_gap_and_fold_policy() {
    let mut request = ResolveScheduleTime {
        local_datetime: "2026-03-08T02:30".into(),
        timezone: "America/New_York".into(),
        ambiguous: AmbiguousTime::Earlier,
        gap: GapTime::Skip,
    };
    assert_eq!(resolve_time(&IanaCalendar, &request).unwrap(), None);
    request.gap = GapTime::NextValid;
    assert_eq!(
        resolve_time(&IanaCalendar, &request).unwrap(),
        Some(utc(2026, 3, 8, 7, 0, 0))
    );
    request.local_datetime = "2026-11-01T01:30".into();
    assert_eq!(
        resolve_time(&IanaCalendar, &request).unwrap(),
        Some(utc(2026, 11, 1, 5, 30, 0))
    );
    request.ambiguous = AmbiguousTime::Later;
    assert_eq!(
        resolve_time(&IanaCalendar, &request).unwrap(),
        Some(utc(2026, 11, 1, 6, 30, 0))
    );
}

#[test]
fn existing_next_occurrence_uses_real_gap_policy_and_only_selected_fold() {
    let gap = daily(
        "America/New_York",
        2,
        30,
        AmbiguousTime::Earlier,
        GapTime::NextValid,
    );
    let before_gap = utc(2026, 3, 8, 6, 59, 59);
    assert_eq!(
        next(&IanaCalendar, &gap, before_gap).unwrap(),
        Some(utc(2026, 3, 8, 7, 0, 0))
    );
    let skip = daily(
        "America/New_York",
        2,
        30,
        AmbiguousTime::Earlier,
        GapTime::Skip,
    );
    assert_eq!(
        next(&IanaCalendar, &skip, before_gap).unwrap(),
        Some(utc(2026, 3, 9, 6, 30, 0))
    );
    let earlier = utc(2026, 11, 1, 5, 30, 0);
    let later = utc(2026, 11, 1, 6, 30, 0);
    let early_policy = daily(
        "America/New_York",
        1,
        30,
        AmbiguousTime::Earlier,
        GapTime::Skip,
    );
    let late_policy = daily(
        "America/New_York",
        1,
        30,
        AmbiguousTime::Later,
        GapTime::Skip,
    );
    assert_eq!(
        next(&IanaCalendar, &early_policy, earlier - 1).unwrap(),
        Some(earlier)
    );
    assert_eq!(
        next(&IanaCalendar, &early_policy, earlier).unwrap(),
        Some(utc(2026, 11, 2, 6, 30, 0))
    );
    assert_eq!(
        next(&IanaCalendar, &late_policy, earlier).unwrap(),
        Some(later)
    );
    assert_eq!(
        next(&IanaCalendar, &late_policy, later).unwrap(),
        Some(utc(2026, 11, 2, 6, 30, 0))
    );
}

#[test]
fn existing_next_occurrence_crosses_skipped_day_without_duplicate_gap_end() {
    let before = utc(2011, 12, 30, 0, 0, 0); // Dec 29, 14:00 in Apia.
    let shifted = daily(
        "Pacific/Apia",
        12,
        0,
        AmbiguousTime::Earlier,
        GapTime::NextValid,
    );
    let skip = daily("Pacific/Apia", 12, 0, AmbiguousTime::Earlier, GapTime::Skip);
    let gap_end = utc(2011, 12, 30, 10, 0, 0);
    let following_noon = utc(2011, 12, 30, 22, 0, 0);
    assert_eq!(
        next(&IanaCalendar, &shifted, before).unwrap(),
        Some(gap_end)
    );
    assert_eq!(
        next(&IanaCalendar, &skip, before).unwrap(),
        Some(following_noon)
    );
    assert_eq!(
        next(&IanaCalendar, &shifted, gap_end).unwrap(),
        Some(following_noon)
    );
}

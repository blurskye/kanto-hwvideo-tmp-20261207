//! Wall-clock occurrence calculation. No process-local timezone or guessed DST.
pub mod iana;

use kanto_contracts::schedules::*;
use time::{Date, PrimitiveDateTime, Time, UtcOffset};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalResolution {
    Unique(i64),
    Ambiguous { earlier: i64, later: i64 },
    Gap { next_valid: i64 },
}
/// A narrow timezone database seam, not another scheduler. The installation
/// supplies one implementation. IANA support requires an actual timezone crate.
pub trait Calendar: Send + Sync {
    fn date_at(&self, timezone: &str, at: i64) -> anyhow::Result<Date>;
    fn resolve(&self, timezone: &str, local: PrimitiveDateTime) -> anyhow::Result<LocalResolution>;
    fn supports(&self, timezone: &str) -> bool;
}
pub struct FixedCalendar;
impl Calendar for FixedCalendar {
    fn date_at(&self, timezone: &str, at: i64) -> anyhow::Result<Date> {
        Ok(fixed_date_at(offset(timezone)?, at)?)
    }
    fn resolve(&self, timezone: &str, local: PrimitiveDateTime) -> anyhow::Result<LocalResolution> {
        Ok(resolve_fixed(offset(timezone)?, local)?)
    }
    fn supports(&self, timezone: &str) -> bool {
        offset(timezone).is_ok()
    }
}
fn fixed_date_at(offset: UtcOffset, at: i64) -> Result<Date, iana::CalendarError> {
    Ok(iana::checked_timestamp(at)?
        .checked_to_offset(offset)
        .ok_or(iana::CalendarError::OutOfRange)?
        .date())
}

fn resolve_fixed(
    offset: UtcOffset,
    local: PrimitiveDateTime,
) -> Result<LocalResolution, iana::CalendarError> {
    let at = local
        .assume_utc()
        .unix_timestamp()
        .checked_sub(i64::from(offset.whole_seconds()))
        .ok_or(iana::CalendarError::OutOfRange)?;
    iana::checked_timestamp(at)?;
    Ok(LocalResolution::Unique(at))
}

fn offset(zone: &str) -> anyhow::Result<UtcOffset> {
    if zone == "UTC" {
        return Ok(UtcOffset::UTC);
    }
    let bytes = zone.as_bytes();
    anyhow::ensure!(bytes.len() == 9 && &bytes[..3] == b"UTC" && matches!(bytes[3], b'+' | b'-') && bytes[6] == b':'
        && [bytes[4],bytes[5],bytes[7],bytes[8]].iter().all(u8::is_ascii_digit),
        "IANA timezones require the installation's timezone database; use UTC or UTC±HH:MM meanwhile.");
    let hours = ((bytes[4] - b'0') * 10 + bytes[5] - b'0') as i8;
    let minutes = ((bytes[7] - b'0') * 10 + bytes[8] - b'0') as i8;
    anyhow::ensure!(
        hours <= 14 && minutes < 60 && (hours < 14 || minutes == 0),
        "Invalid fixed timezone offset."
    );
    let sign = if bytes[3] == b'-' { -1 } else { 1 };
    Ok(UtcOffset::from_hms(hours * sign, minutes * sign, 0)?)
}
/// A second week allows a selected day to be skipped by a civil-time gap.
const WALL_TIME_SEARCH_DAYS: usize = 15;

fn selected_day(days: &[ScheduleWeekday], date: Date) -> bool {
    use ScheduleWeekday::*;
    let weekday = match date.weekday() {
        time::Weekday::Monday => Monday,
        time::Weekday::Tuesday => Tuesday,
        time::Weekday::Wednesday => Wednesday,
        time::Weekday::Thursday => Thursday,
        time::Weekday::Friday => Friday,
        time::Weekday::Saturday => Saturday,
        time::Weekday::Sunday => Sunday,
    };
    days.is_empty() || days.contains(&weekday)
}

fn wall_time_at(
    calendar: &dyn Calendar,
    timing: &ScheduleTiming,
    date: Date,
) -> anyhow::Result<Option<i64>> {
    let (timezone, hour, minute, ambiguous, gap) = match timing {
        ScheduleTiming::Weekly { days, .. } if !selected_day(days, date) => return Ok(None),
        ScheduleTiming::Daily {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
        }
        | ScheduleTiming::Weekly {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
            ..
        } => (timezone, hour, minute, ambiguous, gap),
        _ => anyhow::bail!("Not a wall-clock schedule."),
    };
    let local = PrimitiveDateTime::new(date, Time::from_hms(*hour, *minute, 0)?);
    select_local_time(calendar.resolve(timezone, local)?, *ambiguous, *gap)
}

fn select_local_time(
    resolved: LocalResolution,
    ambiguous: AmbiguousTime,
    gap: GapTime,
) -> anyhow::Result<Option<i64>> {
    Ok(match resolved {
        LocalResolution::Unique(at) => Some(at),
        LocalResolution::Ambiguous { earlier, later } => {
            anyhow::ensure!(earlier < later, "Invalid ambiguous timezone observation.");
            Some(match ambiguous {
                AmbiguousTime::Earlier => earlier,
                AmbiguousTime::Later => later,
            })
        }
        LocalResolution::Gap { next_valid } => match gap {
            GapTime::Skip => None,
            GapTime::NextValid => Some(next_valid),
        },
    })
}
pub fn next(
    calendar: &dyn Calendar,
    timing: &ScheduleTiming,
    after: i64,
) -> anyhow::Result<Option<i64>> {
    if let ScheduleTiming::Once { at, .. } = timing {
        return Ok((*at > after).then_some(*at));
    }
    let timezone = match timing {
        ScheduleTiming::Daily { timezone, .. } | ScheduleTiming::Weekly { timezone, .. } => {
            timezone
        }
        _ => return Ok(None),
    };
    let mut date = calendar.date_at(timezone, after)?;
    // Bounded search accommodates skipped civil days without a years-long loop.
    for _ in 0..WALL_TIME_SEARCH_DAYS {
        if let Some(at) = wall_time_at(calendar, timing, date)? {
            if at > after {
                return Ok(Some(at));
            }
        }
        date = date
            .next_day()
            .ok_or_else(|| anyhow::anyhow!("Schedule exceeds calendar range."))?;
    }
    anyhow::bail!("No valid wall-clock occurrence in the bounded timezone horizon.")
}
pub fn resolve_time(
    calendar: &dyn Calendar,
    request: &ResolveScheduleTime,
) -> anyhow::Result<Option<i64>> {
    let text = request.local_datetime.as_bytes();
    anyhow::ensure!(
        text.len() == 16
            && text[4] == b'-'
            && text[7] == b'-'
            && text[10] == b'T'
            && text[13] == b':'
            && text
                .iter()
                .enumerate()
                .all(|(i, b)| matches!(i, 4 | 7 | 10 | 13) || b.is_ascii_digit()),
        "Choose a local date/time as YYYY-MM-DDTHH:MM."
    );
    let number = |start: usize, end: usize| request.local_datetime[start..end].parse::<u16>();
    let year = i32::from(number(0, 4)?);
    let month = time::Month::try_from(u8::try_from(number(5, 7)?)?)?;
    let date = Date::from_calendar_date(year, month, u8::try_from(number(8, 10)?)?)?;
    let local = date.with_hms(
        u8::try_from(number(11, 13)?)?,
        u8::try_from(number(14, 16)?)?,
        0,
    )?;
    select_local_time(
        calendar.resolve(&request.timezone, local)?,
        request.ambiguous,
        request.gap,
    )
}
pub fn first(
    calendar: &dyn Calendar,
    timing: &ScheduleTiming,
    now: i64,
) -> anyhow::Result<Option<i64>> {
    match timing {
        ScheduleTiming::Once { at, .. } => Ok(Some(*at)),
        _ => next(calendar, timing, now),
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct DuePlan {
    pub at: i64,
    pub next: Option<i64>,
    pub omitted: u32,
    pub admit: bool,
}
/// Coalesce downtime without generating a task or assistant turn per missed day.
pub fn due(
    calendar: &dyn Calendar,
    timing: &ScheduleTiming,
    policy: MissedPolicy,
    cursor: i64,
    now: i64,
    online_since: i64,
) -> anyhow::Result<DuePlan> {
    anyhow::ensure!(cursor <= now, "Occurrence is not due.");
    let (latest, omitted) = match timing {
        ScheduleTiming::Daily { timezone, .. } | ScheduleTiming::Weekly { timezone, .. } => {
            let mut date = calendar.date_at(timezone, now)?;
            let old = calendar.date_at(timezone, cursor)?;
            let mut found = None;
            for _ in 0..WALL_TIME_SEARCH_DAYS {
                if let Some(at) = wall_time_at(calendar, timing, date)? {
                    if at <= now && at >= cursor {
                        found = Some(at);
                        break;
                    }
                }
                date = date
                    .previous_day()
                    .ok_or_else(|| anyhow::anyhow!("Schedule exceeds calendar range."))?;
            }
            let latest = found
                .ok_or_else(|| anyhow::anyhow!("Due cursor does not resolve in this timezone."))?;
            let days = u32::try_from((date - old).whole_days().max(0))?;
            let omitted = match timing {
                ScheduleTiming::Weekly { days: selected, .. } => {
                    let tail = (0..days % 7)
                        .filter(|offset| {
                            selected_day(selected, old + time::Duration::days(i64::from(*offset)))
                        })
                        .count() as u32;
                    (days / 7) * selected.len() as u32 + tail
                }
                _ => days,
            };
            (latest, omitted)
        }
        _ => (cursor, 0),
    };
    Ok(DuePlan {
        at: if policy == MissedPolicy::CatchUp || latest >= online_since {
            latest
        } else {
            cursor
        },
        next: next(calendar, timing, now)?,
        omitted,
        admit: policy == MissedPolicy::CatchUp || latest >= online_since,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(year: i32, month: time::Month, day: u8, hour: u8, minute: u8) -> i64 {
        Date::from_calendar_date(year, month, day)
            .unwrap()
            .with_hms(hour, minute, 0)
            .unwrap()
            .assume_utc()
            .unix_timestamp()
    }
    fn daily(zone: &str, hour: u8, minute: u8) -> ScheduleTiming {
        ScheduleTiming::Daily {
            timezone: zone.into(),
            hour,
            minute,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        }
    }
    #[test]
    fn fixed_offset_midnight_exact_boundary_and_no_host_timezone() {
        let now = at(2026, time::Month::January, 1, 0, 0);
        assert_eq!(
            next(&FixedCalendar, &daily("UTC+05:30", 5, 30), now).unwrap(),
            Some(now + 86400)
        );
        assert_eq!(
            next(&FixedCalendar, &daily("UTC-03:30", 21, 0), now).unwrap(),
            Some(now + 1800)
        );
        assert!(!FixedCalendar.supports("America/New_York"));
        for bad in ["UTC+14:01", "UTC+01:60", "local", "UTC+1:00", "UTC＋01:00"] {
            assert!(!FixedCalendar.supports(bad));
        }
    }
    #[test]
    fn local_datetime_conversion_is_backend_timezone_exact_and_validated() {
        let request = ResolveScheduleTime {
            local_datetime: "2026-01-01T05:30".into(),
            timezone: "UTC+05:30".into(),
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        assert_eq!(
            resolve_time(&FixedCalendar, &request).unwrap(),
            Some(at(2026, time::Month::January, 1, 0, 0))
        );
        for local in [
            "2026-02-30T09:00",
            "2026-01-01T24:00",
            "2026-01-01T9:00",
            "２０２６-01-01T09:00",
        ] {
            assert!(resolve_time(
                &FixedCalendar,
                &ResolveScheduleTime {
                    local_datetime: local.into(),
                    ..request.clone()
                }
            )
            .is_err());
        }
    }
    #[test]
    fn missed_skip_latest_and_bounded_coalescing() {
        let cursor = at(2020, time::Month::January, 1, 9, 0);
        let now = at(2026, time::Month::January, 1, 9, 1);
        let timing = daily("UTC", 9, 0);
        let skip = due(
            &FixedCalendar,
            &timing,
            MissedPolicy::Skip,
            cursor,
            now,
            now,
        )
        .unwrap();
        assert!(!skip.admit);
        assert!(skip.omitted > 2000);
        assert_eq!(skip.next, Some(now - 60 + 86400));
        let latest = due(
            &FixedCalendar,
            &timing,
            MissedPolicy::CatchUp,
            cursor,
            now,
            now,
        )
        .unwrap();
        assert!(latest.admit);
        assert_eq!(latest.at, now - 60);
    }
    #[test]
    fn weekly_crosses_week_and_counts_only_selected_days() {
        let monday = at(2026, time::Month::January, 5, 9, 0);
        let timing = ScheduleTiming::Weekly {
            days: vec![ScheduleWeekday::Monday, ScheduleWeekday::Thursday],
            timezone: "UTC".into(),
            hour: 9,
            minute: 0,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        let day = 86_400;
        assert_eq!(
            next(&FixedCalendar, &timing, monday).unwrap(),
            Some(monday + 3 * day)
        );
        let now = monday + 10 * day + 1;
        let plan = due(
            &FixedCalendar,
            &timing,
            MissedPolicy::CatchUp,
            monday,
            now,
            now,
        )
        .unwrap();
        assert_eq!(plan.at, now - 1);
        assert_eq!(plan.omitted, 3);
        assert_eq!(plan.next, Some(monday + 14 * day));
        assert!(
            due(
                &FixedCalendar,
                &timing,
                MissedPolicy::Skip,
                monday,
                now,
                now - day
            )
            .unwrap()
            .admit
        );
    }
    // Synthetic resolver tests policies only; this is NOT IANA-database acceptance.
    struct Dst;
    impl Calendar for Dst {
        fn supports(&self, _: &str) -> bool {
            true
        }
        fn date_at(&self, _: &str, at: i64) -> anyhow::Result<Date> {
            Ok(time::OffsetDateTime::from_unix_timestamp(at)?.date())
        }
        fn resolve(&self, _: &str, local: PrimitiveDateTime) -> anyhow::Result<LocalResolution> {
            let at = local.assume_utc().unix_timestamp();
            Ok(
                if local.date().month() == time::Month::March && local.hour() == 2 {
                    LocalResolution::Gap {
                        next_valid: local
                            .replace_time(Time::from_hms(3, 0, 0)?)
                            .assume_utc()
                            .unix_timestamp(),
                    }
                } else if local.date().month() == time::Month::November && local.hour() == 1 {
                    LocalResolution::Ambiguous {
                        earlier: at,
                        later: at + 3600,
                    }
                } else {
                    LocalResolution::Unique(at)
                },
            )
        }
    }
    #[test]
    fn dst_gap_and_fold_are_explicit_never_duplicate_a_wall_time() {
        let march = Date::from_calendar_date(2026, time::Month::March, 8).unwrap();
        let mut timing = daily("test", 2, 30);
        assert_eq!(wall_time_at(&Dst, &timing, march).unwrap(), None);
        if let ScheduleTiming::Daily { gap, .. } = &mut timing {
            *gap = GapTime::NextValid;
        }
        assert_eq!(
            wall_time_at(&Dst, &timing, march).unwrap(),
            Some(at(2026, time::Month::March, 8, 3, 0))
        );
        let november = Date::from_calendar_date(2026, time::Month::November, 1).unwrap();
        let mut timing = daily("test", 1, 30);
        let earlier = wall_time_at(&Dst, &timing, november).unwrap().unwrap();
        if let ScheduleTiming::Daily { ambiguous, .. } = &mut timing {
            *ambiguous = AmbiguousTime::Later;
        }
        assert_eq!(
            wall_time_at(&Dst, &timing, november).unwrap(),
            Some(earlier + 3600)
        );
    }
}

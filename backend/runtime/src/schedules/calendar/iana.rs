//! The compiled IANA database for the existing scheduled-prompt calendar.
//!
//! No host timezone discovery, timers, storage or execution lives here. The
//! daemon supplies this same calendar to schedule admission and due calculation.
//! `NextValid` is the first instant after a database gap, not a guessed DST
//! duration added to the requested wall time.

use super::{Calendar, LocalResolution};
use chrono::{DateTime, Datelike, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc};
use chrono_tz::{GapInfo, Tz};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime};

/// Safe, typed failures; caller-supplied text is never echoed into diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarError {
    UnknownTimezone,
    OutOfRange,
    UnresolvedLocalTime,
}

impl std::fmt::Display for CalendarError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnknownTimezone => "Unknown timezone. Choose an exact installed IANA name or UTC±HH:MM.",
            Self::OutOfRange => "Date/time is outside the supported calendar range.",
            Self::UnresolvedLocalTime => "The timezone database could not establish this local time or a valid end for its gap.",
        })
    }
}

impl std::error::Error for CalendarError {}

#[derive(Clone, Copy, Debug, Default)]
pub struct IanaCalendar;

impl Calendar for IanaCalendar {
    fn date_at(&self, timezone: &str, at: i64) -> anyhow::Result<Date> {
        if let Ok(offset) = super::offset(timezone) {
            return Ok(super::fixed_date_at(offset, at)?);
        }
        let zone = parse_zone(timezone)?;
        checked_timestamp(at)?;
        let utc = DateTime::<Utc>::from_timestamp(at, 0).ok_or(CalendarError::OutOfRange)?;
        let naive_utc = utc.naive_utc();
        let seconds = zone
            .offset_from_utc_datetime(&naive_utc)
            .fix()
            .local_minus_utc();
        // `DateTime::naive_local` can panic at Chrono's range edges. Use its
        // checked arithmetic instead, then a checked conversion to time::Date.
        let shift =
            chrono::TimeDelta::try_seconds(i64::from(seconds)).ok_or(CalendarError::OutOfRange)?;
        let local = naive_utc
            .checked_add_signed(shift)
            .ok_or(CalendarError::OutOfRange)?;
        Ok(to_time_date(local.date())?)
    }

    fn resolve(&self, timezone: &str, local: PrimitiveDateTime) -> anyhow::Result<LocalResolution> {
        if let Ok(offset) = super::offset(timezone) {
            return Ok(super::resolve_fixed(offset, local)?);
        }
        let zone = parse_zone(timezone)?;
        let local = to_chrono_local(local)?;
        Ok(match zone.from_local_datetime(&local) {
            LocalResult::Single(instant) => LocalResolution::Unique(checked_instant(instant)?),
            LocalResult::Ambiguous(first, second) => {
                let first = checked_instant(first)?;
                let second = checked_instant(second)?;
                let earlier = first.min(second);
                let later = first.max(second);
                if earlier == later {
                    return Err(CalendarError::UnresolvedLocalTime.into());
                }
                LocalResolution::Ambiguous { earlier, later }
            }
            // None can also mean an overflow/resolution failure. Only a real
            // GapInfo with an end establishes the promised next-valid instant.
            LocalResult::None => {
                let end = GapInfo::new(&local, &zone)
                    .and_then(|gap| gap.end)
                    .ok_or(CalendarError::UnresolvedLocalTime)?;
                LocalResolution::Gap {
                    next_valid: checked_instant(end)?,
                }
            }
        })
    }

    fn supports(&self, timezone: &str) -> bool {
        super::offset(timezone).is_ok() || parse_zone(timezone).is_ok()
    }
}

fn parse_zone(name: &str) -> Result<Tz, CalendarError> {
    // Exact saved identity only: no trim, case correction, abbreviation guess,
    // machine-local default or fallback after an unknown name.
    name.parse().map_err(|_| CalendarError::UnknownTimezone)
}

pub(super) fn checked_timestamp(at: i64) -> Result<OffsetDateTime, CalendarError> {
    OffsetDateTime::from_unix_timestamp(at).map_err(|_| CalendarError::OutOfRange)
}

fn checked_instant(instant: DateTime<Tz>) -> Result<i64, CalendarError> {
    // Calendar has second-precision timestamps, matching FixedCalendar. Keep
    // nanoseconds during timezone resolution; timestamp() floors to the second,
    // including before the Unix epoch. No millis/nanos integer multiplication.
    let at = instant.timestamp();
    checked_timestamp(at)?;
    Ok(at)
}

fn to_chrono_local(local: PrimitiveDateTime) -> Result<NaiveDateTime, CalendarError> {
    NaiveDate::from_ymd_opt(local.year(), local.month() as u32, u32::from(local.day()))
        .and_then(|date| {
            date.and_hms_nano_opt(
                u32::from(local.hour()),
                u32::from(local.minute()),
                u32::from(local.second()),
                local.nanosecond(),
            )
        })
        .ok_or(CalendarError::OutOfRange)
}

fn to_time_date(date: NaiveDate) -> Result<Date, CalendarError> {
    let month = u8::try_from(date.month()).map_err(|_| CalendarError::OutOfRange)?;
    let month = Month::try_from(month).map_err(|_| CalendarError::OutOfRange)?;
    let day = u8::try_from(date.day()).map_err(|_| CalendarError::OutOfRange)?;
    Date::from_calendar_date(date.year(), month, day).map_err(|_| CalendarError::OutOfRange)
}

#[cfg(test)]
mod tests;

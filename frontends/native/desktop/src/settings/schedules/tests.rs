use super::*;
use kanto_contracts::schedules::{AmbiguousTime, GapTime};

/// A zone no test machine is set to, so its city always shows.
const AWAY: &str = "Pacific/Chatham";

fn daily(hour: u8, minute: u8) -> ScheduleTiming {
    ScheduleTiming::Daily {
        timezone: AWAY.into(),
        hour,
        minute,
        ambiguous: AmbiguousTime::Later,
        gap: GapTime::Skip,
    }
}

fn weekly(days: Vec<ScheduleWeekday>) -> ScheduleTiming {
    ScheduleTiming::Weekly {
        days,
        timezone: AWAY.into(),
        hour: 18,
        minute: 30,
        ambiguous: AmbiguousTime::Earlier,
        gap: GapTime::Skip,
    }
}

fn view(id: &str, paused: bool, timing: ScheduleTiming, next_at: Option<i64>) -> ScheduleView {
    let mut definition = editor::new_definition();
    definition.paused = paused;
    definition.timing = timing;
    ScheduleView {
        id: id.into(),
        revision: 1,
        definition,
        retired: false,
        next_at,
        last: None,
        support_reason: None,
    }
}

/// Noon on the viewer's day `offset` days from today.
fn noon(offset: i64) -> i64 {
    let day = chrono::Local::now().date_naive() + chrono::Duration::days(offset);
    let noon = day.and_hms_opt(12, 0, 0).unwrap();
    noon.and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp()
}

#[test]
fn schedule_dates_use_the_viewers_day_and_an_unpadded_clock() {
    let day = chrono::NaiveDate::from_ymd_opt(2000, 2, 29).unwrap();
    let at = day.and_hms_opt(9, 4, 0).unwrap();
    assert_eq!(day_and_time(at, day), "Today 9:04");
    assert_eq!(day_and_time(at, day.succ_opt().unwrap()), "Yesterday 9:04");
    assert_eq!(day_and_time(at, day.pred_opt().unwrap()), "Tomorrow 9:04");
    assert_eq!(day_and_time(at, day + chrono::Days::new(2)), "Feb 29 9:04");
}

#[test]
fn timing_reads_as_the_mock_words_it() {
    assert_eq!(timing_label(&daily(9, 5)), "Every day 9:05 Chatham");
    let weekdays = editor::WEEKDAYS.to_vec();
    assert_eq!(timing_label(&weekly(weekdays)), "Weekdays 18:30 Chatham");
    let some = vec![ScheduleWeekday::Wednesday, ScheduleWeekday::Sunday];
    assert_eq!(timing_label(&weekly(some)), "Sun, Wed 18:30 Chatham");
    let all = DAY_NAMES.iter().map(|(day, _)| *day).collect();
    assert_eq!(timing_label(&weekly(all)), "Every day 18:30 Chatham");
    let unset = ScheduleTiming::Once {
        at: 0,
        timezone: AWAY.into(),
    };
    assert_eq!(timing_label(&unset), "Once");
}

#[test]
fn the_local_zone_comes_from_the_zoneinfo_path() {
    let berlin = zone_from_path("/usr/share/zoneinfo/Europe/Berlin");
    assert_eq!(berlin.as_deref(), Some("Europe/Berlin"));
    let mac = zone_from_path("/var/db/timezone/zoneinfo/America/New_York");
    assert_eq!(mac.as_deref(), Some("America/New_York"));
    assert_eq!(zone_from_path("/etc/localtime"), None);
    assert_eq!(zone_from_path("/usr/share/zoneinfo/"), None);
}

#[test]
fn schedules_group_by_their_next_day_then_off() {
    let today = chrono::Local::now().date_naive();
    let mut retired = view("retired", false, daily(9, 0), Some(noon(0)));
    retired.retired = true;
    let schedules = vec![
        view("later", false, daily(9, 0), Some(noon(5))),
        view("today-late", false, daily(9, 0), Some(noon(0) + 3600)),
        view("off", true, daily(9, 0), Some(noon(0))),
        view("tomorrow", false, daily(9, 0), Some(noon(1))),
        view("today", false, daily(9, 0), Some(noon(0))),
        view("never", false, daily(9, 0), None),
        retired,
    ];
    let groups: Vec<(Group, Vec<&str>)> = grouped(&schedules, today)
        .into_iter()
        .map(|(group, rows)| (group, rows.iter().map(|row| row.id.as_str()).collect()))
        .collect();
    assert_eq!(
        groups,
        vec![
            (Group::Today, vec!["today", "today-late"]),
            (Group::Tomorrow, vec!["tomorrow"]),
            (Group::Later, vec!["later", "never"]),
            (Group::Off, vec!["off"]),
        ]
    );
}

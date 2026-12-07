//! Today on this machine: what runs now and what settled, from the run history.
//! Workers fold under the run that started them, so only root runs show.
use kanto_contracts::runs::{
    history::{RunKind, RunRecord},
    RunLifecycleState,
};

/// Translate internal step names that would otherwise read as implementation details.
pub(crate) fn run_step(run: &RunRecord) -> Option<&str> {
    match run.step.as_deref() {
        Some("ask_user") => Some("Waiting for an answer"),
        Some("") | None => None,
        step => step,
    }
}

/// A run that ended because someone stopped it or the machine went away.
pub(crate) fn stopped(run: &RunRecord) -> bool {
    matches!(
        run.status,
        RunLifecycleState::Cancelled | RunLifecycleState::Interrupted
    )
}

fn root(run: &RunRecord) -> bool {
    run.parent_run_id.is_none()
}

/// Root runs still going, the longest-running first.
pub(crate) fn running(runs: &[RunRecord]) -> Vec<RunRecord> {
    let mut rows: Vec<_> = runs
        .iter()
        .filter(|run| root(run) && run.status.is_active())
        .cloned()
        .collect();
    rows.sort_by_key(|run| run.created_at);
    rows
}

/// Root runs that settled during the local calendar day.
fn settled(runs: &[RunRecord], from: i64, to: i64) -> impl Iterator<Item = &RunRecord> {
    runs.iter().filter(move |run| {
        root(run)
            && !run.status.is_active()
            && run.settled_at.is_some_and(|at| at >= from && at < to)
    })
}

/// The Done feed's runs: settled today, failures left to Needs you.
pub(crate) fn finished(runs: &[RunRecord], from: i64, to: i64) -> Vec<RunRecord> {
    let mut rows: Vec<_> = settled(runs, from, to)
        .filter(|run| run.status != RunLifecycleState::Failed)
        .cloned()
        .collect();
    rows.sort_by(|a, b| b.settled_at.cmp(&a.settled_at));
    rows
}

pub(crate) fn failed(runs: &[RunRecord], from: i64, to: i64) -> usize {
    settled(runs, from, to)
        .filter(|run| run.status == RunLifecycleState::Failed)
        .count()
}

#[derive(Clone, Debug, PartialEq)]
enum GroupBy {
    Project(String),
    Bot(String),
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    by: GroupBy,
    pub name: String,
    pub rows: Vec<RunRecord>,
    pub done: usize,
    pub stopped: usize,
}

impl Group {
    pub(crate) fn key(&self) -> String {
        match &self.by {
            GroupBy::Project(id) => format!("project:{id}"),
            GroupBy::Bot(id) => format!("bot:{id}"),
            GroupBy::Other => "other".into(),
        }
    }
}

/// Finished runs by project; a bot's runs without one sit under the bot's name.
/// Biggest group first.
pub(crate) fn groups(
    runs: &[RunRecord],
    project: impl Fn(&str) -> Option<String>,
    bot: impl Fn(&str) -> Option<String>,
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for run in runs {
        let by = if let Some(id) = &run.project_id {
            GroupBy::Project(id.clone())
        } else if let Some(id) = &run.bot_id {
            GroupBy::Bot(id.clone())
        } else {
            GroupBy::Other
        };
        let index = match groups.iter().position(|group| group.by == by) {
            Some(index) => index,
            None => {
                groups.push(Group {
                    by,
                    name: String::new(),
                    rows: Vec::new(),
                    done: 0,
                    stopped: 0,
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[index];
        if stopped(run) {
            group.stopped += 1;
        } else {
            group.done += 1;
        }
        group.rows.push(run.clone());
    }
    for group in &mut groups {
        group.name = match &group.by {
            GroupBy::Project(id) => project(id).unwrap_or_else(|| {
                let bots = || group.rows.iter().filter_map(|run| run.bot_id.as_deref());
                bots()
                    .find_map(&bot)
                    .or_else(|| bots().next().map(str::to_owned))
                    .unwrap_or_else(|| "Other".into())
            }),
            GroupBy::Bot(id) => bot(id).unwrap_or_else(|| id.clone()),
            GroupBy::Other => "Other".into(),
        };
    }
    groups.sort_by(|a, b| b.rows.len().cmp(&a.rows.len()));
    groups
}

/// "2 done, 1 stopped", only the counts that exist.
pub(crate) fn group_counts(group: &Group) -> String {
    counts(&[(group.done, "done"), (group.stopped, "stopped")])
}

/// One line for the day so far; only counts that exist.
pub(crate) fn summary(running: usize, done: usize, stopped: usize, failed: usize) -> String {
    counts(&[
        (running, "running"),
        (done, "done"),
        (stopped, "stopped"),
        (failed, "failed"),
    ])
}

fn counts(parts: &[(usize, &str)]) -> String {
    parts
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A running run's meta line: who runs it, for how long, and its workers.
pub(crate) fn run_meta(run: &RunRecord, agent: &str, now: i64) -> String {
    let who = if run.kind == RunKind::Workflow {
        "Workflow"
    } else {
        agent
    };
    let workers = match run.worker_count {
        0 => String::new(),
        1 => "+1 worker".into(),
        count => format!("+{count} workers"),
    };
    [
        who.to_owned(),
        crate::features::attention::needs::duration(now - run.created_at),
        workers,
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

pub(crate) fn local_clock(at: i64) -> String {
    crate::features::attention::needs::clock(at, crate::platform::clock::utc_offset_minutes(at))
}

/// The Done row's second line.
pub(crate) fn report(run: &RunRecord) -> String {
    if stopped(run) {
        let ran = run.settled_at.unwrap_or(run.created_at) - run.created_at;
        format!(
            "Stopped after {}",
            crate::features::attention::needs::duration(ran)
        )
    } else {
        run.report.clone().unwrap_or_default()
    }
}

/// A running row's end: "5s", "38m", "2h".
pub(crate) fn short_elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h", seconds / 3600)
    }
}

/// How long something took, as the wide dashboard says it: "1h 05m", "5m", "4s".
pub(crate) fn spent(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

/// What a running run is doing: its step, then its subagents.
pub(crate) fn doing(run: &RunRecord) -> String {
    let workers = match run.worker_count {
        0 => String::new(),
        1 => "1 subagent".into(),
        count => format!("{count} subagents"),
    };
    [run_step(run).unwrap_or_default().to_owned(), workers]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A Done row's second line on the wide dashboard.
pub(crate) fn outcome(run: &RunRecord) -> String {
    if stopped(run) {
        let ran = run.settled_at.unwrap_or(run.created_at) - run.created_at;
        format!("Stopped after {}", spent(ran))
    } else {
        run.report.clone().unwrap_or_default()
    }
}

/// "Today 8:00", "Tomorrow 2:00", "Yesterday 9:00", else "Nov 3 9:00".
pub(crate) fn day_and_time(at: i64, now: i64, offset_minutes: i32) -> String {
    use crate::features::attention::needs::{clock, day_start};
    let apart = (day_start(at, offset_minutes) - day_start(now, offset_minutes)).div_euclid(86_400);
    let day = match apart {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        -1 => "Yesterday".to_owned(),
        _ => crate::features::formatting::month_day(at, offset_minutes),
    };
    format!("{day} {}", clock(at, offset_minutes))
}

/// When a schedule runs, in the device's time: "Every day 8:00", "Once on Nov 3 9:00", "After project work".
pub(crate) fn schedule_when(
    timing: &kanto_contracts::schedules::ScheduleTiming,
    next_at: Option<i64>,
    offset_minutes: i32,
) -> String {
    use crate::features::attention::needs::clock;
    use kanto_contracts::schedules::ScheduleTiming;
    match timing {
        ScheduleTiming::Once { at, .. } => format!(
            "Once on {} {}",
            crate::features::formatting::month_day(*at, offset_minutes),
            clock(*at, offset_minutes)
        ),
        ScheduleTiming::Daily { hour, minute, .. } => match next_at {
            Some(at) => format!("Every day {}", clock(at, offset_minutes)),
            None => format!("Every day {hour}:{minute:02}"),
        },
        ScheduleTiming::Weekly {
            days, hour, minute, ..
        } => {
            let time = match next_at {
                Some(at) => clock(at, offset_minutes),
                None => format!("{hour}:{minute:02}"),
            };
            format!("{} {time}", weekdays(days))
        }
    }
}

/// "Every day", "Weekdays", or the short day names in week order: "Mon, Wed".
fn weekdays(days: &[kanto_contracts::schedules::ScheduleWeekday]) -> String {
    use kanto_contracts::schedules::ScheduleWeekday as Day;
    const WEEK: [(Day, &str); 7] = [
        (Day::Monday, "Mon"),
        (Day::Tuesday, "Tue"),
        (Day::Wednesday, "Wed"),
        (Day::Thursday, "Thu"),
        (Day::Friday, "Fri"),
        (Day::Saturday, "Sat"),
        (Day::Sunday, "Sun"),
    ];
    let on: Vec<&str> = WEEK
        .iter()
        .filter(|(day, _)| days.contains(day))
        .map(|(_, name)| *name)
        .collect();
    match on.len() {
        7 => "Every day".into(),
        5 if !days.contains(&Day::Saturday) && !days.contains(&Day::Sunday) => "Weekdays".into(),
        _ => on.join(", "),
    }
}

/// The kind's colour name, as dashboard.css reads it.
pub(crate) const fn kind(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Chat => "chat",
        RunKind::Subagent => "subagent",
        RunKind::Bot => "bot",
        RunKind::Workflow => "workflow",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::history::RunOrigin;

    fn run(id: &str, status: RunLifecycleState, start: i64, end: Option<i64>) -> RunRecord {
        RunRecord {
            run_id: id.into(),
            chat_id: 1,
            parent_run_id: None,
            kind: RunKind::Chat,
            title: id.into(),
            agent_id: None,
            agent_name: None,
            assignment: None,
            model: None,
            project_id: Some("7".into()),
            bot_id: None,
            origin: RunOrigin::Session,
            created_at: start,
            settled_at: end,
            status,
            worker_count: 0,
            step: None,
            report: Some("Lint is clean.".into()),
        }
    }

    #[test]
    fn dashboard_today_splits_running_done_stopped_and_failed() {
        use RunLifecycleState::*;
        let day = 86_400;
        let mut worker = run("worker", Running, day + 5, None);
        worker.parent_run_id = Some("a".into());
        let mut bot = run("bot", Completed, day + 10, Some(day + 20));
        bot.project_id = None;
        bot.bot_id = Some("kanto".into());
        let runs = vec![
            run("a", Running, day + 100, None),
            run("b", Queued, day - 50, None),
            worker,
            run("done", Completed, day + 1, Some(day + 300)),
            run("stop", Cancelled, day, Some(day + 54 * 60)),
            run("fail", Failed, day, Some(day + 60)),
            run("yesterday", Completed, 0, Some(day - 1)),
            bot,
        ];
        let live: Vec<_> = running(&runs).into_iter().map(|run| run.run_id).collect();
        assert_eq!(live, ["b", "a"], "workers fold under their run");
        let done = finished(&runs, day, day + 86_400);
        assert_eq!(
            done.iter()
                .map(|run| run.run_id.as_str())
                .collect::<Vec<_>>(),
            ["stop", "done", "bot"]
        );
        assert_eq!(failed(&runs, day, day + 86_400), 1);
        assert_eq!(report(&done[0]), "Stopped after 54m 00s");
        assert_eq!(report(&done[1]), "Lint is clean.");
        let reversed = run("clock-reversed", Cancelled, day + 1, Some(day));
        assert_eq!(report(&reversed), "Stopped after 0s");
        let grouped = groups(
            &done,
            |id| (id == "7").then(|| "Kanto".to_owned()),
            |id| Some(format!("bot {id}")),
        );
        assert_eq!(grouped[0].name, "Kanto");
        assert_eq!(group_counts(&grouped[0]), "1 done, 1 stopped");
        assert_eq!(grouped[1].name, "bot kanto");
        let mut missing_project = done[2].clone();
        missing_project.project_id = Some("missing".into());
        let mut no_bot = done[1].clone();
        no_bot.project_id.clone_from(&missing_project.project_id);
        let grouped = groups(
            &[no_bot, missing_project],
            |_| None,
            |id| Some(format!("bot {id}")),
        );
        assert_eq!(grouped[0].name, "bot kanto");
        assert_eq!(grouped[0].key(), "project:missing");
        assert_eq!(
            summary(2, 2, 1, 1),
            "2 running, 2 done, 1 stopped, 1 failed"
        );
        assert_eq!(summary(0, 3, 0, 0), "3 done");
    }

    #[test]
    fn dashboard_times_read_short() {
        assert_eq!(short_elapsed(5), "5s");
        assert_eq!(short_elapsed(38 * 60 + 5), "38m");
        assert_eq!(short_elapsed(2 * 3600 + 59), "2h");
        assert_eq!(spent(3900), "1h 05m");
        assert_eq!(spent(300), "5m");
        assert_eq!(spent(4), "4s");
        let day = 86_400;
        assert_eq!(day_and_time(day + 8 * 3600, day + 60, 0), "Today 8:00");
        assert_eq!(day_and_time(2 * day + 2 * 3600, day, 0), "Tomorrow 2:00");
        assert_eq!(day_and_time(9 * 3600, day, 0), "Yesterday 9:00");
        assert_eq!(day_and_time(3 * day + 9 * 3600, day, 0), "Jan 4 9:00");
        // A device an hour ahead of UTC is already in tomorrow at 23:30 UTC.
        assert_eq!(day_and_time(day - 1800, day - 7200, 60), "Tomorrow 0:30");
    }

    #[test]
    fn dashboard_schedule_when_reads_like_the_mock() {
        use kanto_contracts::schedules::{AmbiguousTime, GapTime, ScheduleTiming};
        let daily = ScheduleTiming::Daily {
            timezone: "UTC".into(),
            hour: 8,
            minute: 0,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        assert_eq!(schedule_when(&daily, Some(8 * 3600), 60), "Every day 9:00");
        assert_eq!(schedule_when(&daily, None, 0), "Every day 8:00");
        let once = ScheduleTiming::Once {
            at: 2 * 86_400 + 9 * 3600,
            timezone: "UTC".into(),
        };
        assert_eq!(schedule_when(&once, None, 0), "Once on Jan 3 9:00");
        use kanto_contracts::schedules::ScheduleWeekday as Day;
        let weekly = |days: Vec<Day>| ScheduleTiming::Weekly {
            days,
            timezone: "UTC".into(),
            hour: 8,
            minute: 0,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        assert_eq!(
            schedule_when(&weekly(vec![Day::Wednesday, Day::Monday]), None, 0),
            "Mon, Wed 8:00"
        );
        assert_eq!(
            schedule_when(
                &weekly(vec![
                    Day::Monday,
                    Day::Tuesday,
                    Day::Wednesday,
                    Day::Thursday,
                    Day::Friday
                ]),
                Some(8 * 3600),
                60
            ),
            "Weekdays 9:00"
        );
    }

    #[test]
    fn dashboard_rows_say_what_runs_and_how_it_ended() {
        let mut live = run("a", RunLifecycleState::Running, 0, None);
        assert_eq!(doing(&live), "");
        live.step = Some("ask_user".into());
        live.worker_count = 2;
        assert_eq!(doing(&live), "Waiting for an answer · 2 subagents");
        live.step = None;
        live.worker_count = 1;
        assert_eq!(doing(&live), "1 subagent");
        let stop = run("stop", RunLifecycleState::Cancelled, 0, Some(54 * 60));
        assert_eq!(outcome(&stop), "Stopped after 54m");
        let done = run("done", RunLifecycleState::Completed, 0, Some(5));
        assert_eq!(outcome(&done), "Lint is clean.");
    }

    #[test]
    fn dashboard_running_meta_names_agent_time_and_workers() {
        let mut live = run("a", RunLifecycleState::Running, 0, None);
        live.worker_count = 2;
        assert_eq!(
            run_meta(&live, "Sisyphus", 38 * 60 + 5),
            "Sisyphus · 38m 05s · +2 workers"
        );
        live.kind = RunKind::Workflow;
        live.worker_count = 1;
        assert_eq!(run_meta(&live, "", 4), "Workflow · 4s · +1 worker");
    }
}

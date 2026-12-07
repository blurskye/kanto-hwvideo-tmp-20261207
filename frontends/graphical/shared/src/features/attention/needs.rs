//! Names and times the Needs you rows use: who a row is about, and when
//! something happened, in the app's one way of saying it.
use kanto_contracts::runs::questions::PendingQuestion;
use std::collections::BTreeMap;

/// Names the rows refer to by id, gathered by the caller from what it has loaded.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Names {
    pub bots: BTreeMap<String, String>,
    /// Project names by directory id and by saved project id.
    pub projects: BTreeMap<String, String>,
    /// Agent ID and display name by run ID.
    pub agents: BTreeMap<String, (String, String)>,
    pub chats: BTreeMap<i64, String>,
    /// Provider id and account label, by account id.
    pub accounts: BTreeMap<String, (String, String)>,
    /// A connection's service name ("Telegram"), by connection id.
    pub services: BTreeMap<String, String>,
    pub now: i64,
    pub offset_minutes: i32,
}

impl Names {
    pub(crate) fn project(&self, id: Option<&str>) -> String {
        id.and_then(|id| self.projects.get(id))
            .cloned()
            .unwrap_or_default()
    }
    pub(super) fn bot(&self, id: Option<&str>) -> Option<String> {
        id.map(|id| self.bots.get(id).cloned().unwrap_or_else(|| id.to_owned()))
    }
    pub(super) fn account(&self, id: &str) -> (String, String, Option<&'static str>) {
        match self.accounts.get(id) {
            Some((provider, label)) => {
                let found = kanto_contracts::providers::inventory::find_provider(provider);
                (
                    found.map_or_else(|| provider.clone(), |p| p.label.to_owned()),
                    label.clone(),
                    found.map(|p| p.logo_svg),
                )
            }
            None => ("Account".into(), String::new(), None),
        }
    }
}

/// The bot's name, else the agent that ran the run, else the chat.
pub(super) fn who(bot: Option<String>, question: &PendingQuestion, names: &Names) -> String {
    bot.or_else(|| {
        names
            .agents
            .get(&question.run_id)
            .map(|(_, name)| name.clone())
    })
    .or_else(|| names.chats.get(&question.chat_id).cloned())
    .unwrap_or_else(|| "Agent".into())
}

pub(super) fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn join(provider: &str, account: &str) -> String {
    [provider, account]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) const DAY: i64 = 86_400;

// The range of Unix seconds representable as years 0001–9999.
pub(super) fn known_time(at: i64) -> bool {
    (-62_135_596_800..=253_402_300_799).contains(&at)
}

/// How long something has waited, in this device's time: "now", "4m", "2h", "3d", then "Nov 21".
pub(crate) fn age(at: i64, now: i64) -> String {
    relative(at, now, crate::platform::clock::utc_offset_minutes(at))
}

/// "age" said as the mock's list rows say it: "4m ago", "2h ago", "now", "Nov 21".
pub(crate) fn ago(at: i64, now: i64) -> String {
    let age = age(at, now);
    if age.starts_with(|c: char| c.is_ascii_digit()) && age.ends_with(['m', 'h', 'd']) {
        format!("{age} ago")
    } else {
        age
    }
}

/// Now (unix seconds) for rows that say how long a run has gone: it moves
/// every second while the youngest run is under a minute old, else every
/// minute, as the mock's place lists tick. "youngest" is read on each tick.
pub(crate) fn use_run_clock(youngest: impl Fn() -> Option<i64> + 'static) -> i64 {
    use dioxus::prelude::*;
    let mut now = use_signal(crate::platform::clock::now_seconds);
    let youngest = use_hook(move || std::rc::Rc::new(youngest));
    use_future(move || {
        let youngest = youngest.clone();
        async move {
            loop {
                futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
                let at = crate::platform::clock::now_seconds();
                let fast = (*youngest)().is_some_and(|since| at - since < 61);
                if fast || at - *now.peek() >= 60 {
                    now.set(at);
                }
            }
        }
    });
    now()
}

/// A running row's when: "Running · 2m" from its start, else "Running".
pub(crate) fn running_for(since: Option<i64>, now: i64) -> String {
    since.map_or_else(
        || "Running".to_owned(),
        |since| {
            format!(
                "Running · {}",
                crate::features::workspace::dashboard::today::short_elapsed(now - since)
            )
        },
    )
}

/// The one way the app says when something happened or will: "now", "4m", "2h",
/// "3d", then the date ("Nov 21") from a week away. A time ahead reads "in 4m".
pub(crate) fn relative(at: i64, now: i64, offset_minutes: i32) -> String {
    if !known_time(at) || !known_time(now) {
        return "Unknown".into();
    }
    let gap = (now - at).abs();
    if gap < 60 {
        return "now".into();
    }
    if gap >= 7 * DAY {
        return crate::features::formatting::month_day(at, offset_minutes);
    }
    let short = if gap < 3600 {
        format!("{}m", gap / 60)
    } else if gap < DAY {
        format!("{}h", gap / 3600)
    } else {
        format!("{}d", gap / DAY)
    };
    if at > now {
        format!("in {short}")
    } else {
        short
    }
}

/// Elapsed time: "38m 05s", "1h 02m", "4s".
pub(crate) fn duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// Local wall-clock time, 24-hour: "9:05", "14:30".
pub(crate) fn clock(at: i64, offset_minutes: i32) -> String {
    if !known_time(at) {
        return "Unknown".into();
    }
    let local = (at + i64::from(offset_minutes) * 60).rem_euclid(DAY);
    format!("{}:{:02}", local / 3600, local % 3600 / 60)
}

/// Unix seconds of the local midnight before `at`.
pub(crate) fn day_start(at: i64, offset_minutes: i32) -> i64 {
    let shift = i64::from(offset_minutes) * 60;
    (at + shift).div_euclid(DAY) * DAY - shift
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_times_read_plainly() {
        assert_eq!(age(i64::MIN, 100), "Unknown");
        assert_eq!(clock(i64::MAX, 60), "Unknown");
        assert_eq!(age(100, 100), "now");
        assert_eq!(relative(100, 159, 0), "now");
        assert_eq!(relative(100, 340, 0), "4m");
        assert_eq!(relative(0, 3 * 3600 + 59, 0), "3h");
        assert_eq!(relative(0, 3 * DAY, 0), "3d");
        assert_eq!(relative(3 * DAY + 5, 5, 0), "in 3d");
        assert_eq!(relative(0, 7 * DAY, 0), "Jan 1");
        assert_eq!(
            relative(DAY - 60, 9 * DAY, 120),
            "Jan 2",
            "the date is local"
        );
        assert_eq!(duration(4), "4s");
        assert_eq!(duration(38 * 60 + 5), "38m 05s");
        assert_eq!(duration(54 * 60), "54m 00s");
        assert_eq!(duration(3720), "1h 02m");
        assert_eq!(clock(14 * 3600 + 30 * 60, 0), "14:30");
        assert_eq!(clock(0, 330), "5:30");
        assert_eq!(day_start(DAY + 5, 0), DAY);
        assert_eq!(day_start(DAY + 5, 120), DAY - 7200);
    }
}

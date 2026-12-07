//! Transcript rows: what the chat list shows. Built from stored messages and
//! from the live run projection that the Dioxus and terminal clients share.
//! Pure data, so folding and mapping are tested without a window.

use kanto_contracts::attachments::StoredAttachment;
use kanto_contracts::conversations::transcript::{
    MessageSender, TranscriptEntry, TranscriptMessage, PROMPT_REMINDER_ROLE,
};
use kanto_contracts::device_preferences::{CodemodeCallView, ToolCallView};
use kanto_contracts::runs::submissions::UnsentMessage;
use kanto_frontend_shared::{
    conversations::{
        activity,
        run_projection::{MessageRole, RunMessage, ToolCall, ToolStatus},
        stored_tool::stored_tool_call,
    },
    presentation::tool_views,
    tool_fold,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    User {
        text: String,
        files: Vec<StoredAttachment>,
        /// The bot that sent it, when a bot speaks where a person would.
        bot: Option<String>,
    },
    Assistant {
        text: String,
        /// The stored message's id, which a fork starts from. `None` while the run is live.
        id: Option<i64>,
    },
    Thinking {
        text: String,
    },
    Tool(ToolCall),
    /// Compaction markers.
    Notice(String),
    /// The quiet line where the agent's reminder prompts were sent again, naming them and opening
    /// to their words.
    Reminder {
        text: String,
        names: Vec<String>,
    },
    /// A run that failed, with why when the transcript says (one short line, secrets masked).
    Failed(Option<String>),
    UsageLimit {
        run_id: Option<String>,
        state: kanto_contracts::runs::UsageLimitResume,
    },
    /// The chosen model's account is signed out, so the message above went nowhere. The chat
    /// keeps it: Sign in again opens the account, Retry sends the kept message.
    SignedOut {
        provider_id: String,
        account_id: String,
        /// The provider's name, as "<label> is signed out" says it.
        label: String,
        /// The kept message Retry sends.
        message: UnsentMessage,
    },
}

pub(super) struct Retry {
    until: std::time::Instant,
    attempt: u32,
    max: u32,
}

impl Retry {
    pub(super) fn new(attempt: u32, max: u32, delay_ms: u64) -> Self {
        let now = std::time::Instant::now();
        Self {
            until: now
                .checked_add(std::time::Duration::from_millis(delay_ms))
                .unwrap_or(now),
            attempt,
            max,
        }
    }

    pub(super) fn label(&self, now: std::time::Instant) -> String {
        let seconds = self
            .until
            .saturating_duration_since(now)
            .as_millis()
            .div_ceil(1000);
        // The mock's retry line: the wait, without the attempt count.
        if seconds > 0 {
            format!("Retrying in {seconds}s\u{2026}")
        } else {
            "Retrying\u{2026}".into()
        }
    }
}

impl Row {
    pub fn is_tool(&self) -> bool {
        matches!(self, Row::Tool(_))
    }
}

/// How one row shows in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fold {
    Plain,
    /// A codemode row the chosen view leaves out: an exec whose calls show as their own
    /// rows (Tools), or a call its script's card lists (Script).
    Hidden,
    /// The first call of a compressed stretch. It carries the stretch's line, and its
    /// own call shows under that line while the stretch is open.
    Group {
        /// A summary without failures, which `failed` counts.
        summary: String,
        failed: usize,
        open: bool,
        /// A call of the stretch is still working.
        running: bool,
    },
    /// A later call of a compressed stretch; it shows only while the stretch is open.
    Member {
        visible: bool,
    },
}

impl Fold {
    /// Takes no space in the list.
    pub fn is_gone(&self) -> bool {
        matches!(self, Fold::Hidden | Fold::Member { visible: false })
    }
}

/// For each exec row that the Script view draws as a card, the rows of the calls its
/// script made, in call order.
pub type Scripts = HashMap<usize, Vec<usize>>;

/// Lay out every row for the chosen views. `open_runs` holds the row index of each
/// compressed stretch the user opened.
///
/// Codemode: Tools hides a successful exec that has recorded calls, so those
/// calls read as ordinary rows; Script hides them and draws the exec as its script.
/// Tool calls: only Compressed folds. Every stretch of calls up to the next text is
/// one line, even a single call. Thinking does not end a stretch; a call that must stay
/// on screen does. An exec counts as the calls its script made.
pub fn fold_rows(
    rows: &[Row],
    tools: ToolCallView,
    codemode: CodemodeCallView,
    open_runs: &HashSet<usize>,
) -> (Vec<Fold>, Scripts) {
    fold_tools(rows, tools, codemode, open_runs, false)
}

fn fold_tools(
    rows: &[Row],
    tools: ToolCallView,
    codemode: CodemodeCallView,
    open_runs: &HashSet<usize>,
    pin_activity: bool,
) -> (Vec<Fold>, Scripts) {
    let mut folds = vec![Fold::Plain; rows.len()];
    let tool = move |index: usize| match &rows[index] {
        Row::Tool(tool) => Some(tool),
        _ => None,
    };
    let mut execs = Vec::new();
    let mut calls: Scripts = HashMap::new();
    // Live calls put the script first; stored results can put it after its children.
    // Look both ways within a turn, never in the rest of the chat.
    let mut start = 0;
    for end in (0..rows.len())
        .filter(|&index| turn_boundary(&rows[index]))
        .chain(std::iter::once(rows.len()))
    {
        let turn: HashMap<_, _> = (start..end)
            .filter_map(|index| {
                let tool = tool(index)?;
                tool_views::is_exec(tool).then_some((tool.id.as_str(), index))
            })
            .collect();
        for index in start..end {
            let exec = tool(index)
                .and_then(tool_views::parent_call_id)
                .and_then(|parent| turn.get(parent.as_str()).copied());
            if let Some(exec) = exec {
                calls.entry(exec).or_default().push(index);
            }
        }
        execs.extend(turn.into_values());
        start = end + 1;
    }
    for list in calls.values_mut() {
        list.sort_by_key(|&index| tool(index).map_or(u64::MAX, |t| tool_views::call_index(&t.id)));
    }
    let scripts: Scripts = match codemode {
        CodemodeCallView::Script => {
            for &index in calls.values().flatten() {
                folds[index] = Fold::Hidden;
            }
            execs
                .into_iter()
                .map(|exec| (exec, calls.remove(&exec).unwrap_or_default()))
                .collect()
        }
        CodemodeCallView::Tools => {
            // Keep the parent unless its children can stand in for a successful script.
            for &exec in calls.keys() {
                if tool(exec).is_some_and(|tool| tool.status == ToolStatus::Succeeded) {
                    folds[exec] = Fold::Hidden;
                }
            }
            HashMap::new()
        }
    };
    if tools != ToolCallView::Compressed {
        return (folds, scripts);
    }
    let close = |stretch: &mut Vec<usize>, folds: &mut Vec<Fold>| {
        let Some(&first) = stretch.first() else {
            return;
        };
        let open = open_runs.contains(&first);
        let members: Vec<&ToolCall> = stretch
            .iter()
            .flat_map(
                |&index| match scripts.get(&index).filter(|c| !c.is_empty()) {
                    Some(calls) => calls.iter().filter_map(|&call| tool(call)).collect(),
                    None => tool(index).into_iter().collect::<Vec<_>>(),
                },
            )
            .collect();
        let listed: Vec<_> = members.iter().filter_map(|t| tool_fold::call(t)).collect();
        folds[first] = Fold::Group {
            summary: tool_fold::listing(&listed),
            failed: members
                .iter()
                .filter(|t| {
                    matches!(
                        t.status,
                        ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Unknown
                    )
                })
                .count(),
            open,
            running: stretch
                .iter()
                .filter_map(|&index| tool(index))
                .any(|t| t.status.is_running()),
        };
        for &index in &stretch[1..] {
            folds[index] = Fold::Member { visible: open };
        }
        stretch.clear();
    };
    let mut stretch = Vec::new();
    for index in 0..rows.len() {
        if folds[index] == Fold::Hidden {
            continue;
        }
        if pin_activity
            && activity_row(&rows[index], &script_calls(rows, &scripts, index)).pinned()
            && rows[index].is_tool()
        {
            close(&mut stretch, &mut folds);
            continue;
        }
        match &rows[index] {
            Row::Thinking { .. } => {}
            Row::Tool(tool)
                if scripts.contains_key(&index)
                    || tool_fold::call(tool).is_some_and(|call| !call.visible) =>
            {
                stretch.push(index)
            }
            _ => close(&mut stretch, &mut folds),
        }
    }
    close(&mut stretch, &mut folds);
    (folds, scripts)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ActivityLine {
    pub label: String,
    /// A finished bot run's time, past ten seconds.
    pub time: Option<String>,
    /// A bot chat's work line (mock botchat/WorkLine.svelte): smaller, its chevron after.
    pub work: bool,
    pub live: bool,
    pub open: bool,
    pub toggle: bool,
    pub first_step: ActivityStep,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ActivityStep {
    #[default]
    Plain,
    Inset,
    Pinned,
    Hidden,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ActivityRow {
    pub line: Option<ActivityLine>,
    pub step: ActivityStep,
    pub ends_steps: bool,
}

pub(super) fn script_calls(rows: &[Row], scripts: &Scripts, index: usize) -> Vec<ToolCall> {
    scripts
        .get(&index)
        .into_iter()
        .flatten()
        .filter_map(|&index| match rows.get(index) {
            Some(Row::Tool(tool)) => Some(tool.clone()),
            _ => None,
        })
        .collect()
}

fn activity_row<'a>(row: &'a Row, children: &'a [ToolCall]) -> activity::Row<'a> {
    match row {
        Row::User { .. } => activity::Row::User,
        Row::Notice(_)
        | Row::Reminder { .. }
        | Row::Failed(_)
        | Row::UsageLimit { .. }
        | Row::SignedOut { .. } => activity::Row::Notice,
        Row::Assistant { .. } => activity::Row::Answer,
        Row::Thinking { text } => activity::Row::Thinking {
            has_text: !text.trim().is_empty(),
        },
        Row::Tool(call) => activity::Row::Tool { call, children },
    }
}

pub(super) fn transcript_folds(
    rows: &[Row],
    tools: ToolCallView,
    codemode: CodemodeCallView,
    open_runs: &HashSet<usize>,
    flipped_activity: &HashSet<usize>,
    live: bool,
    thinking: bool,
    show_live_thought: bool,
    bot_chat: bool,
) -> (Vec<Fold>, Scripts, Vec<ActivityRow>) {
    let (folds, scripts) = fold_tools(rows, tools, codemode, open_runs, true);
    let children: HashMap<_, _> = scripts
        .keys()
        .map(|&index| (index, script_calls(rows, &scripts, index)))
        .collect();
    let steps: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            if folds[index] == Fold::Hidden {
                activity::Row::Answer
            } else {
                activity_row(row, children.get(&index).map_or(&[], Vec::as_slice))
            }
        })
        .collect();
    let mut layout = vec![ActivityRow::default(); rows.len()];
    for fold in activity::activity_folds(&steps, live) {
        let anchor = fold.members.start;
        // A bot chat folds its work into one quiet line: what it used, and the time past ten
        // seconds. Quick finished work gets no line; only steps that must stay show.
        let (label, time, quiet) = if fold.live {
            (
                activity::current_step(&steps[fold.members.clone()], thinking),
                None,
                false,
            )
        } else if bot_chat {
            let work = activity::work_summary(&steps, &fold);
            (work.label, work.time, work.quick)
        } else {
            (activity::fold_summary(&fold), None, false)
        };
        let open = !quiet && (tools == ToolCallView::Full) != flipped_activity.contains(&anchor);
        let mut line = ActivityLine {
            label,
            time,
            work: bot_chat,
            live: fold.live,
            open,
            toggle: fold.steps > 0,
            first_step: ActivityStep::Plain,
        };
        let mut last = None;
        for index in fold.members {
            if !matches!(
                steps[index],
                activity::Row::Tool { .. } | activity::Row::Thinking { .. }
            ) {
                continue;
            }
            let live_thought = fold.live
                && thinking
                && show_live_thought
                && index + 1 == rows.len()
                && matches!(steps[index], activity::Row::Thinking { has_text: true });
            layout[index].step = if open {
                ActivityStep::Inset
            } else if steps[index].pinned() || live_thought {
                ActivityStep::Pinned
            } else {
                ActivityStep::Hidden
            };
            if layout[index].step != ActivityStep::Hidden && !folds[index].is_gone() {
                if last.is_none() {
                    line.first_step = layout[index].step;
                }
                last = Some(index);
            }
        }
        if let Some(last) = last {
            layout[last].ends_steps = true;
        }
        if quiet {
            continue;
        }
        if anchor == rows.len() {
            layout.push(ActivityRow {
                line: Some(line),
                ..Default::default()
            });
        } else {
            layout[anchor].line = Some(line);
        }
    }
    (folds, scripts, layout)
}

pub fn row_from_stored(message: &TranscriptMessage, tool_call_id: Option<String>) -> Row {
    match message.role.as_str() {
        "error" if message.content.trim() == "Run cancelled." => Row::Notice("Stopped.".into()),
        "user" => Row::User {
            text: message.content.clone(),
            files: message.attachments.clone(),
            bot: match &message.sender {
                Some(MessageSender::Bot { bot_id }) => Some(bot_id.clone()),
                _ => None,
            },
        },
        "thinking" => Row::Thinking {
            text: message.content.clone(),
        },
        "tool" => Row::Tool(stored_tool_call(message, tool_call_id)),
        "compaction" => Row::Notice(
            message
                .tool_title
                .clone()
                .unwrap_or_else(|| "Context compacted".to_owned()),
        ),
        "error" => Row::Failed(None),
        PROMPT_REMINDER_ROLE => Row::Reminder {
            text: message.content.clone(),
            names: message.reminder_prompt_names.clone(),
        },
        kanto_client::conversations::UNSUPPORTED_TRANSCRIPT_ROLE => {
            Row::Notice(message.content.clone())
        }
        _ => Row::Assistant {
            text: message.content.clone(),
            id: Some(message.id),
        },
    }
}

/// The rows of a stored transcript, oldest first. As in the web's transcript, an
/// empty assistant or thinking message shows nothing: a turn that only calls tools
/// stores one, and a row there would split the calls that fold together.
pub fn rows_from_stored(entries: &[TranscriptEntry]) -> Vec<Row> {
    opening_rows(entries, None).0
}

/// Beside each row: when its message was written, and the bot whose run wrote a reply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Stamp {
    /// UTC Unix seconds.
    pub at: Option<i64>,
    pub bot: Option<String>,
}

impl Stamp {
    fn of(message: &TranscriptMessage) -> Self {
        Self {
            at: message.created_at,
            bot: message.bot_id.clone(),
        }
    }
}

/// In a chat with one bot a pause this long gets its own time line, even on the same day.
const TIME_GAP: i64 = 60 * 60;

/// A chat with a bot reads like messaging: a line with the day and time above the first
/// thing said on a new day, and, with one bot, after an hour's pause too. Keyed by row; a
/// chat no bot replied in gets none.
pub(super) fn day_lines(
    rows: &[Row],
    stamps: &[Stamp],
    now: chrono::NaiveDateTime,
) -> HashMap<usize, String> {
    let said = |row: &Row| matches!(row, Row::User { .. } | Row::Assistant { .. });
    let bots: HashSet<&str> = rows
        .iter()
        .zip(stamps)
        .filter(|(row, _)| matches!(row, Row::Assistant { .. }))
        .filter_map(|(_, stamp)| stamp.bot.as_deref())
        .collect();
    let mut lines = HashMap::new();
    if bots.is_empty() {
        return lines;
    }
    let pauses = bots.len() == 1;
    let (mut day, mut last) = (None, None::<i64>);
    for (index, (row, stamp)) in rows.iter().zip(stamps).enumerate() {
        let Some((at, time)) = stamp
            .at
            .filter(|_| said(row))
            .and_then(|at| local_time(at).map(|time| (at, time)))
        else {
            continue;
        };
        if day != Some(time.date()) || pauses && last.is_some_and(|last| at - last >= TIME_GAP) {
            lines.insert(
                index,
                format!("{} {}", day_label(time, now), time.format("%-H:%M")),
            );
            day = Some(time.date());
        }
        last = Some(at);
    }
    lines
}

fn local_time(at: i64) -> Option<chrono::NaiveDateTime> {
    chrono::DateTime::from_timestamp(at, 0)
        .map(|time| time.with_timezone(&chrono::Local).naive_local())
}

/// "Today", "Yesterday", a weekday in the last week, else "Nov 18" (with the year when it
/// isn't this one).
fn day_label(at: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    use chrono::Datelike;
    match (now.date() - at.date()).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => at.format("%A").to_string(),
        _ if at.year() == now.year() => at.format("%b %-d").to_string(),
        _ => at.format("%b %-d, %Y").to_string(),
    }
}

/// Map the seen mark to a rendered row, skipping entries that don't draw a message.
pub(super) fn opening_rows(
    entries: &[TranscriptEntry],
    seen_through: Option<i64>,
) -> (
    Vec<Row>,
    Option<usize>,
    Vec<(usize, TranscriptEntry)>,
    Vec<Stamp>,
) {
    let mut deferred = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut rows = Vec::new();
    let mut stamps = Vec::new();
    let mut first_unseen = None;
    for entry in entries {
        let message = &entry.message;
        if !seen_ids.insert(message.id) {
            continue;
        }
        if let Some(notice) = &entry.usage_limit {
            if first_unseen.is_none() && seen_through.is_some_and(|seen| message.id > seen) {
                first_unseen = Some(rows.len());
            }
            rows.push(Row::UsageLimit {
                run_id: Some(notice.run_id.clone()),
                state: notice.state.clone(),
            });
            stamps.push(Stamp::of(message));
            continue;
        }
        let body_incomplete = (message.content.chars().count() as u64) < entry.content_chars;
        if !body_incomplete && is_empty_speech(message) {
            continue;
        }
        if first_unseen.is_none() && seen_through.is_some_and(|seen| message.id > seen) {
            first_unseen = Some(rows.len());
        }
        if entry.presentation_deferred || body_incomplete {
            deferred.push((rows.len(), entry.clone()));
        }
        let mut row = row_from_stored(message, entry.tool_call_id.clone());
        // A failed run's error carries its reason.
        if let (Row::Failed(reason), Some(notice)) = (&mut row, &entry.failed_run) {
            *reason = Some(notice.reason.clone());
        }
        rows.push(row);
        stamps.push(Stamp::of(message));
        // A message a signed-out send kept: the line under it names the provider.
        if let Some(kept) = &entry.signed_out {
            rows.push(Row::SignedOut {
                provider_id: kept.provider_id.clone(),
                account_id: kept.account_id.clone(),
                label: kept.provider_label.clone(),
                message: UnsentMessage {
                    chat_id: message.chat_id,
                    message_id: message.id,
                },
            });
            stamps.push(Stamp::of(message));
        }
    }
    (rows, first_unseen, deferred, stamps)
}

fn is_empty_speech(message: &TranscriptMessage) -> bool {
    matches!(message.role.as_str(), "assistant" | "thinking") && message.content.trim().is_empty()
}

pub fn row_from_message(message: &RunMessage) -> Row {
    match message.role {
        MessageRole::Thinking => Row::Thinking {
            text: message.content.clone(),
        },
        MessageRole::Assistant => Row::Assistant {
            text: message.content.clone(),
            id: None,
        },
        MessageRole::Tool => match &message.tool {
            Some(tool) => Row::Tool(tool.clone()),
            None => Row::Notice(message.content.clone()),
        },
    }
}

fn turn_boundary(row: &Row) -> bool {
    matches!(
        row,
        Row::User { .. }
            | Row::Assistant { .. }
            | Row::Notice(_)
            | Row::Reminder { .. }
            | Row::Failed(_)
            | Row::UsageLimit { .. }
            | Row::SignedOut { .. }
    )
}

/// Compaction and other display notices do not advance the live replay cursor.
pub(super) fn live_turn_start(rows: &[Row]) -> usize {
    rows.iter()
        .rposition(|row| {
            matches!(
                row,
                Row::User { .. }
                    | Row::Assistant { .. }
                    | Row::Failed(_)
                    | Row::UsageLimit { .. }
                    | Row::SignedOut { .. }
            )
        })
        .map_or(0, |index| index + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_frontend_shared::conversations::run_projection::ToolStatus;

    fn local_at(
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        year: i32,
    ) -> (i64, chrono::NaiveDateTime) {
        use chrono::TimeZone;
        let time = chrono::NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|date| date.and_hms_opt(hour, minute, 0))
            .unwrap();
        (
            chrono::Local
                .from_local_datetime(&time)
                .earliest()
                .unwrap()
                .timestamp(),
            time,
        )
    }

    fn said(you: bool, bot: Option<&str>, when: (u32, u32, u32, u32, i32)) -> (Row, Stamp) {
        let (month, day, hour, minute, year) = when;
        let row = if you {
            Row::User {
                text: "hi".into(),
                files: Vec::new(),
                bot: None,
            }
        } else {
            text("hello")
        };
        let at = Some(local_at(month, day, hour, minute, year).0);
        (
            row,
            Stamp {
                at,
                bot: bot.map(str::to_owned),
            },
        )
    }

    #[test]
    fn a_bot_chat_dates_each_new_day_and_a_long_pause() {
        let now = local_at(11, 30, 12, 0, 2026).1;
        let (rows, stamps): (Vec<_>, Vec<_>) = [
            said(true, None, (12, 31, 23, 50, 2025)),
            said(false, Some("scout"), (11, 18, 9, 4, 2026)),
            said(true, None, (11, 18, 9, 30, 2026)),
            // An hour after the last thing said, the same day.
            said(false, Some("scout"), (11, 18, 10, 30, 2026)),
            (
                tool("t"),
                Stamp {
                    at: Some(local_at(11, 26, 8, 0, 2026).0),
                    bot: None,
                },
            ),
            said(true, None, (11, 26, 8, 5, 2026)),
            said(false, Some("scout"), (11, 29, 21, 0, 2026)),
            said(true, None, (11, 30, 9, 4, 2026)),
            // A live reply: no time yet, so no line.
            (text("live"), Stamp::default()),
        ]
        .into_iter()
        .unzip();
        let lines = day_lines(&rows, &stamps, now);
        let mut lines: Vec<_> = lines.into_iter().collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                (0, "Dec 31, 2025 23:50".to_owned()),
                (1, "Nov 18 9:04".to_owned()),
                (3, "Nov 18 10:30".to_owned()),
                (5, "Thursday 8:05".to_owned()),
                (6, "Yesterday 21:00".to_owned()),
                (7, "Today 9:04".to_owned()),
            ]
        );
    }

    #[test]
    fn a_group_dates_only_new_days_and_a_plain_chat_none() {
        let now = local_at(11, 30, 12, 0, 2026).1;
        let (rows, stamps): (Vec<_>, Vec<_>) = [
            said(false, Some("scout"), (11, 30, 8, 0, 2026)),
            said(false, Some("quill"), (11, 30, 10, 0, 2026)),
        ]
        .into_iter()
        .unzip();
        assert_eq!(
            day_lines(&rows, &stamps, now)
                .into_iter()
                .collect::<Vec<_>>(),
            [(0, "Today 8:00".to_owned())]
        );
        let plain: Vec<_> = stamps
            .into_iter()
            .map(|stamp| Stamp { bot: None, ..stamp })
            .collect();
        assert!(day_lines(&rows, &plain, now).is_empty());
    }

    fn tool(id: &str) -> Row {
        Row::Tool(ToolCall {
            id: id.to_owned(),
            name: "file_read".to_owned(),
            title: "Read".to_owned(),
            target: Some(format!("src/{id}.rs")),
            presentation_json: Some(format!(
                r#"{{"version":1,"kind":"read","title":"Read","target":"src/{id}.rs","arguments":{{}},"before":null,"after":null,"preview_omitted":null,"duration_ms":null}}"#
            )),
            arguments_json: String::new(),
            details: String::new(),
            status: ToolStatus::Succeeded,
            duration_ms: None,
        })
    }

    fn text(value: &str) -> Row {
        Row::Assistant {
            text: value.to_owned(),
            id: None,
        }
    }

    fn thinking(value: &str) -> Row {
        Row::Thinking {
            text: value.to_owned(),
        }
    }

    fn stored(role: &str, content: &str) -> TranscriptMessage {
        TranscriptMessage {
            created_at: None,
            reminder_prompt_names: Vec::new(),
            sender: None,
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id: 7,
            chat_id: 1,
            role: role.to_owned(),
            content: content.to_owned(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            tool_presentation_json: None,
        }
    }

    #[test]
    fn opening_divider_precedes_the_first_unseen_rendered_message() {
        let entries = [
            (3, "user", "Request"),
            (8, "assistant", ""),
            (12, "assistant", "Reply"),
        ]
        .map(|(id, role, content)| TranscriptEntry {
            signed_out: None,
            message: TranscriptMessage {
                created_at: None,
                reminder_prompt_names: Vec::new(),
                sender: None,
                id,
                ..stored(role, content)
            },
            content_chars: content.len() as u64,
            tool_call_id: None,
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        });

        let (rows, divider, _, _) = opening_rows(&entries, Some(3));
        assert!(matches!(
            &rows[divider.unwrap()],
            Row::Assistant { id: Some(12), .. }
        ));
        assert_eq!(divider, Some(1));
        assert_eq!(opening_rows(&entries, Some(12)).1, None);
        assert_eq!(opening_rows(&entries, None).1, None);
    }

    fn layout(rows: &[Row], tools: ToolCallView, open: &[usize]) -> Vec<Fold> {
        let open: HashSet<usize> = open.iter().copied().collect();
        fold_rows(rows, tools, CodemodeCallView::Tools, &open).0
    }

    #[test]
    fn compressed_folds_each_stretch_up_to_the_next_text_and_open_reveals_members() {
        let rows = vec![text("hi"), tool("a"), tool("b"), tool("c"), text("done")];
        let closed = layout(&rows, ToolCallView::Compressed, &[]);
        assert_eq!(closed[0], Fold::Plain);
        assert_eq!(
            closed[1],
            Fold::Group {
                summary: "Read 3 files".into(),
                failed: 0,
                open: false,
                running: false,
            }
        );
        assert_eq!(closed[2], Fold::Member { visible: false });
        assert_eq!(closed[3], Fold::Member { visible: false });
        assert_eq!(closed[4], Fold::Plain);

        let opened = layout(&rows, ToolCallView::Compressed, &[1]);
        assert!(matches!(&opened[1], Fold::Group { open: true, .. }));
        assert_eq!(opened[2], Fold::Member { visible: true });
    }

    #[test]
    fn compressed_folds_a_lone_call_and_thinking_does_not_end_a_stretch() {
        let rows = vec![
            tool("a"),
            text("between"),
            tool("b"),
            thinking("t"),
            tool("c"),
        ];
        let folds = layout(&rows, ToolCallView::Compressed, &[]);
        assert!(matches!(&folds[0], Fold::Group { summary, .. } if summary == "Read 1 file"));
        assert_eq!(folds[1], Fold::Plain);
        assert!(matches!(&folds[2], Fold::Group { summary, .. } if summary == "Read 2 files"));
        assert_eq!(folds[3], Fold::Plain, "the thought stays on screen");
        assert_eq!(folds[4], Fold::Member { visible: false });
    }

    #[test]
    fn minimal_and_full_never_fold() {
        let rows = vec![tool("a"), tool("b")];
        for view in [ToolCallView::Minimal, ToolCallView::Full] {
            assert_eq!(layout(&rows, view, &[]), vec![Fold::Plain, Fold::Plain]);
        }
    }

    fn nested(id: &str, parent: &str, method: &str, status: ToolStatus) -> Row {
        let Row::Tool(mut call) = tool(id) else {
            unreachable!()
        };
        call.status = status;
        call.presentation_json = Some(format!(
            r#"{{"version":1,"kind":"read","title":"Read","target":"src/{id}.rs","parent_call_id":"{parent}","script_method":"{method}","arguments":{{}},"before":null,"after":null,"preview_omitted":null,"duration_ms":null}}"#
        ));
        Row::Tool(call)
    }

    fn exec(id: &str) -> Row {
        let Row::Tool(mut call) = tool(id) else {
            unreachable!()
        };
        call.name = "exec".into();
        call.presentation_json = Some(
            r#"{"version":1,"kind":"other","title":"Run script","target":null,"arguments":{},"before":null,"after":null,"preview_omitted":null,"duration_ms":null}"#.into(),
        );
        Row::Tool(call)
    }

    #[test]
    fn codemode_views_hide_the_exec_or_its_calls() {
        let rows = vec![
            exec("x"),
            nested("x:js:2", "x", "file.read", ToolStatus::Failed),
            nested("x:js:1", "x", "file.read", ToolStatus::Succeeded),
            text("done"),
            nested("x:js:1", "x", "file.read", ToolStatus::Succeeded),
            exec("x"),
        ];
        let none = HashSet::new();
        let (folds, scripts) =
            fold_rows(&rows, ToolCallView::Minimal, CodemodeCallView::Tools, &none);
        assert_eq!(folds[..3], [Fold::Hidden, Fold::Plain, Fold::Plain]);
        assert_eq!(folds[4..], [Fold::Plain, Fold::Hidden]);
        assert!(scripts.is_empty());
        let (folds, scripts) = fold_rows(
            &rows,
            ToolCallView::Minimal,
            CodemodeCallView::Script,
            &none,
        );
        assert_eq!(folds[..3], [Fold::Plain, Fold::Hidden, Fold::Hidden]);
        assert_eq!(
            scripts[&0],
            vec![2, 1],
            "the calls in the order the script made them"
        );
        assert_eq!(
            scripts[&5],
            vec![4],
            "stored child belongs to the second turn"
        );
        // Compressed counts the script as the calls it made.
        let (folds, _) = fold_rows(
            &rows,
            ToolCallView::Compressed,
            CodemodeCallView::Script,
            &none,
        );
        assert_eq!(
            folds[0],
            Fold::Group {
                summary: "Read 2 files".into(),
                failed: 1,
                open: false,
                running: false,
            }
        );
    }

    #[test]
    fn stored_roles_map_to_rows() {
        assert_eq!(
            row_from_stored(&stored("user", "q"), None),
            Row::User {
                text: "q".into(),
                files: Vec::new(),
                bot: None,
            }
        );
        assert_eq!(
            row_from_stored(&stored("assistant", "a"), None),
            Row::Assistant {
                text: "a".into(),
                id: Some(7)
            }
        );
        assert_eq!(
            row_from_stored(&stored("error", "boom"), None),
            Row::Failed(None)
        );
        let mut reminder = stored(PROMPT_REMINDER_ROLE, "Stay in budget.");
        reminder.reminder_prompt_names = vec!["Budget".into(), "Tone".into()];
        assert_eq!(
            row_from_stored(&reminder, None),
            Row::Reminder {
                text: "Stay in budget.".into(),
                names: vec!["Budget".into(), "Tone".into()],
            }
        );
    }

    #[test]
    fn only_the_stored_run_notice_is_shown_as_stopped() {
        assert_eq!(
            row_from_stored(&stored("error", "Run cancelled."), None),
            Row::Notice("Stopped.".into())
        );
        let prose = stored("assistant", "Run cancelled.");
        assert_eq!(
            row_from_stored(&prose, None),
            Row::Assistant {
                text: prose.content,
                id: Some(prose.id),
            }
        );
        assert_eq!(
            row_from_message(&RunMessage {
                role: MessageRole::Assistant,
                content: "Run cancelled.".into(),
                tool: None,
                persisted: true,
                streaming: false,
            }),
            Row::Assistant {
                text: "Run cancelled.".into(),
                id: None,
            }
        );
    }

    #[test]
    fn a_message_a_bot_sent_keeps_the_bot() {
        let sent = TranscriptMessage {
            sender: Some(MessageSender::Bot {
                bot_id: "scout".into(),
            }),
            ..stored("user", "Look at the build")
        };
        assert!(matches!(
            row_from_stored(&sent, None),
            Row::User { bot: Some(bot), .. } if bot == "scout"
        ));
        let typed = TranscriptMessage {
            sender: Some(MessageSender::Person),
            ..stored("user", "q")
        };
        assert!(matches!(
            row_from_stored(&typed, None),
            Row::User { bot: None, .. }
        ));
    }

    #[test]
    fn the_live_turn_starts_after_the_last_user_or_assistant_row() {
        let rows = vec![
            Row::User {
                text: "q".into(),
                files: Vec::new(),
                bot: None,
            },
            thinking("a"),
            text("b"),
            tool("c"),
            Row::Notice("Context compacted".into()),
            thinking("d"),
        ];
        assert_eq!(live_turn_start(&rows), 3);
        assert_eq!(live_turn_start(&rows[..1]), 1);
        assert_eq!(live_turn_start(&[]), 0);
    }

    fn message(id: i64, role: &str, content: &str) -> TranscriptMessage {
        TranscriptMessage {
            created_at: None,
            reminder_prompt_names: Vec::new(),
            sender: None,
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id,
            chat_id: 1,
            role: role.to_owned(),
            content: content.to_owned(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            tool_presentation_json: None,
        }
    }

    fn tool_message(
        id: i64,
        name: &str,
        title: &str,
        target: &str,
        presentation: &str,
        content: &str,
    ) -> TranscriptMessage {
        TranscriptMessage {
            created_at: None,
            reminder_prompt_names: Vec::new(),
            sender: None,
            steered: false,
            bot_id: None,
            tool_name: Some(name.to_owned()),
            tool_title: Some(title.to_owned()),
            tool_target: Some(target.to_owned()),
            tool_success: Some(true),
            tool_presentation_json: Some(presentation.to_owned()),
            ..message(id, "tool", content)
        }
    }

    fn transcript(stored: TranscriptMessage, tool_call_id: Option<&str>) -> TranscriptEntry {
        TranscriptEntry {
            signed_out: None,
            content_chars: stored.content.chars().count() as u64,
            message: stored,
            tool_call_id: tool_call_id.map(str::to_owned),
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        }
    }

    #[test]
    fn a_failed_run_shows_the_reason_its_transcript_gives() {
        let mut entry = transcript(stored("error", "boom"), None);
        entry.failed_run = Some(
            kanto_contracts::conversations::transcript::FailedRunNotice {
                run_id: "run".into(),
                retry_allowed: true,
                reason: "Provider refused the key.".into(),
            },
        );
        let (rows, ..) = opening_rows(&[entry], None);
        assert_eq!(
            rows,
            vec![Row::Failed(Some("Provider refused the key.".into()))]
        );
    }

    #[test]
    fn a_kept_signed_out_message_shows_with_its_line_under_it() {
        let mut entry = transcript(message(5, "user", "Compare the plans"), None);
        entry.signed_out = Some(kanto_contracts::conversations::transcript::SignedOutSend {
            provider_id: "openai".into(),
            account_id: "account-1".into(),
            provider_label: "OpenAI".into(),
        });
        let chat_id = entry.message.chat_id;
        let (rows, _, _, stamps) = opening_rows(&[entry], None);
        assert_eq!(rows.len(), 2);
        assert_eq!(stamps.len(), 2);
        assert!(matches!(&rows[0], Row::User { text, .. } if text == "Compare the plans"));
        assert_eq!(
            rows[1],
            Row::SignedOut {
                provider_id: "openai".into(),
                account_id: "account-1".into(),
                label: "OpenAI".into(),
                message: UnsentMessage {
                    chat_id,
                    message_id: 5,
                },
            }
        );
    }

    /// A chat whose turns call tools, as its transcript stores it: each turn
    /// stores an empty assistant message that carries its tool calls, then the
    /// results. Ids, roles, presentation and call ids follow the stored chat;
    /// the read result is shortened.
    #[test]
    fn a_tool_turn_stored_with_an_empty_assistant_message_compresses_into_one_line() {
        let run_presentation = r#"{"version":1,"kind":"command","title":"Run command","target":"find demo-src -type f -print0 | xargs -0 wc -l","arguments":{"command":"find demo-src -type f -print0 | xargs -0 wc -l","cwd":".","timeout_seconds":120},"before":null,"after":null,"preview_omitted":null,"duration_ms":153,"project_details":{"type":"command","scope":"kanto-command-0a6f064d3b8f1c2701919caa9d366904.scope","status":"exited","exit_code":0,"signal":null,"stdout_bytes":504,"stderr_bytes":0,"output_lossy":false,"output_truncated":false,"cleanup_confirmed":true}}"#;
        let read_presentation = r#"{"version":1,"kind":"read","title":"Read","target":"demo-src/theme.rs","arguments":{"path":"demo-src/theme.rs","offset":1,"limit":250},"before":null,"after":null,"preview_omitted":null,"duration_ms":20}"#;
        let entries = vec![
            transcript(
                message(
                    1,
                    "user",
                    "Look at demo-src: list its files, then read theme.rs.",
                ),
                None,
            ),
            transcript(message(2, "assistant", ""), None),
            transcript(
                tool_message(
                    3,
                    "command_run",
                    "Run command",
                    "find demo-src -type f -print0 | xargs -0 wc -l",
                    run_presentation,
                    r#"{"status":"exited","exit_code":0}"#,
                ),
                Some("call_run"),
            ),
            transcript(message(4, "assistant", ""), None),
            transcript(
                tool_message(
                    5,
                    "file_read",
                    "Read",
                    "demo-src/theme.rs",
                    read_presentation,
                    "Read file, lines 1-182. EOF.",
                ),
                Some("call_read"),
            ),
            transcript(message(6, "assistant", "### demo-src files"), None),
        ];

        let rows = rows_from_stored(&entries);
        assert_eq!(rows.len(), 4, "the empty assistant messages show no row");
        let folds = layout(&rows, ToolCallView::Compressed, &[]);
        assert_eq!(
            folds,
            vec![
                Fold::Plain,
                Fold::Group {
                    summary: "Read 1 file, ran 1 shell command".to_owned(),
                    failed: 0,
                    open: false,
                    running: false,
                },
                Fold::Member { visible: false },
                Fold::Plain,
            ]
        );
    }
}

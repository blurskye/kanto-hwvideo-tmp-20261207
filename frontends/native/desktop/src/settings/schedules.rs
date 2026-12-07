//! Scheduled: the selected machine's schedules grouped by when they run next, each opening its
//! own page, and the dialog that adds one.

pub(super) mod editor;
#[cfg(test)]
mod tests;

use super::layout::{card, empty, outline_button, row, row_text, run, switch};
use crate::{
    avatar, icons, net,
    session::Session,
    theme::{px, Theme, TEXT_BASE},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Entity, EntityId, EventEmitter,
    FontWeight, Hsla, Render, SharedString, Subscription, Task, Window,
};
use kanto_client::{bots::BotConnection, connection::ClientError, schedules::SchedulesConnection};
use kanto_contracts::bots::Bot;
use kanto_contracts::conversations::sessions::StoredProject;
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::schedules::{
    OccurrenceState, PauseSchedule, RunScheduleNow, ScheduleMutation, ScheduleTiming, ScheduleView,
    ScheduleWeekday,
};

/// A project's name as the sidebar shows it: its saved title, else its folder's name.
pub(super) fn project_name(directory: &ProjectDirectory, titles: &[StoredProject]) -> String {
    directory
        .record_id
        .and_then(|id| titles.iter().find(|project| project.id == id))
        .map_or_else(|| directory.label.clone(), |project| project.title.clone())
}

pub enum ScheduleEvent {
    OpenChat(Session, i64),
}

impl EventEmitter<ScheduleEvent> for SchedulesPage {}

pub struct SchedulesPage {
    session: Session,
    editor: Option<(Entity<editor::ScheduleEditor>, Subscription)>,
    projects: Vec<ProjectDirectory>,
    /// The saved projects, whose titles the rows show instead of folder names.
    titles: Vec<StoredProject>,
    bots: Vec<Bot>,
    schedules: Vec<ScheduleView>,
    list_read: Option<Task<()>>,
    schedule_read: Option<Task<()>>,
    /// Run requests whose replies were unclear. A retry uses the same operation ID.
    manual: Vec<RunScheduleNow>,
    starting_run: Option<ScheduleMutation>,
    loaded: bool,
    failed: bool,
}

impl SchedulesPage {
    pub fn standalone(session: Session, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            session,
            editor: None,
            projects: Vec::new(),
            titles: Vec::new(),
            bots: Vec::new(),
            schedules: Vec::new(),
            list_read: None,
            schedule_read: None,
            manual: Vec::new(),
            starting_run: None,
            loaded: false,
            failed: false,
        };
        page.reload(cx);
        let connection = page.session.connection.clone();
        run(
            cx,
            async move {
                use kanto_client::{
                    conversations::ConversationConnection, projects::ProjectConnection,
                };
                let (projects, titles, bots) = futures_util::join!(
                    connection.projects(),
                    connection.list_projects(),
                    connection.bots()
                );
                Ok::<_, String>((projects.ok(), titles.ok(), bots.ok()))
            },
            |page, result, cx| {
                if let Ok((projects, titles, bots)) = result {
                    page.projects = projects.unwrap_or_default();
                    page.titles = titles.unwrap_or_default();
                    page.bots = bots.unwrap_or_default();
                }
                cx.notify();
            },
        );
        page
    }

    /// The connection these schedules belong to.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Opens a schedule's page, as the Dashboard's rows do.
    pub(crate) fn open_schedule(&mut self, id: String, cx: &mut Context<Self>) {
        self.read_schedule(id, cx);
    }

    pub(crate) fn cancel_schedule_read(&mut self, cx: &mut Context<Self>) {
        self.schedule_read = None;
        cx.notify();
    }

    fn read_schedule(&mut self, id: String, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move { connection.load_schedule(id).await });
        self.schedule_read = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                page.schedule_read = None;
                match result {
                    Ok(view) => page.edit(Some(view), cx),
                    Err(_) => crate::toast::show("Couldn't open the schedule.", cx),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn edit(&mut self, view: Option<ScheduleView>, cx: &mut Context<Self>) {
        self.schedule_read = None;
        let session = self.session.clone();
        let target = view.as_ref().map(mutation_target);
        let starting = target
            .as_ref()
            .is_some_and(|target| self.starting_run.as_ref() == Some(target));
        let retry = target
            .as_ref()
            .is_some_and(|target| self.can_check_run(target));
        let editor = cx.new(|cx| editor::ScheduleEditor::new(session, view, starting, retry, cx));
        let subscription = cx.subscribe(
            &editor,
            |this: &mut Self, editor, event: &editor::EditorEvent, cx| {
                match event {
                    editor::EditorEvent::Close => this.editor = None,
                    editor::EditorEvent::Changed => this.reload(cx),
                    editor::EditorEvent::OpenChat(chat_id) => {
                        cx.emit(ScheduleEvent::OpenChat(this.session.clone(), *chat_id));
                    }
                    editor::EditorEvent::Run(target) => {
                        this.run_now(editor.entity_id(), target.clone(), cx);
                    }
                }
                cx.notify();
            },
        );
        self.editor = Some((editor, subscription));
        cx.notify();
    }

    /// Replaces any earlier read; only the latest reload can update the list.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        const MAX_PAGES: usize = 128;

        let connection = self.session.connection.clone();
        let read = net::spawn(cx, async move {
            let mut schedules = Vec::new();
            let mut after = None;
            for _ in 0..MAX_PAGES {
                let page = connection.list_schedules(after).await?;
                schedules.extend(page.schedules);
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
            Ok::<_, ClientError>(schedules)
        });
        self.list_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |page, cx| {
                page.list_read = None;
                match result {
                    Ok(schedules) => {
                        page.schedules = schedules;
                        page.loaded = true;
                        page.failed = false;
                    }
                    Err(_) => page.failed = true,
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The row's switch: pauses or resumes the schedule at the revision the list shows.
    fn set_paused(&mut self, target: ScheduleMutation, paused: bool, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let request = PauseSchedule { target, paused };
                connection
                    .pause_schedule(request)
                    .await
                    .map_err(|e| e.to_string())
            },
            |page, result, cx| {
                if result.is_err() {
                    crate::toast::show("Couldn't change the schedule.", cx);
                }
                page.reload(cx);
            },
        );
    }

    /// Uses the exact revision the editor confirmed, even after the list has refreshed.
    fn run_now(&mut self, origin: EntityId, target: ScheduleMutation, cx: &mut Context<Self>) {
        let retained = self
            .manual
            .iter()
            .find(|request| request.target == target)
            .cloned();
        let retry = retained.is_some();
        if self.starting_run.is_some() {
            self.finish_run(origin, "Another run is still starting.".into(), retry, cx);
            return;
        }
        self.starting_run = Some(target.clone());
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move {
            let request = match retained {
                Some(request) => request,
                None => RunScheduleNow {
                    target,
                    operation_id: connection.schedule_operation_id().await?,
                },
            };
            let result = connection.run_schedule_now(request.clone()).await;
            Ok::<_, ClientError>((request, result))
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                let target = page.starting_run.take();
                match result {
                    Ok((request, Ok(occurrence))) => {
                        page.manual
                            .retain(|pending| pending.target != request.target);
                        if let Some(editor) = page.originating_editor(origin) {
                            editor.update(cx, |editor, cx| editor.run_started(occurrence, cx));
                        }
                        page.reload(cx);
                    }
                    Ok((request, Err(error))) if retry || !definite_schedule_rejection(&error) => {
                        if !retry {
                            page.manual.push(request);
                        }
                        page.finish_run(origin, "Couldn't confirm the run.".into(), true, cx);
                    }
                    Ok((_, Err(_))) | Err(_) => {
                        page.finish_run(origin, "Couldn't run the schedule.".into(), false, cx)
                    }
                }
                // A reopened editor can check the same request, but it doesn't own the result.
                if let (Some(target), Some((editor, _))) = (target, page.editor.as_ref()) {
                    if editor.entity_id() != origin {
                        let retry = page.can_check_run(&target);
                        editor.update(cx, |editor, cx| editor.sync_run_retry(&target, retry, cx));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn can_check_run(&self, target: &ScheduleMutation) -> bool {
        self.manual.iter().any(|request| request.target == *target)
    }

    fn originating_editor(&self, origin: EntityId) -> Option<&Entity<editor::ScheduleEditor>> {
        self.editor
            .as_ref()
            .map(|(editor, _)| editor)
            .filter(|editor| editor.entity_id() == origin)
    }

    fn finish_run(&self, origin: EntityId, message: String, retry: bool, cx: &mut Context<Self>) {
        if let Some(editor) = self.originating_editor(origin) {
            editor.update(cx, |editor, cx| editor.run_failed(message, retry, cx));
        }
    }
}

fn mutation_target(view: &ScheduleView) -> ScheduleMutation {
    ScheduleMutation {
        id: view.id.clone(),
        expected_revision: view.revision,
    }
}

fn definite_schedule_rejection(error: &ClientError) -> bool {
    error.definitely_rejected() || *error == ClientError::Conflict
}

/// The viewer's IANA time zone: TZ, else where /etc/localtime points. None where neither says,
/// as on Windows; schedules there start in UTC and show their zone.
pub(crate) fn local_zone() -> Option<&'static str> {
    static ZONE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ZONE.get_or_init(read_local_zone).as_deref()
}

fn read_local_zone() -> Option<String> {
    if let Ok(zone) = std::env::var("TZ") {
        let zone = zone.trim_start_matches(':');
        if let Some(zone) = zone_from_path(zone) {
            return Some(zone);
        }
        if !zone.is_empty() && !zone.starts_with('/') {
            return Some(zone.to_owned());
        }
    }
    let target = std::fs::read_link("/etc/localtime").ok()?;
    zone_from_path(&target.to_string_lossy())
}

/// "/usr/share/zoneinfo/Europe/Berlin" is Europe/Berlin.
fn zone_from_path(path: &str) -> Option<String> {
    let (_, zone) = path.split_once("zoneinfo/")?;
    (!zone.is_empty()).then(|| zone.to_owned())
}

/// A small rounded label: the tone's colour on a tint of it, or neutral.
pub(super) fn chip(text: &'static str, tone: Option<Hsla>, theme: Theme) -> Div {
    div()
        .flex_none()
        .min_h(px(20.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(999.))
        .whitespace_nowrap()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .bg(tone.map_or(theme.raised, |tone| tone.opacity(0.16)))
        .text_color(tone.unwrap_or(theme.secondary))
        .child(text)
}

/// "Today 9:00", "Tomorrow 9:00", "Yesterday 9:00" or "Nov 3 9:00", in the viewer's clock.
pub(crate) fn format_time(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or_else(
        || "—".into(),
        |time| {
            let local = time.with_timezone(&chrono::Local);
            day_and_time(local.naive_local(), chrono::Local::now().date_naive())
        },
    )
}

fn day_and_time(at: chrono::NaiveDateTime, today: chrono::NaiveDate) -> String {
    let day = match (at.date() - today).num_days() {
        -1 => "Yesterday".into(),
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        _ => at.format("%b %-d").to_string(),
    };
    format!("{day} {}", at.format("%-H:%M"))
}

/// Sunday first, as the day names read.
const DAY_NAMES: [(ScheduleWeekday, &str); 7] = [
    (ScheduleWeekday::Sunday, "Sun"),
    (ScheduleWeekday::Monday, "Mon"),
    (ScheduleWeekday::Tuesday, "Tue"),
    (ScheduleWeekday::Wednesday, "Wed"),
    (ScheduleWeekday::Thursday, "Thu"),
    (ScheduleWeekday::Friday, "Fri"),
    (ScheduleWeekday::Saturday, "Sat"),
];

/// "Every day 9:00", "Weekdays 9:00", "Mon, Wed 9:00", "Once on Nov 21 9:00", or "Once" for a
/// schedule the upgrade turned off. A clock in another zone than the viewer's names its city.
pub(crate) fn timing_label(timing: &ScheduleTiming) -> String {
    let clock = |hour: &u8, minute: &u8, zone: &str| {
        if Some(zone) == local_zone() {
            return format!("{hour}:{minute:02}");
        }
        let city = zone.rsplit('/').next().unwrap_or(zone);
        format!("{hour}:{minute:02} {}", city.replace('_', " "))
    };
    match timing {
        ScheduleTiming::Daily {
            timezone,
            hour,
            minute,
            ..
        } => format!("Every day {}", clock(hour, minute, timezone)),
        ScheduleTiming::Weekly {
            days,
            timezone,
            hour,
            minute,
            ..
        } => {
            let words = if days.len() == 7 {
                "Every day".to_owned()
            } else if editor::is_weekdays(days) {
                "Weekdays".to_owned()
            } else {
                let names = DAY_NAMES.iter().filter(|(day, _)| days.contains(day));
                names.map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
            };
            format!("{words} {}", clock(hour, minute, timezone))
        }
        ScheduleTiming::Once { at, .. } => match chrono::DateTime::from_timestamp(*at, 0) {
            Some(time) if *at > 0 => {
                let local = time.with_timezone(&chrono::Local);
                format!("Once on {}", local.format("%b %-d %-H:%M"))
            }
            _ => "Once".into(),
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Today,
    Tomorrow,
    Later,
    Off,
}

impl Group {
    const ALL: [Group; 4] = [Group::Today, Group::Tomorrow, Group::Later, Group::Off];

    fn title(self) -> &'static str {
        match self {
            Group::Today => "Today",
            Group::Tomorrow => "Tomorrow",
            Group::Later => "Later",
            Group::Off => "Off",
        }
    }
}

/// Where a schedule is listed: off, or by the day of its next run.
fn group_of(schedule: &ScheduleView, today: chrono::NaiveDate) -> Group {
    let definition = &schedule.definition;
    if definition.paused {
        return Group::Off;
    }
    let day = schedule
        .next_at
        .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
        .map(|at| at.with_timezone(&chrono::Local).date_naive());
    match day.map(|day| (day - today).num_days()) {
        Some(days) if days <= 0 => Group::Today,
        Some(1) => Group::Tomorrow,
        _ => Group::Later,
    }
}

/// The listed schedules by group, each group soonest first.
fn grouped(
    schedules: &[ScheduleView],
    today: chrono::NaiveDate,
) -> Vec<(Group, Vec<&ScheduleView>)> {
    let mut visible: Vec<&ScheduleView> = schedules
        .iter()
        .filter(|schedule| !schedule.retired && schedule.definition.workflow.is_none())
        .collect();
    visible.sort_by_key(|schedule| schedule.next_at.unwrap_or(i64::MAX));
    Group::ALL
        .into_iter()
        .map(|group| {
            let rows = visible.iter().copied();
            let rows = rows.filter(|schedule| group_of(schedule, today) == group);
            (group, rows.collect::<Vec<_>>())
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

impl Render for SchedulesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let page = self
            .editor
            .as_ref()
            .filter(|(editor, _)| !editor.read(cx).modal);
        if let Some((editor, _)) = page {
            return div().size_full().child(editor.clone()).into_any_element();
        }
        // The new-schedule dialog draws over the window; its entity sits after the list.
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.scheduled_view(theme, cx))
            .when_some(self.editor.as_ref(), |s, (editor, _)| {
                s.child(editor.clone())
            })
            .into_any_element()
    }
}

impl SchedulesPage {
    fn scheduled_view(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let today = chrono::Local::now().date_naive();
        let groups = grouped(&self.schedules, today);
        let title = div()
            .text_size(px(20.))
            .line_height(px(28.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child("Scheduled");
        // The mock's settings page: 32px between sections, under the title's 24px.
        let mut column = div().flex().flex_col().gap(px(32.));
        let page = div()
            .w_full()
            .max_w(px(1240.))
            .mx_auto()
            .pt(px(24.))
            .px(px(32.))
            .pb(px(40.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(title);
        if self.failed && self.schedules.is_empty() {
            column = column.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(super::layout::alert(
                        "Couldn't load schedules.".into(),
                        theme,
                    ))
                    .when(self.list_read.is_none(), |s| {
                        s.child(
                            outline_button("scheduled-retry", "Try again", theme).on_click(
                                cx.listener(|page, _: &ClickEvent, _, cx| page.reload(cx)),
                            ),
                        )
                    }),
            );
        } else if self.loaded && groups.is_empty() {
            column = column.child(
                card(theme)
                    .child(empty("Nothing scheduled yet", theme).pl(px(40.)))
                    .child(self.add_row(theme, cx)),
            );
        }
        let count = groups.len();
        for (index, (group, rows)) in groups.into_iter().enumerate() {
            let last_group = index + 1 == count;
            let mut body = card(theme);
            for (position, schedule) in rows.iter().enumerate() {
                let last = !last_group && position + 1 == rows.len();
                body = body.child(self.schedule_row(schedule, last, theme, cx));
            }
            if last_group {
                body = body.child(self.add_row(theme, cx));
            }
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap(px(8.))
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(group.title())
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted)
                                    .child(rows.len().to_string()),
                            ),
                    )
                    .child(body),
            );
        }
        div()
            .id("scheduled-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .bg(theme.chrome)
            .child(page.child(column))
    }

    /// The last row of the last card: Add schedule.
    fn add_row(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        row(theme, true)
            .id("scheduled-add")
            .cursor_pointer()
            .hover(move |s| s.bg(theme.hover))
            .text_size(px(TEXT_BASE))
            .text_color(theme.secondary)
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icons::icon(icons::KIT_PLUS, px(15.), theme.muted)),
            )
            .child("Add schedule")
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.edit(None, cx)))
    }

    fn schedule_row(
        &self,
        schedule: &ScheduleView,
        last: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let definition = &schedule.definition;
        let bot = definition
            .bot_id
            .as_ref()
            .and_then(|id| self.bots.iter().find(|bot| bot.id == *id));
        let project = definition
            .project_directory_id
            .as_ref()
            .and_then(|id| self.projects.iter().find(|project| project.id == *id))
            .map(|project| project_name(project, &self.titles));
        let view = schedule.clone();
        schedule_row(
            schedule,
            bot,
            project,
            last,
            theme,
            cx,
            move |page: &mut Self, cx| page.edit(Some(view.clone()), cx),
            |page: &mut Self, target, paused, cx| page.set_paused(target, paused, cx),
        )
    }
}

/// The one schedule row, wherever a schedule is listed (Scheduled and a bot's Runs tab): a bot's
/// face or a calendar, the name, "when · project", a Needs approval chip, the next run and the
/// switch. `pause` gets the revision shown and whether the schedule should now be off.
#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_row<V: 'static>(
    schedule: &ScheduleView,
    bot: Option<&Bot>,
    project: Option<String>,
    last: bool,
    theme: Theme,
    cx: &mut Context<V>,
    open: impl Fn(&mut V, &mut Context<V>) + 'static,
    pause: impl Fn(&mut V, ScheduleMutation, bool, &mut Context<V>) + 'static,
) -> AnyElement {
    let definition = &schedule.definition;
    let lead: AnyElement = match bot {
        Some(bot) => {
            let key = SharedString::from(format!("scheduled-face-{}", schedule.id));
            avatar::avatar(key, avatar::Look::of(bot), 20., theme).into_any_element()
        }
        None => icons::icon(icons::SB_CALENDAR, px(16.), theme.secondary).into_any_element(),
    };
    let when = timing_label(&definition.timing);
    let meta = match project {
        Some(project) => format!("{when} · {project}"),
        None => when.clone(),
    };
    let on = !definition.paused;
    let time = match schedule.next_at {
        Some(at) => format_time(at),
        None if !on => "Off".to_owned(),
        None => when,
    };
    let waiting = schedule
        .last
        .as_ref()
        .is_some_and(|last| last.state == OccurrenceState::PendingConfirmation);
    let name = if definition.name.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        definition.name.clone()
    };
    let target = mutation_target(schedule);
    row(theme, last)
        .id(SharedString::from(format!(
            "scheduled-open-{}",
            schedule.id
        )))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(lead),
        )
        .child(row_text(name, meta, theme))
        .when(waiting, |s| s.child(chip("Needs approval", None, theme)))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(px(12.5))
                .text_color(theme.secondary)
                .child(time),
        )
        .child(
            switch(
                SharedString::from(format!("scheduled-on-{}", schedule.id)),
                on,
                theme,
            )
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                pause(page, target.clone(), on, cx)
            })),
        )
        .child(super::layout::chevron(theme))
        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| open(page, cx)))
        .into_any_element()
}

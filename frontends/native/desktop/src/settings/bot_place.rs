//! A bot's place in a bot chat's side panel (mock workbench/bot/PlaceLists.svelte): the Chats,
//! Projects and Activity tabs, built from the bot page's own parts.
//! - Chats: the chats it started in your projects, Running then Recent, each with its face and
//!   its project, then how long its run has gone ("Running · 2m"), "Queued" while it waits to
//!   start, or when it last moved ("4m ago");
//! - Projects: what it made, the projects it has a copy of (each with ×), Add project and Any
//!   project; then what it left in its copy, each opening the chat to review it;
//! - Activity: its schedules and Add schedule, then what it did lately, each opening the chat it
//!   happened in.
//!
//! A list with nothing in it says so on one muted line, with its add row under it.
use super::{
    bots::{from_bot, of_bot},
    layout::{
        add_row, card, compact_section, empty, link_row, remove_button, row, row_icon, row_text,
        switch,
    },
    pick::{PickDialog, PickEvent, PickItem, PickSection},
    projects::badged_folder,
    schedules::{
        chip,
        editor::{EditorEvent, ScheduleEditor},
        schedule_row,
    },
};
use crate::{
    avatar, icons,
    live::{Live, LiveEvent},
    net,
    session::Session,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Entity, EventEmitter, KeyDownEvent,
    Subscription, Task, Window,
};
use kanto_client::{
    bots::BotConnection, connection::ClientError, conversations::ConversationConnection,
    projects::ProjectConnection, schedules::SchedulesConnection,
};
use kanto_contracts::{
    bots::{Bot, BotChange, BotEvent, BotEventKind, BotStartedChat, ProjectGrant, UpdateBot},
    projects::ProjectDirectory,
    schedules::{PauseSchedule, ScheduleMutation, ScheduleView},
};
use kanto_frontend_shared::presentation::{
    relative_time::{parse_timestamp, relative_time_ago, short_elapsed},
    row_status::RowStatus,
};
use std::{collections::HashMap, time::Duration};

/// The most schedule pages one read walks, as Scheduled does.
const MAX_PAGES: usize = 128;
const MINUTE: Duration = Duration::from_secs(60);
const SECOND: Duration = Duration::from_secs(1);
const PROJECTS_FAILURE: &str = "Couldn't change its projects.";
const SCHEDULE_FAILURE: &str = "Couldn't change the schedule.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaceKind {
    Chats,
    Projects,
    Activity,
}

/// Where a row leads: the chat window opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlaceEvent {
    OpenChat(i64),
    OpenSchedule(String),
    OpenProject(String),
}

pub(crate) struct BotPlace {
    session: Session,
    live: Entity<Live>,
    bot: Bot,
    /// The chats it started, newest first.
    chats: Vec<BotStartedChat>,
    /// The folders of the projects it made.
    made: Vec<String>,
    directories: Vec<ProjectDirectory>,
    project_titles: HashMap<i64, String>,
    schedules: Vec<ScheduleView>,
    /// What it did lately, newest first: the feed's first page.
    events: Vec<BotEvent>,
    /// What it left in its copies of projects.
    changes: Vec<BotChange>,
    /// A change to its projects on its way.
    saving: bool,
    picking: Option<(Entity<PickDialog>, Subscription)>,
    schedule_dialog: Option<(Entity<ScheduleEditor>, Subscription)>,
    _places: Option<Task<()>>,
    _directories: Option<Task<()>>,
    _schedules: Option<Task<()>>,
    _events: Option<Task<()>>,
    _changes: Option<Task<()>>,
    /// The chats that work now, in list order.
    working: Vec<i64>,
    _live: Subscription,
    /// The machine's lists changed: an allowed project request gives the bot that project.
    _lists: Subscription,
    _clock: Task<()>,
}

impl EventEmitter<PlaceEvent> for BotPlace {}

/// Running holds the chats it works in or that wait on you; Recent the rest. Each keeps its
/// newest-first order.
fn running(status: Option<RowStatus>) -> bool {
    matches!(
        status,
        Some(RowStatus::Working | RowStatus::Ask | RowStatus::Question)
    )
}

/// Every second while a working chat's run is under a minute old, else every minute.
fn clock_step(working: &[i64], starts: &HashMap<i64, i64>, now: i64) -> Duration {
    if working
        .iter()
        .filter_map(|chat| starts.get(chat))
        .any(|start| now - start < 60)
    {
        SECOND
    } else {
        MINUTE
    }
}

/// How a working chat's run goes: admitted and waiting to start, or started (when, once known).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Going {
    Queued,
    Running(Option<i64>),
}

/// A chat row's line, as the mock's place list: its project, then "Running · 2m" while it works
/// ("Running" until the start is known), "Queued" while its run waits to start, or when it last
/// moved, "4m ago".
fn place_meta(
    chat: &BotStartedChat,
    projects: &HashMap<i64, String>,
    going: Option<Going>,
    now: i64,
) -> String {
    let when = match going {
        Some(Going::Running(Some(start))) => format!("Running · {}", short_elapsed(now - start)),
        Some(Going::Running(None)) => "Running".to_owned(),
        Some(Going::Queued) => "Queued".to_owned(),
        None => relative_time_ago(parse_timestamp(&chat.updated_at), now),
    };
    let project = chat.project_id.and_then(|id| projects.get(&id));
    [project.map(String::as_str), Some(when.as_str())]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// An "In its copy" row's line: "3 files in its copy · +12 −4".
fn copy_meta(change: &BotChange) -> String {
    let files = if change.files == 1 { "file" } else { "files" };
    format!(
        "{} {files} in its copy · +{} −{}",
        change.files, change.added, change.removed
    )
}

/// What a Recent row says it did.
fn event_title(event: &BotEvent) -> String {
    match &event.kind {
        BotEventKind::RunStarted => "Started working".to_owned(),
        BotEventKind::RunFinished => "Finished".to_owned(),
        BotEventKind::RunFailed => {
            match event.reason.as_deref().filter(|reason| !reason.is_empty()) {
                Some(reason) => format!("Failed: {reason}"),
                None => "Failed".to_owned(),
            }
        }
        BotEventKind::ScheduleFired => {
            match event.schedule.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => format!("Ran {name}"),
                None => "Ran a schedule".to_owned(),
            }
        }
        BotEventKind::Wrote => "Wrote a message".to_owned(),
    }
}

/// A Recent row's line, as the mock's: where it happened, then when, "4m ago".
fn event_meta(event: &BotEvent, now: i64) -> String {
    let when = relative_time_ago(Some(event.at), now);
    [event.chat_title.as_str(), when.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn event_icon(kind: &BotEventKind) -> &'static str {
    match kind {
        BotEventKind::RunStarted => icons::KIT_PLAY,
        BotEventKind::RunFinished => icons::KIT_CHECK,
        BotEventKind::RunFailed => icons::LU_ALERT,
        BotEventKind::ScheduleFired => icons::KIT_CLOCK,
        BotEventKind::Wrote => icons::KIT_MESSAGES,
    }
}

/// The projects it has a copy of, past the ones it made.
fn given<'a>(bot: &'a Bot, made: &'a [String]) -> impl Iterator<Item = &'a ProjectGrant> {
    bot.projects
        .rows
        .iter()
        .filter(move |grant| !made.contains(&grant.project_id))
}

impl BotPlace {
    pub(crate) fn new(
        session: Session,
        live: Entity<Live>,
        bot: Bot,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut place = Self {
            session,
            _live: cx.observe(&live, |place, _, cx| {
                place.sync_clock(cx);
                cx.notify();
            }),
            _lists: cx.subscribe(&live, |place, _, event: &LiveEvent, cx| {
                if matches!(event, LiveEvent::Lists(machine) if *machine == place.session.machine) {
                    place.reload_bot(cx);
                }
            }),
            live,
            bot,
            chats: Vec::new(),
            made: Vec::new(),
            directories: Vec::new(),
            project_titles: HashMap::new(),
            schedules: Vec::new(),
            events: Vec::new(),
            changes: Vec::new(),
            saving: false,
            picking: None,
            schedule_dialog: None,
            _places: None,
            _directories: None,
            _schedules: None,
            _events: None,
            _changes: None,
            working: Vec::new(),
            _clock: Self::clock(MINUTE, cx),
        };
        place.load_places(cx);
        place.load_directories(cx);
        place.load_schedules(cx);
        place.load_events(cx);
        place.load_changes(cx);
        place
    }

    pub(crate) fn bot_id(&self) -> &str {
        &self.bot.id
    }

    /// Ticks once a minute, so "2m" stays true while the panel is open.
    /// Ticks once a minute, so "2m" stays true while the list is open; every second only while a
    /// run under a minute shows its seconds (the mock's PlaceLists timer).
    fn clock(first: Duration, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut step = first;
            loop {
                cx.background_executor().timer(step).await;
                match this.update(cx, |place, cx| {
                    cx.notify();
                    place.step(chrono::Utc::now().timestamp(), cx)
                }) {
                    Ok(next) => step = next,
                    Err(_) => break,
                }
            }
        })
    }

    fn step(&self, now: i64, cx: &App) -> Duration {
        clock_step(&self.working, &self.starts(cx), now)
    }

    /// When each working chat's run started: the machine's chat list has it freshest, else the
    /// bot's own chat list.
    fn starts(&self, cx: &App) -> HashMap<i64, i64> {
        let live = self.live.read(cx);
        let key = live.key_for(&self.session);
        self.chats
            .iter()
            .filter(|chat| self.working.contains(&chat.chat_id))
            .filter_map(|chat| {
                key.and_then(|key| live.running_since(key, chat.chat_id))
                    .or(chat.running_since)
                    .map(|start| (chat.chat_id, start))
            })
            .collect()
    }

    /// Its chats that work now, in list order.
    fn working_chats(&self, cx: &App) -> Vec<i64> {
        let live = self.live.read(cx);
        let Some(key) = live.key_for(&self.session) else {
            return Vec::new();
        };
        self.chats
            .iter()
            .filter(|chat| live.status(key, chat.chat_id) == Some(RowStatus::Working))
            .map(|chat| chat.chat_id)
            .collect()
    }

    /// Sets the clock again when the chats that work change.
    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        let working = self.working_chats(cx);
        if working == self.working {
            return;
        }
        self.working = working;
        let step = self.step(chrono::Utc::now().timestamp(), cx);
        self._clock = Self::clock(step, cx);
    }

    /// Its chats (every page of them), the projects it made and the projects' names. Quiet on
    /// failure: the lists read as empty.
    fn load_places(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let bot = self.bot.id.clone();
        self._places = Some(net::run_owned(
            cx,
            async move {
                let projects = connection.list_projects().await;
                let made = connection.bot_made_projects(bot.clone()).await;
                let mut chats = Vec::new();
                let mut before = None;
                loop {
                    let page = connection.bot_started_chats(bot.clone(), before).await?;
                    chats.extend(page.chats);
                    // The cursor only moves back; one that doesn't is the last page.
                    match page.next_before {
                        Some(next) if before.is_none_or(|before| next < before) => {
                            before = Some(next)
                        }
                        _ => break,
                    }
                }
                Ok::<_, ClientError>((projects, made, chats))
            },
            |place: &mut Self, result, cx| {
                place._places = None;
                let Ok((projects, made, chats)) = result else {
                    return;
                };
                if let Ok(made) = made {
                    place.made = made;
                }
                if let Ok(projects) = projects {
                    place.project_titles = projects
                        .into_iter()
                        .map(|project| (project.id, project.title))
                        .collect();
                }
                place.chats = chats;
                place.sync_clock(cx);
                cx.notify();
            },
        ));
    }

    /// This machine's projects: their names, and what Add project offers.
    fn load_directories(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self._directories = Some(net::run_owned(
            cx,
            async move { connection.projects().await },
            |place: &mut Self, result, cx| {
                place._directories = None;
                if let Ok(directories) = result {
                    place.directories = directories;
                    cx.notify();
                }
            },
        ));
    }

    /// Its live schedules, every page of them, soonest first.
    fn load_schedules(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let bot = self.bot.id.clone();
        self._schedules = Some(net::run_owned(
            cx,
            async move {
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
                Ok::<_, ClientError>(of_bot(schedules, &bot))
            },
            |place: &mut Self, result, cx| {
                place._schedules = None;
                if let Ok(schedules) = result {
                    place.schedules = schedules;
                    cx.notify();
                }
            },
        ));
    }

    /// What it did lately: the feed's newest page. Quiet on failure: the section stays away.
    fn load_events(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let bot = self.bot.id.clone();
        self._events = Some(net::run_owned(
            cx,
            async move { net::retry_read(|| connection.bot_events(bot.clone(), None)).await },
            |place: &mut Self, result, cx| {
                place._events = None;
                if let Ok(page) = result {
                    place.events = page.events;
                    cx.notify();
                }
            },
        ));
    }

    /// What it left in its copies. Quiet on failure, like a copy that couldn't be checked.
    fn load_changes(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let bot = self.bot.id.clone();
        self._changes = Some(net::run_owned(
            cx,
            async move { net::retry_read(|| connection.bot_copy_changes(bot.clone())).await },
            |place: &mut Self, result, cx| {
                place._changes = None;
                if let Ok(changes) = result {
                    place.changes = changes;
                    cx.notify();
                }
            },
        ));
    }

    /// The bot as saved now, after a change that didn't land.
    fn reload_bot(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let id = self.bot.id.clone();
        net::run_owned(
            cx,
            async move { connection.bots().await },
            move |place: &mut Self, result, cx| {
                if let Some(bot) = result
                    .ok()
                    .and_then(|bots| bots.into_iter().find(|bot| bot.id == id))
                {
                    place.bot = bot;
                    cx.notify();
                }
            },
        )
        .detach();
    }

    fn project_name(&self, folder: &str) -> Option<&str> {
        self.directories
            .iter()
            .find(|project| project.id == folder)
            .map(|project| project.label.as_str())
    }

    /// A change to the projects it has, shown at once and saved; one that doesn't land goes back
    /// with a toast.
    fn change_projects(
        &mut self,
        change: impl FnOnce(&mut kanto_contracts::bots::BotProjects),
        cx: &mut Context<Self>,
    ) {
        if self.saving || self.bot.revision == 0 {
            return;
        }
        let before = self.bot.projects.clone();
        change(&mut self.bot.projects);
        if self.bot.projects == before {
            return;
        }
        self.saving = true;
        let request = UpdateBot {
            id: self.bot.id.clone(),
            expected_revision: self.bot.revision,
            draft: from_bot(&self.bot),
        };
        let connection = self.session.connection.clone();
        net::run_owned(
            cx,
            async move { connection.update_bot(request).await },
            move |place: &mut Self, result, cx| {
                place.saving = false;
                match result {
                    Ok(saved) => place.bot = saved,
                    Err(_) => {
                        place.bot.projects = before;
                        crate::toast::show(PROJECTS_FAILURE, cx);
                        place.reload_bot(cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    fn remove_project(&mut self, folder: String, cx: &mut Context<Self>) {
        self.change_projects(
            |projects| projects.rows.retain(|grant| grant.project_id != folder),
            cx,
        );
    }

    fn add_project(&mut self, folder: String, cx: &mut Context<Self>) {
        self.change_projects(
            |projects| {
                if !projects.rows.iter().any(|grant| grant.project_id == folder) {
                    projects.rows.push(ProjectGrant::new(folder));
                }
            },
            cx,
        );
    }

    /// Add project: every project it hasn't got, found by name or path.
    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.picking.is_some() {
            return;
        }
        let has = |id: &str| {
            self.made.iter().any(|made| made == id)
                || self
                    .bot
                    .projects
                    .rows
                    .iter()
                    .any(|grant| grant.project_id == id)
        };
        let items = self
            .directories
            .iter()
            .filter(|project| !has(&project.id))
            .map(|project| {
                PickItem::new(project.id.clone(), project.label.clone())
                    .meta(project.path.clone())
                    .icon(icons::KIT_FOLDER)
            })
            .collect::<Vec<_>>();
        let sections = vec![PickSection::new("Projects", items)];
        let dialog = cx.new(|cx| {
            PickDialog::new(
                "Add project",
                "Search projects",
                "Every project is already here",
                sections,
                window,
                cx,
            )
        });
        let events = cx.subscribe(&dialog, |place: &mut Self, _, event: &PickEvent, cx| {
            place.picking = None;
            if let PickEvent::Picked(folder) = event {
                place.add_project(folder.clone(), cx);
            }
            cx.notify();
        });
        self.picking = Some((dialog, events));
        cx.notify();
    }

    /// A schedule row's switch: on or off at the revision the row shows.
    fn pause_schedule(&mut self, target: ScheduleMutation, paused: bool, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        net::run_owned(
            cx,
            async move {
                connection
                    .pause_schedule(PauseSchedule { target, paused })
                    .await
            },
            |place: &mut Self, result, cx| {
                if result.is_err() {
                    crate::toast::show(SCHEDULE_FAILURE, cx);
                }
                place.load_schedules(cx);
            },
        )
        .detach();
    }

    /// Add schedule: the new-schedule dialog, running as this bot.
    fn add_schedule(&mut self, cx: &mut Context<Self>) {
        if self.schedule_dialog.is_some() {
            return;
        }
        let session = self.session.clone();
        let bot = self.bot.clone();
        let dialog = cx.new(|cx| ScheduleEditor::for_bot(session, &bot, cx));
        let events = cx.subscribe(&dialog, |place: &mut Self, _, event: &EditorEvent, cx| {
            match event {
                EditorEvent::Close => place.schedule_dialog = None,
                EditorEvent::Changed => place.load_schedules(cx),
                // A new schedule has no runs to start or chats to open yet.
                EditorEvent::Run(_) | EditorEvent::OpenChat(_) => {}
            }
            cx.notify();
        });
        self.schedule_dialog = Some((dialog, events));
        cx.notify();
    }

    /// The list a place tab shows, with a dialog over the panel while one is open.
    pub(crate) fn list(
        &mut self,
        kind: PlaceKind,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sections = match kind {
            PlaceKind::Chats => self.chats_list(theme, cx),
            PlaceKind::Projects => self.projects_list(theme, cx),
            PlaceKind::Activity => {
                let mut sections = vec![self.schedules_section(theme, cx)];
                sections.extend(self.events_section(theme, cx));
                sections
            }
        };
        div()
            .id(match kind {
                PlaceKind::Chats => "bot-place-chats",
                PlaceKind::Projects => "bot-place-projects",
                PlaceKind::Activity => "bot-place-activity",
            })
            .size_full()
            .overflow_y_scroll()
            .pt(px(16.))
            .px(px(16.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .children(sections)
            .children(
                self.picking
                    .as_ref()
                    .map(|(dialog, _)| dialog.clone().into_any_element()),
            )
            .children(
                self.schedule_dialog
                    .as_ref()
                    .map(|(dialog, _)| dialog.clone().into_any_element()),
            )
            .into_any_element()
    }

    fn chats_list(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.chats.is_empty() {
            return vec![card(theme)
                .child(empty("No chats yet", theme))
                .into_any_element()];
        }
        let live = self.live.read(cx);
        let key = live.key_for(&self.session);
        let statuses = self
            .chats
            .iter()
            .map(|chat| key.and_then(|key| live.status(key, chat.chat_id)))
            .collect::<Vec<_>>();
        let now = chrono::Utc::now().timestamp();
        let starts = self.starts(cx);
        let mut sections = Vec::new();
        for (title, live_group) in [("Running", true), ("Recent", false)] {
            let members = self
                .chats
                .iter()
                .zip(&statuses)
                .enumerate()
                .filter(|(_, (_, status))| running(**status) == live_group)
                .collect::<Vec<_>>();
            if members.is_empty() {
                continue;
            }
            let count = members.len();
            let mut rows = card(theme);
            for (at, (index, (chat, status))) in members.into_iter().enumerate() {
                let chat_id = chat.chat_id;
                let working = *status == Some(RowStatus::Working);
                // The machine's chat list is freshest; the bot's own list says it too.
                let queued = key
                    .and_then(|key| live.queued(key, chat_id))
                    .unwrap_or(chat.queued);
                let going = working.then(|| {
                    if queued {
                        Going::Queued
                    } else {
                        Going::Running(starts.get(&chat_id).copied())
                    }
                });
                let meta = place_meta(chat, &self.project_titles, going, now);
                let face = avatar::avatar(
                    ("bot-place-face", index),
                    avatar::Look::of(&self.bot),
                    20.,
                    theme,
                );
                let end = match status {
                    Some(RowStatus::Working) => Some(crate::workspace::status_running(
                        theme,
                        format!("bot-place-chat-{chat_id}"),
                    )),
                    Some(RowStatus::Ask | RowStatus::Question) => {
                        Some(crate::sidebar::row_needs_dot(theme).into_any_element())
                    }
                    Some(status @ (RowStatus::Failed | RowStatus::Limited)) => {
                        Some(chip(status.label(), None, theme).into_any_element())
                    }
                    _ => None,
                };
                rows = rows.child(
                    link_row(
                        ("bot-place-chat", index),
                        face.into_any_element(),
                        chat.title.clone(),
                        meta,
                        end,
                        at + 1 == count,
                        theme,
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PlaceEvent::OpenChat(chat_id))
                    })),
                );
            }
            sections.push(compact_section(title, div(), rows, theme).into_any_element());
        }
        sections
    }

    fn project_link(
        &self,
        id: (&'static str, usize),
        folder: &str,
        lead: AnyElement,
        end: Option<AnyElement>,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> AnyElement {
        let title = self.project_name(folder).unwrap_or("Unavailable project");
        let open = folder.to_owned();
        link_row(id, lead, title, "", end, false, theme)
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(PlaceEvent::OpenProject(open.clone()))
            }))
            .into_any_element()
    }

    fn projects_list(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut sections = Vec::new();
        if !self.made.is_empty() {
            let mut rows = card(theme);
            for (index, folder) in self.made.iter().enumerate() {
                let lead =
                    badged_folder(16., Some(&self.bot), theme.panel, theme).into_any_element();
                rows = rows.child(self.project_link(
                    ("bot-place-made", index),
                    folder,
                    lead,
                    None,
                    cx,
                    theme,
                ));
            }
            sections.push(
                compact_section(&format!("Made by {}", self.bot.name), div(), rows, theme)
                    .into_any_element(),
            );
        }
        let mut rows = card(theme);
        let given = given(&self.bot, &self.made)
            .map(|grant| grant.project_id.clone())
            .collect::<Vec<_>>();
        if given.is_empty() {
            rows = rows.child(empty("No projects yet", theme));
        }
        for (index, folder) in given.into_iter().enumerate() {
            let remove = folder.clone();
            let key_remove = folder.clone();
            let end = remove_button(("bot-place-remove", index), theme)
                .on_click(cx.listener(move |place, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    place.remove_project(remove.clone(), cx);
                }))
                .on_key_down(cx.listener(move |place, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        place.remove_project(key_remove.clone(), cx);
                    }
                }))
                .into_any_element();
            let lead = row_icon(icons::KIT_FOLDER, theme).into_any_element();
            rows = rows.child(self.project_link(
                ("bot-place-given", index),
                &folder,
                lead,
                Some(end),
                cx,
                theme,
            ));
        }
        let any = self.bot.projects.any_project;
        rows = rows
            .child(
                add_row("bot-place-add-project", "Add project", theme)
                    .when(self.saving, |row| row.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|place, _: &ClickEvent, window, cx| {
                        place.open_picker(window, cx)
                    })),
            )
            .child(
                row(theme, true)
                    .child(row_icon(icons::KIT_LAYERS, theme))
                    .child(row_text(
                        "Any project",
                        "Copies any project it needs",
                        theme,
                    ))
                    .child(
                        switch("bot-place-any-project", any, theme).on_click(cx.listener(
                            move |place, _: &ClickEvent, _, cx| {
                                place.change_projects(|projects| projects.any_project = !any, cx)
                            },
                        )),
                    ),
            );
        sections.push(compact_section("Has a copy of", div(), rows, theme).into_any_element());
        sections.extend(self.changes_section(theme, cx));
        sections
    }

    /// The mock's "In its copy": each project it left changes in, opening its newest chat there
    /// to review them.
    fn changes_section(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let changed = self
            .changes
            .iter()
            .filter(|change| change.files > 0)
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return None;
        }
        let count = changed.len();
        let mut rows = card(theme);
        for (index, change) in changed.into_iter().enumerate() {
            let title = self
                .project_name(&change.project_id)
                .unwrap_or("Unavailable project")
                .to_owned();
            let row = link_row(
                ("bot-place-copy", index),
                row_icon(icons::KIT_FILE, theme).into_any_element(),
                title,
                copy_meta(change),
                None,
                index + 1 == count,
                theme,
            );
            rows = rows.child(match change.chat_id {
                Some(chat_id) => row.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(PlaceEvent::OpenChat(chat_id))
                })),
                None => row.cursor_default(),
            });
        }
        Some(compact_section("In its copy", div(), rows, theme).into_any_element())
    }

    /// The mock's Activity "Recent": what it did, each opening the chat it happened in.
    fn events_section(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.events.is_empty() {
            return None;
        }
        let now = chrono::Utc::now().timestamp();
        let count = self.events.len();
        let mut rows = card(theme);
        for (index, event) in self.events.iter().enumerate() {
            let chat_id = event.chat_id;
            rows = rows.child(
                link_row(
                    ("bot-place-event", index),
                    row_icon(event_icon(&event.kind), theme).into_any_element(),
                    event_title(event),
                    event_meta(event, now),
                    None,
                    index + 1 == count,
                    theme,
                )
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(PlaceEvent::OpenChat(chat_id))
                })),
            );
        }
        Some(compact_section("Recent", div(), rows, theme).into_any_element())
    }

    fn schedules_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = card(theme);
        if self.schedules.is_empty() {
            rows = rows.child(empty("No schedules yet", theme));
        }
        for schedule in &self.schedules {
            let project = schedule
                .definition
                .project_directory_id
                .as_deref()
                .and_then(|folder| self.project_name(folder))
                .map(str::to_owned);
            let id = schedule.id.clone();
            rows = rows.child(schedule_row(
                schedule,
                Some(&self.bot),
                project,
                false,
                theme,
                cx,
                move |_: &mut Self, cx| cx.emit(PlaceEvent::OpenSchedule(id.clone())),
                |place: &mut Self, target, paused, cx| place.pause_schedule(target, paused, cx),
            ));
        }
        rows = rows.child(
            add_row("bot-place-add-schedule", "Add schedule", theme)
                .on_click(cx.listener(|place, _: &ClickEvent, _, cx| place.add_schedule(cx))),
        );
        compact_section("Schedules", div(), rows, theme).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_says_what_it_did_where_and_when() {
        let event = |kind, reason: Option<&str>, schedule: Option<&str>| BotEvent {
            id: "e".into(),
            kind,
            at: 1_000,
            chat_id: 4,
            chat_title: "Price check".into(),
            project_id: None,
            run_id: None,
            schedule: schedule.map(str::to_owned),
            reason: reason.map(str::to_owned),
        };
        let failed = event(BotEventKind::RunFailed, Some("The key was refused."), None);
        assert_eq!(event_title(&failed), "Failed: The key was refused.");
        assert_eq!(event_meta(&failed, 1_300), "Price check · 5m ago");
        let fired = event(
            BotEventKind::ScheduleFired,
            None,
            Some("Morning price check"),
        );
        assert_eq!(event_title(&fired), "Ran Morning price check");
        assert_eq!(
            event_title(&event(BotEventKind::Wrote, None, None)),
            "Wrote a message"
        );
    }

    #[test]
    fn running_holds_work_and_waits_on_you() {
        assert!(running(Some(RowStatus::Working)));
        assert!(running(Some(RowStatus::Ask)));
        assert!(running(Some(RowStatus::Question)));
        assert!(!running(Some(RowStatus::Failed)));
        assert!(!running(Some(RowStatus::Idle)));
        assert!(!running(None));
    }

    #[test]
    fn a_chat_row_says_how_long_it_runs_or_when_it_moved() {
        let now = 1_000_000;
        let chat = |project_id, updated_at: &str| BotStartedChat {
            chat_id: 7,
            title: "Weekly check".into(),
            project_id,
            updated_at: updated_at.into(),
            running_since: None,
            queued: false,
        };
        let projects = HashMap::from([(4, "Site".to_owned())]);
        let moved = (now - 240).to_string();
        assert_eq!(
            place_meta(
                &chat(Some(4), &moved),
                &projects,
                Some(Going::Running(Some(now - 120))),
                now
            ),
            "Site · Running · 2m"
        );
        assert_eq!(
            place_meta(
                &chat(None, &moved),
                &projects,
                Some(Going::Running(Some(now - 12))),
                now
            ),
            "Running · 12s"
        );
        assert_eq!(
            place_meta(
                &chat(Some(4), &moved),
                &projects,
                Some(Going::Running(None)),
                now
            ),
            "Site · Running"
        );
        assert_eq!(
            place_meta(&chat(Some(4), &moved), &projects, Some(Going::Queued), now),
            "Site · Queued"
        );
        assert_eq!(
            place_meta(&chat(Some(4), &moved), &projects, None, now),
            "Site · 4m ago"
        );
        assert_eq!(
            place_meta(&chat(None, &(now - 5).to_string()), &projects, None, now),
            "now"
        );
    }

    #[test]
    fn the_clock_ticks_seconds_only_under_a_minute() {
        let young = HashMap::from([(1, 990)]);
        assert_eq!(clock_step(&[1], &young, 1_000), SECOND);
        assert_eq!(clock_step(&[1], &HashMap::from([(1, 900)]), 1_000), MINUTE);
        assert_eq!(clock_step(&[], &young, 1_000), MINUTE);
    }

    #[test]
    fn given_projects_leave_out_the_ones_it_made() {
        let mut bot: Bot = serde_json::from_value(serde_json::json!({
            "id": "scout", "name": "Scout", "icon": "", "instructions": "",
            "provider": "", "model": "", "thinking_variant": "medium", "created_at": 0
        }))
        .unwrap();
        bot.projects = kanto_contracts::bots::BotProjects::chosen(vec![
            ProjectGrant::new("made".into()),
            ProjectGrant::new("lab".into()),
        ]);
        let made = vec!["made".to_owned()];
        let ids = given(&bot, &made)
            .map(|grant| grant.project_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["lab"]);
    }
}

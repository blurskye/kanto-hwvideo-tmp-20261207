//! Feature-owned schedule list/edit/activity. Settings only composes this panel.
mod form;
mod picker_row;
mod runs_with;
mod state;
use crate::{
    features::settings::kit::{SkAddRow, SkCard, SkIcon, SkRow, SkSwitch},
    features::{run_view, session::Endpoint},
    models::AppState,
    primitives::controls::{Button, Div, Section},
};
use dioxus::{core::Task, prelude::*};
use kanto_client::{
    connection::ClientError, projects::ProjectConnection, schedules::SchedulesConnection,
};
use kanto_contracts::{
    runs::access::AccessScope,
    schedules::*,
    tasks::{TaskExecutionStatus, TaskHandle, TaskLimits},
};
use std::rc::Rc;

#[derive(Clone, Default, PartialEq)]
struct Choices {
    projects: Vec<(String, String)>,
    error: Option<String>,
}
#[derive(Clone)]
struct OpenEditor {
    key: usize,
    id: String,
    source: run_view::Source,
    view: Option<ScheduleView>,
    /// Where a new schedule starts (one made for a bot); unset for a blank one.
    seed: Option<ScheduleDefinition>,
    owner: Option<(String, String)>,
}
impl PartialEq for OpenEditor {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
#[derive(Clone)]
struct ScheduleScope {
    source: run_view::Source,
    generation: crate::features::draft::Edit,
}
impl PartialEq for ScheduleScope {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation
    }
}
/// Scheduled lists the prompt schedules that are not deleted; past runs of a
/// deleted one stay in its chats.
const LISTED: Option<ScheduleListFilter> = Some(ScheduleListFilter::ActivePrompts);

#[derive(Clone, Default)]
struct Panel {
    source: Option<run_view::Source>,
    filter: Option<ScheduleListFilter>,
    rows: Option<Vec<ScheduleView>>,
    unavailable: Vec<UnavailableSchedule>,
    next: Option<String>,
    reference_read: Option<run_view::Source>,
    support: Option<ScheduleSupport>,
    notice: Option<String>,
    pending: bool,
    loading: bool,
    choices: Choices,
    editors: Vec<OpenEditor>,
    selected: Option<usize>,
    next_editor_key: usize,
    generation: usize,
}
impl Panel {
    /// A saved or paused schedule replaces its row; a deleted one leaves the list.
    fn update_row(&mut self, view: ScheduleView) {
        if !self.source.as_ref().is_some_and(owner_current)
            || self.filter != LISTED
            || view.definition.workflow.is_some()
            || self
                .rows
                .iter()
                .flatten()
                .any(|row| row.id == view.id && row.revision > view.revision)
        {
            return;
        }
        if self.loading {
            self.generation += 1;
            self.loading = false;
        }
        if let Some(rows) = &mut self.rows {
            if view.retired {
                rows.retain(|row| row.id != view.id);
            } else {
                replace_row(rows, view);
            }
        }
    }
}

fn replace_row(rows: &mut Vec<ScheduleView>, view: ScheduleView) {
    if let Some(row) = rows.iter_mut().find(|row| row.id == view.id) {
        *row = view;
    } else {
        rows.push(view);
    }
}

fn append_rows(rows: &mut Vec<ScheduleView>, more: Vec<ScheduleView>) {
    for row in more {
        if !rows.iter().any(|existing| existing.id == row.id) {
            rows.push(row);
        }
    }
}

fn owner_current(source: &run_view::Source) -> bool {
    source.root_current() && source.authority_current()
}
fn endpoint(source: &run_view::Source) -> Result<&Endpoint, ClientError> {
    if !owner_current(source) {
        return Err(ClientError::StaleContext);
    }
    source.connection.endpoint.as_ref().map_err(Clone::clone)
}
fn observe(
    app: Signal<AppState>,
    mut panel: Signal<Panel>,
    filter: Option<ScheduleListFilter>,
    append: bool,
) {
    let after = {
        let state = panel.peek();
        if state.pending || state.loading {
            return;
        }
        if append {
            state.next.clone()
        } else {
            None
        }
    };
    if append && after.is_none() {
        return;
    }
    let source = run_view::capture(app);
    let source_for_rows = source.clone();
    let generation = {
        let mut state = panel.write();
        state.loading = true;
        state.generation += 1;
        state.generation
    };
    // Both reads belong to this panel, not the longer-lived connection.
    spawn(async move {
        let source = source_for_rows;
        let result = match endpoint(&source) {
            Ok(c) => c.list_filtered_schedules(after, filter).await,
            Err(error) => Err(error),
        };
        if !owner_current(&source) || panel.peek().generation != generation {
            return;
        }
        let mut state = panel.write();
        state.loading = false;
        match result {
            Ok(page) => {
                if append {
                    if let Some(rows) = &mut state.rows {
                        append_rows(rows, page.schedules);
                    }
                    state.unavailable.extend(page.unavailable);
                } else {
                    state.rows = Some(page.schedules);
                    state.unavailable = page.unavailable;
                }
                state.source = Some(source);
                state.filter = filter;
                state.next = page.next_after;
                state.notice = None;
            }
            Err(_) => state.notice = Some("Couldn't load schedules.".into()),
        }
    });
    if !append {
        read_choices(panel, source);
    }
}
/// The projects the rows and the editor name, read once per owner.
fn read_choices(mut panel: Signal<Panel>, source: run_view::Source) {
    if !panel
        .peek()
        .reference_read
        .as_ref()
        .is_some_and(owner_current)
    {
        panel.write().reference_read = Some(source.clone());
        spawn(async move {
            let reference = match endpoint(&source) {
                Ok(c) => Some(futures_util::join!(c.schedule_support(), c.projects())),
                Err(_) => None,
            };
            if !owner_current(&source) {
                return;
            }
            let mut state = panel.write();
            state.reference_read = None;
            let Some((support, projects)) = reference else {
                return;
            };
            state.support = support.ok();
            state.choices.error = projects
                .is_err()
                .then(|| "Couldn't load projects.".to_owned());
            if let Ok(projects) = projects {
                state.choices.projects = projects.into_iter().map(|p| (p.id, p.label)).collect();
            }
        });
    }
}
fn open(
    mut panel: Signal<Panel>,
    source: run_view::Source,
    id: String,
    view: Option<ScheduleView>,
    seed: Option<ScheduleDefinition>,
) {
    let mut state = panel.write();
    if let Some(editor) = state
        .editors
        .iter()
        .find(|e| e.id == id && owner_current(&e.source))
    {
        let key = editor.key;
        state.selected = Some(key);
        return;
    }
    let owner = source
        .app
        .peek()
        .auth
        .owner_identity()
        .map(|b| (b.runtime_id.clone(), b.principal_id.clone()));
    let key = state.next_editor_key;
    state.next_editor_key += 1;
    state.editors.push(OpenEditor {
        key,
        id,
        source,
        view,
        seed,
        owner,
    });
    state.selected = Some(key);
}
fn create(app: Signal<AppState>, mut panel: Signal<Panel>, seed: Option<ScheduleDefinition>) {
    if panel.peek().pending || panel.peek().loading {
        return;
    }
    let source = run_view::capture(app);
    panel.write().pending = true;
    spawn(async move {
        let result = match endpoint(&source) {
            Ok(c) => c.schedule_operation_id().await,
            Err(e) => Err(e),
        };
        if !owner_current(&source) {
            return;
        }
        panel.write().pending = false;
        match result {
            Ok(id) => open(panel, source, id, None, seed),
            Err(_) => crate::features::notice::show(app, "Couldn't create schedule"),
        }
    });
}
#[component]
pub(crate) fn SchedulesSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] desktop: bool,
    #[props(default)] phone_back: Option<EventHandler<()>>,
) -> Element {
    let mut panel = use_signal(Panel::default);
    let filter = LISTED;
    let scope = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.chat_sessions.authority.clone(),
        )
    });
    use_effect(use_reactive!(|active| {
        let _ = scope();
        let current = {
            let state = panel.peek();
            state.filter == filter && state.source.as_ref().is_some_and(owner_current)
        };
        if active && !current {
            panel.with_mut(|p| {
                p.pending = false;
                p.loading = false;
                p.choices = Choices::default();
                p.support = None;
            });
            observe(app, panel, filter, false);
        }
    }));
    let snapshot = panel();
    let current = snapshot.filter == filter && snapshot.source.as_ref().is_some_and(owner_current);
    let rows = if current { snapshot.rows.clone() } else { None };
    let now = crate::platform::clock::now_seconds();
    let groups = rows
        .as_deref()
        .map(|rows| day_groups(rows, now, crate::platform::clock::utc_offset_minutes(now)))
        .unwrap_or_default();
    let unavailable = snapshot
        .unavailable
        .into_iter()
        .filter(|row| current && !row.retired)
        .collect::<Vec<_>>();
    let editors = snapshot.editors.clone();
    let unsaved = editors
        .iter()
        .filter(|e| {
            e.view.is_none()
                && app.peek().auth.owner_identity().is_some_and(|b| {
                    e.owner.as_ref() == Some(&(b.runtime_id.clone(), b.principal_id.clone()))
                })
        })
        .map(|e| e.key)
        .collect::<Vec<_>>();
    let pending = snapshot.pending || snapshot.loading;
    let listed = rows.is_some();
    let last = groups.len().saturating_sub(1);
    let empty = groups.is_empty();
    rsx! {
        Section {class:if desktop {"desktop-scheduled-view"} else {"phone-schedules"},inert:(!active).then_some("true"),aria_label:"Scheduled",
            style { dangerous_inner_html: include_str!("schedules/schedule.css") }
            if let Some(back) = phone_back.filter(|_| !desktop) {
                header { class: "pd-bar",
                    Button { r#type: "button", class: "pd-icon", aria_label: "Back", onclick: move |_| back.call(()),
                        crate::features::settings::kit::SkIcon { name: "back", size: 18 }
                    }
                    h1 { "Scheduled" }
                    Button { r#type: "button", class: "pd-icon", aria_label: "Add schedule", disabled: pending, onclick: move |_| create(app, panel, None),
                        crate::features::settings::kit::SkIcon { name: "plus", size: 18 }
                    }
                }
            }
            Div { class: if desktop {"desktop-scheduled-scroll"} else {"phone-schedules-scroll"},
            Div { class: if desktop {"desktop-scheduled-inner sk-page schedule-list"} else {"phone-schedules-inner sk-page schedule-list"},
            if desktop { h1 { class: "sk-page-title", "Scheduled" } }
            if let Some(notice)=snapshot.notice {
                Div { class: "sk-context-alert",
                    p { role: "alert", class: "sk-alert", "{notice}" }
                    Button {r#type:"button",class:"sk-btn",disabled:pending,onclick:move |_|observe(app,panel,filter,false),"Retry"}
                }
            }
            if snapshot.selected.is_none() {
                if !unsaved.is_empty() {
                    section { aria_label: "Not created yet",
                        div { class: "sk-section-head", h2 { "Not created yet" } }
                        SkCard {
                            for key in unsaved {
                                SkRow { key: "unsaved-{key}", title: "New schedule", icon: "calendar",
                                    onclick: move |_| panel.write().selected = Some(key) }
                            }
                        }
                    }
                }
                if listed {
                    for (index, (day, items)) in groups.into_iter().enumerate() {
                        section { key: "{day}", aria_label: day,
                            div { class: "sk-section-head", h2 { "{day}" span { class: "sk-count", "{items.len()}" } } }
                            SkCard {
                                for row in items {
                                    ScheduleRow { key: "{row.id}", app, panel, choices: snapshot.choices.clone(), row, pending, desktop, now }
                                }
                                if index == last && snapshot.next.is_some() {
                                    SkRow { title: "Show more", icon: "down", disabled: pending, onclick: move |_| observe(app, panel, filter, true) }
                                }
                                if index == last { SkAddRow { label: "Add schedule", disabled: pending, on_click: move |_| create(app, panel, None) } }
                            }
                        }
                    }
                    if empty {
                        SkCard {
                            p { class: "sk-empty-line", "Nothing scheduled yet" }
                            if snapshot.next.is_some() {
                                SkRow { title: "Show more", icon: "down", disabled: pending, onclick: move |_| observe(app, panel, filter, true) }
                            }
                            SkAddRow { label: "Add schedule", disabled: pending, on_click: move |_| create(app, panel, None) }
                        }
                    }
                    if !unavailable.is_empty() {
                        section { aria_label: "Can't run",
                            div { class: "sk-section-head", h2 { "Can't run" span { class: "sk-count", "{unavailable.len()}" } } }
                            SkCard {
                                for row in unavailable {
                                    UnavailableScheduleRow { key: "{row.id}", row }
                                }
                            }
                        }
                    }
                }
            }
            }
            }
            // Retained forms keep their draft and Undo state across navigation.
        for editor in editors {
            Div {key:"schedule-editor-{editor.key}",class:"desktop-schedule-overlay",hidden:snapshot.selected!=Some(editor.key),inert:(snapshot.selected!=Some(editor.key) || !active).then_some("true"),
                form::ScheduleEditor {app,desktop,page:true,editor:Rc::new(editor.clone()),choices:Rc::new(snapshot.choices.clone()),active:active && snapshot.selected==Some(editor.key),
                    on_back: { let key = editor.key; move |_| panel.with_mut(|p| {
                        if p.selected == Some(key) { p.selected = None; }
                    }) },
                    on_clean: { let key = editor.key; move |_| {
                        if panel.peek().selected != Some(key) {
                            panel.write().editors.retain(|e| e.key != key);
                        }
                    } },
                    on_revalidated:{let key=editor.key;move |source:run_view::Source|panel.with_mut(|p|if let Some(e)=p.editors.iter_mut().find(|e|e.key==key) {e.source=source;})},
                    on_saved: move |view: ScheduleView| panel.with_mut(|p| p.update_row(view)),
                }
            }
        }
        }
    }
}

/// A bot's schedules, read for its page: the list under Runs and the next run
/// its hero names. Every page of the listed schedules is read, so none of its
/// own is missed; a failed read lists nothing.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct BotSchedules {
    panel: Signal<Panel>,
}

pub(crate) fn use_bot_schedules(app: Signal<AppState>, bot: Option<String>) -> BotSchedules {
    let panel = use_signal(Panel::default);
    use_hook(move || {
        if bot.is_some() {
            observe_all(app, panel);
        }
    });
    BotSchedules { panel }
}

impl BotSchedules {
    /// Its schedules, soonest next run first; None until they are read.
    fn rows(&self, bot: &str) -> Option<Vec<ScheduleView>> {
        let panel = self.panel.read();
        if !panel.source.as_ref().is_some_and(owner_current) {
            return None;
        }
        panel.rows.as_deref().map(|rows| bot_rows(rows, bot))
    }
    /// When its soonest schedule that is on runs next.
    pub(crate) fn next_run(&self, bot: &str) -> Option<i64> {
        next_run(&self.rows(bot)?)
    }
}

/// The soonest next run of the rows that are on (rows soonest first).
/// How long a run took: "4 min", "1 h 5 min"; under a minute reads "1 min".
/// None until it has both ends.
pub(crate) fn took(started: Option<i64>, finished: Option<i64>) -> Option<String> {
    let seconds = finished?.checked_sub(started?)?;
    if seconds < 0 {
        return None;
    }
    let minutes = ((seconds + 30) / 60).max(1);
    Some(match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    })
}

/// How a run's delivery reads on its row: only when it is unknown, or a
/// Done that was not sent.
fn delivery_note(run: &OccurrenceView) -> Option<&'static str> {
    match (run.delivery, run.outcome) {
        (_, None) => None,
        (ResultDelivery::Unknown, _) => Some("Delivery unknown"),
        (ResultDelivery::NotSent, Some(ScheduleOutcome::Done)) => Some("Not sent"),
        _ => None,
    }
}

/// A run row's line: when it was due, Test run, then a delivery note.
fn run_row_meta(run: &OccurrenceView) -> String {
    [
        Some(schedule_date(run.due_at)),
        run.manual.then(|| "Test run".to_owned()),
        delivery_note(run).map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// A run page's line: how long it took, whether it was sent, Test run.
fn run_page_line(run: &OccurrenceView) -> String {
    let delivery = run.outcome.map(|_| match run.delivery {
        ResultDelivery::Sent => "Sent",
        ResultDelivery::NotSent => "Not sent",
        ResultDelivery::Unknown => "Delivery unknown",
    });
    [
        took(run.started_at, run.finished_at),
        delivery.map(str::to_owned),
        run.manual.then(|| "Test run".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// How a run ended, as its row's icon: a tick, a dash, a shield, an error, or
/// the spinner while it is still going.
fn run_icon(run: &OccurrenceView) -> &'static str {
    match (run.outcome, run.state) {
        (Some(ScheduleOutcome::Done), _) => "check",
        (Some(ScheduleOutcome::NothingChanged | ScheduleOutcome::Skipped), _)
        | (None, OccurrenceState::Skipped) => "minus",
        (Some(ScheduleOutcome::Blocked), _) | (None, OccurrenceState::Blocked) => "shield",
        (Some(ScheduleOutcome::Failed), _) => "error",
        (None, _) => "loader",
    }
}

/// How a run ended, as a chip: Done green, Failed red, Blocked in the accent,
/// the quiet ones neutral.
fn run_chip(run: &OccurrenceView) -> (&'static str, String) {
    let tone = match (run.outcome, run.state) {
        (Some(ScheduleOutcome::Done), _) => "sk-chip ok",
        (Some(ScheduleOutcome::Failed), _) => "sk-chip bad",
        (Some(ScheduleOutcome::Blocked), _) | (None, OccurrenceState::Blocked) => "sk-chip warn",
        _ => "sk-chip",
    };
    let label = match run.label() {
        "Running" => "Running…",
        label => label,
    };
    (tone, label.to_owned())
}

fn next_run(rows: &[ScheduleView]) -> Option<i64> {
    rows.iter()
        .filter(|row| !row.definition.paused)
        .find_map(|row| row.next_at)
}

/// A bot's own listed schedules, soonest next run first (one with none last).
fn bot_rows(rows: &[ScheduleView], bot: &str) -> Vec<ScheduleView> {
    let mut own = rows
        .iter()
        .filter(|row| {
            !row.retired
                && row.definition.workflow.is_none()
                && row.definition.bot_id.as_deref() == Some(bot)
        })
        .cloned()
        .collect::<Vec<_>>();
    own.sort_by(|a, b| {
        (a.next_at.unwrap_or(i64::MAX), &a.definition.name, &a.id).cmp(&(
            b.next_at.unwrap_or(i64::MAX),
            &b.definition.name,
            &b.id,
        ))
    });
    own
}

/// Reads every page of the listed schedules in one go (bounded).
fn observe_all(app: Signal<AppState>, mut panel: Signal<Panel>) {
    const MAX_PAGES: usize = 20;
    if panel.peek().loading {
        return;
    }
    let source = run_view::capture(app);
    let generation = {
        let mut state = panel.write();
        state.loading = true;
        state.generation += 1;
        state.generation
    };
    let rows_source = source.clone();
    spawn(async move {
        let source = rows_source;
        let mut rows = Vec::new();
        let mut unavailable = Vec::new();
        let mut after = None;
        let result: Result<(), ClientError> = async {
            for _ in 0..MAX_PAGES {
                let page = endpoint(&source)?
                    .list_filtered_schedules(after.clone(), LISTED)
                    .await?;
                append_rows(&mut rows, page.schedules);
                unavailable.extend(page.unavailable);
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
            Ok(())
        }
        .await;
        if !owner_current(&source) || panel.peek().generation != generation {
            return;
        }
        let mut state = panel.write();
        state.loading = false;
        state.filter = LISTED;
        if result.is_ok() {
            state.rows = Some(rows);
            state.unavailable = unavailable;
            state.next = after;
            state.source = Some(source);
        }
    });
    read_choices(panel, source);
}

/// The new schedule Add schedule opens on a bot's page: it runs as the bot,
/// with its agent and model, in the first project it has a row for.
pub(crate) fn bot_seed(bot: &kanto_contracts::bots::Bot) -> ScheduleDefinition {
    use kanto_contracts::providers::pools::ModelSelection;
    let mut seed = state::blank_definition();
    seed.bot_id = Some(bot.id.clone());
    seed.agent_id = (!bot.agent_id.is_empty()).then(|| bot.agent_id.clone());
    if let Some(selection) = &bot.model_selection {
        seed.selection = match selection {
            ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                ..
            } => ScheduleSelection::Direct {
                provider_id: provider_id.clone(),
                account_id: account_id.clone(),
                model_id: model_id.clone(),
            },
            ModelSelection::PoolAlias {
                pool_id,
                alias_id,
                revision,
            } => ScheduleSelection::Pool {
                pool_id: pool_id.clone(),
                alias_id: alias_id.clone(),
                revision: *revision,
            },
        };
    }
    seed.project_directory_id = bot
        .projects
        .rows
        .first()
        .map(|grant| grant.project_id.clone());
    seed
}

/// The Schedules section of a bot's page (mock BotPage): its schedules as the
/// Scheduled list draws them, "No schedules yet", then Add schedule, which
/// opens a new one for the bot. A schedule opens over the page.
#[component]
pub(crate) fn BotScheduleList(
    app: Signal<AppState>,
    schedules: BotSchedules,
    bot: String,
    seed: ScheduleDefinition,
    desktop: bool,
) -> Element {
    let mut panel = schedules.panel;
    let rows = schedules.rows(&bot);
    let snapshot = panel();
    let pending = snapshot.pending || snapshot.loading;
    let now = crate::platform::clock::now_seconds();
    let editors = snapshot.editors.clone();
    rsx! {
        section { aria_label: "Schedules",
            style { dangerous_inner_html: include_str!("schedules/schedule.css") }
            div { class: "sk-section-head", h2 { "Schedules" } }
            SkCard {
                if let Some(rows) = rows {
                    for row in rows.iter().cloned() {
                        ScheduleRow { key: "{row.id}", app, panel, choices: snapshot.choices.clone(), row, pending, desktop, now }
                    }
                    if rows.is_empty() { p { class: "sk-empty-line", "No schedules yet" } }
                }
                SkAddRow { label: "Add schedule", disabled: pending, on_click: move |_| create(app, panel, Some(seed.clone())) }
            }
            for editor in editors {
                Div { key: "schedule-editor-{editor.key}", class: "desktop-schedule-overlay", hidden: snapshot.selected != Some(editor.key),
                    inert: (snapshot.selected != Some(editor.key)).then_some("true"),
                    form::ScheduleEditor { app, desktop, editor: Rc::new(editor.clone()), choices: Rc::new(snapshot.choices.clone()),
                        active: snapshot.selected == Some(editor.key),
                        on_back: { let key = editor.key; move |_| panel.with_mut(|p| {
                            if p.selected == Some(key) { p.selected = None; }
                        }) },
                        on_clean: { let key = editor.key; move |_| {
                            if panel.peek().selected != Some(key) {
                                panel.write().editors.retain(|e| e.key != key);
                            }
                        } },
                        on_revalidated: { let key = editor.key; move |source: run_view::Source| panel.with_mut(|p| if let Some(e) = p.editors.iter_mut().find(|e| e.key == key) { e.source = source; }) },
                        on_saved: move |view: ScheduleView| panel.with_mut(|p| p.update_row(view)),
                    }
                }
            }
        }
    }
}

/// Listed schedules by when they next run: Today, Tomorrow, Later, then Off.
/// Soonest first within each.
fn day_groups(
    rows: &[ScheduleView],
    now: i64,
    offset: i32,
) -> Vec<(&'static str, Vec<ScheduleView>)> {
    use crate::features::attention::needs::day_start;
    const DAYS: [&str; 4] = ["Today", "Tomorrow", "Later", "Off"];
    let group = |row: &ScheduleView| -> usize {
        if row.definition.paused {
            return 3;
        }
        match row.next_at {
            None => 3,
            Some(at) => match (day_start(at, offset) - day_start(now, offset)).div_euclid(86_400) {
                ..=0 => 0,
                1 => 1,
                _ => 2,
            },
        }
    };
    let mut listed = rows
        .iter()
        .filter(|row| !row.retired && row.definition.workflow.is_none())
        .cloned()
        .collect::<Vec<_>>();
    listed.sort_by(|a, b| {
        (a.next_at.unwrap_or(i64::MAX), &a.definition.name, &a.id).cmp(&(
            b.next_at.unwrap_or(i64::MAX),
            &b.definition.name,
            &b.id,
        ))
    });
    DAYS.iter()
        .enumerate()
        .map(|(index, day)| {
            (
                *day,
                listed
                    .iter()
                    .filter(|row| group(row) == index)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

/// A schedule the machine can't run: why, and how its last run ended.
#[component]
fn UnavailableScheduleRow(row: UnavailableSchedule) -> Element {
    let blocked = row.last.as_ref().is_some_and(|last| {
        last.schedule_revision == row.revision && last.state == OccurrenceState::Blocked
    });
    let last = row
        .last
        .as_ref()
        .map(|last| format!(" · {} {}", schedule_date(last.due_at), last.label()))
        .unwrap_or_default();
    rsx! {
        SkRow { title: if blocked { "Blocked" } else { "Can't run on this machine" }, icon: "calendar",
            meta: format!("{}{last}", row.reason) }
    }
}

/// One schedule: its bot's face or a calendar, its name, when and where it
/// runs, then Needs approval, the next run and its switch. On the phone the
/// chip and the next run join the line under the name.
#[component]
fn ScheduleRow(
    app: Signal<AppState>,
    mut panel: Signal<Panel>,
    choices: Choices,
    row: ScheduleView,
    pending: bool,
    desktop: bool,
    now: i64,
) -> Element {
    let offset = crate::platform::clock::utc_offset_minutes(now);
    let project = row
        .definition
        .project_directory_id
        .as_ref()
        .and_then(|id| choices.projects.iter().find(|p| &p.0 == id))
        .map(|p| p.1.clone());
    let paused = row.definition.paused;
    let when = crate::features::workspace::dashboard::today::schedule_when(
        &row.definition.timing,
        row.next_at,
        offset,
    );
    let next = row
        .next_at
        .filter(|_| !paused)
        .map(|at| crate::features::workspace::dashboard::today::day_and_time(at, now, offset));
    let shown = next.clone().unwrap_or_else(|| {
        if paused {
            "Off".to_owned()
        } else {
            when.clone()
        }
    });
    let asks = row.last.as_ref().is_some_and(|last| {
        last.schedule_revision == row.revision && last.state == OccurrenceState::PendingConfirmation
    });
    let meta = if desktop {
        [Some(when), project]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        [
            asks.then(|| "Needs approval".to_owned()),
            Some(next.clone().unwrap_or(when)),
            project,
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    };
    let bot = row.definition.bot_id.clone();
    let name = if row.definition.name.is_empty() {
        "Untitled".to_owned()
    } else {
        row.definition.name.clone()
    };
    let toggle_row = row.clone();
    let open_row = row.clone();
    rsx! {
        SkRow { title: name.clone(), meta,
            onclick: move |_| open(panel, run_view::capture(app), open_row.id.clone(), Some(open_row.clone()), None),
            leading: rsx! {
                span { class: "sk-row-icon schedule-mark",
                    if let Some(bot) = bot {
                        crate::components::shared::avatar::BotAvatar { id: bot, size: if desktop { 20 } else { 28 }, row: true, badge: false }
                    } else {
                        SkIcon { name: "calendar", size: 16 }
                    }
                }
            },
            end: rsx! {
                if desktop {
                    if asks { span { class: "sk-chip", "Needs approval" } }
                    time { class: "schedule-next", title: if next.is_some() { "Next run" } else { "" }, "{shown}" }
                }
                SkSwitch { value: !paused, disabled: pending,
                    label: format!("{name}: on"),
                    on_change: move |on: bool| {
                        if panel.peek().pending || panel.peek().loading { return; }
                        let source = run_view::capture(app);
                        let request = PauseSchedule { target: ScheduleMutation { id: toggle_row.id.clone(), expected_revision: toggle_row.revision }, paused: !on };
                        panel.write().pending = true;
                        source.clone().spawn(async move {
                            let result = match endpoint(&source) { Ok(c) => c.pause_schedule(request).await, Err(e) => Err(e) };
                            if !owner_current(&source) { return; }
                            panel.write().pending = false;
                            match result {
                                Ok(view) => panel.with_mut(|p| { p.update_row(view); p.notice = None; }),
                                Err(_) => crate::features::notice::show(app, "Couldn't change the schedule."),
                            }
                        });
                    }
                }
            }
        }
    }
}

fn schedule_date(seconds: i64) -> String {
    crate::features::formatting::short_date_time(
        seconds,
        crate::platform::clock::utc_offset_minutes(seconds),
    )
}

#[cfg(test)]
mod desktop_tests {
    use super::*;

    #[test]
    fn schedule_times_use_readable_local_dates() {
        use crate::features::formatting::short_date_time;
        assert_eq!(short_date_time(0, 0), "Jan 1, 12:00 AM");
        assert_eq!(short_date_time(-1, 0), "Dec 31, 11:59 PM");
        assert_eq!(short_date_time(951_782_400, 60), "Feb 29, 1:00 AM");
        assert_eq!(short_date_time(1_704_067_200, -60), "Dec 31, 11:00 PM");
    }

    fn view(
        id: &str,
        next_at: Option<i64>,
        paused: bool,
        timing: Option<ScheduleTiming>,
    ) -> ScheduleView {
        let mut definition = state::Draft::new(id.into(), None).definition;
        definition.name = id.into();
        definition.paused = paused;
        if let Some(timing) = timing {
            definition.timing = timing;
        }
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

    #[test]
    fn scheduled_groups_by_day_soonest_first_with_off_last() {
        // 2026-11-30 10:00 UTC.
        let now = 1_796_032_800;
        let rows = vec![
            view("later", Some(now + 3 * 86_400), false, None),
            view("off", Some(now + 600), true, None),
            view("tomorrow", Some(now + 86_400), false, None),
            view("soon", Some(now + 600), false, None),
            view("sooner", Some(now + 60), false, None),
            view("done", None, false, None),
        ];
        let groups = day_groups(&rows, now, 0)
            .into_iter()
            .map(|(day, items)| (day, items.into_iter().map(|row| row.id).collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        assert_eq!(
            groups,
            vec![
                ("Today", vec!["sooner".to_owned(), "soon".to_owned()]),
                ("Tomorrow", vec!["tomorrow".to_owned()]),
                ("Later", vec!["later".to_owned()]),
                ("Off", vec!["off".to_owned(), "done".to_owned()]),
            ]
        );
    }

    #[test]
    fn a_run_reads_as_the_mock_history() {
        assert_eq!(took(Some(100), Some(340)).as_deref(), Some("4 min"));
        assert_eq!(took(Some(100), Some(110)).as_deref(), Some("1 min"));
        assert_eq!(took(Some(0), Some(3_900)).as_deref(), Some("1 h 5 min"));
        assert_eq!(took(Some(0), Some(7_200)).as_deref(), Some("2 h"));
        assert_eq!(took(Some(5), None), None);
        assert_eq!(took(Some(9), Some(5)), None);
        let mut run = OccurrenceView {
            id: "o1".into(),
            schedule_id: "s1".into(),
            schedule_revision: 1,
            due_at: 1_796_032_800,
            observed_at: 1_796_032_800,
            manual: true,
            omitted: 0,
            state: OccurrenceState::Submitted,
            reason: None,
            work: None,
            execution_status: None,
            started_at: Some(100),
            finished_at: None,
            outcome: None,
            delivery: ResultDelivery::Unknown,
            result_through_message_id: None,
            summary: None,
            report: None,
            source_run_id: None,
        };
        let date = schedule_date(run.due_at);
        assert_eq!(run_row_meta(&run), format!("{date} · Test run"));
        assert_eq!(run_chip(&run), ("sk-chip", "Running…".to_owned()));
        assert_eq!(run_icon(&run), "loader");
        assert_eq!(run_page_line(&run), "Test run");
        run.finished_at = Some(340);
        run.outcome = Some(ScheduleOutcome::Done);
        run.delivery = ResultDelivery::NotSent;
        assert_eq!(run_row_meta(&run), format!("{date} · Test run · Not sent"));
        assert_eq!(run_page_line(&run), "4 min · Not sent · Test run");
        assert_eq!(run_chip(&run).0, "sk-chip ok");
        assert_eq!(run_icon(&run), "check");
        run.outcome = Some(ScheduleOutcome::Blocked);
        run.manual = false;
        run.delivery = ResultDelivery::Sent;
        assert_eq!(run_row_meta(&run), date);
        assert_eq!(run_chip(&run), ("sk-chip warn", "Blocked".to_owned()));
        assert_eq!(run_icon(&run), "shield");
        run.outcome = Some(ScheduleOutcome::Failed);
        assert_eq!(run_chip(&run).0, "sk-chip bad");
    }

    #[test]
    fn a_bot_page_lists_only_its_own_schedules_soonest_first() {
        let now = 1_796_032_800;
        let mine = |id: &str, next: Option<i64>, paused: bool| {
            let mut row = view(id, next, paused, None);
            row.definition.bot_id = Some("ivy".into());
            row
        };
        let mut retired = mine("retired", Some(now + 30), false);
        retired.retired = true;
        let rows = vec![
            mine("evening", Some(now + 7_200), false),
            view("someone else", Some(now + 10), false, None),
            mine("paused", Some(now + 60), true),
            retired,
            mine("morning", Some(now + 600), false),
        ];
        let listed = bot_rows(&rows, "ivy")
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>();
        assert_eq!(listed, ["paused", "morning", "evening"]);
        // The hero's next run skips the paused one.
        assert_eq!(next_run(&bot_rows(&rows, "ivy")), Some(now + 600));
    }
}

async fn refresh_history(
    source: &run_view::Source,
    id: String,
    old: Option<OccurrencePage>,
) -> Result<OccurrencePage, ClientError> {
    let connection = endpoint(source)?;
    let mut head = connection.schedule_activity(id.clone(), None).await?;
    let Some(old) = old.filter(|page| !page.occurrences.is_empty()) else {
        return Ok(head);
    };
    // Fill any gap and reread through the oldest loaded row that can still change.
    let through = &old
        .occurrences
        .iter()
        .rfind(|row| {
            row.outcome.is_none()
                || row.delivery == ResultDelivery::Unknown
                || matches!(
                    row.execution_status,
                    Some(
                        TaskExecutionStatus::Queued
                            | TaskExecutionStatus::Running
                            | TaskExecutionStatus::Cancelling
                    )
                )
        })
        .unwrap_or(&old.occurrences[0])
        .id;
    let mut reached = head.occurrences.iter().any(|row| &row.id == through);
    while let Some(before) = head.next_before {
        if reached {
            break;
        }
        if !owner_current(source) {
            return Err(ClientError::StaleContext);
        }
        let next = connection
            .schedule_activity(id.clone(), Some(before))
            .await?;
        if next
            .next_before
            .is_some_and(|next| next >= before || next <= 0)
        {
            return Err(ClientError::InvalidResponse);
        }
        reached = next.occurrences.iter().any(|row| &row.id == through);
        head.next_before = next.next_before;
        head.occurrences.extend(next.occurrences);
    }
    if head.next_before.is_some() {
        if let Some(index) = head
            .occurrences
            .last()
            .and_then(|last| old.occurrences.iter().position(|row| row.id == last.id))
        {
            head.occurrences
                .extend(old.occurrences.into_iter().skip(index + 1));
            head.next_before = old.next_before;
        }
    }
    Ok(head)
}

#[component]
fn Activity(
    scope: Rc<ScheduleScope>,
    id: String,
    latest_test: Signal<Option<(String, bool)>>,
    #[props(default = true)] active: bool,
    /// The runs read so far; the schedule's page opens one from here.
    mut page: Signal<Option<OccurrencePage>>,
    on_open: EventHandler<OccurrenceView>,
) -> Element {
    let mut pending = use_signal(|| false);
    let mut read_ticket = use_signal(|| 0_u64);
    let mut loaded_scope = use_signal(|| None::<crate::features::draft::Edit>);
    let mut last_seen_test = use_signal(|| None::<(String, bool)>);
    let mut watch = use_signal(|| None::<Task>);
    let mut reload_on_entry = use_signal(|| false);
    let source_load = scope.source.clone();
    let id_load = id.clone();
    let load = use_callback(move |before: Option<i64>| {
        if *pending.peek() || !active || !owner_current(&source_load) {
            return;
        }
        let serial = *read_ticket.peek() + 1;
        read_ticket.set(serial);
        pending.set(true);
        let source = source_load.clone();
        let id = id_load.clone();
        let mut old = page.peek().clone();
        spawn(async move {
            let result = if before.is_some() {
                match endpoint(&source) {
                    Ok(c) => c.schedule_activity(id, before).await,
                    Err(e) => Err(e),
                }
            } else {
                refresh_history(&source, id, old.take()).await
            };
            if !owner_current(&source) || *read_ticket.peek() != serial {
                return;
            }
            pending.set(false);
            match result {
                Ok(mut next) => {
                    if before.is_some() {
                        if let Some(old) = old {
                            let mut rows = old.occurrences;
                            rows.append(&mut next.occurrences);
                            next.occurrences = rows;
                        }
                    }
                    if page.peek().as_ref() != Some(&next) {
                        page.set(Some(next));
                    }
                }
                Err(_) => {}
            }
        });
    });
    use_effect(use_reactive!(|(active, scope)| {
        if loaded_scope.peek().as_ref() != Some(&scope.generation) {
            loaded_scope.set(Some(scope.generation.clone()));
            read_ticket += 1;
            page.set(None);
            pending.set(false);
            reload_on_entry.set(true);
        }
        if !active {
            if watch.peek().is_some() {
                if let Some(task) = watch.with_mut(Option::take) {
                    task.cancel();
                }
            }
            return;
        }
        if watch.peek().is_none() {
            reload_on_entry.set(true);
            // Occurrences can settle quietly, without publishing a run event.
            watch.set(Some(spawn(async move {
                loop {
                    futures_timer::Delay::new(std::time::Duration::from_secs(5)).await;
                    load.call(None);
                }
            })));
        }
        let test = latest_test();
        if !pending() && (*reload_on_entry.peek() || test != *last_seen_test.peek()) {
            reload_on_entry.set(false);
            last_seen_test.set(test);
            load.call(None);
        }
    }));
    let Some(current) = page() else {
        return rsx! {};
    };
    let empty = current.occurrences.is_empty();
    // Each run leads with how it ended, a title (its summary or outcome), when and how it was sent.
    let rows = current.occurrences.into_iter().map(|occurrence| {
        let (tone, outcome) = run_chip(&occurrence);
        let title = occurrence
            .summary
            .clone()
            .filter(|summary| !summary.trim().is_empty())
            .unwrap_or_else(|| occurrence.label().to_owned());
        let meta = run_row_meta(&occurrence);
        let icon = run_icon(&occurrence).to_owned();
        let key = occurrence.id.clone();
        rsx! {
            SkRow { key: "{key}", title, meta, icon,
                onclick: move |_| on_open.call(occurrence.clone()),
                end: rsx! { span { class: tone, "{outcome}" } } }
        }
    });
    rsx! {
        SkCard {
            {rows}
            if empty { p { class: "sk-empty-line", "No runs yet" } }
            if let Some(before) = current.next_before {
                SkRow { title: "Earlier runs", icon: "down", disabled: pending(), onclick: move |_| load.call(Some(before)) }
            }
        }
    }
}

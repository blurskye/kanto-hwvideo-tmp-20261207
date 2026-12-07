//! One schedule: its form and its runs. A new schedule opens as a dialog with Cancel and Create;
//! a saved one opens as a page over Scheduled, saves a moment after each change, and keeps its
//! Run now, Pause and Delete in the page's ⋯ menu.

mod form;
mod page;
#[cfg(test)]
mod tests;

use super::super::models::{read_catalogs, Catalogs};
use crate::{
    composer::{
        input::{InputEvent, TextInput},
        Composer, ComposerEvent, ModelChoice,
    },
    net,
    session::Session,
};
use gpui::{prelude::*, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use kanto_client::{
    bots::BotConnection, connection::ClientError, native::NativeConnection,
    projects::ProjectConnection, schedules::SchedulesConnection,
};
use kanto_contracts::{
    bots::Bot, providers::pools::ModelSelection, runs::access::AccessScope, schedules::*,
    tasks::TaskLimits,
};
use std::time::Duration;

pub enum EditorEvent {
    /// Back to the list: Cancel, the crumb, Escape, or a schedule that was just created.
    Close,
    /// A save landed or the schedule was deleted: the list reads it again.
    Changed,
    Run(ScheduleMutation),
    OpenChat(i64),
}

/// An existing schedule saves this long after the last change, once the form is complete.
const SAVE_DELAY: Duration = Duration::from_millis(400);
const SAVED_TICK: Duration = Duration::from_millis(1600);
pub(super) const SAVE_FAILED: &str = "Couldn't save the schedule.";
pub(super) const STALE: &str = "This schedule changed elsewhere.";
pub(super) const NO_TIME: &str = "That time doesn't exist in this timezone. Choose another.";

/// The choices behind the form's pickers, read once when it opens.
#[derive(Default)]
pub(super) struct Options {
    pub(super) projects: Vec<(String, SharedString)>,
    pub(super) bots: Vec<Bot>,
    pub(super) agents: Vec<(String, SharedString)>,
    /// Pools first, then each connected account's chat models, as the composer's picker lists
    /// them.
    pub(super) models: Vec<ModelChoice>,
    pub(super) zones: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Repeat {
    EveryDay,
    Weekdays,
    SomeDays,
    Once,
}

/// Monday to Friday.
pub(super) const WEEKDAYS: [ScheduleWeekday; 5] = [
    ScheduleWeekday::Monday,
    ScheduleWeekday::Tuesday,
    ScheduleWeekday::Wednesday,
    ScheduleWeekday::Thursday,
    ScheduleWeekday::Friday,
];

pub(super) fn repeat_of(timing: &ScheduleTiming) -> Option<Repeat> {
    match timing {
        ScheduleTiming::Daily { .. } => Some(Repeat::EveryDay),
        ScheduleTiming::Weekly { days, .. } if is_weekdays(days) => Some(Repeat::Weekdays),
        ScheduleTiming::Weekly { .. } => Some(Repeat::SomeDays),
        ScheduleTiming::Once { .. } => Some(Repeat::Once),
    }
}

pub(super) fn is_weekdays(days: &[ScheduleWeekday]) -> bool {
    days.len() == WEEKDAYS.len() && WEEKDAYS.iter().all(|day| days.contains(day))
}

/// A Once schedule's day and time as typed, before the machine turns them into an instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OnceInput {
    /// YYYY-MM-DD, or empty until a day is chosen.
    pub(super) day: String,
    pub(super) hour: u8,
    pub(super) minute: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    Project,
    Day,
    Time,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Confirm {
    Delete,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    History,
    Settings,
}

/// The form's first problem for each field, in the mock's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Problems {
    pub(super) name: Option<&'static str>,
    pub(super) prompt: Option<&'static str>,
    pub(super) model: Option<&'static str>,
    pub(super) day: Option<&'static str>,
}

impl Problems {
    pub(super) fn any(&self) -> bool {
        self.name.is_some() || self.prompt.is_some() || self.model.is_some() || self.day.is_some()
    }
}

pub struct ScheduleEditor {
    pub(super) session: Session,
    /// The saved schedule, or None for a new one.
    pub(super) baseline: Option<ScheduleView>,
    pub(super) definition: ScheduleDefinition,
    pub(super) name: Entity<TextInput>,
    pub(super) prompt: Entity<TextInput>,
    /// The search over the open picker's options (Runs with and time zones).
    pub(super) query: Entity<TextInput>,
    _inputs: [Subscription; 3],
    /// Runs with: the composer's agent | model picker as a field.
    pub(super) runtime: Entity<Composer>,
    _runtime: Subscription,
    pub(super) once: Option<OnceInput>,
    resolving: Option<Task<()>>,
    pub(super) options: Options,
    pub(super) options_failed: bool,
    options_read: Option<Task<()>>,
    pub(super) menu: Option<Menu>,
    /// The hour and minute wheels of the time popover.
    pub(super) wheels: [gpui::ScrollHandle; 2],
    pub(super) zone_view: bool,
    pub(super) tab: Tab,
    pub(super) modal: bool,
    /// What a new schedule started as, which Cancel compares against.
    start: ScheduleDefinition,
    /// Create was tried, so each field shows its problem.
    pub(super) attempted: bool,
    pub(super) busy: bool,
    /// A save whose reply was unclear; checking it sends the same request again.
    pub(super) pending: Option<SaveSchedule>,
    pub(super) error: Option<&'static str>,
    pub(super) notice: Option<&'static str>,
    pub(super) conflict: bool,
    save_timer: Option<Task<()>>,
    /// "Saved" shows for a moment after a change lands.
    pub(super) saved_tick: Option<Task<()>>,
    pub(super) confirming: Option<Confirm>,
    pub(super) run_busy: bool,
    pub(super) retry_run: bool,
    pub(super) run_message: Option<String>,
    run_watch: Option<Task<()>>,
    pub(super) activity: Vec<OccurrenceView>,
    pub(super) older: Option<i64>,
    pub(super) activity_loaded: bool,
    pub(super) activity_failed: bool,
    activity_read: Option<Task<()>>,
    /// The run whose page is open over History.
    pub(super) run: Option<String>,
    opened: bool,
}

impl EventEmitter<EditorEvent> for ScheduleEditor {}

/// A new schedule's form, in the local time zone. What the form doesn't ask has one answer: a new
/// chat each run, skip a run while the last one is going, catch up once after the machine was off,
/// run by itself with Auto-review, and start on.
/// A new schedule that runs as the bot: its model, or none to pick while it has no own model, and
/// the first project it may use.
pub(super) fn bot_definition(bot: &Bot) -> ScheduleDefinition {
    let mut definition = new_definition();
    definition.bot_id = Some(bot.id.clone());
    definition.project_directory_id = bot
        .projects
        .rows
        .first()
        .map(|grant| grant.project_id.clone());
    match &bot.model_selection {
        Some(ModelSelection::Direct {
            provider_id,
            account_id,
            model_id,
            ..
        }) => {
            definition.selection = ScheduleSelection::Direct {
                provider_id: provider_id.clone(),
                account_id: account_id.clone(),
                model_id: model_id.clone(),
            }
        }
        Some(ModelSelection::PoolAlias {
            pool_id,
            alias_id,
            revision,
        }) => {
            definition.selection = ScheduleSelection::Pool {
                pool_id: pool_id.clone(),
                alias_id: alias_id.clone(),
                revision: *revision,
            }
        }
        None => {}
    }
    definition
}

pub(in crate::settings) fn new_definition() -> ScheduleDefinition {
    ScheduleDefinition {
        name: String::new(),
        prompt: String::new(),
        project_directory_id: None,
        target_chat_id: None,
        approval: ScheduleApproval::RunByItself,
        bot_id: None,
        agent_id: None,
        selection: ScheduleSelection::Direct {
            provider_id: String::new(),
            account_id: String::new(),
            model_id: String::new(),
        },
        access_scope: AccessScope::AutoReview,
        timing: ScheduleTiming::Daily {
            timezone: super::local_zone().unwrap_or("UTC").to_owned(),
            hour: 9,
            minute: 0,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        },
        overlap: OverlapPolicy::SkipWhileActive,
        missed: MissedPolicy::CatchUp,
        limits: TaskLimits {
            model_attempts: 8,
            tool_calls: 16,
            parallel_workers: 2,
            elapsed_seconds: 300,
        },
        paused: false,
        workflow: None,
    }
}

fn field(
    cx: &mut Context<ScheduleEditor>,
    value: &str,
    placeholder: &str,
    multiline: bool,
) -> Entity<TextInput> {
    let placeholder = placeholder.to_owned();
    cx.new(|cx| {
        let mut input = TextInput::new(cx, placeholder, multiline, false)
            .faint_placeholder()
            .tab_stop();
        input.set_text(value, cx);
        input
    })
}

/// The saved instant as the viewer's local day and time.
fn once_input(at: i64) -> OnceInput {
    use chrono::{Datelike, Timelike};
    let Some(time) = chrono::DateTime::from_timestamp(at, 0) else {
        return OnceInput {
            day: String::new(),
            hour: 9,
            minute: 0,
        };
    };
    let local = time.with_timezone(&chrono::Local);
    OnceInput {
        day: format!(
            "{:04}-{:02}-{:02}",
            local.year(),
            local.month(),
            local.day()
        ),
        hour: local.hour() as u8,
        minute: local.minute() as u8,
    }
}

impl ScheduleEditor {
    pub fn new(
        session: Session,
        baseline: Option<ScheduleView>,
        run_busy: bool,
        retry_run: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let modal = baseline.is_none();
        let definition = baseline
            .as_ref()
            .map_or_else(new_definition, |view| view.definition.clone());
        let once = match &definition.timing {
            ScheduleTiming::Once { at, .. } => Some(once_input(*at)),
            _ => None,
        };
        let name = field(cx, &definition.name, "Morning review", false);
        let prompt = field(cx, &definition.prompt, "What should it do each time?", true);
        let query = field(cx, "", "Search", false);
        let changed = |cx: &mut Context<Self>, input: &Entity<TextInput>| {
            cx.subscribe(input, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    editor.changed(cx);
                }
            })
        };
        let inputs = [
            changed(cx, &name),
            changed(cx, &prompt),
            cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    cx.notify();
                }
            }),
        ];
        // The new-schedule dialog is already a floating layer, so there the lists open in place.
        let runtime = cx.new(|cx| {
            if modal {
                Composer::dialog_field(cx)
            } else {
                Composer::field(cx)
            }
        });
        let runtime_picks = cx.subscribe(&runtime, Self::runtime_event);
        let mut editor = Self {
            session,
            baseline,
            definition,
            name,
            prompt,
            query,
            _inputs: inputs,
            runtime,
            _runtime: runtime_picks,
            once,
            resolving: None,
            options: Options::default(),
            options_failed: false,
            options_read: None,
            menu: None,
            wheels: [gpui::ScrollHandle::new(), gpui::ScrollHandle::new()],
            zone_view: false,
            tab: Tab::History,
            modal,
            start: new_definition(),
            attempted: false,
            busy: false,
            pending: None,
            error: None,
            notice: None,
            conflict: false,
            save_timer: None,
            saved_tick: None,
            confirming: None,
            run_busy,
            retry_run,
            run_message: None,
            run_watch: None,
            activity: Vec::new(),
            older: None,
            activity_loaded: false,
            activity_failed: false,
            activity_read: None,
            run: None,
            opened: true,
        };
        editor.load_options(cx);
        editor.activity(false, cx);
        editor
    }

    /// A new schedule from a bot's page: it runs as that bot, in the first project it may use.
    pub(in crate::settings) fn for_bot(
        session: Session,
        bot: &Bot,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self::new(session, None, false, false, cx);
        editor.definition = bot_definition(bot);
        editor.start = editor.definition.clone();
        editor
    }

    pub(super) fn load_options(&mut self, cx: &mut Context<Self>) {
        let c = self.session.connection.clone();
        self.options_failed = false;
        self.options_read = Some(net::run_owned(
            cx,
            async move { Ok::<_, ()>(read_options(&c).await) },
            |editor, result, cx| {
                editor.options_read = None;
                if let Ok((options, complete)) = result {
                    editor.options = options;
                    editor.options_failed = !complete;
                }
                cx.notify();
            },
        ));
    }

    /// The bot it runs as: its own work, on the bot's agent and model.
    pub(super) fn bot(&self) -> Option<&Bot> {
        let id = self.definition.bot_id.as_deref()?;
        self.options.bots.iter().find(|bot| bot.id == id)
    }

    /// It runs as a bot with a model of its own, so the form has no model to pick.
    pub(super) fn own_model(&self) -> bool {
        self.bot().is_some_and(|bot| bot.model_selection.is_some())
    }

    /// The schedule's id, once it exists.
    pub(super) fn id(&self) -> Option<&str> {
        self.baseline.as_ref().map(|view| view.id.as_str())
    }

    pub(super) fn retired(&self) -> bool {
        self.baseline.as_ref().is_some_and(|view| view.retired)
    }

    /// What would be saved: a saved schedule keeps its name and prompt while they are blank.
    pub(super) fn savable(&self, cx: &gpui::App) -> ScheduleDefinition {
        let mut definition = self.definition.clone();
        definition.name = self.name.read(cx).text().to_owned();
        definition.prompt = self.prompt.read(cx).text().to_owned();
        if let Some(saved) = self.baseline.as_ref().filter(|view| !view.retired) {
            if definition.name.trim().is_empty() {
                definition.name = saved.definition.name.clone();
            }
            if definition.prompt.trim().is_empty() {
                definition.prompt = saved.definition.prompt.clone();
            }
        }
        definition
    }

    pub(super) fn problems(&self, definition: &ScheduleDefinition) -> Problems {
        let blank = |text: &str| text.trim().is_empty();
        let unchosen = matches!(
            &definition.selection,
            ScheduleSelection::Direct { model_id, .. } if model_id.is_empty()
        );
        let unresolved = self.resolving.is_some()
            || matches!(definition.timing, ScheduleTiming::Once { at, .. } if at <= 0);
        Problems {
            name: blank(&definition.name).then_some("Enter a name."),
            prompt: blank(&definition.prompt).then_some("Enter a prompt."),
            model: unchosen.then_some(if self.own_model() {
                form::BOT_MODEL
            } else {
                "Choose a model."
            }),
            day: unresolved.then_some("Choose a valid day and time."),
        }
    }

    /// The saved schedule differs from the form.
    pub(super) fn dirty(&self, cx: &gpui::App) -> bool {
        match &self.baseline {
            Some(saved) => self.savable(cx) != saved.definition,
            None => self.savable(cx) != self.start,
        }
    }

    /// Something in the form changed: a saved schedule saves a moment later.
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        if self.baseline.is_some() {
            self.save_later(cx);
        }
        cx.notify();
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |editor, cx| {
                editor.save_timer = None;
                editor.autosave(cx);
            })
            .ok();
        }));
    }

    fn autosave(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = &self.baseline else {
            return;
        };
        if saved.retired || self.busy || self.pending.is_some() || self.conflict {
            return;
        }
        let definition = self.savable(cx);
        if definition == saved.definition || self.problems(&definition).any() {
            return;
        }
        self.send(definition, cx);
    }

    /// Create, or the footer's Check save status.
    pub(super) fn create(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.retired() {
            return;
        }
        if let Some(request) = self.pending.clone() {
            self.send_request(request, true, cx);
            return;
        }
        self.attempted = true;
        let definition = self.savable(cx);
        if self.problems(&definition).any() {
            cx.notify();
            return;
        }
        self.send(definition, cx);
    }

    fn send(&mut self, definition: ScheduleDefinition, cx: &mut Context<Self>) {
        let revision = self.baseline.as_ref().map_or(0, |view| view.revision);
        match self.id().map(str::to_owned) {
            Some(id) => {
                let request = SaveSchedule {
                    id,
                    expected_revision: revision,
                    definition,
                };
                self.send_request(request, false, cx);
            }
            None => {
                self.busy = true;
                self.error = None;
                cx.notify();
                let connection = self.session.connection.clone();
                net::run(
                    cx,
                    async move {
                        let id = connection.schedule_operation_id().await;
                        id.map_err(|error| error.to_string())
                    },
                    move |editor, result, cx| match result {
                        Ok(id) => {
                            let request = SaveSchedule {
                                id,
                                expected_revision: 0,
                                definition,
                            };
                            editor.send_request(request, false, cx);
                        }
                        Err(_) => {
                            editor.busy = false;
                            crate::toast::show(SAVE_FAILED, cx);
                            cx.notify();
                        }
                    },
                );
            }
        }
    }

    fn send_request(&mut self, request: SaveSchedule, retry: bool, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
        let connection = self.session.connection.clone();
        let sent = request.clone();
        net::run_owned(
            cx,
            async move {
                match connection.save_schedule(sent.clone()).await {
                    // The first try may have landed: the saved schedule tells.
                    Err(ClientError::Conflict) if retry => {
                        let saved = connection.load_schedule(sent.id.clone()).await;
                        match saved {
                            Ok(view) if view.definition == sent.definition => Ok(view),
                            Ok(_) => Err(ClientError::Conflict),
                            Err(error) => Err(error),
                        }
                    }
                    result => result,
                }
            },
            move |editor, result, cx| editor.saved(request, result, cx),
        )
        .detach();
    }

    pub(super) fn saved(
        &mut self,
        request: SaveSchedule,
        result: Result<ScheduleView, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(view) => {
                let created = self.baseline.is_none();
                self.pending = None;
                self.error = None;
                self.baseline = Some(view);
                cx.emit(EditorEvent::Changed);
                if !created {
                    self.saved_tick = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SAVED_TICK).await;
                        this.update(cx, |editor, cx| {
                            editor.saved_tick = None;
                            cx.notify();
                        })
                        .ok();
                    }));
                }
                if created && !self.dirty(cx) {
                    cx.emit(EditorEvent::Close);
                } else if self.dirty(cx) {
                    // Edits made while this save was on its way follow it.
                    self.save_later(cx);
                }
            }
            Err(ClientError::Conflict) => {
                self.pending = None;
                self.conflict = true;
                self.error = Some(STALE);
            }
            Err(error) if super::definite_schedule_rejection(&error) => {
                self.pending = None;
                crate::toast::show(SAVE_FAILED, cx);
            }
            // The save may have landed: the page keeps it with "Check save status".
            Err(_) => {
                self.pending = Some(request);
                self.error = Some(SAVE_FAILED);
            }
        }
        cx.notify();
    }

    /// Takes the saved schedule after a conflict, dropping the form's edits.
    pub(super) fn use_saved(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id().map(str::to_owned) else {
            return;
        };
        let connection = self.session.connection.clone();
        self.busy = true;
        cx.notify();
        net::run(
            cx,
            async move {
                let view = connection.load_schedule(id).await;
                view.map_err(|e| e.to_string())
            },
            |editor, result, cx| {
                editor.busy = false;
                match result {
                    Ok(view) => editor.reset_to(view, cx),
                    Err(_) => crate::toast::show(SAVE_FAILED, cx),
                }
                cx.notify();
            },
        );
    }

    pub(super) fn reset_to(&mut self, view: ScheduleView, cx: &mut Context<Self>) {
        self.definition = view.definition.clone();
        self.once = match &view.definition.timing {
            ScheduleTiming::Once { at, .. } => Some(once_input(*at)),
            _ => None,
        };
        self.name
            .update(cx, |input, cx| input.set_text(&view.definition.name, cx));
        self.prompt
            .update(cx, |input, cx| input.set_text(&view.definition.prompt, cx));
        self.baseline = Some(view);
        self.save_timer = None;
        self.conflict = false;
        self.pending = None;
        self.error = None;
        cx.emit(EditorEvent::Changed);
    }

    /// Cancel, Escape, or the crumb.
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if self.confirming == Some(Confirm::Discard) {
            cx.emit(EditorEvent::Close);
            return;
        }
        if !self.dirty(cx) {
            cx.emit(EditorEvent::Close);
            return;
        }
        let saved = self.baseline.as_ref().is_some_and(|view| !view.retired);
        let definition = self.savable(cx);
        if saved && self.pending.is_none() && !self.problems(&definition).any() {
            // A saved schedule's complete edits go with it.
            self.save_timer = None;
            self.autosave(cx);
            cx.emit(EditorEvent::Close);
            return;
        }
        self.confirming = Some(Confirm::Discard);
        cx.notify();
    }

    pub(super) fn dismiss_confirm(&mut self, cx: &mut Context<Self>) {
        self.confirming = None;
        cx.notify();
    }

    pub(super) fn ask_delete(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if self.baseline.as_ref().is_some_and(|view| !view.retired) {
            self.confirming = Some(Confirm::Delete);
        }
        cx.notify();
    }

    pub(super) fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.baseline.as_ref().filter(|view| !view.retired) else {
            return;
        };
        if self.busy {
            return;
        }
        let target = super::mutation_target(view);
        let deleted = format!("Deleted {}.", view.definition.name.trim());
        let connection = self.session.connection.clone();
        self.busy = true;
        self.confirming = None;
        self.save_timer = None;
        cx.notify();
        net::run(
            cx,
            async move {
                let view = connection.retire_schedule(target).await;
                view.map_err(|e| e.to_string())
            },
            move |editor, result, cx| {
                editor.busy = false;
                match result {
                    Ok(_) => {
                        cx.emit(EditorEvent::Changed);
                        cx.emit(EditorEvent::Close);
                        crate::toast::show(deleted, cx);
                    }
                    Err(_) => crate::toast::show("Couldn't delete the schedule.", cx),
                }
                cx.notify();
            },
        );
    }

    /// The ⋯ menu's Pause and Resume, through the form like its On switch.
    pub(super) fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.menu = None;
        if self.retired() {
            return;
        }
        self.definition.paused = !on;
        self.changed(cx);
    }

    pub(super) fn run_now(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if self.busy || self.run_busy {
            return;
        }
        let Some(view) = self.baseline.as_ref().filter(|view| !view.retired) else {
            return;
        };
        if self.dirty(cx) || self.pending.is_some() {
            crate::toast::show("Wait for your changes to save, then run it.", cx);
        } else {
            self.run_busy = true;
            self.run_message = None;
            cx.emit(EditorEvent::Run(super::mutation_target(view)));
        }
        cx.notify();
    }

    pub(super) fn sync_run_retry(
        &mut self,
        target: &ScheduleMutation,
        retry: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .baseline
            .as_ref()
            .is_some_and(|view| super::mutation_target(view) == *target)
        {
            self.run_busy = false;
            self.retry_run = retry;
            cx.notify();
        }
    }

    /// A run that may have started keeps its line with "Try again"; any other failure goes to
    /// the toast.
    pub(super) fn run_failed(&mut self, message: String, retry: bool, cx: &mut Context<Self>) {
        self.run_busy = false;
        self.retry_run = retry;
        if retry {
            self.run_message = Some(message);
        } else {
            self.run_message = None;
            crate::toast::show(message, cx);
        }
        cx.notify();
    }

    /// A test run started: History shows it and follows it until it ends.
    pub(super) fn run_started(&mut self, occurrence: OccurrenceView, cx: &mut Context<Self>) {
        self.run_busy = false;
        self.retry_run = false;
        self.run_message = None;
        self.tab = Tab::History;
        self.activity(false, cx);
        if occurrence.outcome.is_some() {
            return;
        }
        let connection = self.session.connection.clone();
        let watch = net::spawn(cx, async move {
            let wait = async {
                loop {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let found = find_run(&connection, &occurrence).await;
                    if let Ok(Some(row)) = found.as_ref() {
                        if row.outcome.is_some() {
                            return;
                        }
                    }
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(600), wait).await;
        });
        self.run_watch = Some(cx.spawn(async move |this, cx| {
            watch.await;
            this.update(cx, |editor, cx| {
                editor.run_watch = None;
                editor.activity(false, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn activity(&mut self, append: bool, cx: &mut Context<Self>) {
        let Some(id) = self.id().map(str::to_owned) else {
            return;
        };
        let before = if append {
            if self.activity_read.is_some() || self.older.is_none() {
                return;
            }
            self.older
        } else {
            None
        };
        let connection = self.session.connection.clone();
        let read = net::spawn(
            cx,
            async move { connection.schedule_activity(id, before).await },
        );
        self.activity_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |editor, cx| {
                editor.activity_read = None;
                match result {
                    Ok(page) => {
                        if !append {
                            editor.activity.clear();
                        }
                        editor.activity.extend(page.occurrences);
                        editor.older = page.next_before;
                        editor.activity_loaded = true;
                        editor.activity_failed = false;
                    }
                    Err(_) => editor.activity_failed = true,
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn set_menu(&mut self, menu: Option<Menu>, cx: &mut Context<Self>) {
        if menu.is_some() && menu == self.menu {
            self.menu = None;
        } else {
            self.menu = menu;
        }
        if self.menu.is_some() {
            self.runtime
                .update(cx, |picker, cx| picker.dismiss_menu(cx));
        }
        self.zone_view = false;
        if self.menu == Some(Menu::Time) {
            self.center_wheels();
        }
        self.query.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// The time popover opens with each wheel's value in the middle of its five rows: from the
    /// top, scrolling to two rows below it brings that row to the bottom edge.
    fn center_wheels(&mut self) {
        let (hour, minute, _) = self.clock();
        self.wheels = [gpui::ScrollHandle::new(), gpui::ScrollHandle::new()];
        for (wheel, row) in self.wheels.iter().zip(wheel_rows(hour, minute)) {
            wheel.scroll_to_item(row);
        }
    }

    /// The wall clock and zone the schedule runs at.
    pub(super) fn clock(&self) -> (u8, u8, String) {
        match &self.definition.timing {
            ScheduleTiming::Daily {
                hour,
                minute,
                timezone,
                ..
            }
            | ScheduleTiming::Weekly {
                hour,
                minute,
                timezone,
                ..
            } => (*hour, *minute, timezone.clone()),
            ScheduleTiming::Once { timezone, .. } => {
                let once = self.once.as_ref();
                let (hour, minute) = once.map_or((9, 0), |once| (once.hour, once.minute));
                (hour, minute, timezone.clone())
            }
        }
    }

    pub(super) fn set_repeat(&mut self, repeat: Repeat, cx: &mut Context<Self>) {
        if repeat_of(&self.definition.timing) == Some(repeat) {
            return;
        }
        let (hour, minute, timezone) = self.clock();
        let (ambiguous, gap) = match &self.definition.timing {
            ScheduleTiming::Daily { ambiguous, gap, .. }
            | ScheduleTiming::Weekly { ambiguous, gap, .. } => (*ambiguous, *gap),
            _ => (AmbiguousTime::Earlier, GapTime::Skip),
        };
        let weekly = |days: Vec<ScheduleWeekday>| ScheduleTiming::Weekly {
            days,
            timezone: timezone.clone(),
            hour,
            minute,
            ambiguous,
            gap,
        };
        self.definition.timing = match repeat {
            Repeat::EveryDay => ScheduleTiming::Daily {
                timezone: timezone.clone(),
                hour,
                minute,
                ambiguous,
                gap,
            },
            Repeat::Weekdays => weekly(WEEKDAYS.to_vec()),
            Repeat::SomeDays => weekly(vec![today()]),
            Repeat::Once => {
                self.once = Some(OnceInput {
                    day: String::new(),
                    hour,
                    minute,
                });
                ScheduleTiming::Once {
                    at: 0,
                    timezone: timezone.clone(),
                }
            }
        };
        self.changed(cx);
    }

    /// Turns one day of a Some days schedule on or off; the last day stays on.
    pub(super) fn toggle_day(&mut self, day: ScheduleWeekday, cx: &mut Context<Self>) {
        let ScheduleTiming::Weekly { days, .. } = &mut self.definition.timing else {
            return;
        };
        if let Some(index) = days.iter().position(|on| *on == day) {
            if days.len() > 1 {
                days.remove(index);
            }
        } else {
            days.push(day);
            days.sort_by_key(|day| *day as u8);
        }
        self.changed(cx);
    }

    pub(super) fn set_time(&mut self, hour: u8, minute: u8, cx: &mut Context<Self>) {
        match &mut self.definition.timing {
            ScheduleTiming::Daily {
                hour: at_hour,
                minute: at_minute,
                ..
            }
            | ScheduleTiming::Weekly {
                hour: at_hour,
                minute: at_minute,
                ..
            } => {
                (*at_hour, *at_minute) = (hour, minute);
                self.changed(cx);
            }
            ScheduleTiming::Once { .. } => {
                let once = self.once.as_ref();
                let day = once.map_or_else(String::new, |once| once.day.clone());
                self.set_once(day, hour, minute, cx);
            }
        }
    }

    pub(super) fn set_zone(&mut self, zone: String, cx: &mut Context<Self>) {
        self.zone_view = false;
        match &mut self.definition.timing {
            ScheduleTiming::Daily { timezone, .. } | ScheduleTiming::Weekly { timezone, .. } => {
                *timezone = zone;
                self.changed(cx);
            }
            ScheduleTiming::Once { timezone, .. } => {
                *timezone = zone;
                if let Some(once) = self.once.clone() {
                    self.set_once(once.day, once.hour, once.minute, cx);
                }
            }
        }
    }

    /// A Once day or time changed: the machine turns it into an instant in the schedule's zone.
    pub(super) fn set_once(&mut self, day: String, hour: u8, minute: u8, cx: &mut Context<Self>) {
        let ScheduleTiming::Once { timezone, at } = &mut self.definition.timing else {
            return;
        };
        *at = 0;
        let request = ResolveScheduleTime {
            local_datetime: format!("{day}T{hour:02}:{minute:02}"),
            timezone: timezone.clone(),
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        let empty = day.is_empty();
        self.once = Some(OnceInput { day, hour, minute });
        self.notice = None;
        self.resolving = None;
        if empty {
            self.changed(cx);
            return;
        }
        let connection = self.session.connection.clone();
        let sent = request.clone();
        self.resolving = Some(net::run_owned(
            cx,
            async move { connection.resolve_schedule_time(sent).await },
            move |editor, result, cx| editor.resolved(request, result, cx),
        ));
        cx.notify();
    }

    pub(super) fn resolved(
        &mut self,
        request: ResolveScheduleTime,
        result: Result<ResolvedScheduleTime, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.resolving = None;
        let ScheduleTiming::Once { at, timezone } = &mut self.definition.timing else {
            return;
        };
        if *timezone != request.timezone {
            return;
        }
        match result {
            Ok(resolved) => match resolved.at {
                Some(instant) => *at = instant,
                None => self.notice = Some(NO_TIME),
            },
            Err(_) => self.notice = Some("Couldn't check that time."),
        }
        self.changed(cx);
    }
}

impl ScheduleEditor {
    /// Runs with's picks: Default (no agent) or a main agent, and a model.
    fn runtime_event(
        &mut self,
        _: Entity<Composer>,
        event: &ComposerEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Agent(id) => {
                let agent = (!id.is_empty()).then(|| id.clone());
                let listed = agent
                    .as_ref()
                    .is_none_or(|id| self.options.agents.iter().any(|(listed, _)| listed == id));
                if listed && agent != self.definition.agent_id {
                    self.definition.agent_id = agent;
                    self.changed(cx);
                }
            }
            ComposerEvent::Model(selection) => {
                let selection = schedule_selection(selection);
                if selection != self.definition.selection {
                    self.definition.selection = selection;
                    self.changed(cx);
                }
            }
            _ => {}
        }
    }
}

/// The schedule's saved form of a model the picker chose.
pub(super) fn schedule_selection(selection: &ModelSelection) -> ScheduleSelection {
    match selection {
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
    }
}

/// Today's weekday in the viewer's clock, for a new Some days schedule.
fn today() -> ScheduleWeekday {
    use chrono::Datelike;
    match chrono::Local::now().weekday() {
        chrono::Weekday::Mon => ScheduleWeekday::Monday,
        chrono::Weekday::Tue => ScheduleWeekday::Tuesday,
        chrono::Weekday::Wed => ScheduleWeekday::Wednesday,
        chrono::Weekday::Thu => ScheduleWeekday::Thursday,
        chrono::Weekday::Fri => ScheduleWeekday::Friday,
        chrono::Weekday::Sat => ScheduleWeekday::Saturday,
        chrono::Weekday::Sun => ScheduleWeekday::Sunday,
    }
}

/// Reads every list the form picks from. The flag is false when one of them couldn't be read.
async fn read_options(c: &NativeConnection) -> (Options, bool) {
    let (projects, titles, bots, agents, catalogs, support) = futures_util::join!(
        c.projects(),
        kanto_client::conversations::ConversationConnection::list_projects(c),
        c.bots(),
        c.list_agents(),
        read_catalogs(c),
        c.schedule_support(),
    );
    let pools = crate::chat::read_pool_models(c).await;
    let complete =
        projects.is_ok() && bots.is_ok() && agents.is_ok() && catalogs.is_ok() && pools.is_ok();
    let mut zones: Vec<String> = support.map(|support| support.timezones).unwrap_or_default();
    let local = super::local_zone();
    zones.retain(|zone| Some(zone.as_str()) != local && zone != "UTC");
    zones.sort();
    zones.insert(0, "UTC".into());
    if let Some(local) = local {
        zones.insert(0, local.to_owned());
    }
    let mut models = pools.unwrap_or_default();
    if let Ok(catalogs) = &catalogs {
        models.extend(account_models(catalogs));
    }
    let options = Options {
        projects: {
            let titles = titles.unwrap_or_default();
            projects
                .unwrap_or_default()
                .into_iter()
                .map(|project| {
                    let name = super::project_name(&project, &titles);
                    (project.id, name.into())
                })
                .collect()
        },
        bots: bots.unwrap_or_default(),
        agents: agents
            .unwrap_or_default()
            .into_iter()
            .filter(|agent| agent.is_main_agent)
            .map(|agent| (agent.id, agent.name.into()))
            .collect(),
        models,
        zones,
    };
    (options, complete)
}

/// Each connected account's chat models as the composer lists them, naming the account where
/// a provider has more than one. A schedule keeps no effort, so none is offered.
pub(super) fn account_models(catalogs: &Catalogs) -> Vec<ModelChoice> {
    let mut models = Vec::new();
    for catalog in catalogs.accounts.iter() {
        let shared = catalogs
            .accounts
            .iter()
            .filter(|other| other.provider_id == catalog.provider_id)
            .count()
            > 1;
        let account = catalogs.account_name(catalog).to_owned();
        for mut model in
            crate::chat::model_choices(&catalog.provider_id, &catalog.account_id, &catalog.models)
        {
            model.efforts.clear();
            model.account_label = shared.then(|| account.clone());
            models.push(model);
        }
    }
    models
}

/// One run of this schedule, looked up in its history.
async fn find_run(
    connection: &NativeConnection,
    occurrence: &OccurrenceView,
) -> Result<Option<OccurrenceView>, ClientError> {
    let mut before = None;
    for _ in 0..8 {
        let page = connection
            .schedule_activity(occurrence.schedule_id.clone(), before)
            .await?;
        if let Some(row) = page
            .occurrences
            .into_iter()
            .find(|row| row.id == occurrence.id)
        {
            return Ok(Some(row));
        }
        let Some(next) = page.next_before else {
            break;
        };
        before = Some(next);
    }
    Ok(None)
}

/// The row each wheel scrolls to so its value sits in the middle: two below it, or the last.
pub(super) fn wheel_rows(hour: u8, minute: u8) -> [usize; 2] {
    let minutes = form::minutes(minute);
    let minute_row = minutes
        .iter()
        .position(|&value| value == minute)
        .unwrap_or(0);
    [
        (usize::from(hour) + 2).min(23),
        (minute_row + 2).min(minutes.len().saturating_sub(1)),
    ]
}

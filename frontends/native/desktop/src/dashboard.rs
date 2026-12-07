//! The home page: what needs you, what runs and is due, what the accounts have left, and the day.
mod data;
mod needs;
mod timeline;
pub(crate) mod usage;
use crate::{
    avatar,
    composer::input::TextInput,
    icons,
    live::{Live, LiveEvent},
    motion, net,
    session::Session,
    settings::{
        catalog::Page,
        layout,
        schedules::{format_time, timing_label},
    },
    sidebar::Sidebar,
    single_line::SingleLine,
    theme::{px, Theme},
};
use chrono::{Local, TimeZone};
use data::{Listing, LOCAL};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, EventEmitter, FontWeight, Hsla,
    IntoElement, Render, SharedString, Subscription, Task, Window,
};
use kanto_client::connection::RuntimeConnection;
use kanto_contracts::{
    attention::AttentionKind,
    runs::questions::{AnswerQuestion, AskUser, PendingQuestion, QuestionKind},
    runs::{history::RunOrigin, RunLifecycleState},
    schedules::ScheduleView,
};
use kanto_frontend_shared::presentation::relative_time::short_elapsed;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

pub enum DashboardEvent {
    Open(Session, i64, String),
    Schedules(Session, Option<String>),
    Settings(Session, Page, Option<String>),
    NewChat,
    NewBot,
}
struct Answer {
    session: Session,
    machine: String,
    pending: PendingQuestion,
    input: Entity<TextInput>,
    sending: bool,
    error: Option<&'static str>,
}

const ANSWER_ERROR: &str = "Couldn't send your answer.";
/// The answer box's own check, shown under it.
const ANSWER_INVALID: &str = "Check your answer and try again.";
const STOP_ERROR: &str = "Couldn't stop the run.";
/// The first finished runs of a day; the rest fold under "Show all N".
const DONE_ROWS: usize = 7;
/// The next day's schedules the Scheduled card lists.
const AGENDA_ROWS: usize = 5;

pub struct Dashboard {
    session: Session,
    live: Entity<Live>,
    sidebar: Entity<Sidebar>,
    listing: Option<Listing>,
    loading: bool,
    reload_pending: bool,
    _load_task: Option<Task<()>>,
    answered: HashSet<(String, String)>,
    stopping: HashSet<(String, String)>,
    answers: std::collections::HashMap<(String, String), Answer>,
    /// The word a row shows once acted on, by (machine, event), until the row leaves the feed.
    settled: HashMap<(String, String), &'static str>,
    all_needs: bool,
    all_done: bool,
    /// The Used card's day under the pointer.
    pointed: Option<usize>,
    /// Needs you's Sign in dialog, while it is open.
    sign_in: Option<needs::NeedSignIn>,
    usage_reads: HashMap<String, Task<()>>,
    pending_open: Option<Task<()>>,
    time: timeline::TimeWindow,
    _clock: Task<()>,
    _live: Subscription,
    _sidebar: Subscription,
}
impl EventEmitter<DashboardEvent> for Dashboard {}
impl Dashboard {
    pub fn new(
        session: Session,
        live: Entity<Live>,
        sidebar: Entity<Sidebar>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Relative ages advance locally; only the push stream reads data again.
        let clock = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this
                .update(cx, |this, cx| {
                    if this.time.tick(timeline::now()) {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        });
        let subscription = cx.subscribe(&live, |this: &mut Self, _, event: &LiveEvent, cx| {
            let (machine, lists) = match event {
                LiveEvent::Lists(machine) | LiveEvent::Reconnected(machine) => (machine, true),
                LiveEvent::Work(machine) => (machine, false),
            };
            let runtime = machine.as_deref().unwrap_or(LOCAL);
            if let Some(feed) = this.live.read(cx).feed(machine) {
                if lists {
                    this.answers.retain(|(source, id), answer| {
                        answer.sending || source != runtime || feed.rows.iter().any(|row| {
                            matches!(&row.kind, AttentionKind::Question { question } if question.id == *id)
                        })
                    });
                }
                this.answered.retain(|(source, id)| {
                    source != runtime
                        || feed.rows.iter().any(|row| {
                            matches!(&row.kind, AttentionKind::Question { question } if question.id == *id)
                        })
                });
                this.settled.retain(|(source, event), _| {
                    source != runtime || feed.rows.iter().any(|row| row.event_id == *event)
                });
            }
            let shown = machine.is_none()
                || this.listing.as_ref().is_some_and(|listing| {
                    listing.failed.contains(runtime)
                        || listing.machines.iter().any(|machine| machine.id == runtime)
                });
            if shown || this.live.read(cx).machines().iter().any(|saved| saved.key == *machine) {
                this.load(cx);
                cx.notify();
            }
        });
        let sidebar_subscription = cx.observe(&sidebar, |_, _, cx| cx.notify());
        let mut dashboard = Self {
            session,
            live,
            sidebar,
            listing: None,
            loading: false,
            reload_pending: false,
            _load_task: None,
            answered: HashSet::new(),
            stopping: HashSet::new(),
            answers: Default::default(),
            settled: HashMap::new(),
            all_needs: false,
            all_done: false,
            pointed: None,
            sign_in: None,
            usage_reads: HashMap::new(),
            pending_open: None,
            time: timeline::TimeWindow::new(timeline::now()),
            _clock: clock,
            _live: subscription,
            _sidebar: sidebar_subscription,
        };
        dashboard.load(cx);
        dashboard
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.reload_pending = true;
            return;
        }
        self.loading = true;
        let (send, mut updates) = tokio::sync::mpsc::channel(4);
        // Fetch the range the day controls can show, not just the current viewport.
        let pending = net::spawn(
            cx,
            data::load(
                self.session.clone(),
                self.live.read(cx).paired_machines,
                self.time.earliest,
                self.time.latest,
                send,
            ),
        );
        self._load_task = Some(cx.spawn(async move |this, cx| {
            while let Some(update) = updates.recv().await {
                if this
                    .update(cx, |this, cx| this.apply_load(update, cx))
                    .is_err()
                {
                    return;
                }
            }
            pending.await;
        }));
    }

    fn apply_load(&mut self, update: data::Update, cx: &mut Context<Self>) {
        let done = matches!(update, data::Update::Done(_));
        if let data::Update::Done(Some(saved)) = &update {
            self.answers.retain(|(source, _), _| saved.contains(source));
            self.usage_reads
                .retain(|machine, _| saved.contains(machine));
        }
        let read = match &update {
            data::Update::Machine(id, Some(_)) => Some(id.clone()),
            _ => None,
        };
        self.listing
            .get_or_insert_with(Listing::default)
            .apply(update);
        if let Some(machine) = read {
            self.read_usage(machine, cx);
        }
        if done {
            self.loading = false;
            if std::mem::take(&mut self.reload_pending) {
                self.load(cx);
            }
        }
        cx.notify();
    }

    /// A machine's usage, quietly: a failed read keeps what the dashboard showed.
    fn read_usage(&mut self, machine: String, cx: &mut Context<Self>) {
        let Some(session) = self
            .listing
            .as_ref()
            .and_then(|listing| listing.sessions.get(&machine).cloned())
        else {
            return;
        };
        let query = usage::week(self.time.now).1;
        let id = machine.clone();
        let task = net::run_owned(
            cx,
            async move { Ok::<_, ()>(data::load_usage(session, query).await) },
            move |this, result, cx| {
                if let (Some(listing), Ok((accounts, costs))) = (&mut this.listing, result) {
                    listing.set_usage(&id, accounts, costs);
                    cx.notify();
                }
            },
        );
        self.usage_reads.insert(machine, task);
    }

    fn stop(&mut self, session: Session, machine: String, id: String, cx: &mut Context<Self>) {
        let key = (machine, id.clone());
        if !self.stopping.insert(key.clone()) {
            return;
        }
        let connection = session.connection;
        net::run(
            cx,
            async move {
                connection
                    .cancel_run(&id)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |this, result, cx| this.finish_stop(key, result, cx),
        );
        cx.notify();
    }

    fn finish_stop(
        &mut self,
        key: (String, String),
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.stopping.remove(&key);
        if result.is_ok() {
            self.load(cx);
        } else {
            crate::toast::show(STOP_ERROR, cx);
        }
        cx.notify();
    }

    fn send_answer(&mut self, key: &(String, String), cx: &mut Context<Self>) {
        let Some(answer) = self.answers.get_mut(key).filter(|answer| !answer.sending) else {
            return;
        };
        let value = answer.input.read(cx).text().trim().to_owned();
        let answers = vec![vec![value]];
        if (AskUser {
            questions: answer.pending.questions.clone(),
        })
        .validate_answers(&answers)
        .is_err()
        {
            answer.error = Some(ANSWER_INVALID);
            cx.notify();
            return;
        }
        let request = AnswerQuestion {
            question_id: answer.pending.id.clone(),
            answers,
        };
        answer.sending = true;
        answer
            .input
            .update(cx, |input, _| input.set_read_only(true));
        answer.error = None;
        let input = answer.input.clone();
        let key = (answer.machine.clone(), answer.pending.id.clone());
        let connection = answer.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .answer_question(request)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            },
            move |this, result, cx| this.finish_answer(&input, key, result, cx),
        );
        cx.notify();
    }

    fn finish_answer(
        &mut self,
        input: &Entity<TextInput>,
        key: (String, String),
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if result.is_ok() {
            self.answered.insert(key.clone());
            self.answers.remove(&key);
        } else if let Some(answer) = self
            .answers
            .get_mut(&key)
            .filter(|answer| answer.input == *input)
        {
            answer.sending = false;
            answer
                .input
                .update(cx, |input, _| input.set_read_only(false));
            crate::toast::show(ANSWER_ERROR, cx);
        }
        if result.is_ok() {
            self.load(cx);
        }
        cx.notify();
    }

    fn navigate(&mut self, event: DashboardEvent, cx: &mut Context<Self>) {
        self.cancel_open();
        cx.emit(event);
    }

    pub(crate) fn cancel_open(&mut self) {
        self.pending_open = None;
    }

    /// A bot's look on a machine, or its stable face when the bot is gone.
    fn bot_look(&self, machine: &str, bot: &str) -> avatar::Look {
        self.listing
            .as_ref()
            .and_then(|listing| listing.bots.get(machine))
            .and_then(|bots| bots.iter().find(|saved| saved.id == bot))
            .map_or_else(|| avatar::Look::face(bot), avatar::Look::of)
    }

    /// Work a bot asked for says so first: "Research lab · asked by Forge", or "asked by Forge"
    /// when it is in no project.
    fn asked_by(&self, run: &data::Running) -> Option<String> {
        let record = &run.record;
        let bot = record.bot_id.as_deref()?;
        let project = record
            .project_id
            .as_deref()
            .and_then(|id| id.parse::<i64>().ok());
        let listing = self.listing.as_ref()?;
        let name = listing
            .bots
            .get(&run.machine)
            .and_then(|bots| bots.iter().find(|saved| saved.id == bot))
            .map_or(bot, |saved| saved.name.as_str());
        let asked = format!("asked by {name}");
        Some(
            match project.and_then(|id| listing.project_title(&run.machine, id)) {
                Some(title) => format!("{title} · {asked}"),
                None => asked,
            },
        )
    }

    /// Root runs still going, newest first.
    fn running(&self) -> Vec<&data::Running> {
        let mut runs: Vec<_> = self
            .listing
            .iter()
            .flat_map(|listing| &listing.runs)
            .filter(|run| run.record.parent_run_id.is_none() && run.record.status.is_active())
            .collect();
        runs.sort_by_key(|run| std::cmp::Reverse(run.record.created_at));
        runs
    }

    /// Nothing has run and nothing is due: the page shows the start card instead of the day.
    fn blank(&self) -> bool {
        self.listing.as_ref().is_some_and(|listing| {
            listing.history_ready
                && !listing.incomplete()
                && listing.runs.is_empty()
                && listing.history.is_empty()
                && !listing
                    .schedules
                    .iter()
                    .any(|item| upcoming(&item.schedule, self.time.now))
        })
    }

    fn running_section(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runs = self.running();
        let count = (!runs.is_empty()).then_some(runs.len());
        if runs.is_empty() {
            return section("Running", count, theme)
                .child(none_line("Nothing running", theme))
                .into_any_element();
        }
        let mut card = layout::card(theme);
        for run in runs {
            let record = &run.record;
            let id = format!("dashboard-run-{}-{}", run.machine, record.run_id);
            let host = avatar::Host::new(SharedString::from(format!("{id}-gaze")), window, cx);
            let lead = match &record.bot_id {
                Some(bot) => avatar::avatar(
                    SharedString::from(format!("{id}-face")),
                    self.bot_look(&run.machine, bot),
                    20.,
                    theme,
                )
                .working(true)
                .badge(false)
                .host(&host)
                .into_any_element(),
                None => crate::workspace::status_running(theme, &id),
            };
            let key = (run.machine.clone(), record.run_id.clone());
            let meta = (
                doing(run, self.asked_by(run), self.stopping.contains(&key)),
                theme.muted,
            );
            let group = SharedString::from(format!("{id}-group"));
            let (session, machine, run_id) = (
                run.session.clone(),
                run.machine.clone(),
                record.run_id.clone(),
            );
            let stop = div()
                .id(SharedString::from(format!("{id}-stop")))
                .absolute()
                .top_0()
                .right(px(-6.))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .cursor_pointer()
                .hover(move |style| style.bg(theme.selected))
                .tooltip(|_, cx| cx.new(|_| timeline::GhostTooltip("Stop".into())).into())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.stop(session.clone(), machine.clone(), run_id.clone(), cx);
                }))
                .child(div().size(px(9.)).rounded(px(2.)).bg(theme.text));
            let end = div()
                .relative()
                .flex_none()
                .h(px(28.))
                .flex()
                .items_center()
                .child(
                    when_text(short_elapsed(self.time.now - record.created_at), theme)
                        .group_hover(group.clone(), |style| style.opacity(0.)),
                )
                .child(stop);
            let open = (run.session.clone(), record.chat_id, record.title.clone());
            card = card.child(
                run_row(&id, &open, cx, theme)
                    .group(group)
                    .child(host.layer())
                    .child(lead_slot(lead))
                    .child(row_text(&record.title, false, meta, theme))
                    .child(end)
                    .child(layout::chevron(theme)),
            );
        }
        section("Running", count, theme)
            .child(card)
            .into_any_element()
    }

    fn scheduled_section(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = self.time.now;
        let Some(listing) = self.listing.as_ref() else {
            return section("Scheduled", None, theme).into_any_element();
        };
        // A scheduled run that failed in the last day is its schedule's row with a red chip.
        let mut missed: Vec<_> = listing
            .history
            .iter()
            .filter(|run| {
                let record = &run.record;
                record.parent_run_id.is_none()
                    && record.status == RunLifecycleState::Failed
                    && matches!(record.origin, RunOrigin::Schedule { .. })
                    && record
                        .settled_at
                        .is_some_and(|at| now.saturating_sub(at) < 86_400)
            })
            .collect();
        missed.sort_by_key(|run| run.record.settled_at);
        let failed_schedule = |run: &data::History| {
            let RunOrigin::Schedule { occurrence_id } = &run.record.origin else {
                return None;
            };
            listing.schedules.iter().find(|item| {
                item.machine == run.machine
                    && item
                        .schedule
                        .last
                        .as_ref()
                        .is_some_and(|last| last.id == *occurrence_id)
            })
        };
        let mut agenda: Vec<_> = listing
            .schedules
            .iter()
            .filter(|item| upcoming(&item.schedule, now))
            .filter(|item| {
                !missed.iter().any(|run| {
                    failed_schedule(run).is_some_and(|failed| std::ptr::eq(failed, *item))
                })
            })
            .collect();
        agenda.sort_by_key(|item| item.schedule.next_at);
        agenda.truncate(AGENDA_ROWS);
        if missed.is_empty() && agenda.is_empty() {
            let session = self.session.clone();
            let link = div()
                .id("dashboard-scheduled-none")
                .text_size(px(12.))
                .text_color(theme.muted)
                .cursor_pointer()
                .hover(move |style| style.text_color(theme.text))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.navigate(DashboardEvent::Schedules(session.clone(), None), cx)
                }))
                .child("Nothing in the next day");
            return section("Scheduled", None, theme)
                .child(link)
                .into_any_element();
        }
        let total = missed.len() + agenda.len();
        let mut card = layout::card(theme);
        let mut index = 0;
        for run in missed {
            index += 1;
            let last = index == total;
            let record = &run.record;
            let id = format!("dashboard-missed-{}-{}", run.machine, record.run_id);
            let chip = failed_chip("Failed", true, theme);
            let row = match failed_schedule(run) {
                Some(item) => self.schedule_row(&id, item, Some(chip), last, theme, window, cx),
                None => {
                    let open = (run.session.clone(), record.chat_id, record.title.clone());
                    run_row(&id, &open, cx, theme)
                        .when(!last, |row| row.border_b_1().border_color(theme.line))
                        .child(lead_slot(
                            icons::icon(icons::SB_CALENDAR, px(16.), theme.secondary)
                                .into_any_element(),
                        ))
                        .child(row_text(
                            &record.title,
                            false,
                            (record.report.clone().unwrap_or_default(), theme.muted),
                            theme,
                        ))
                        .child(chip)
                        .child(when_text(
                            record.settled_at.map(timeline::clock).unwrap_or_default(),
                            theme,
                        ))
                        .child(layout::chevron(theme))
                        .into_any_element()
                }
            };
            card = card.child(row);
        }
        for item in agenda {
            index += 1;
            let id = format!("dashboard-agenda-{}-{}", item.machine, item.schedule.id);
            let waiting = item.schedule.last.as_ref().is_some_and(|last| {
                last.state == kanto_contracts::schedules::OccurrenceState::PendingConfirmation
            });
            let chip = waiting.then(|| failed_chip("Needs approval", false, theme));
            let row = self.schedule_row(&id, item, chip, index == total, theme, window, cx);
            card = card.child(row);
        }
        section("Scheduled", None, theme)
            .child(card)
            .into_any_element()
    }

    /// The compact schedule row: face, name, "when · project", a chip and the next run.
    #[allow(clippy::too_many_arguments)]
    fn schedule_row(
        &self,
        id: &str,
        item: &data::Scheduled,
        chip: Option<gpui::Div>,
        last: bool,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let schedule = &item.schedule;
        let definition = &schedule.definition;
        let host = avatar::Host::new(SharedString::from(format!("{id}-gaze")), window, cx);
        let lead = match &definition.bot_id {
            Some(bot) => avatar::avatar(
                SharedString::from(format!("{id}-face")),
                self.bot_look(&item.machine, bot),
                20.,
                theme,
            )
            .host(&host)
            .into_any_element(),
            None => icons::icon(icons::SB_CALENDAR, px(16.), theme.secondary).into_any_element(),
        };
        let when = timing_label(&definition.timing);
        let meta = [Some(when.clone()), item.project.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let time = match schedule.next_at {
            Some(at) => Some(format_time(at)),
            None if definition.paused => Some("Off".to_owned()),
            None => Some(when),
        };
        let name = if definition.name.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            definition.name.clone()
        };
        let (session, schedule_id) = (item.session.clone(), schedule.id.clone());
        let keyboard = (session.clone(), schedule_id.clone());
        motion::feedback(
            layout::row(theme, last)
                .id(SharedString::from(id.to_owned()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let id = Some(schedule_id.clone());
                    this.navigate(DashboardEvent::Schedules(session.clone(), id), cx)
                }))
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        let (session, id) = keyboard.clone();
                        this.navigate(DashboardEvent::Schedules(session, Some(id)), cx);
                        cx.stop_propagation();
                    }
                })),
            gpui::transparent_black(),
            theme.hover,
            theme.hover,
            true,
        )
        .focus_outline(theme.secondary)
        .child(host.layer())
        .child(lead_slot(lead))
        .child(row_text(&name, false, (meta, theme.muted), theme))
        .children(chip)
        .children(time.map(|time| when_text(time, theme)))
        .child(layout::chevron(theme))
        .into_any_element()
    }

    fn blank_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let local = self.session.clone();
        let button = |button: motion::Feedback| button.h(px(32.)).px(px(12.)).text_size(px(13.));
        div()
            .mt(px(8.))
            .mb(px(32.))
            .px(px(24.))
            .py(px(44.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(theme.line_strong)
            .text_center()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Nothing has run yet"),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .child("Chats, bots and schedules show up here once they start."),
            )
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.))
                    .child(button(
                        layout::primary_button("dashboard-new-chat", "New chat", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.navigate(DashboardEvent::NewChat, cx)
                            }),
                        ),
                    ))
                    .child(button(
                        layout::outline_button("dashboard-new-bot", "New bot", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.navigate(DashboardEvent::NewBot, cx)
                            }),
                        ),
                    ))
                    .child(button(
                        layout::outline_button("dashboard-new-schedule", "Add a schedule", theme)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let event = DashboardEvent::Schedules(local.clone(), None);
                                this.navigate(event, cx)
                            })),
                    )),
            )
            .into_any_element()
    }

    /// The day's root runs that settled and didn't fail, newest first; failures stay in Needs you.
    fn done_runs(&self) -> Vec<&data::History> {
        let day = self.time.selected_day();
        let mut runs: Vec<_> = self
            .listing
            .iter()
            .flat_map(|listing| &listing.history)
            .filter(|run| {
                let record = &run.record;
                record.parent_run_id.is_none()
                    && !record.status.is_active()
                    && record.status != RunLifecycleState::Failed
                    && record.settled_at.is_some_and(|at| {
                        Local
                            .timestamp_opt(at, 0)
                            .single()
                            .is_some_and(|at| at.date_naive() == day)
                    })
            })
            .collect();
        runs.sort_by_key(|run| std::cmp::Reverse(run.record.settled_at));
        runs
    }

    fn done_section(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let day = self.time.label();
        let runs = self.done_runs();
        let title = if self.time.is_today() {
            "Done".to_owned()
        } else {
            format!("Done · {day}")
        };
        let label = section(title, (!runs.is_empty()).then_some(runs.len()), theme);
        if runs.is_empty() {
            let none = if self.time.is_today() {
                "Nothing finished yet today".to_owned()
            } else if day == "Yesterday" {
                "Nothing finished yesterday".to_owned()
            } else {
                format!("Nothing finished on {day}")
            };
            return label.child(none_line(none, theme)).into_any_element();
        }
        let shown = if self.all_done {
            runs.len()
        } else {
            runs.len().min(DONE_ROWS)
        };
        let mut card = layout::card(theme);
        for run in runs.iter().take(shown) {
            let record = &run.record;
            let id = format!("dashboard-done-{}-{}", run.machine, record.run_id);
            let stopped = matches!(
                record.status,
                RunLifecycleState::Cancelled | RunLifecycleState::Interrupted
            );
            let host = avatar::Host::new(SharedString::from(format!("{id}-gaze")), window, cx);
            let lead = match &record.bot_id {
                Some(bot) => {
                    let look = match &run.bot {
                        Some((_, look)) => look.clone(),
                        None => self.bot_look(&run.machine, bot),
                    };
                    avatar::avatar(SharedString::from(format!("{id}-face")), look, 20., theme)
                        .host(&host)
                        .into_any_element()
                }
                None => {
                    let mark = if stopped {
                        icons::MARK_STOPPED
                    } else {
                        icons::MARK_DONE
                    };
                    icons::icon(mark, px(12.), theme.muted).into_any_element()
                }
            };
            let meta = match (stopped, record.settled_at) {
                (true, Some(end)) => {
                    format!("Stopped after {}", elapsed_duration(record.created_at, end))
                }
                _ => record.report.clone().unwrap_or_default(),
            };
            let open = (run.session.clone(), record.chat_id, record.title.clone());
            card = card.child(
                run_row(&id, &open, cx, theme)
                    .child(host.layer())
                    .child(lead_slot(lead))
                    .child(row_text(&record.title, stopped, (meta, theme.muted), theme))
                    .child(when_text(
                        record.settled_at.map(timeline::clock).unwrap_or_default(),
                        theme,
                    )),
            );
        }
        if shown < runs.len() {
            card = card.child(
                more_row("dashboard-done-all", runs.len(), 44., theme).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.all_done = true;
                        cx.notify();
                    },
                )),
            );
        }
        label.child(card).into_any_element()
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let needs = self.needs(cx);
        if needs.len() <= needs::SHOWN {
            self.all_needs = false;
        }
        let upkeep = self.upkeep(cx);
        let blank = self.blank();
        let needs = (!needs.is_empty()).then(|| self.needs_section(&needs, theme, window, cx));
        let upkeep = (!upkeep.is_empty()).then(|| self.upkeep_section(upkeep, theme, cx));
        // Running and Scheduled side by side, 1.25 : 1, as the mock's pair.
        let pair = (!blank).then(|| {
            let mut running = div().flex_1().min_w_0();
            running.style().flex_grow = Some(1.25);
            div()
                .flex()
                .items_start()
                .gap(px(24.))
                .child(running.child(self.running_section(theme, window, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.scheduled_section(theme, window, cx)),
                )
        });
        let usage = self.usage_section(theme, cx);
        let day = if blank {
            vec![self.blank_section(theme, cx)]
        } else {
            vec![
                div()
                    .mb(px(32.))
                    .child(self.timeline_controls(theme, cx))
                    .child(self.timeline(theme, window, cx))
                    .into_any_element(),
                self.done_section(theme, window, cx),
            ]
        };
        let page = div()
            .w_full()
            .max_w(px(1240.))
            .mx_auto()
            .pt(px(24.))
            .px(px(32.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .child(
                div()
                    .mb(px(20.))
                    .text_size(px(20.))
                    .line_height(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Dashboard"),
            )
            .children(needs)
            .children(upkeep)
            .children(pair)
            .child(usage)
            .children(day);
        let dialog = self.sign_in_dialog(theme, window, cx);
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("dashboard-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    // The mock's settings surface: grey under white cards, as Scheduled.
                    .bg(theme.chrome)
                    .text_size(px(13.))
                    .text_color(theme.text)
                    .child(page),
            )
            .children(dialog)
    }
}

fn action_button(
    button: gpui::Stateful<gpui::Div>,
    enabled: bool,
    theme: Theme,
    cx: &mut Context<Dashboard>,
    action: impl Fn(&mut Dashboard, &mut Context<Dashboard>) + 'static,
) -> motion::Feedback {
    let button = button.when(enabled, |button| {
        let click = Rc::new(action);
        let key = click.clone();
        button
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| click(this, cx)))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    key(this, cx);
                    cx.stop_propagation();
                }
            }))
    });
    let feedback = motion::feedback(
        button,
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        enabled,
    );
    if enabled {
        feedback.focus_outline(theme.secondary)
    } else {
        feedback
    }
}

fn inline_answer(questions: &[kanto_contracts::runs::questions::Question]) -> bool {
    questions.len() == 1
        && questions
            .iter()
            .all(|question| matches!(question.kind, QuestionKind::Text | QuestionKind::Number))
}

fn upcoming(schedule: &ScheduleView, now: i64) -> bool {
    !schedule.retired
        && !schedule.definition.paused
        && schedule.support_reason.is_none()
        && due_in_day(schedule.next_at, now)
}

fn due_in_day(at: Option<i64>, now: i64) -> bool {
    at.is_some_and(|at| at >= now && at.saturating_sub(now) < 86_400)
}

/// A section of the page: its label, with a count when it has one, over what it holds.
fn section(title: impl Into<SharedString>, count: Option<usize>, theme: Theme) -> gpui::Div {
    div().mb(px(32.)).flex().flex_col().child(
        div()
            .mb(px(8.))
            .flex()
            .items_baseline()
            .gap(px(8.))
            .text_size(px(13.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child(title.into())
            .children(count.map(|count| {
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.muted)
                    .child(count.to_string())
            })),
    )
}

/// An empty section: one quiet line.
fn none_line(text: impl Into<SharedString>, theme: Theme) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(text.into())
}

/// A run's row: opens its chat on click, Enter or Space.
fn run_row(
    id: &str,
    open: &(Session, i64, String),
    cx: &mut Context<Dashboard>,
    theme: Theme,
) -> motion::Feedback {
    let (session, chat, title) = open.clone();
    let keyboard = open.clone();
    motion::feedback(
        layout::row(theme, true)
            .id(SharedString::from(id.to_owned()))
            .relative()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.navigate(
                    DashboardEvent::Open(session.clone(), chat, title.clone()),
                    cx,
                )
            }))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    let (session, chat, title) = keyboard.clone();
                    this.navigate(DashboardEvent::Open(session, chat, title), cx);
                    cx.stop_propagation();
                }
            })),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        true,
    )
    .focus_outline(theme.secondary)
}

/// The 20px slot a row's face or icon sits in.
fn lead_slot(lead: AnyElement) -> gpui::Div {
    div()
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(lead)
}

/// A row's title, secondary when the run was stopped, over its one-line meta: the kit's 14px
/// title and 12.5px meta.
fn row_text(title: &str, quiet: bool, (meta, color): (String, Hsla), theme: Theme) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_center()
        .child(
            div()
                .single_line()
                .text_size(px(layout::TITLE))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if quiet { theme.secondary } else { theme.text })
                .child(title.to_owned()),
        )
        // As the kit's rows: a second line makes the row 56px high.
        .when(!meta.is_empty(), |text| {
            text.min_h(px(41.)).child(
                div()
                    .single_line()
                    .text_size(px(layout::META))
                    .line_height(px(16.))
                    .text_color(color)
                    .child(meta),
            )
        })
}

/// A row's time at its end.
fn when_text(text: impl Into<SharedString>, theme: Theme) -> gpui::Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(px(12.5))
        .text_color(theme.secondary)
        .child(text.into())
}

/// A schedule row's chip: red "Failed", or the quiet "Needs approval".
fn failed_chip(text: &'static str, bad: bool, theme: Theme) -> gpui::Div {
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
        .bg(if bad {
            theme.danger.opacity(0.16)
        } else {
            theme.raised
        })
        .text_color(if bad { theme.danger } else { theme.secondary })
        .child(text)
}

/// "Show all N" under a folded list; `indent` lines its words up with the rows' titles.
fn more_row(id: &'static str, count: usize, indent: f32, theme: Theme) -> motion::Feedback {
    motion::feedback(
        div()
            .id(id)
            .min_h(px(40.))
            .pl(px(indent))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_t_1()
            .border_color(theme.line)
            .text_size(px(13.))
            .cursor_pointer()
            .child(format!("Show all {count}"))
            .child(icons::icon(icons::KIT_CHEVRON, px(13.), theme.muted)),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        true,
    )
    .foreground(theme.muted, theme.text, theme.text)
    .focus_outline(theme.secondary)
}

/// What a running row says it is doing: who asked for it, the remote machine, its step and its subagents.
fn doing(run: &data::Running, asked_by: Option<String>, stopping: bool) -> String {
    let record = &run.record;
    let step = match record.status {
        _ if stopping => Some("Stopping…".to_owned()),
        RunLifecycleState::Queued => Some("Queued".to_owned()),
        RunLifecycleState::Cancelling => Some("Stopping…".to_owned()),
        // A run that hasn't named a step yet is Working, as the mock's rows say.
        _ => match &record.step {
            None => Some("Working".to_owned()),
            // A bot never waits on an OK (it carries on meanwhile), so it keeps its own step.
            Some(step) => (record.bot_id.is_none()
                || !step.to_lowercase().contains("waiting for your ok"))
            .then(|| step.clone()),
        },
    };
    let workers = match record.worker_count {
        0 => None,
        1 => Some("1 subagent".to_owned()),
        count => Some(format!("{count} subagents")),
    };
    [
        asked_by,
        (run.machine != LOCAL).then(|| run.machine_name.clone()),
        step,
        workers,
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

/// How long a run took: 12s, 4m, 1h 05m.
fn elapsed_duration(start: i64, end: i64) -> String {
    let elapsed = end.saturating_sub(start).max(0);
    if elapsed >= 3600 {
        format!("{}h {:02}m", elapsed / 3600, elapsed % 3600 / 60)
    } else if elapsed >= 60 {
        format!("{}m", elapsed / 60)
    } else {
        format!("{elapsed}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::history::RunRecord;

    #[test]
    fn colliding_ghosts_keep_the_nearest_label_and_list_the_rest_later() {
        let ghosts = [
            ("local", 200, 80.),
            ("local", 220, 80.),
            ("local", 1100, 80.),
        ];
        let layout = timeline::ghost_layout(&ghosts, 0, 1000, 1000.);
        assert_eq!(
            layout.labelled,
            std::collections::HashMap::from([(0, false)])
        );
        assert_eq!(layout.later, vec![1, 2]);
        assert!(!layout.later.contains(&0));
    }

    #[test]
    fn timeline_rows_and_title_placement() {
        assert_eq!(timeline::pack_rows(&[(0, 600), (300, 900)]).len(), 2);
        assert_eq!(timeline::pack_rows(&[(0, 600), (900, 1200)]).len(), 1);
        assert!(timeline::inside(96., "A long run title"));
        assert!(!timeline::inside(95., "A long run title"));
        assert!(timeline::inside(31., "A"));
    }

    #[gpui::test]
    fn visible_pushes_coalesce_without_timed_reloads(cx: &mut gpui::TestAppContext) {
        // Leave network work pending so each admitted load is counted before it finishes.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        cx.update(|cx| cx.set_global(net::Runtime(runtime.handle().clone())));
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: "local".into(),
        };
        let live = cx.new(|cx| Live::new(session.clone(), || Some(Vec::new()), cx));
        // Count dashboard loads, not the sidebar's independent list refreshes.
        let sidebar_live = cx.new(|cx| Live::new(session.clone(), || Some(Vec::new()), cx));
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), sidebar_live, cx));
        let dashboard = cx.new(|cx| Dashboard::new(session, live.clone(), sidebar, cx));
        dashboard.update(cx, |dashboard, _| {
            assert!(dashboard.loading); // One load on open.
            let mut listing = Listing::default();
            listing.machines.push(data::Machine {
                id: "paired".into(),
                name: "Paired".into(),
            });
            dashboard.listing = Some(listing);
        });
        cx.run_until_parked();
        let loads = runtime.metrics().num_alive_tasks();
        cx.executor().advance_clock(Duration::from_secs(30));
        cx.run_until_parked();
        assert_eq!(
            runtime.metrics().num_alive_tasks(),
            loads,
            "no reload timer"
        );
        live.update(cx, |_, cx| {
            cx.emit(LiveEvent::Lists(Some("unrelated".into())))
        });
        cx.run_until_parked();
        assert_eq!(runtime.metrics().num_alive_tasks(), loads);
        dashboard.update(cx, |dashboard, _| assert!(!dashboard.reload_pending));
        live.update(cx, |_, cx| {
            cx.emit(LiveEvent::Lists(Some("paired".into())));
            cx.emit(LiveEvent::Lists(Some("paired".into())));
        });
        cx.run_until_parked();
        assert_eq!(runtime.metrics().num_alive_tasks(), loads);
        dashboard.update(cx, |dashboard, cx| {
            assert!(dashboard.loading);
            assert!(dashboard.reload_pending);
            dashboard.apply_load(
                data::Update::Done(Some(HashSet::from([LOCAL.into(), "paired".into()]))),
                cx,
            );
            assert!(dashboard.loading);
            assert!(!dashboard.reload_pending);
        });
        cx.run_until_parked();
        assert_eq!(runtime.metrics().num_alive_tasks(), loads + 1);
        live.update(cx, |_, cx| cx.emit(LiveEvent::Lists(None)));
        dashboard.update(cx, |dashboard, _| {
            assert!(dashboard.reload_pending);
        });
        live.update(cx, |_, cx| cx.emit(LiveEvent::Lists(None)));
        dashboard.update(cx, |dashboard, _| assert!(dashboard.reload_pending));
        cx.run_until_parked();
        assert_eq!(runtime.metrics().num_alive_tasks(), loads + 1);
    }
    #[gpui::test]
    fn background_read_failure_keeps_rows_without_a_notice(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        cx.update(|cx| {
            cx.set_global(net::Runtime(runtime.handle().clone()));
            crate::toast::install(cx);
        });
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: "local".into(),
        };
        let live = cx.new(|cx| Live::new(session.clone(), || Some(Vec::new()), cx));
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), live.clone(), cx));
        let dashboard = cx.new(|cx| Dashboard::new(session, live, sidebar, cx));
        dashboard.update(cx, |dashboard, cx| {
            let mut listing = Listing::default();
            listing.projects_by_machine.insert(
                LOCAL.into(),
                vec![kanto_contracts::conversations::sessions::StoredProject {
                    made_by: None,
                    id: 1,
                    title: "Saved".into(),
                    location: None,
                }],
            );
            dashboard.listing = Some(listing);
            dashboard.apply_load(data::Update::Machine(LOCAL.into(), None), cx);
            dashboard.apply_load(data::Update::Done(Some(HashSet::from([LOCAL.into()]))), cx);
            assert!(!dashboard.loading);
            assert!(crate::toast::shown(cx).is_none());
            let listing = dashboard.listing.as_ref().unwrap();
            assert_eq!(listing.project_title(LOCAL, 1), Some("Saved"));
        });
    }

    type TestDashboard = (tokio::runtime::Runtime, Entity<Dashboard>);

    fn action_dashboard(cx: &mut gpui::TestAppContext) -> TestDashboard {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        cx.update(|cx| {
            cx.set_global(net::Runtime(runtime.handle().clone()));
            crate::toast::install(cx);
        });
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: "local".into(),
        };
        let live = cx.new(|cx| Live::new(session.clone(), || Some(Vec::new()), cx));
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), live.clone(), cx));
        let dashboard = cx.new(|cx| Dashboard::new(session, live, sidebar, cx));
        (runtime, dashboard)
    }

    #[gpui::test]
    fn rejected_stop_leaves_that_run_stoppable(cx: &mut gpui::TestAppContext) {
        let (_runtime, dashboard) = action_dashboard(cx);
        dashboard.update(cx, |dashboard, cx| {
            let key = ("local".into(), "run".into());
            dashboard.stop(dashboard.session.clone(), LOCAL.into(), "run".into(), cx);
            dashboard.finish_stop(
                key.clone(),
                Err("distinctive raw stop rejection".into()),
                cx,
            );
            assert!(!dashboard.stopping.contains(&key));
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't stop the run.")
            );
            dashboard.stop(dashboard.session.clone(), LOCAL.into(), "run".into(), cx);
            assert!(dashboard.stopping.contains(&key));
        });
    }

    #[gpui::test]
    fn rejected_answer_leaves_the_typed_answer_in_the_form(cx: &mut gpui::TestAppContext) {
        let (_runtime, dashboard) = action_dashboard(cx);
        dashboard.update(cx, |dashboard, cx| {
            use kanto_contracts::runs::questions::QuestionStatus;
            let input = cx.new(|cx| {
                let mut input = TextInput::new(cx, "Your answer", false, false);
                input.set_text("Use the recent results", cx);
                input
            });
            dashboard.answers.insert(
                (LOCAL.into(), "question".into()),
                Answer {
                    session: dashboard.session.clone(),
                    machine: LOCAL.into(),
                    pending: PendingQuestion {
                        id: "question".into(),
                        chat_id: 1,
                        run_id: "run".into(),
                        tool_call_id: "ask".into(),
                        handoff: None,
                        questions: vec![],
                        created_at: 1,
                        answers: None,
                        answered_at: None,
                        status: QuestionStatus::Pending,
                    },
                    input: input.clone(),
                    sending: true,
                    error: None,
                },
            );
            dashboard.finish_answer(
                &input,
                (LOCAL.into(), "question".into()),
                Err("distinctive raw answer rejection".into()),
                cx,
            );
            let answer = dashboard.answers.values().next().unwrap();
            assert_eq!(answer.error, None);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't send your answer.")
            );
            assert_eq!(answer.input.read(cx).text(), "Use the recent results");
            assert!(!answer.sending);
        });
    }

    #[test]
    fn inline_answers_use_the_chat_form_when_typed_answers_are_not_allowed() {
        use kanto_contracts::runs::questions::Question;
        let mut question = Question {
            question: "Which split?".into(),
            header: None,
            options: vec![],
            multi_select: false,
            kind: QuestionKind::Text,
            allow_other: true,
        };
        assert!(inline_answer(&[question.clone()]));
        question.kind = QuestionKind::Choice;
        assert!(!inline_answer(&[question.clone()]));
        question.allow_other = false;
        assert!(!inline_answer(&[question.clone()]));
        question.kind = QuestionKind::Checkbox;
        assert!(!inline_answer(&[question.clone()]));
        assert!(!inline_answer(&[question.clone(), question]));
        assert!(!inline_answer(&[]));
    }

    #[test]
    fn up_next_includes_only_the_next_day() {
        assert!(due_in_day(Some(1_000), 1_000));
        assert!(due_in_day(Some(87_399), 1_000));
        assert!(!due_in_day(Some(87_400), 1_000));
        assert!(!due_in_day(Some(999), 1_000));
        assert!(!due_in_day(None, 1_000));
    }

    #[test]
    fn running_and_done_times_read_like_the_mock() {
        assert_eq!(elapsed_duration(0, 12), "12s");
        assert_eq!(elapsed_duration(0, 4 * 60 + 30), "4m");
        assert_eq!(elapsed_duration(0, 3_900), "1h 05m");
    }

    #[gpui::test]
    fn done_lists_the_days_finished_root_runs_newest_first(cx: &mut gpui::TestAppContext) {
        let (_runtime, dashboard) = action_dashboard(cx);
        dashboard.update(cx, |dashboard, _| {
            let now = dashboard.time.now;
            let record = |id: &str, parent: Option<&str>, status: &str, settled: Option<i64>| {
                serde_json::from_value::<RunRecord>(serde_json::json!({
                    "run_id": id,
                    "chat_id": 1,
                    "parent_run_id": parent,
                    "kind": "chat",
                    "title": id,
                    "origin": { "type": "session" },
                    "created_at": now - 600,
                    "settled_at": settled,
                    "status": status,
                    "worker_count": 0,
                }))
                .unwrap()
            };
            let session = dashboard.session.clone();
            let mut listing = Listing::default();
            for record in [
                record("older", None, "completed", Some(now - 120)),
                record("newer", None, "cancelled", Some(now - 60)),
                record("failed", None, "failed", Some(now - 30)),
                record("child", Some("newer"), "completed", Some(now - 30)),
                record("going", None, "running", None),
            ] {
                listing.history.push(data::History {
                    bot: None,
                    record,
                    session: session.clone(),
                    machine: LOCAL.into(),
                });
            }
            dashboard.listing = Some(listing);
            let done: Vec<_> = dashboard
                .done_runs()
                .iter()
                .map(|run| run.record.run_id.clone())
                .collect();
            // Runs settled within the last two minutes may sit on yesterday just after midnight.
            if Local.timestamp_opt(now - 120, 0).unwrap().date_naive()
                == dashboard.time.selected_day()
            {
                assert_eq!(done, ["newer", "older"]);
            }
            assert!(!dashboard.blank());
        });
    }

    #[test]
    fn a_running_row_says_where_what_and_how_many_helpers() {
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: "local".into(),
        };
        let mut record: RunRecord = serde_json::from_value(serde_json::json!({
            "run_id": "run",
            "chat_id": 1,
            "kind": "chat",
            "title": "Ship it",
            "origin": { "type": "session" },
            "created_at": 0,
            "status": "running",
            "worker_count": 2,
            "step": "Reading files",
        }))
        .unwrap();
        let run = |record: &RunRecord, machine: &str| data::Running {
            record: record.clone(),
            name: String::new(),
            session: session.clone(),
            machine: machine.into(),
            machine_name: "Studio".into(),
        };
        assert_eq!(
            doing(&run(&record, LOCAL), None, false),
            "Reading files · 2 subagents"
        );
        assert_eq!(
            doing(&run(&record, "paired"), None, true),
            "Studio · Stopping… · 2 subagents"
        );
        record.status = RunLifecycleState::Queued;
        record.worker_count = 1;
        assert_eq!(
            doing(&run(&record, LOCAL), None, false),
            "Queued · 1 subagent"
        );
        assert_eq!(
            doing(
                &run(&record, LOCAL),
                Some("Research lab · asked by Forge".into()),
                false
            ),
            "Research lab · asked by Forge · Queued · 1 subagent"
        );
        record.status = RunLifecycleState::Running;
        record.step = None;
        record.worker_count = 0;
        assert_eq!(
            doing(
                &run(&record, LOCAL),
                Some("Kanto · asked by Forge".into()),
                false
            ),
            "Kanto · asked by Forge · Working"
        );
    }
}

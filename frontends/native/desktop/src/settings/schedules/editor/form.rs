//! The schedule's form, in the mock's order: Task, Where and When, one decision per row.
//! Everything else has one fixed answer (see `new_definition`): each run is a new chat, its time
//! zone sits in the time popover, an overlapping run is skipped, a missed one runs once when the
//! machine is back, and it runs by itself with Auto-review. A bot's schedule is the bot's own
//! work, on its agent and model, so it only picks the project.

use super::{schedule_selection, Menu, Repeat, ScheduleEditor};
use crate::{
    composer::{
        Choice as RuntimeChoice, ComposerState, ModelCatalogStatus, ModelChoice, RuntimeView,
    },
    icons,
    settings::layout::{alert, card, input_box, note, primary_button, row, seg, tall_box, CONTROL},
    theme::{px, Theme, RADIUS, ROW, TEXT_BASE, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, FontWeight, SharedString, Stateful,
};
use kanto_contracts::schedules::*;
use std::rc::Rc;

/// Once schedules can be set this many days ahead.
const DAYS_AHEAD: i64 = 90;
/// Runs with's agent when the schedule names none, as the mock's picker calls it.
const DEFAULT_AGENT: &str = "Default";
/// A bot's schedule runs on the bot's model, which is fixed on the bot's page.
pub(super) const BOT_MODEL: &str = "Its model isn\u{2019}t available. Fix it on its page.";

/// Sunday first, as the day buttons read.
const DAY_BUTTONS: [(ScheduleWeekday, &str); 7] = [
    (ScheduleWeekday::Sunday, "S"),
    (ScheduleWeekday::Monday, "M"),
    (ScheduleWeekday::Tuesday, "T"),
    (ScheduleWeekday::Wednesday, "W"),
    (ScheduleWeekday::Thursday, "T"),
    (ScheduleWeekday::Friday, "F"),
    (ScheduleWeekday::Saturday, "S"),
];

/// One option of a picker. An unavailable one is the saved value that is no longer listed.
pub(super) struct Choice {
    pub(super) label: SharedString,
    pub(super) unavailable: bool,
}

fn choice(label: impl Into<SharedString>) -> Choice {
    Choice {
        label: label.into(),
        unavailable: false,
    }
}

fn gone(label: &str) -> Choice {
    Choice {
        label: label.to_owned().into(),
        unavailable: true,
    }
}

/// "Local" for the viewer's own zone, else its city: America/New_York reads "New York".
pub(super) fn zone_label(zone: &str) -> String {
    if Some(zone) == super::super::local_zone() {
        return "Local".into();
    }
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

/// Today and the next 90 days, as YYYY-MM-DD with the day picker's label.
pub(super) fn days_ahead(today: chrono::NaiveDate) -> Vec<(String, String)> {
    (0..=DAYS_AHEAD)
        .filter_map(|offset| today.checked_add_signed(chrono::Duration::days(offset)))
        .map(|day| (day.format("%Y-%m-%d").to_string(), day_label(day, today)))
        .collect()
}

/// "Today", "Tomorrow", or "Tue, Dec 2".
pub(super) fn day_label(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    match (day - today).num_days() {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        _ => day.format("%a, %b %-d").to_string(),
    }
}

/// Minutes every 5, with the chosen one kept when it falls between.
pub(super) fn minutes(chosen: u8) -> Vec<u8> {
    let mut minutes: Vec<u8> = (0..60).step_by(5).collect();
    if !minutes.contains(&chosen) && chosen < 60 {
        minutes.push(chosen);
        minutes.sort_unstable();
    }
    minutes
}

/// Pools match on the pool and alias: a newer pool revision is still the saved choice.
pub(super) fn same_model(a: &ScheduleSelection, b: &ScheduleSelection) -> bool {
    match (a, b) {
        (
            ScheduleSelection::Pool {
                pool_id, alias_id, ..
            },
            ScheduleSelection::Pool {
                pool_id: other_pool,
                alias_id: other_alias,
                ..
            },
        ) => pool_id == other_pool && alias_id == other_alias,
        _ => a == b,
    }
}

fn head(title: &'static str, theme: Theme) -> Div {
    div()
        .text_size(px(TEXT_BASE))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(title)
}

fn block(title: &'static str, body: impl IntoElement, theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(head(title, theme))
        .child(body)
}

/// A typed input with its label above it and its problem under it.
fn field(
    label: &'static str,
    control: impl IntoElement,
    problem: Option<&'static str>,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(TEXT_SMALL))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary)
                .child(label),
        )
        .child(control)
        .when_some(problem, |s, problem| s.child(alert(problem.into(), theme)))
}

/// A card of rows, each a name and its control.
fn lines(rows: Vec<(&'static str, AnyElement)>, theme: Theme) -> Div {
    let count = rows.len();
    let mut body = card(theme);
    for (index, (title, control)) in rows.into_iter().enumerate() {
        body = body.child(
            row(theme, index + 1 == count)
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TEXT_BASE))
                        .text_color(theme.text)
                        .child(title),
                )
                .child(control),
        );
    }
    body
}

impl ScheduleEditor {
    pub(super) fn form(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let draft = self.savable(cx);
        let problems = self.problems(&draft);
        let shown = |problem: Option<&'static str>| problem.filter(|_| self.attempted);
        let task = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(field(
                "Name",
                input_box(self.name.clone(), theme),
                shown(problems.name),
                theme,
            ))
            .child(field(
                "Prompt",
                tall_box(self.prompt.clone(), theme).h(px(96.)),
                shown(problems.prompt),
                theme,
            ));
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .when(self.options_failed, |s| {
                s.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(alert("Couldn't load choices.".into(), theme))
                        .child(
                            div()
                                .id("schedule-options-retry")
                                .text_size(px(TEXT_SMALL))
                                .text_color(theme.secondary)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(theme.text))
                                .child("Try again")
                                .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| {
                                    editor.load_options(cx)
                                })),
                        ),
                )
            })
            .child(block("Task", task, theme))
            .child(self.place_rows(problems.model.filter(|_| self.attempted), theme, cx))
            .child(self.timing(problems.day.filter(|_| self.attempted), theme, cx))
    }

    pub(super) fn loaded(&self) -> bool {
        self.options_read.is_none()
    }

    /// A picker's trigger: its value and a chevron. Its options float below it on the page and
    /// open in place inside the new-schedule dialog, which GPUI can't float over again.
    #[allow(clippy::too_many_arguments)]
    fn picker(
        &self,
        id: &'static str,
        menu: Menu,
        choices: Vec<Choice>,
        selected: Option<usize>,
        placeholder: &str,
        search: bool,
        theme: Theme,
        cx: &mut Context<Self>,
        choose: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let open = self.menu == Some(menu);
        let chosen = selected.and_then(|index| choices.get(index));
        let value: SharedString = match chosen {
            Some(choice) => choice.label.clone(),
            None => placeholder.to_owned().into(),
        };
        let trigger = self.trigger(id, menu, value, chosen.is_some(), theme, cx);
        let list = open.then(|| {
            let query = self.query.read(cx).text().trim().to_lowercase();
            let choose = Rc::new(choose);
            let mut list = div()
                .id((id, usize::MAX))
                .flex()
                .flex_col()
                .max_h(px(240.))
                .overflow_y_scroll();
            for (index, choice) in choices.iter().enumerate() {
                if !query.is_empty() && !choice.label.to_lowercase().contains(&query) {
                    continue;
                }
                let hint = choice
                    .unavailable
                    .then(|| SharedString::from("Unavailable"));
                let label = crate::dropdown::label(choice.label.clone(), hint, theme);
                let on = selected == Some(index);
                if choice.unavailable {
                    list = list.child(
                        crate::dropdown::item(theme)
                            .opacity(0.45)
                            .child(label)
                            .when(on, |s| s.child(crate::dropdown::row_check(theme))),
                    );
                    continue;
                }
                let choose = choose.clone();
                list = list.child(
                    crate::dropdown::row((id, index), theme)
                        .child(label)
                        .when(on, |s| s.child(crate::dropdown::row_check(theme)))
                        .on_click(cx.listener(move |editor, _: &ClickEvent, _, cx| {
                            editor.set_menu(None, cx);
                            choose(editor, index, cx);
                        })),
                );
            }
            crate::dropdown::surface(theme)
                .min_w(px(240.))
                .max_w(px(360.))
                .when(search, |s| {
                    s.child(crate::dropdown::search(self.query.clone(), theme))
                })
                .child(list)
                .into_any_element()
        });
        self.place(id, trigger, list, cx)
    }

    fn trigger(
        &self,
        id: &'static str,
        menu: Menu,
        value: SharedString,
        chosen: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(ROW))
            .max_w(px(CONTROL))
            .min_w_0()
            .px(px(8.))
            .mr(px(-8.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .rounded(px(RADIUS))
            .text_size(px(TEXT_BASE))
            .text_color(if chosen { theme.secondary } else { theme.muted })
            .cursor_pointer()
            .hover(move |s| s.bg(theme.hover).text_color(theme.text))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(value),
            )
            .child(icons::icon(icons::KIT_CHEVRON, px(14.), theme.muted))
            .on_click(
                cx.listener(move |editor, _: &ClickEvent, _, cx| editor.set_menu(Some(menu), cx)),
            )
    }

    fn place(
        &self,
        id: &'static str,
        trigger: Stateful<Div>,
        menu: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.modal {
            return crate::dropdown::floating(
                trigger,
                menu,
                crate::dropdown::Placement::Below { end: true },
                px(4.),
                cx.listener(|editor, _, _, cx| editor.set_menu(None, cx)),
            );
        }
        div()
            .id((id, 0_usize))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(4.))
            .child(trigger)
            .when_some(menu, |root, menu| {
                root.child(menu)
                    .on_mouse_down_out(cx.listener(|editor, _, _, cx| editor.set_menu(None, cx)))
            })
            .into_any_element()
    }

    /// The saved id among `items`, after the `first` option that stands for none. A saved id that
    /// is no longer listed stays, marked Unavailable.
    fn listed(
        &self,
        first: &str,
        items: Vec<(String, SharedString)>,
        current: Option<&str>,
        missing: &str,
    ) -> (Vec<Choice>, Option<usize>, Rc<Vec<String>>) {
        let mut choices = vec![choice(first.to_owned())];
        let mut selected = Some(0);
        if let Some(current) = current {
            selected = items
                .iter()
                .position(|(id, _)| id == current)
                .map(|index| index + 1);
        }
        let ids: Vec<String> = items.iter().map(|(id, _)| id.clone()).collect();
        choices.extend(items.into_iter().map(|(_, label)| choice(label)));
        if selected.is_none() && self.loaded() {
            choices.push(gone(missing));
            selected = Some(choices.len() - 1);
        }
        (choices, selected, Rc::new(ids))
    }

    /// Where: the project, and for your own schedule what it runs with.
    fn place_rows(
        &self,
        problem: Option<&'static str>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let bot = self.bot();
        // A bot's schedule picks one of the projects the bot can work in.
        let projects: Vec<(String, SharedString)> = self
            .options
            .projects
            .iter()
            .filter(|(id, _)| bot.is_none_or(|bot| bot.projects.reaches(id)))
            .cloned()
            .collect();
        let current = self.definition.project_directory_id.as_deref();
        let (choices, selected, ids) =
            self.listed("No project", projects, current, "Removed project");
        let project = self.picker(
            "schedule-project",
            Menu::Project,
            choices,
            selected,
            "",
            false,
            theme,
            cx,
            move |editor, index, cx| {
                let id = index.checked_sub(1).and_then(|index| ids.get(index));
                editor.definition.project_directory_id = id.cloned();
                editor.changed(cx);
            },
        );
        let mut rows = vec![("Project", project)];
        let mut model_note = None;
        // A bot on its agent's default model picks one here, as your own schedule does.
        if !self.own_model() {
            let (runs_with, note) = self.runs_with(problem, theme, cx);
            rows.push(("Runs with", runs_with));
            model_note = note;
        } else if problem.is_some() || self.model_missing() {
            model_note = Some(alert(BOT_MODEL.into(), theme));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(head("Where", theme))
            .child(lines(rows, theme))
            .children(model_note)
    }

    /// The listed model the schedule runs on.
    pub(super) fn listed_model(&self) -> Option<&ModelChoice> {
        self.options.models.iter().find(|model| {
            model.selection.as_ref().is_some_and(|selection| {
                same_model(&schedule_selection(selection), &self.definition.selection)
            })
        })
    }

    /// The saved model is no longer listed.
    fn model_missing(&self) -> bool {
        let unchosen = matches!(
            &self.definition.selection,
            ScheduleSelection::Direct { model_id, .. } if model_id.is_empty()
        );
        !unchosen && self.loaded() && self.listed_model().is_none()
    }

    /// What the Runs with pill shows: the agent, Default when it has none, then the model as the
    /// picker names it. A schedule has no effort.
    fn runtime_view(&self) -> RuntimeView {
        let loaded = self.loaded();
        let agent = match &self.definition.agent_id {
            None => RuntimeChoice {
                id: String::new(),
                label: DEFAULT_AGENT.to_owned(),
            },
            Some(id) => RuntimeChoice {
                id: id.clone(),
                label: match self.options.agents.iter().find(|(listed, _)| listed == id) {
                    Some((_, name)) => name.to_string(),
                    None if loaded => "Removed agent".to_owned(),
                    None => String::new(),
                },
            },
        };
        let listed = self.listed_model();
        let label = |gone: &str, fallback: &str| match listed {
            Some(model) => model.label.clone(),
            None if loaded => gone.to_owned(),
            None => fallback.to_owned(),
        };
        let (provider, model) = match &self.definition.selection {
            ScheduleSelection::Direct { model_id, .. } if model_id.is_empty() => (
                String::new(),
                RuntimeChoice {
                    id: String::new(),
                    label: "Choose a model".to_owned(),
                },
            ),
            ScheduleSelection::Direct {
                provider_id,
                model_id,
                ..
            } => (
                provider_id.clone(),
                RuntimeChoice {
                    id: model_id.clone(),
                    label: label(model_id, model_id),
                },
            ),
            ScheduleSelection::Pool {
                pool_id, alias_id, ..
            } => (
                "Pools".to_owned(),
                RuntimeChoice {
                    id: format!("{pool_id}/{alias_id}"),
                    label: label("Removed pool", ""),
                },
            ),
        };
        RuntimeView {
            agent: Some(agent),
            provider,
            model: Some(model),
            model_selection: listed.and_then(|model| model.selection.clone()),
            effort: None,
        }
    }

    /// Runs with: the composer's agent | model picker, Default first among the agents.
    fn runs_with(
        &self,
        problem: Option<&'static str>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<Div>) {
        let loaded = self.loaded();
        let agents = std::iter::once(RuntimeChoice {
            id: String::new(),
            label: DEFAULT_AGENT.to_owned(),
        })
        .chain(self.options.agents.iter().map(|(id, name)| RuntimeChoice {
            id: id.clone(),
            label: name.to_string(),
        }))
        .collect();
        let state = ComposerState {
            runtime: self.runtime_view(),
            models: loaded.then(|| self.options.models.clone()),
            model_catalog: if !loaded {
                ModelCatalogStatus::Loading
            } else if self.options_failed {
                ModelCatalogStatus::Incomplete
            } else {
                ModelCatalogStatus::Ready
            },
            agents: loaded.then_some(agents),
            ..ComposerState::default()
        };
        self.runtime
            .update(cx, |picker, cx| picker.set_state(state, cx));
        let unchosen = matches!(
            &self.definition.selection,
            ScheduleSelection::Direct { model_id, .. } if model_id.is_empty()
        );
        let note_text = if problem.is_some() {
            Some(alert("Choose a model.".into(), theme))
        } else if unchosen && loaded && self.options.models.is_empty() {
            Some(note("Connect a provider to choose a model.", theme))
        } else if self.model_missing() {
            Some(note(
                "This model isn't available. Choose another to run it.",
                theme,
            ))
        } else {
            None
        };
        (self.runtime.clone().into_any_element(), note_text)
    }

    fn timing(&self, problem: Option<&'static str>, theme: Theme, cx: &mut Context<Self>) -> Div {
        let notice = problem.or(self.notice);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(head("When", theme))
            .child(lines(self.clock_rows(theme, cx), theme))
            .when_some(notice, |s, notice| s.child(alert(notice.into(), theme)))
    }

    fn clock_rows(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<(&'static str, AnyElement)> {
        let repeat = super::repeat_of(&self.definition.timing);
        let index = repeat.map(|repeat| repeat as usize);
        let repeats = [
            Repeat::EveryDay,
            Repeat::Weekdays,
            Repeat::SomeDays,
            Repeat::Once,
        ];
        let mut rows = vec![(
            "Repeat",
            seg(
                "schedule-repeat",
                &["Every day", "Weekdays", "Some days", "Once"],
                index,
                theme,
                cx,
                move |editor, index, cx| editor.set_repeat(repeats[index], cx),
            )
            .into_any_element(),
        )];
        if let ScheduleTiming::Weekly { days, .. } = &self.definition.timing {
            if repeat == Some(Repeat::SomeDays) {
                rows.push(("Days", self.day_buttons(days, theme, cx)));
            }
        }
        if repeat == Some(Repeat::Once) {
            rows.push(("Day", self.day_picker(theme, cx)));
        }
        rows.push(("Time", self.time_picker(theme, cx)));
        rows
    }

    fn day_buttons(
        &self,
        days: &[ScheduleWeekday],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut buttons = div().flex().flex_row().gap(px(4.));
        for (index, (day, letter)) in DAY_BUTTONS.iter().copied().enumerate() {
            let on = days.contains(&day);
            buttons =
                buttons.child(
                    div()
                        .id(("schedule-day", index))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(if on { theme.text } else { theme.line_strong })
                        .when(on, |s| s.bg(theme.text))
                        .text_size(px(TEXT_SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if on { theme.bg } else { theme.secondary })
                        .cursor_pointer()
                        .when(!on, |s| s.hover(move |s| s.bg(theme.hover)))
                        .child(letter)
                        .on_click(cx.listener(move |editor, _: &ClickEvent, _, cx| {
                            editor.toggle_day(day, cx)
                        })),
                );
        }
        buttons.into_any_element()
    }

    fn day_picker(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let today = chrono::Local::now().date_naive();
        let days = days_ahead(today);
        let once = self.once.clone();
        let chosen = once.as_ref().map_or("", |once| once.day.as_str());
        let mut choices: Vec<Choice> = days
            .iter()
            .map(|(_, label)| choice(label.clone()))
            .collect();
        let mut selected = days.iter().position(|(day, _)| day == chosen);
        if selected.is_none() && !chosen.is_empty() {
            let label = chrono::NaiveDate::parse_from_str(chosen, "%Y-%m-%d")
                .map_or_else(|_| chosen.to_owned(), |day| day_label(day, today));
            choices.push(gone(&label));
            selected = Some(choices.len() - 1);
        }
        let days: Rc<Vec<String>> = Rc::new(days.into_iter().map(|(day, _)| day).collect());
        self.picker(
            "schedule-once-day",
            Menu::Day,
            choices,
            selected,
            "Choose a day",
            false,
            theme,
            cx,
            move |editor, index, cx| {
                let Some(day) = days.get(index).cloned() else {
                    return;
                };
                let (hour, minute, _) = editor.clock();
                editor.set_once(day, hour, minute, cx);
            },
        )
    }

    fn time_picker(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let (hour, minute, _) = self.clock();
        let value = format!("{hour}:{minute:02}");
        let trigger = self.trigger("schedule-time", Menu::Time, value.into(), true, theme, cx);
        let menu = (self.menu == Some(Menu::Time)).then(|| self.time_menu(theme, cx));
        self.place("schedule-time", trigger, menu, cx)
    }

    /// The time popover: an hour and a minute wheel, the time zone, and Done. Its zone view lists
    /// the machine's time zones with a search.
    fn time_menu(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let (hour, minute, zone) = self.clock();
        let surface = crate::dropdown::surface(theme).w(px(280.));
        if self.zone_view {
            let zones = self.zone_list(&zone, theme, cx);
            return surface.child(zones).into_any_element();
        }
        let wheel = |id: &'static str,
                     values: Vec<u8>,
                     chosen: u8,
                     scroll: &gpui::ScrollHandle,
                     cx: &mut Context<Self>| {
            let mut column = div()
                .id(id)
                .flex_1()
                .h(px(180.))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(scroll);
            for value in values {
                let on = value == chosen;
                let label = if id == "schedule-hours" {
                    value.to_string()
                } else {
                    format!("{value:02}")
                };
                column = column.child(
                    div()
                        .id((id, value as usize))
                        .flex_none()
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .text_size(px(TEXT_BASE))
                        .text_color(if on { theme.text } else { theme.secondary })
                        .when(on, |s| s.font_weight(FontWeight::SEMIBOLD).bg(theme.hover))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.hover))
                        .child(label)
                        .on_click(cx.listener(move |editor, _: &ClickEvent, _, cx| {
                            let (hour, minute, _) = editor.clock();
                            if id == "schedule-hours" {
                                editor.set_time(value, minute, cx);
                            } else {
                                editor.set_time(hour, value, cx);
                            }
                        })),
                );
            }
            column
        };
        let hours = wheel(
            "schedule-hours",
            (0..24).collect(),
            hour,
            &self.wheels[0],
            cx,
        );
        let minutes = wheel(
            "schedule-minutes",
            minutes(minute),
            minute,
            &self.wheels[1],
            cx,
        );
        surface
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.))
                    .child(hours)
                    .child(minutes),
            )
            .child(crate::dropdown::separator(theme))
            .child(
                crate::dropdown::row("schedule-time-zone", theme)
                    .child(crate::dropdown::label("Time zone", None, theme))
                    .child(
                        div()
                            .ml_auto()
                            .text_color(theme.muted)
                            .child(zone_label(&zone)),
                    )
                    .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| {
                        editor.zone_view = true;
                        editor.query.update(cx, |input, cx| input.set_text("", cx));
                        cx.notify();
                    })),
            )
            .child(
                div().pt(px(4.)).child(
                    primary_button("schedule-time-done", "Done", theme)
                        .w_full()
                        .on_click(
                            cx.listener(|editor, _: &ClickEvent, _, cx| editor.set_menu(None, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    fn zone_list(&self, zone: &str, theme: Theme, cx: &mut Context<Self>) -> Div {
        let query = self.query.read(cx).text().trim().to_lowercase();
        let local = super::super::local_zone();
        let mut list = div()
            .id("schedule-zones")
            .flex()
            .flex_col()
            .max_h(px(240.))
            .overflow_y_scroll();
        for (index, name) in self.options.zones.iter().enumerate() {
            let is_local = Some(name.as_str()) == local;
            let city = if is_local {
                "Local time".to_owned()
            } else {
                zone_label(name)
            };
            let found = |text: &str| text.to_lowercase().contains(&query);
            if !query.is_empty() && !found(&city) && !found(name) {
                continue;
            }
            let hint = (!is_local).then(|| SharedString::from(name.clone()));
            let name = name.clone();
            list = list.child(
                crate::dropdown::row(("schedule-zone-option", index), theme)
                    .child(crate::dropdown::label(city, hint, theme))
                    .when(name == zone, |s| s.child(crate::dropdown::row_check(theme)))
                    .on_click(cx.listener(move |editor, _: &ClickEvent, _, cx| {
                        editor.set_zone(name.clone(), cx)
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(
                crate::dropdown::item(theme)
                    .child(
                        div()
                            .id("schedule-zone-back")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover))
                            .child(icons::icon(icons::KIT_BACK, px(14.), theme.secondary))
                            .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| {
                                editor.zone_view = false;
                                cx.notify();
                            })),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Time zone")),
            )
            .child(crate::dropdown::search(self.query.clone(), theme))
            .child(list)
    }
}

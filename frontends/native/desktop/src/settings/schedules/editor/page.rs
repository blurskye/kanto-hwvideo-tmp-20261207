//! The frames around the form: the new-schedule dialog, the saved schedule's page with its
//! History and Settings tabs, and the page of one run.

use super::{Confirm, EditorEvent, Menu, ScheduleEditor, Tab};
use crate::{
    avatar, icons,
    settings::{
        detail,
        layout::{
            card, danger_button, empty, footer, outline_button, primary_button, row, row_text,
        },
        modal,
    },
    theme::{px, Theme, TEXT_BASE},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Focusable, FontWeight, KeyDownEvent,
    Render, Window,
};
use kanto_contracts::schedules::*;

/// A run's icon by how it ended; a run still going has the loader.
fn outcome_icon(run: &OccurrenceView) -> &'static str {
    match run.outcome {
        None => icons::LU_LOADER,
        Some(ScheduleOutcome::Done) => icons::KIT_CHECK,
        Some(ScheduleOutcome::NothingChanged | ScheduleOutcome::Skipped) => icons::KIT_MINUS,
        Some(ScheduleOutcome::Blocked) => icons::SHIELD,
        Some(ScheduleOutcome::Failed) => icons::LU_ALERT,
    }
}

/// "Running…" while it goes, then how it ended.
pub(super) fn outcome_words(run: &OccurrenceView) -> &'static str {
    match run.outcome {
        Some(outcome) => outcome.label(),
        None if run.state == OccurrenceState::PendingConfirmation => "Needs approval",
        None => "Running…",
    }
}

/// How long a run took, "4 min", from its attempt's start and finish. Nothing while either is
/// missing, or when the finish is recorded before the start.
pub(super) fn run_took(run: &OccurrenceView) -> Option<String> {
    let seconds = run.finished_at?.checked_sub(run.started_at?)?;
    if seconds < 0 {
        return None;
    }
    let minutes = seconds / 60;
    Some(match (minutes / 60, minutes % 60) {
        (0, 0) => "Under a minute".to_owned(),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    })
}

/// The delivery words a run's line carries: only the ones worth reading.
pub(super) fn delivery_note(run: &OccurrenceView) -> Option<&'static str> {
    match (run.delivery, run.outcome) {
        (ResultDelivery::Unknown, _) => Some("Delivery unknown"),
        (ResultDelivery::NotSent, Some(ScheduleOutcome::Done)) => Some("Not sent"),
        _ => None,
    }
}

/// A run's line: its summary, else why it stopped (as the upgrade that turned event schedules
/// off says), else how it ended.
pub(super) fn run_title(run: &OccurrenceView) -> String {
    let said = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    said(&run.summary)
        .or_else(|| said(&run.reason))
        .unwrap_or_else(|| outcome_words(run).to_owned())
}

/// "Nov 3 9:00 · Test run · Delivery unknown".
pub(super) fn run_meta(run: &OccurrenceView) -> String {
    let at = super::super::format_time(run.due_at);
    let test = run.manual.then_some("Test run");
    [Some(at.as_str()), test, delivery_note(run)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The outcome chip: Done green, Failed red, Blocked in the accent, the rest neutral.
fn outcome_chip(run: &OccurrenceView, theme: Theme) -> Div {
    let tone = match run.outcome {
        Some(ScheduleOutcome::Done) => Some(theme.success),
        Some(ScheduleOutcome::Failed) => Some(theme.danger),
        Some(ScheduleOutcome::Blocked) => Some(theme.accent),
        _ => None,
    };
    super::super::chip(outcome_words(run), tone, theme)
}

/// "Scheduled / Morning review": the page it opened from, as the way back.
fn crumb(
    id: &'static str,
    back: &str,
    title: &str,
    theme: Theme,
    go_back: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .mb(px(4.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .text_size(px(TEXT_BASE))
        .text_color(theme.muted)
        .child(
            div()
                .id(id)
                .cursor_pointer()
                .hover(move |s| s.text_color(theme.text))
                .child(back.to_owned())
                .on_click(go_back),
        )
        .child("/")
        .child(div().text_color(theme.secondary).child(title.to_owned()))
}

fn title_block(title: String, subtitle: String, theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .text_size(px(20.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .when(!subtitle.is_empty(), |s| {
            s.child(
                div()
                    .text_size(px(TEXT_BASE))
                    .text_color(theme.muted)
                    .child(subtitle),
            )
        })
}

impl ScheduleEditor {
    pub(super) fn title(&self) -> String {
        let saved = self.baseline.as_ref();
        let name = saved.map(|view| view.definition.name.trim());
        match name {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => "Untitled".to_owned(),
        }
    }

    /// "Paused · Every day 9:00 · Kanto".
    fn subtitle(&self) -> String {
        let Some(view) = &self.baseline else {
            return String::new();
        };
        let definition = &view.definition;
        let project = definition.project_directory_id.as_ref().and_then(|id| {
            let mut projects = self.options.projects.iter();
            let found = projects.find(|(project, _)| project == id);
            found.map(|(_, label)| label.to_string())
        });
        let when = super::super::timing_label(&definition.timing);
        [
            definition.paused.then(|| "Paused".to_owned()),
            Some(when),
            project,
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }

    fn lead(&self, theme: Theme) -> AnyElement {
        let bot = self
            .definition
            .bot_id
            .as_ref()
            .and_then(|id| self.options.bots.iter().find(|bot| bot.id == *id));
        let tile = div()
            .size(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised);
        match bot {
            Some(bot) => tile
                .child(avatar::avatar(
                    "schedule-face",
                    avatar::Look::of(bot),
                    28.,
                    theme,
                ))
                .into_any_element(),
            None => tile
                .child(icons::icon(icons::SB_CALENDAR, px(20.), theme.text))
                .into_any_element(),
        }
    }

    fn more_menu(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu == Some(Menu::More);
        let trigger = crate::settings::layout::icon_button("schedule-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(
                cx.listener(|editor, _: &ClickEvent, _, cx| editor.set_menu(Some(Menu::More), cx)),
            );
        let on = !self.definition.paused;
        let menu = open.then(|| {
            let (pause_icon, pause_label) = if on {
                (icons::KIT_PAUSE, "Pause")
            } else {
                (icons::KIT_PLAY, "Resume")
            };
            crate::dropdown::surface(theme)
                .w(px(168.))
                .child(
                    crate::dropdown::row("schedule-run-now", theme)
                        .h(px(32.))
                        .child(crate::dropdown::row_icon(icons::KIT_PLAY, theme))
                        .child(crate::dropdown::label("Run now", None, theme))
                        .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| editor.run_now(cx))),
                )
                .child(
                    crate::dropdown::row("schedule-pause", theme)
                        .h(px(32.))
                        .child(crate::dropdown::row_icon(pause_icon, theme))
                        .child(crate::dropdown::label(pause_label, None, theme))
                        .on_click(
                            cx.listener(move |editor, _: &ClickEvent, _, cx| {
                                editor.set_on(!on, cx)
                            }),
                        ),
                )
                .child(
                    crate::dropdown::row("schedule-delete", theme)
                        .h(px(32.))
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(icons::icon(icons::KIT_TRASH, px(14.), theme.danger))
                        .child(crate::dropdown::label("Delete schedule", None, theme))
                        .on_click(
                            cx.listener(|editor, _: &ClickEvent, _, cx| editor.ask_delete(cx)),
                        ),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|editor, _, _, cx| editor.set_menu(None, cx)),
        )
    }

    /// The saved schedule's page over Scheduled.
    fn page(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(run) = self.open_run() {
            return self.run_page(run.clone(), theme, cx);
        }
        let retired = self.retired();
        let mut end = Vec::new();
        if self.saved_tick.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        if !retired {
            end.push(self.more_menu(theme, cx));
        }
        let head = div()
            .flex()
            .flex_col()
            .child(crumb(
                "schedule-crumb",
                "Scheduled",
                &self.title(),
                theme,
                cx.listener(|editor, _: &ClickEvent, _, cx| editor.close(cx)),
            ))
            .child(detail::hero(
                Some(self.lead(theme)),
                title_block(self.title(), self.subtitle(), theme),
                end,
            ));
        // A deleted schedule keeps only its runs.
        let tab = if retired { Tab::History } else { self.tab };
        let tabs = detail::tabs(theme)
            .child(
                detail::tab(
                    "schedule-tab-history",
                    "History",
                    tab == Tab::History,
                    theme,
                )
                .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| {
                    editor.tab = Tab::History;
                    cx.notify();
                })),
            )
            .when(!retired, |s| {
                s.child(
                    detail::tab(
                        "schedule-tab-settings",
                        "Settings",
                        tab == Tab::Settings,
                        theme,
                    )
                    .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| {
                        editor.tab = Tab::Settings;
                        cx.notify();
                    })),
                )
            });
        let body = match tab {
            Tab::History => self.history(theme, cx),
            Tab::Settings => self.form(theme, cx).into_any_element(),
        };
        let notes = self.page_notes(theme, cx);
        detail::view(
            div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(head)
                .children(notes)
                .child(tabs)
                .child(body),
            None,
            theme,
        )
        .into_any_element()
    }

    /// What the page says above its tabs: a deleted schedule, a save that failed or a run that
    /// couldn't start.
    fn page_notes(&self, theme: Theme, cx: &mut Context<Self>) -> Option<Div> {
        use crate::settings::layout::alert;
        if self.retired() {
            return Some(crate::settings::layout::note(
                "This schedule was deleted. Its runs are kept.",
                theme,
            ));
        }
        if let Some(error) = self.error {
            let action = if self.conflict {
                Some(("schedule-use-saved", "Use saved"))
            } else if self.pending.is_some() {
                Some(("schedule-check-save", "Check save status"))
            } else {
                None
            };
            return Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(alert(error.into(), theme))
                    .when_some(action, |s, (id, label)| {
                        s.child(outline_button(id, label, theme).on_click(cx.listener(
                            |editor, _: &ClickEvent, _, cx| {
                                if editor.conflict {
                                    editor.use_saved(cx);
                                } else {
                                    editor.create(cx);
                                }
                            },
                        )))
                    }),
            );
        }
        self.run_message.as_ref().map(|message| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(alert(message.clone(), theme))
                .when(self.retry_run, |s| {
                    s.child(
                        outline_button("schedule-run-retry", "Try again", theme).on_click(
                            cx.listener(|editor, _: &ClickEvent, _, cx| editor.run_now(cx)),
                        ),
                    )
                })
        })
    }

    pub(super) fn open_run(&self) -> Option<&OccurrenceView> {
        let id = self.run.as_ref()?;
        self.activity.iter().find(|run| run.id == *id)
    }

    fn history(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.activity.is_empty() {
            let text = if self.activity_failed {
                "Couldn't load runs."
            } else if self.activity_loaded {
                "No runs yet"
            } else {
                ""
            };
            return card(theme).child(empty(text, theme)).into_any_element();
        }
        let count = self.activity.len();
        let mut rows = card(theme);
        for (index, run) in self.activity.iter().enumerate() {
            let title = run_title(run);
            let id = run.id.clone();
            let last = index + 1 == count && self.older.is_none();
            rows = rows.child(
                row(theme, last)
                    .id(("schedule-run", index))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .child(crate::settings::layout::row_icon(outcome_icon(run), theme))
                    .child(row_text(title, run_meta(run), theme))
                    .child(outcome_chip(run, theme))
                    .on_click(cx.listener(move |editor, _: &ClickEvent, _, cx| {
                        editor.run = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        if self.older.is_some() {
            rows = rows.child(
                row(theme, true)
                    .id("schedule-runs-older")
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .text_size(px(TEXT_BASE))
                    .text_color(theme.secondary)
                    .child("Show older runs")
                    .on_click(
                        cx.listener(|editor, _: &ClickEvent, _, cx| editor.activity(true, cx)),
                    ),
            );
        }
        rows.into_any_element()
    }

    fn run_page(&self, run: OccurrenceView, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let at = super::super::format_time(run.due_at);
        let delivery = match run.delivery {
            ResultDelivery::Unknown => Some("Delivery unknown"),
            ResultDelivery::Sent => Some("Sent"),
            ResultDelivery::NotSent => Some("Not sent"),
        };
        let took = run_took(&run);
        let subtitle = [took.as_deref(), delivery, run.manual.then_some("Test run")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let mut end = vec![outcome_chip(&run, theme).into_any_element()];
        if let Some(chat) = run.work.as_ref().map(|work| work.chat_id) {
            end.push(
                outline_button("schedule-open-run", "Open run", theme)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(EditorEvent::OpenChat(chat))
                    }))
                    .into_any_element(),
            );
        }
        let report = run.report.clone().unwrap_or_default();
        let lines: Vec<String> = report
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect();
        let mut body = card(theme)
            .px(px(16.))
            .py(px(14.))
            .gap(px(8.))
            .text_size(px(TEXT_BASE))
            .line_height(px(20.8))
            .text_color(theme.secondary);
        if lines.is_empty() {
            let reason = run
                .reason
                .clone()
                .filter(|reason| !reason.trim().is_empty());
            let text = match reason {
                Some(reason) => reason,
                None if run.outcome.is_none() => "Running now.".to_owned(),
                None => "No report.".to_owned(),
            };
            body = body.child(text);
        }
        for line in lines {
            body = body.child(div().child(line));
        }
        let head = div()
            .flex()
            .flex_col()
            .child(crumb(
                "schedule-run-crumb",
                &self.title(),
                &at,
                theme,
                cx.listener(|editor, _: &ClickEvent, _, cx| {
                    editor.run = None;
                    cx.notify();
                }),
            ))
            .child(detail::hero(
                None,
                title_block(at.clone(), subtitle, theme),
                end,
            ));
        let report = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Report"),
            )
            .child(body);
        detail::view(
            div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(head)
                .child(report),
            None,
            theme,
        )
        .into_any_element()
    }

    /// The new-schedule dialog: the form, then Cancel and Create.
    fn dialog(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let label = if self.pending.is_some() {
            "Check save status"
        } else {
            "Create"
        };
        let create = if self.busy {
            crate::settings::layout::primary_button_off("schedule-create", label, theme)
                .into_any_element()
        } else {
            primary_button("schedule-create", label, theme)
                .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| editor.create(cx)))
                .into_any_element()
        };
        let buttons = footer()
            .when_some(self.error, |s, error| {
                s.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(crate::settings::layout::alert(error.into(), theme)),
                )
            })
            .child(
                outline_button("schedule-cancel", "Cancel", theme)
                    .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| editor.close(cx))),
            )
            .child(create);
        modal::render(
            "New schedule",
            self.form(theme, cx),
            buttons,
            theme,
            window,
            cx,
            |editor, cx| editor.close(cx),
        )
    }

    fn confirm_dialog(
        &self,
        confirm: Confirm,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cancel = outline_button("schedule-confirm-cancel", "Cancel", theme)
            .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| editor.dismiss_confirm(cx)));
        match confirm {
            Confirm::Delete => modal::render(
                "Delete schedule?",
                div()
                    .text_size(px(TEXT_BASE))
                    .text_color(theme.secondary)
                    .child("Upcoming runs stop. Past runs are kept."),
                footer().child(cancel).child(
                    danger_button("schedule-confirm-delete", "Delete", theme)
                        .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| editor.delete(cx))),
                ),
                theme,
                window,
                cx,
                |editor, cx| editor.dismiss_confirm(cx),
            ),
            Confirm::Discard => modal::confirm(
                "Discard changes?",
                footer().child(cancel).child(
                    danger_button("schedule-confirm-discard", "Discard", theme)
                        .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| editor.close(cx))),
                ),
                theme,
                window,
                cx,
                |editor, cx| editor.dismiss_confirm(cx),
            ),
        }
    }
}

impl Render for ScheduleEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.opened) && self.modal {
            window.focus(&self.name.focus_handle(cx));
        }
        let content = if self.modal {
            self.dialog(theme, window, cx)
        } else {
            self.page(theme, cx)
        };
        let confirm = self
            .confirming
            .map(|confirm| self.confirm_dialog(confirm, theme, window, cx));
        div()
            .id("schedule-editor")
            .when(!self.modal, |s| s.size_full())
            .on_key_down(cx.listener(|editor, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                cx.stop_propagation();
                if editor.confirming.is_some() {
                    editor.dismiss_confirm(cx);
                } else if editor.menu.is_some() {
                    editor.set_menu(None, cx);
                } else if editor.run.take().is_some() {
                    cx.notify();
                } else {
                    editor.close(cx);
                }
            }))
            .child(content)
            .children(confirm)
    }
}

#[cfg(test)]
mod took_tests {
    use super::{run_title, run_took};
    use kanto_contracts::schedules::OccurrenceView;

    fn run(started_at: Option<i64>, finished_at: Option<i64>) -> OccurrenceView {
        serde_json::from_value(serde_json::json!({
            "id": "o1", "schedule_id": "s1", "schedule_revision": 1, "due_at": 0,
            "observed_at": 0, "manual": false, "omitted": 0, "state": "queued",
            "reason": null, "work": null, "execution_status": null,
            "started_at": started_at, "finished_at": finished_at,
            "outcome": null, "delivery": "sent", "result_through_message_id": null,
            "summary": null, "report": null, "source_run_id": null
        }))
        .expect("an occurrence from its fields")
    }

    #[test]
    fn a_run_says_how_long_it_took_only_when_both_ends_are_known() {
        assert_eq!(
            run_took(&run(Some(100), Some(340))).as_deref(),
            Some("4 min")
        );
        assert_eq!(
            run_took(&run(Some(100), Some(130))).as_deref(),
            Some("Under a minute")
        );
        assert_eq!(run_took(&run(Some(0), Some(3_600))).as_deref(), Some("1 h"));
        assert_eq!(
            run_took(&run(Some(0), Some(4_500))).as_deref(),
            Some("1 h 15 min")
        );
        assert_eq!(run_took(&run(Some(100), None)), None);
        assert_eq!(run_took(&run(None, Some(100))), None);
        assert_eq!(run_took(&run(Some(200), Some(100))), None);
    }

    #[test]
    fn a_run_the_upgrade_blocked_says_why() {
        let mut blocked = run(None, None);
        blocked.state = kanto_contracts::schedules::OccurrenceState::Blocked;
        blocked.outcome = Some(kanto_contracts::schedules::ScheduleOutcome::Blocked);
        assert_eq!(run_title(&blocked), "Blocked");
        blocked.reason =
            Some("Turned off because schedules no longer start after an event.".into());
        assert_eq!(
            run_title(&blocked),
            "Turned off because schedules no longer start after an event."
        );
        blocked.summary = Some("Checked the inbox.".into());
        assert_eq!(run_title(&blocked), "Checked the inbox.");
    }
}

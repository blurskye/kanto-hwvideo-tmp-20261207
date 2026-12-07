//! One transcript row: a message, a thought, a tool call or a compressed stretch of
//! calls, or a notice. The list asks for rows by index; this module only draws them.
//! Tool rows are drawn by free functions, so Settings › Chat previews them with the
//! very same code.

use super::{
    column_width, markdown,
    rows::{fold_rows, script_calls, ActivityLine, ActivityStep, Fold, Row, Scripts},
};
use crate::composer::attachments;
use crate::single_line::SingleLine;
use crate::theme::px;
use crate::{chat::ChatView, icons, theme::Theme};
use gpui::{
    div, font, prelude::*, relative, svg, AnimationExt, AnyElement, App, ClickEvent, Context, Div,
    ElementId, FontWeight, Hsla, Image, IntoElement, SharedString, StyledText, TextRun, Window,
};
use kanto_contracts::attachments::StoredAttachment;
use kanto_contracts::device_preferences::{CodemodeCallView, ThinkingView, ToolCallView};
use kanto_contracts::runs::{
    pieces::{ChartKind, Piece, Series},
    questions::{PendingQuestion, QuestionStatus},
};
use kanto_contracts::tools::{
    project::{FileChangeKind, ProjectToolDetails},
    ToolPresentation, ToolPresentationKind, ToolSources,
};
use kanto_frontend_shared::conversations::chips::{self, ChipKind};
use kanto_frontend_shared::conversations::pieces::{number_text, progress_fraction, ChartScale};
use kanto_frontend_shared::conversations::run_projection::{ToolCall, ToolStatus};
use kanto_frontend_shared::presentation::{
    diffs::{line_diff_preview, LineDiff, LineOp},
    tool_output::{self, CommandText, ReadPage},
    tool_summary::tool_summary,
    tool_views::{self, Script, Syntax, OUTPUT_FOLD},
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

/// Longest output or diff a call shows in full, so one huge result cannot stall the list.
const BODY_LINES: usize = 5_000;
const SCRIPT_PAGE_LINES: usize = 100;

pub(super) const NEW_DIVIDER_TOP: f32 = 4.;

fn new_divider(theme: Theme) -> impl IntoElement {
    div()
        .pt(px(NEW_DIVIDER_TOP))
        .pb(px(16.))
        .pl(px(10.))
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(crate::theme::TEXT_CAPTION))
        .line_height(px(crate::theme::TEXT_CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.accent)
        .child("New")
        .child(div().flex_1().h(px(1.)).bg(gpui::Hsla {
            a: theme.accent.a * 0.4,
            ..theme.accent
        }))
}

/// A chat with a bot dates what was said, like messaging: "Today 9:04" centred above it.
fn day_line(label: &str, theme: Theme) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .mt(px(22.))
        .mb(px(12.))
        .text_size(px(crate::theme::TEXT_CAPTION))
        .line_height(px(18.))
        .text_color(theme.muted)
        .child(label.to_owned())
}

/// One 30px action under a message, as the web's transcript actions are.
fn message_action(
    name: &'static str,
    index: usize,
    icon: &'static str,
    theme: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id((name, index))
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .text_color(theme.secondary)
        .hover(|style| style.bg(theme.hover))
        .child(icons::icon(icon, px(17.), theme.secondary))
}

/// What a tool row's control does when clicked.
#[derive(Clone)]
pub(crate) enum Action {
    /// Open one call in full, or close it back to the chosen view.
    Call(usize),
    /// Open or close a compressed stretch.
    Run(usize),
    /// Show a script's whole output, or its first lines again.
    Output(usize),
    Agent(String),
    Editor(kanto_frontend_shared::editor::link::EditorLink),
}

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// How tool rows draw. The chat wires `act` to itself; the Settings preview is a
/// picture of the views, so it has no `act` and its rows take no clicks.
pub(crate) struct Look<'a> {
    pub theme: Theme,
    pub tools: ToolCallView,
    /// A run is live, so its unsettled calls spin.
    pub active: bool,
    pub agents: &'a [kanto_contracts::configuration::StoredAgent],
    pub workers: &'a [kanto_contracts::runs::workers::Worker],
    pub act: Option<&'a dyn Fn(Action) -> Handler>,
    /// Calls opened or closed against the view's default.
    pub flipped: &'a HashSet<usize>,
    /// Script outputs shown in full.
    pub unfolded: &'a HashSet<usize>,
}

impl Look<'_> {
    fn expanded(&self, index: usize) -> bool {
        (self.tools == ToolCallView::Full) != self.flipped.contains(&index)
    }

    fn handler(&self, action: Action) -> Option<Handler> {
        self.act.map(|act| act(action))
    }
}

impl ChatView {
    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Call(index) => self.toggle_call(index, cx),
            Action::Run(index) => self.toggle_group(index, cx),
            Action::Output(index) => self.toggle_output(index, cx),
            Action::Agent(run_id) => self.open_agent(run_id, cx),
            Action::Editor(link) => cx.emit(super::ChatEvent::OpenEditor(link)),
        }
    }

    pub(super) fn render_row(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::for_appearance(window.appearance());
        let Some(activity) = self.activity.get(index) else {
            return div().into_any_element();
        };
        let row = self.rows.get(index).zip(self.folds.get(index));
        let visible =
            activity.step != ActivityStep::Hidden && row.is_some_and(|(_, fold)| !fold.is_gone());
        let divider = (self.new_row == Some(index)).then(|| new_divider(theme));
        let day = visible
            .then(|| self.day_lines.get(&index))
            .flatten()
            .map(|label| day_line(label, theme));
        // The chat's open requests follow its newest line, as the mock's run notice does.
        let tail = (index + 1 == self.activity.len())
            .then(|| self.transcript_approvals(theme, cx))
            .flatten();
        if !visible && divider.is_none() && activity.line.is_none() && tail.is_none() {
            return div().into_any_element();
        }
        let headline = activity.line.as_ref().map(|line| {
            let elapsed = self
                .run
                .as_ref()
                .filter(|_| line.live)
                .and_then(|run| run.clock);
            let gap = match line.first_step {
                ActivityStep::Inset => 2.,
                ActivityStep::Pinned => 4.,
                _ => 12.,
            };
            div().mt(px(2.)).mb(px(gap)).child(activity_line(
                line,
                index,
                elapsed,
                self.run
                    .as_ref()
                    .filter(|_| line.live)
                    .and_then(|run| run.retry.as_ref()),
                theme,
                cx,
            ))
        });
        let mut below = px(18.);
        let content = row.filter(|_| visible).map(|(row, fold)| match row {
            Row::User { text, files, bot } => {
                below = px(24.);
                let message = user_message(index, text, files, &self.thumbnails, theme, cx);
                match self.said_by(bot.as_deref()) {
                    Some(said) => bot_said(index, said, message, theme, cx),
                    None => message,
                }
            }
            Row::Assistant { text, id } => {
                below = px(20.);
                self.assistant_message(index, text, *id, theme, cx)
            }
            Row::Thinking { text } => {
                let (thought, shown) = self.thought(index, text, window, theme, cx);
                below = px(if shown { 14. } else { 4. });
                thought
            }
            Row::Tool(tool) => {
                if let Some(card) = self.plan_card(index, tool, theme, cx) {
                    below = px(24.);
                    return card;
                }
                if let Some(card) = self.asked_project_card(tool, theme, cx) {
                    below = px(20.);
                    return card;
                }
                // The mock's `.tool { margin: 10px 0 }`: 10px between calls.
                below = px(10.);
                let chat = cx.entity().downgrade();
                let act = move |action: Action| -> Handler {
                    let chat = chat.clone();
                    Rc::new(move |_: &mut Window, cx: &mut App| {
                        chat.update(cx, |chat, cx| chat.act(action.clone(), cx))
                            .ok();
                    })
                };
                let look = Look {
                    theme,
                    tools: self.tool_view,
                    active: self.run.is_some(),
                    agents: self.agents.as_deref().unwrap_or_default(),
                    workers: {
                        let workers = self.bar_workers(cx);
                        if workers.is_empty() {
                            self.sidebar
                                .as_ref()
                                .map_or(&[], |side| side.read(cx).workers())
                        } else {
                            workers
                        }
                    },
                    act: Some(&act),
                    flipped: &self.flipped_calls,
                    unfolded: &self.unfolded_outputs,
                };
                if look.active && tool.status.is_running() && theme.motion {
                    window.request_animation_frame();
                }
                if let Some(question) = tool_views::presentation(tool).and_then(|p| p.question) {
                    below = px(12.);
                    question_row(
                        &question,
                        self.question_names.get(&question.id).map(String::as_str),
                        &look,
                        index,
                    )
                } else {
                    tool_row(&look, index, tool, fold, &self.rows, &self.scripts)
                }
            }
            Row::Notice(text) => notice(text, theme),
            Row::Reminder { text, names } => {
                let state = self.reminders.get(&index).copied();
                reminder_line(index, text, names, state, window, theme, cx)
            }
            Row::Failed(reason) => {
                // The mock's failed run notice: Failed, why, and Retry on the newest. A line
                // the transcript gave no reason takes the feed's, for the newest failure.
                below = px(20.);
                let retry = self.retry_button(index);
                let reason = reason
                    .clone()
                    .or_else(|| retry.and_then(|_| self.failure_reason(cx)));
                let mut body = div()
                    .child(div().text_color(theme.text).child(super::RUN_FAILURE))
                    .children(reason.map(|reason| notice_meta(reason, theme)));
                if let Some(disabled) = retry {
                    body = body.child(
                        notice_action(("retry-turn", index), "Retry", disabled, theme).when(
                            !disabled,
                            |button| {
                                button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.retry_failed_turn(index, cx)
                                }))
                            },
                        ),
                    );
                }
                run_notice_line(icons::LU_ALERT, theme.danger, body, theme).into_any_element()
            }
            Row::UsageLimit { run_id, state } => {
                below = px(20.);
                self.usage_limit(index, run_id.is_some(), state, theme, cx)
            }
            Row::SignedOut {
                provider_id,
                account_id,
                label,
                ..
            } => {
                below = px(20.);
                self.signed_out_line(index, provider_id, account_id, label, theme, cx)
            }
        });
        // A reminder line reads the rest of its words when it opens.
        let reminder = matches!(row, Some((Row::Reminder { .. }, _)));
        let more = (visible && !reminder && self.deferred_at(index).is_some()).then(|| {
            if self.reading_message.is_some() {
                div()
                    .text_color(theme.muted)
                    .child("Load more")
                    .into_any_element()
            } else {
                crate::settings::layout::outline_button("load-message", "Load more", theme)
                    .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                        chat.load_more_message(index, cx);
                    }))
                    .into_any_element()
            }
        });
        // The web's message column: 840px wide, 20px clear at each side, each item spaced by
        // its own bottom margin, and 24px under the last visible one.
        let last_visible = self.last_visible_row.is_none_or(|last| index >= last);
        if last_visible {
            below = px(24.);
        }
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(20.))
            .child(
                div()
                    .w_full()
                    .max_w(px(column_width()))
                    .children(day)
                    .children(divider)
                    .children(headline)
                    .children(content.map(|content| {
                        div()
                            .pb(below)
                            .when(activity.ends_steps && !last_visible, |step| {
                                step.mb(px(10.))
                            })
                            .when(activity.step == ActivityStep::Inset, |step| {
                                step.ml(px(7.))
                                    .pl(px(13.))
                                    .border_l_1()
                                    .border_color(theme.line)
                            })
                            .child(content)
                            .children(more)
                    }))
                    .children(tail),
            )
            .into_any_element()
    }

    /// A thought: its marker, and when shown its text, quieter than the answer. No box,
    /// rule or copy. Full shows the text, Compact shows it while it streams, Compressed
    /// keeps the marker only; a click opens or folds that one thought. Returns whether the
    /// text shows.
    fn thought(
        &self,
        index: usize,
        text: &str,
        window: &mut Window,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let running = self.run.is_some() && index + 1 == self.rows.len();
        let shimmer = theme.motion && running;
        if shimmer {
            window.request_animation_frame();
        }
        let empty = text.trim().is_empty();
        let shown = !empty
            && thought_shown(
                self.thinking,
                running,
                self.closed_reasoning.contains(&index),
            );
        let mut marker = div()
            .id(("thought", index))
            .flex()
            .items_center()
            .min_h(px(28.))
            .mx(px(-6.))
            .px(px(6.))
            .rounded(px(6.))
            .text_size(px(13.))
            .text_color(theme.muted)
            .child(if running {
                thinking_label(theme, window).into_any_element()
            } else {
                div().child("Thought").into_any_element()
            });
        if !empty {
            marker = marker
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover).text_color(theme.secondary))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_reasoning_row(index, cx)
                }));
        }
        let color = theme.text.alpha(0.58);
        let column = div()
            .flex()
            .flex_col()
            .items_start()
            .child(marker)
            .when(shown, |column| {
                column.child(
                    div()
                        .id(("thought-markdown", index))
                        .w_full()
                        .italic()
                        .text_size(px(13.5))
                        .line_height(px(13.5 * 1.65))
                        .text_color(color)
                        .child(markdown::render_italic(text, theme, color, link_opener(cx))),
                )
            });
        (column.into_any_element(), shown)
    }

    /// An assistant message, with the web's copy and fork actions under it. The actions wait for
    /// the run to finish, unless a later user message follows the message.
    fn assistant_message(
        &self,
        index: usize,
        text: &str,
        id: Option<i64>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The mock's desktop message: 15px on 24px lines (`.message`, 1.6).
        let body = div()
            .text_size(px(15.))
            .line_height(px(24.))
            .child(markdown::answer(
                text,
                theme,
                link_opener(cx),
                markdown::AnswerRender::new(
                    index,
                    self.answer_pick.clone(),
                    self.transcript_focus.clone(),
                    cx.entity().downgrade(),
                    theme,
                ),
            ))
            .into_any_element();
        let shown = (self.run.is_none() || self.last_user_row.is_some_and(|last| last > index))
            && !matches!(self.rows.get(index + 1), Some(Row::Tool(_)));
        if !shown {
            return body;
        }
        let copy = TranscriptCopy {
            id: ("copy", index).into(),
            text: text.to_owned(),
            label: None,
            copied: "Copied",
            theme,
            interactive: true,
            message: true,
        };
        let mut row = div().mt(px(8.)).flex().items_center().gap(px(2.));
        if !self.message_body_incomplete(index) {
            row = row.child(copy);
        }
        if let Some(message) = id {
            row = row.child(message_action("fork", index, icons::FORK, theme).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.fork_from(message, cx)),
            ));
        }
        div()
            .flex()
            .flex_col()
            .child(body)
            .child(row)
            .into_any_element()
    }
}

fn activity_line(
    line: &ActivityLine,
    index: usize,
    clock: Option<(std::time::Duration, std::time::Instant)>,
    retry: Option<&super::rows::Retry>,
    theme: Theme,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    // A bot chat's work line (mock botchat/WorkLine.svelte) is smaller and secondary; the
    // label of the step running now is in the text colour.
    let work = line.work;
    let (size, glyph, color) = if work {
        (12., 13., theme.secondary)
    } else {
        (13., 14., theme.muted)
    };
    let mut button = div()
        .id(("activity", index))
        .flex()
        .items_center()
        .gap(px(if work { 7. } else { 8. }))
        .min_h(px(if work { 26. } else { 28. }))
        .max_w_full()
        .when(work, |button| button.ml(px(-2.)).pl(px(2.)).pr(px(6.)))
        .when(!work, |button| button.mx(px(-6.)).px(px(6.)))
        .rounded(px(6.))
        .text_size(px(size))
        .text_color(color)
        .when(retry.is_some(), |button| {
            button.child(icons::icon(icons::KIT_REFRESH, px(glyph), theme.muted))
        })
        .when(line.live && retry.is_none(), |button| {
            button.child(spinning_glyph(
                ("activity-loader", index),
                icons::LU_LOADER,
                glyph,
                theme.muted,
                theme.motion,
            ))
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(work && line.live, |label| label.text_color(theme.text))
                .child(retry.map_or_else(
                    || line.label.clone(),
                    |retry| retry.label(std::time::Instant::now()),
                )),
        )
        .when_some(
            line.time.clone().filter(|_| clock.is_none()),
            |button, time| button.child(div().flex_none().text_color(theme.muted).child(time)),
        )
        .when_some(
            clock.filter(|_| retry.is_none()),
            |button, (elapsed, observed_at)| {
                let seconds = elapsed.saturating_add(observed_at.elapsed()).as_secs();
                button.child(meta(
                    kanto_frontend_shared::conversations::activity::duration(
                        seconds.saturating_mul(1000),
                    ),
                    theme,
                ))
            },
        );
    if !line.toggle {
        return div().flex().child(button).into_any_element();
    }
    let title = if line.open {
        "Hide steps"
    } else {
        "Show steps"
    };
    button = button
        .cursor_pointer()
        .tooltip(move |_, cx| cx.new(|_| CopyTooltip(title)).into())
        .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| chat.toggle_activity(index, cx)))
        .on_key_down(cx.listener(move |chat, event: &gpui::KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                chat.toggle_activity(index, cx);
            }
        }))
        .child(icons::icon(
            if line.open {
                icons::LU_CHEVRON_DOWN
            } else {
                icons::LU_CHEVRON_RIGHT
            },
            px(if work { 13. } else { 12. }),
            theme.muted,
        ));
    // The mock fades the button's background and label in 120ms (CSS ease).
    // It switches the chevron and the steps immediately, without a slide.
    div()
        .flex()
        .child(
            crate::motion::feedback(
                button,
                gpui::transparent_black(),
                theme.hover,
                theme.hover,
                theme.motion,
            )
            .timing(crate::motion::HOVER, crate::motion::ease)
            .foreground(
                color,
                if work { theme.text } else { theme.secondary },
                if work { theme.text } else { theme.secondary },
            )
            .focus_outline(theme.secondary),
        )
        .into_any_element()
}

/// One tool row as its fold says: a compressed stretch's line (with its own call under
/// it while open), an opened stretch's call indented 12px, or a call on its own.
pub(crate) fn tool_row(
    look: &Look<'_>,
    index: usize,
    tool: &ToolCall,
    fold: &Fold,
    rows: &[Row],
    scripts: &Scripts,
) -> AnyElement {
    let call = |look: &Look<'_>| {
        let calls = script_calls(rows, scripts, index);
        tool_call(
            look,
            index,
            tool,
            scripts.contains_key(&index).then_some(&calls[..]),
        )
    };
    match fold {
        Fold::Group {
            summary,
            failed,
            open,
            running,
        } => {
            let head = run_head(
                look,
                index,
                summary,
                *failed,
                *open,
                *running && look.active,
            );
            if !*open {
                return head;
            }
            div()
                .flex()
                .flex_col()
                .child(head)
                .child(div().mt(px(2.)).ml(px(12.)).child(call(look)))
                .into_any_element()
        }
        Fold::Member { .. } => div().ml(px(12.)).child(call(look)).into_any_element(),
        Fold::Plain | Fold::Hidden => call(look),
    }
}

/// A call as its kind draws it. `script` holds the calls a Script-view exec made.
fn tool_call(
    look: &Look<'_>,
    index: usize,
    tool: &ToolCall,
    script: Option<&[ToolCall]>,
) -> AnyElement {
    let presentation = tool_views::presentation(tool);
    if let Some(question) = presentation.as_ref().and_then(|p| p.question.as_ref()) {
        return question_row(question, None, look, index);
    }
    if let Some(calls) = script {
        return script_card(look, index, tool, calls);
    }
    if tool.name == "subagent_start" {
        return agent_row(look, index, tool);
    }
    tool_message(look, index, tool, presentation.as_ref())
}

/// Whether a thought's text shows: Full always, Compact while it streams, Compressed
/// never, each turned around for a thought the user clicked.
fn thought_shown(view: ThinkingView, running: bool, flipped: bool) -> bool {
    let default = match view {
        ThinkingView::Full => true,
        ThinkingView::Compact => running,
        ThinkingView::Compressed => false,
    };
    default != flipped
}

/// The mock's `.tool-head`: a 28px row 6px wider than the column on each side, which
/// lights up under the pointer when it does something.
fn head(
    look: &Look<'_>,
    id: impl Into<ElementId>,
    minimal: bool,
    action: Option<Action>,
) -> crate::motion::Feedback {
    let theme = look.theme;
    let line = div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .min_h(px(28.))
        .mx(px(-6.))
        .px(px(6.))
        .py(px(if minimal { 3. } else { 4. }))
        .rounded(px(6.))
        .text_size(px(13.))
        .line_height(px(19.5))
        .text_color(theme.secondary);
    let handler = action.and_then(|action| look.handler(action));
    crate::motion::feedback(
        line,
        gpui::transparent_black(),
        if handler.is_some() {
            theme.hover
        } else {
            gpui::transparent_black()
        },
        if handler.is_some() {
            theme.hover
        } else {
            gpui::transparent_black()
        },
        theme.motion,
    )
    .timing(crate::motion::HOVER, crate::motion::ease)
    .when_some(handler, |line, handler| {
        let keyboard = handler.clone();
        line.cursor_pointer()
            .focus_outline(theme.secondary)
            .foreground(theme.secondary, theme.text, theme.text)
            .on_click(move |_: &ClickEvent, window, cx| handler(window, cx))
            .on_key_down(move |event, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    keyboard(window, cx);
                }
            })
    })
}

/// A row's 15px icon; a working call's loader turns.
fn glyph(
    look: &Look<'_>,
    key: (&'static str, usize),
    path: &'static str,
    size: f32,
    color: Hsla,
    spinning: bool,
) -> AnyElement {
    spinning_glyph(key, path, size, color, spinning && look.theme.motion)
}

fn spinning_glyph(
    key: (&'static str, usize),
    path: &'static str,
    size: f32,
    color: Hsla,
    spinning: bool,
) -> AnyElement {
    let icon = svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(color);
    if !spinning {
        return icon.into_any_element();
    }
    icon.with_animation(
        ElementId::from(key),
        gpui::Animation::new(std::time::Duration::from_secs(1)).repeat(),
        |icon, turn| icon.with_transformation(gpui::Transformation::rotate(gpui::percentage(turn))),
    )
    .into_any_element()
}

/// The status and time at a row's right end: 11px mono, muted.
fn meta(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .flex_none()
        .font_family(theme.mono)
        .text_size(px(11.))
        .line_height(px(11.))
        .text_color(theme.muted)
        .child(text.into())
}

/// Text in the row's own colour with some parts in others, wrapping as one paragraph.
fn spans(parts: &[(&str, Option<Hsla>)], family: &'static str, base: Hsla) -> StyledText {
    let text: String = parts.iter().map(|(part, _)| *part).collect();
    let runs = parts
        .iter()
        .filter(|(part, _)| !part.is_empty())
        .map(|(part, color)| TextRun {
            len: part.len(),
            font: font(family),
            color: color.unwrap_or(base),
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    StyledText::new(SharedString::from(text)).with_runs(runs)
}

fn copy_button(
    look: &Look<'_>,
    id: impl Into<ElementId>,
    text: String,
    label: Option<&'static str>,
) -> AnyElement {
    TranscriptCopy {
        id: id.into(),
        text,
        label,
        copied: "Copied",
        theme: look.theme,
        interactive: look.act.is_some(),
        message: false,
    }
    .into_any_element()
}

const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1600);

#[derive(Default)]
struct CopiedState {
    source: String,
    until: Option<std::time::Instant>,
}

impl CopiedState {
    fn reset(&mut self, now: std::time::Instant) {
        if self.until.is_some_and(|until| now >= until) {
            self.until = None;
        }
    }
}

#[derive(IntoElement)]
pub(super) struct TranscriptCopy {
    pub(super) id: ElementId,
    pub(super) text: String,
    /// The tooltip, and the button's words beside a call. A message's button is its icon.
    pub(super) label: Option<&'static str>,
    /// What the label reads for a moment after copying.
    pub(super) copied: &'static str,
    pub(super) theme: Theme,
    pub(super) interactive: bool,
    pub(super) message: bool,
}

pub(crate) struct CopyTooltip(pub(crate) &'static str);
impl gpui::Render for CopyTooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::body(self.0, window)
    }
}

/// Local keyed state survives transcript redraws, but never a change of copied source.
impl RenderOnce for TranscriptCopy {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state((self.id.clone(), "copied-state"), cx, |_, _| {
            CopiedState::default()
        });
        let copied = state.update(cx, |state, _| {
            if state.source != self.text {
                state.source = self.text.clone();
                state.until = None;
            }
            state.reset(std::time::Instant::now());
            state.until.is_some()
        });
        let theme = self.theme;
        let label = if copied {
            self.copied
        } else {
            self.label.unwrap_or("Copy")
        };
        let icon = if copied {
            icons::LU_CHECK
        } else {
            icons::LU_COPY
        };
        let mut button = div()
            .id(self.id)
            .debug_selector(|| "transcript-copy".into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .h(px(if self.message { 30. } else { 24. }))
            .px(px(6.))
            .rounded(px(if self.message { 8. } else { 4. }))
            .text_size(px(11.))
            .text_color(theme.muted);
        if self.message {
            button = button.w(px(30.));
        }
        if self.interactive {
            button = button
                .cursor_pointer()
                // motion::feedback owns hover and press, with the mock's 120ms ease.
                .tooltip(move |_, cx| cx.new(|_| CopyTooltip(label)).into())
                .on_click(move |_: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.text.clone()));
                    state.update(cx, |state, cx| {
                        let until = std::time::Instant::now() + COPIED_FOR;
                        state.until = Some(until);
                        cx.notify();
                        cx.spawn(async move |state, cx| {
                            cx.background_executor().timer(COPIED_FOR).await;
                            state
                                .update(cx, |state, cx| {
                                    state.reset(std::time::Instant::now());
                                    cx.notify();
                                })
                                .ok();
                        })
                        .detach();
                    });
                });
        }
        let mut feedback = crate::motion::feedback(
            button,
            gpui::transparent_black(),
            if self.interactive {
                theme.hover
            } else {
                gpui::transparent_black()
            },
            if self.interactive {
                theme.hover
            } else {
                gpui::transparent_black()
            },
            theme.motion,
        )
        .foreground(theme.muted, theme.text, theme.text)
        .colored_child(theme.muted, theme.text, theme.text, move |color| {
            icons::icon(icon, px(if self.message { 17. } else { 14. }), color).into_any_element()
        });
        if self.label.is_some() && !self.message {
            feedback = feedback.child(label);
        }
        feedback
    }
}

/// The mock's icon for a call's kind: a file for reads, a terminal for commands, a
/// magnifier for searches and a pencil for edits. Kinds the mock has no icon for keep
/// the web's.
fn kind_icon(tool: &ToolCall, kind: ToolPresentationKind) -> &'static str {
    // A glob finds files by name; it shows the search icon, like its "Found" summary.
    if tool.name == "glob" {
        return icons::LU_SEARCH;
    }
    match kind {
        ToolPresentationKind::Read => icons::LU_FILE_CODE,
        ToolPresentationKind::Command => icons::LU_TERMINAL,
        ToolPresentationKind::Search => icons::LU_SEARCH,
        ToolPresentationKind::Edit | ToolPresentationKind::Write => icons::LU_PENCIL,
        ToolPresentationKind::Delegate => icons::AGENT,
        ToolPresentationKind::List => icons::TOOL_LIST,
        ToolPresentationKind::Fetch => icons::TOOL_FETCH,
        ToolPresentationKind::Memory => icons::TOOL_MEMORY,
        ToolPresentationKind::Todo => icons::TOOL_TODO,
        ToolPresentationKind::Other => icons::TOOL_OTHER,
    }
}

/// The verb and the target of a summary, split so a long target can wrap on its own.
fn split_target(
    summary: &str,
    target: Option<&str>,
    kind: ToolPresentationKind,
) -> (String, Option<String>) {
    if let Some(verb) = target
        .and_then(|t| summary.strip_suffix(t))
        .and_then(|v| v.strip_suffix(' '))
    {
        return (verb.to_owned(), target.map(str::to_owned));
    }
    if kind == ToolPresentationKind::Search {
        // The mock shows the query bare, without the summary's quotes.
        if let Some((verb, query)) = summary.split_once(' ') {
            let query = query.trim_matches(['“', '”', '"']);
            return (verb.to_owned(), Some(query.to_owned()));
        }
    }
    (summary.to_owned(), None)
}

/// A compressed stretch: its summary, failures and a chevron.
fn run_head(
    look: &Look<'_>,
    index: usize,
    summary: &str,
    failed: usize,
    open: bool,
    running: bool,
) -> AnyElement {
    let theme = look.theme;
    let icon = if running {
        icons::LU_LOADER
    } else {
        icons::LU_CHECKS
    };
    let mut line = head(look, ("run", index), false, Some(Action::Run(index)))
        .child(glyph(
            look,
            ("run-icon", index),
            icon,
            15.,
            theme.muted,
            running,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme.secondary)
                .child(summary.to_owned()),
        );
    if failed > 0 {
        line = line.child(meta(format!("{failed} failed"), theme));
    }
    line.child(icons::icon(
        if open {
            icons::LU_CHEVRON_DOWN
        } else {
            icons::LU_CHEVRON_RIGHT
        },
        px(12.),
        theme.secondary,
    ))
    .into_any_element()
}

/// One call. Minimal is its line: icon, verb and target, and the status only when it
/// failed. Full adds the status, the time and what the call returned.
fn tool_message(
    look: &Look<'_>,
    index: usize,
    tool: &ToolCall,
    presentation: Option<&ToolPresentation>,
) -> AnyElement {
    let theme = look.theme;
    if let Some((command, reason)) = presentation.and_then(|p| {
        Some((
            p.target.as_deref().unwrap_or_default(),
            p.project_details.as_ref()?.reviewer_block()?,
        ))
    }) {
        return div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(28.))
            .text_size(px(13.))
            .text_color(theme.muted)
            .child(icons::icon(icons::SHIELD, px(13.), theme.muted))
            .child("Reviewer blocked")
            .child(
                div()
                    .font_family(theme.mono.clone())
                    .child(command.to_owned()),
            )
            .child(format!("— {reason}"))
            .into_any_element();
    }
    let expanded = look.expanded(index);
    let kind = presentation.map_or(ToolPresentationKind::Other, |p| p.kind);
    let summary = tool_summary(tool, presentation, kind);
    let target = presentation
        .and_then(|p| p.target.clone())
        .or_else(|| tool.target.clone())
        .filter(|target| !target.trim().is_empty());
    let (verb, target) = split_target(&summary, target.as_deref(), kind);
    let pending = look.active && tool.status.is_running();
    let failed = tool_views::failed(tool.status);
    let (icon, color) = if pending {
        (icons::LU_LOADER, theme.muted)
    } else if failed {
        (icons::LU_ALERT, theme.danger)
    } else {
        (kind_icon(tool, kind), theme.muted)
    };
    let mut parts = vec![(verb.as_str(), None)];
    if let Some(target) = &target {
        parts.push((" ", None));
        parts.push((target.as_str(), None));
    }
    let mut line = head(look, ("call", index), !expanded, Some(Action::Call(index)))
        .child(glyph(look, ("call-icon", index), icon, 15., color, pending))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(spans(&parts, theme.sans, theme.secondary)),
        );
    if expanded || failed {
        line = line.child(meta(tool_views::status_label(tool.status), theme));
    }
    if expanded {
        if let Some(ms) = tool_views::duration_ms(tool, presentation) {
            line = line.child(meta(tool_views::format_duration(ms), theme));
        }
        line = line.child(icons::icon(
            icons::LU_CHEVRON_DOWN,
            px(12.),
            theme.secondary,
        ));
    }
    let mut column = div().flex().flex_col().min_w_0().child(line);
    if tool.status == ToolStatus::Succeeded {
        if let Some(piece) = presentation
            .and_then(|p| p.piece.as_ref())
            .filter(|piece| !piece.is_interactive())
        {
            return column
                .child(body(shown_piece(index, piece, look)))
                .into_any_element();
        }
    }
    if !expanded {
        return column.into_any_element();
    }
    if let Some(sources) = presentation
        .and_then(|p| p.sources.clone())
        .filter(|sources| !sources.links.is_empty() || sources.more)
    {
        // A search shows the links it returned; its raw output folds behind one line.
        column = column.child(SourceLinks {
            index,
            sources,
            theme,
            interactive: look.act.is_some(),
        });
        let open = look.unfolded.contains(&index);
        let mut toggle = div()
            .id(("raw-output", index))
            .ml(px(22.))
            .py(px(8.))
            .text_size(px(12.))
            .text_color(theme.muted)
            .child(if open {
                "▾ Raw output"
            } else {
                "▸ Raw output"
            });
        if let Some(handler) = look.handler(Action::Output(index)) {
            toggle = toggle
                .cursor_pointer()
                .hover(move |style| style.text_color(theme.text))
                .on_click(move |_: &ClickEvent, window, cx| handler(window, cx));
        }
        column = column.child(toggle);
        if open {
            column = column.child(body(raw_output(look, index, tool)));
        }
        return column.into_any_element();
    }
    let readable = presentation.and_then(|presentation| match &presentation.project_details {
        Some(ProjectToolDetails::Command(outcome))
            if presentation.kind == ToolPresentationKind::Command =>
        {
            tool_output::command_text(&tool.details, outcome)
                .map(|text| command_output(look, index, &text, outcome.output_truncated))
        }
        _ if tool.name == "file_read"
            && presentation.kind == ToolPresentationKind::Read
            && tool.status == ToolStatus::Succeeded =>
        {
            let path = presentation.target.as_deref().or(tool.target.as_deref())?;
            let page = tool_output::read_page(&tool.details)?;
            Some(read_card(look, index, path, &page))
        }
        _ => None,
    });
    let content = readable.unwrap_or_else(|| tool_details(look, index, tool, presentation));
    column.child(body(content)).into_any_element()
}

fn shown_piece(index: usize, piece: &Piece, look: &Look<'_>) -> AnyElement {
    let theme = look.theme;
    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.panel)
        .text_size(px(13.))
        .text_color(theme.secondary)
        .children(piece.heading().map(|title| {
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title.to_owned())
        }));
    match piece {
        Piece::Table { columns, rows, .. } => {
            let row = |cells: &[String], header| {
                div()
                    .flex()
                    .border_b_1()
                    .border_color(theme.line)
                    .children(cells.iter().map(|cell| {
                        div()
                            .flex_none()
                            .w(px(140.))
                            .p(px(5.))
                            .when(header, |cell| cell.font_weight(FontWeight::MEDIUM))
                            .child(cell.clone())
                    }))
            };
            card = card.child(
                div()
                    .id(("piece-table", index))
                    .max_h(px(360.))
                    .overflow_scroll()
                    .child(row(columns, true))
                    .children(rows.iter().map(|cells| row(cells, false))),
            );
        }
        Piece::Card { body, link, .. } => {
            card = card.child(body.clone());
            if let Some(link) = link.as_ref().filter(|link| link.is_web()) {
                let url = link.url.clone();
                let label = link.label.clone().unwrap_or_else(|| url.clone());
                card = card.child(
                    div()
                        .id(("piece-link", index))
                        .text_color(theme.primary)
                        .child(label)
                        .when(look.act.is_some(), |link| {
                            link.cursor_pointer()
                                .on_click(move |_, _, cx| cx.open_url(&url))
                        }),
                );
            }
        }
        Piece::Progress { label, value, max } => {
            let fraction = progress_fraction(*value, *max);
            card = card
                .child(format!(
                    "{label} — {} / {}",
                    number_text(*value),
                    number_text(*max)
                ))
                .child(
                    div().h(px(5.)).rounded_full().bg(theme.line).child(
                        div()
                            .w(relative(fraction as f32))
                            .h_full()
                            .rounded_full()
                            .bg(theme.accent),
                    ),
                );
        }
        Piece::Chart {
            chart,
            labels,
            series,
            ..
        } => {
            card = card.child(piece_chart(index, *chart, labels, series, theme));
        }
        Piece::Choices { .. } | Piece::Form { .. } => {}
    }
    card.into_any_element()
}

fn piece_chart(
    index: usize,
    chart: ChartKind,
    labels: &[String],
    series: &[Series],
    theme: Theme,
) -> impl IntoElement {
    let scale = ChartScale::new(series);
    let colors = [theme.accent, theme.secondary];
    let plotted = series.to_vec();
    div()
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let count = plotted.first().map_or(0, |item| item.values.len());
                    if count == 0 {
                        return;
                    }
                    let step = bounds.size.width * (1.0 / count as f32);
                    let y =
                        |value| bounds.bottom() - bounds.size.height * scale.fraction(value) as f32;
                    for (group, item) in plotted.iter().enumerate() {
                        let color = colors[group];
                        let mut line = gpui::PathBuilder::stroke(px(1.5));
                        for (x, &value) in item.values.iter().enumerate() {
                            let center = bounds.left() + step * (x as f32 + 0.5);
                            let point = gpui::point(center, y(value));
                            if chart == ChartKind::Bar {
                                let bar = step * (0.7 / plotted.len() as f32);
                                let left = center - step * 0.35 + bar * group as f32;
                                let baseline = y(0.);
                                let area = gpui::Bounds::new(
                                    gpui::point(left, point.y.min(baseline)),
                                    gpui::size(
                                        bar,
                                        (point.y.max(baseline) - point.y.min(baseline)).max(px(1.)),
                                    ),
                                );
                                window.paint_quad(gpui::fill(area, color));
                            } else if x == 0 {
                                line.move_to(point);
                                let dot = gpui::Bounds::new(
                                    gpui::point(point.x - px(2.), point.y - px(2.)),
                                    gpui::size(px(4.), px(4.)),
                                );
                                window.paint_quad(gpui::fill(dot, color));
                            } else {
                                line.line_to(point);
                            }
                        }
                        if chart == ChartKind::Line {
                            if let Ok(path) = line.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }
                },
            )
            .w_full()
            .h(px(96.)),
        )
        .child(
            div()
                .id(("piece-chart-values", index))
                .max_h(px(128.))
                .overflow_y_scroll()
                .children(labels.iter().enumerate().map(|(point, label)| {
                    let values = series
                        .iter()
                        .map(|item| format!("{}: {}", item.name, number_text(item.values[point])))
                        .collect::<Vec<_>>()
                        .join(", ");
                    note(format!("{label} — {values}"), theme)
                })),
        )
}

/// The mock's `.tool-body`: under the row's text, 2px above and 10px below.
fn body(content: AnyElement) -> Div {
    div()
        .ml(px(22.))
        .mt(px(2.))
        .mb(px(10.))
        .min_w_0()
        .child(content)
}

/// "OUTPUT" in 10px mono capitals, with a copy button at the right.
fn output_head(
    look: &Look<'_>,
    id: (&'static str, usize),
    label: &'static str,
    text: String,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .min_h(px(24.))
        .font_family(look.theme.mono)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(10.))
        .text_color(look.theme.muted)
        .child(label.to_uppercase())
        .child(copy_button(look, id, text, None))
}

/// Recorded text in 12px mono at 1.6, cut to [`BODY_LINES`] lines.
fn pre(text: &str, theme: Theme) -> Div {
    let mut lines = text.lines();
    let mut shown: String = lines
        .by_ref()
        .take(BODY_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let rest = lines.count();
    if rest > 0 {
        shown.push_str(&format!("\n… {rest} more lines"));
    }
    preformatted(shown, theme)
}

fn preformatted(text: String, theme: Theme) -> Div {
    div()
        .min_w_0()
        .font_family(theme.mono)
        .text_size(px(12.))
        .line_height(px(19.2))
        .text_color(theme.secondary)
        .child(text)
}

fn note(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(theme.muted)
        .child(text.into())
}

/// What a command printed: stdout, then stderr, never the recorded outcome record.
fn command_output(look: &Look<'_>, index: usize, text: &CommandText, cut_off: bool) -> AnyElement {
    let shown = text.shown();
    let theme = look.theme;
    div()
        .flex()
        .flex_col()
        .child(output_head(
            look,
            ("copy-output", index),
            "Output",
            shown.clone(),
        ))
        .child(div().py(px(8.)).child(pre(
            if shown.is_empty() {
                "No output recorded."
            } else {
                &shown
            },
            theme,
        )))
        .children(text.note.clone().map(|text| note(text, theme)))
        .when(cut_off, |column| {
            column.child(note("Output was cut off.", theme))
        })
        .into_any_element()
}

/// The raw text a call returned, under an "Output" head ("Arguments" when it returned none).
fn raw_output(look: &Look<'_>, index: usize, tool: &ToolCall) -> AnyElement {
    let (label, text) = if tool.details.is_empty() {
        ("Arguments", tool.arguments_json.clone())
    } else {
        ("Output", tool.details.clone())
    };
    let pending = look.active && tool.status.is_running();
    let empty = if pending {
        "Waiting for result…"
    } else {
        "No output recorded."
    };
    div()
        .flex()
        .flex_col()
        .child(output_head(look, ("copy-raw", index), label, text.clone()))
        .child(div().py(px(8.)).child(pre(
            if text.trim().is_empty() { empty } else { &text },
            look.theme,
        )))
        .into_any_element()
}

/// A file read: the mock's code panel with the file name, line numbers and an exact copy.
fn read_card(look: &Look<'_>, index: usize, path: &str, page: &ReadPage) -> AnyElement {
    let theme = look.theme;
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_owned();
    let head = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .min_h(px(36.))
        .pl(px(10.))
        .pr(px(6.))
        .border_b_1()
        .border_color(theme.line)
        .text_size(px(12.))
        .text_color(theme.text)
        .child(icons::icon(icons::LU_FILE_CODE, px(16.), theme.text))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(theme.mono)
                .child(name),
        )
        .child(copy_button(
            look,
            ("copy-source", index),
            page.source.clone(),
            Some(if page.more {
                "Copy page"
            } else {
                "Copy exact source"
            }),
        ));
    let content = if page.source.is_empty() {
        div()
            .px(px(12.))
            .py(px(8.))
            .text_size(px(12.))
            .text_color(theme.muted)
            .child("Empty file")
            .into_any_element()
    } else {
        let mut lines = div()
            .id(("read-body", index))
            .max_h(px(512.))
            .overflow_scroll()
            .py(px(8.))
            .font_family(theme.mono)
            .text_size(px(12.))
            .line_height(px(19.8))
            .text_color(theme.secondary);
        for (offset, tokens) in tool_views::highlight(&page.source, path)
            .iter()
            .take(BODY_LINES)
            .enumerate()
        {
            lines = lines.child(
                div()
                    .flex()
                    .flex_row()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(42.))
                            .pr(px(12.))
                            .flex()
                            .justify_end()
                            .text_color(theme.muted)
                            .child((page.first_line + offset as u64).to_string()),
                    )
                    .child(div().flex_none().child(script_line(tokens, theme))),
            );
        }
        lines.into_any_element()
    };
    div()
        .mt(px(6.))
        .mb(px(10.))
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.panel)
        .overflow_hidden()
        .child(head)
        .child(content)
        .when(page.more, |card| {
            card.child(note("More lines follow this page.", theme).px(px(10.)))
        })
        .into_any_element()
}

/// The changes a call recorded: each file's line diff, and how many files were left out.
fn changes(presentation: &ToolPresentation) -> (Vec<(String, LineDiff)>, usize) {
    let lines = |value: &str| value.lines().map(str::to_owned).collect::<Vec<_>>();
    let diff = |before: &str, after: &str| line_diff_preview(&lines(before), &lines(after));
    if let Some(ProjectToolDetails::FileEdits {
        files,
        omitted_files,
    }) = &presentation.project_details
    {
        let files = files
            .iter()
            .map(|file| (file.path.clone(), diff(&file.before, &file.after)))
            .collect();
        return (files, *omitted_files);
    }
    if presentation.before.is_some() || presentation.after.is_some() {
        let path = presentation
            .target
            .clone()
            .unwrap_or_else(|| "File".to_owned());
        let ops = diff(
            presentation.before.as_deref().unwrap_or_default(),
            presentation.after.as_deref().unwrap_or_default(),
        );
        return (vec![(path, ops)], 0);
    }
    (Vec::new(), 0)
}

/// Any other call: the changes it recorded as diffs, then what it returned.
fn tool_details(
    look: &Look<'_>,
    index: usize,
    tool: &ToolCall,
    presentation: Option<&ToolPresentation>,
) -> AnyElement {
    let theme = look.theme;
    let (files, omitted) = presentation.map(changes).unwrap_or_default();
    let mut column = div().flex().flex_col().gap(px(6.));
    let has_files = !files.is_empty();
    for (file_index, (path, diff)) in files.into_iter().enumerate() {
        let (kind, source) = presentation
            .map(|p| match &p.project_details {
                Some(ProjectToolDetails::FileEdits { files, .. }) => {
                    let file = &files[file_index];
                    (
                        file.kind,
                        (file.kind != FileChangeKind::Deleted).then(|| file.after.clone()),
                    )
                }
                _ => (FileChangeKind::Modified, p.after.clone()),
            })
            .unwrap_or_default();
        let editor = presentation
            .filter(|p| {
                kind != FileChangeKind::Deleted
                    && (tool.status == ToolStatus::Succeeded
                        || matches!(
                            &p.project_details,
                            Some(ProjectToolDetails::FileEdits { .. })
                        ))
            })
            .and_then(|p| p.edit_checkout.as_ref())
            .and_then(|checkout| {
                let target = kanto_contracts::projects::editor::FileTarget {
                    project_directory_id: checkout.project_directory_id.clone(),
                    path: match &checkout.worktree {
                        Some(worktree) => format!("{worktree}/{path}"),
                        None => path.clone(),
                    },
                };
                target
                    .valid()
                    .then(|| kanto_frontend_shared::editor::link::EditorLink {
                        project: target.project_directory_id,
                        path: Some(target.path),
                    })
            })
            .and_then(|link| look.handler(Action::Editor(link)));
        column = column.child(EditCard {
            id: SharedString::from(format!("edit-card-{index}-{file_index}")),
            path,
            kind,
            ops: diff.ops,
            approximate: diff.approximate,
            source,
            theme,
            interactive: look.act.is_some(),
            editor,
        });
    }
    if omitted > 0 {
        column = column.child(note(
            format!("{omitted} more files changed, too large to preview."),
            theme,
        ));
    }
    // The diffs already show what a successful edit wrote; its text output repeats them.
    let repeats = tool.status == ToolStatus::Succeeded
        && has_files
        && omitted == 0
        && tool.details.trim().is_empty();
    if !repeats {
        column = column.child(raw_output(look, index, tool));
    }
    column.into_any_element()
}

/// Count the additions and removals in an exact diff.
fn diff_counts(ops: &[LineOp]) -> (usize, usize) {
    (
        ops.iter().filter(|op| matches!(op, LineOp::Add(_))).count(),
        ops.iter()
            .filter(|op| matches!(op, LineOp::Remove(_)))
            .count(),
    )
}

fn diff_context(ops: &[LineOp]) -> Vec<bool> {
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| (!matches!(op, LineOp::Context(_))).then_some(i))
        .collect();
    let mut keep = vec![changed.is_empty(); ops.len()];
    for i in changed {
        let end = (i + 4).min(keep.len());
        keep[i.saturating_sub(3)..end].fill(true);
    }
    keep
}

#[derive(Default)]
struct DiffState {
    source: Option<String>,
    full: bool,
}

#[derive(IntoElement)]
struct EditCard {
    id: SharedString,
    path: String,
    kind: FileChangeKind,
    ops: Vec<LineOp>,
    approximate: bool,
    source: Option<String>,
    theme: Theme,
    interactive: bool,
    editor: Option<Handler>,
}

impl RenderOnce for EditCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| DiffState::default());
        let full = state.update(cx, |state, _| {
            if state.source != self.source {
                state.source = self.source.clone();
                state.full = false;
            }
            state.full
        });
        let theme = self.theme;
        let large = self.ops.len()
            + self
                .ops
                .iter()
                .filter(|op| matches!(op, LineOp::Context(_)))
                .count()
            > 4000;
        let keep = diff_context(&self.ops);
        let can_elide = keep.contains(&false);
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(36.))
            .pl(px(10.))
            .pr(px(6.))
            .border_b_1()
            .border_color(theme.line)
            .text_size(px(12.))
            .text_color(theme.text)
            .child(icons::icon(icons::LU_FILE_CODE, px(16.), theme.text))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono)
                    .child(
                        self.path
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(&self.path)
                            .to_owned(),
                    ),
            );
        header = header.children(match self.kind {
            FileChangeKind::Created => Some(meta("Created", theme)),
            FileChangeKind::Deleted => Some(meta("Deleted", theme)),
            FileChangeKind::Modified => None,
        });
        if self.approximate {
            header = header.child(meta("Approximate diff", theme));
        } else {
            let (added, removed) = diff_counts(&self.ops);
            header = header
                .child(div().text_color(theme.success).child(format!("+{added}")))
                .child(div().text_color(theme.danger).child(format!("−{removed}")));
        }
        if !large && can_elide {
            let state = state.clone();
            let mut button = card_action((ElementId::from(self.id.clone()), "full").into(), theme)
                .child(if full { "Changes only" } else { "Full file" });
            if self.interactive {
                button = button.on_click(move |_: &ClickEvent, _, cx| {
                    state.update(cx, |state, cx| {
                        state.full = !state.full;
                        cx.notify();
                    });
                });
            }
            header = header.child(button);
        }
        if let Some(editor) = self.editor {
            header = header.child(
                card_action((ElementId::from(self.id.clone()), "editor").into(), theme)
                    .colored_child(theme.muted, theme.text, theme.text, move |color| {
                        icons::icon(icons::LU_FILE_CODE, px(14.), color).into_any_element()
                    })
                    .child("Open in Editor")
                    .on_click(move |_: &ClickEvent, window, cx| editor(window, cx)),
            );
        }
        if let Some(source) = &self.source {
            header = header.child(TranscriptCopy {
                id: (ElementId::from(self.id.clone()), "copy").into(),
                text: source.clone(),
                label: Some("Copy exact source"),
                copied: "Copied",
                theme,
                interactive: self.interactive,
                message: false,
            });
        }
        let mut lines = div()
            .py(px(8.))
            .font_family(theme.mono)
            .text_size(px(12.))
            .line_height(px(19.8));
        let mut offset = 0;
        let mut shown = 0;
        while offset < self.ops.len() && shown < BODY_LINES {
            shown += 1;
            if (large || (!full && can_elide)) && !keep[offset] {
                let start = offset;
                while offset < self.ops.len() && !keep[offset] {
                    offset += 1;
                }
                if large {
                    lines =
                        lines.child(note(format!("⋯ {} unchanged lines", offset - start), theme));
                    continue;
                }
                let state = state.clone();
                lines = lines.child(
                    crate::motion::feedback(
                        div()
                            .id((self.id.clone(), start))
                            .w_full()
                            .min_h(px(26.))
                            .py(px(4.))
                            .px(px(12.))
                            .border_y_1()
                            .border_color(theme.line)
                            .text_size(px(11.))
                            .text_center()
                            .cursor_pointer()
                            .on_click(move |_: &ClickEvent, _, cx| {
                                state.update(cx, |state, cx| {
                                    state.full = true;
                                    cx.notify();
                                });
                            }),
                        theme.panel,
                        theme.hover,
                        theme.hover,
                        theme.motion,
                    )
                    .foreground(theme.muted, theme.text, theme.text)
                    .child(format!("⋯ {} unchanged lines", offset - start)),
                );
                continue;
            }
            let (sign, line, color, fill) = match &self.ops[offset] {
                LineOp::Context(line) => (" ", line, theme.secondary, None),
                LineOp::Remove(line) => ("-", line, theme.danger, Some(theme.danger.alpha(0.1))),
                LineOp::Add(line) => ("+", line, theme.success, Some(theme.success.alpha(0.1))),
            };
            lines = lines.child(
                div()
                    .flex()
                    .px(px(10.))
                    .text_color(color)
                    .when_some(fill, |row, fill| row.bg(fill))
                    .child(div().flex_none().w(px(16.)).child(sign))
                    .child(div().flex_1().min_w_0().child(line.clone())),
            );
            offset += 1;
        }
        if offset < self.ops.len() {
            lines = lines.child(note(
                format!("{} diff lines not shown.", self.ops.len() - offset),
                theme,
            ));
        }
        div()
            .min_w_0()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .overflow_hidden()
            .child(header)
            .child(lines)
    }
}

fn card_action(id: ElementId, theme: Theme) -> crate::motion::Feedback {
    crate::motion::feedback(
        div()
            .id(id)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(24.))
            .px(px(6.))
            .rounded(px(4.))
            .text_size(px(11.))
            .cursor_pointer(),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .foreground(theme.muted, theme.text, theme.text)
}

/// The links a search returned: title, address and excerpt.
#[derive(IntoElement)]
struct SourceLinks {
    index: usize,
    sources: ToolSources,
    theme: Theme,
    interactive: bool,
}

impl RenderOnce for SourceLinks {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let sources = self.sources;
        let state = window.use_keyed_state(("source-links-open", self.index), cx, |_, _| false);
        let open = *state.read(cx);
        let mut list = div()
            .id(("source-links", self.index))
            .flex()
            .flex_col()
            .min_w_0()
            .when(open, |list| list.max_h(px(360.)).overflow_y_scroll());
        for (index, source) in sources
            .links
            .iter()
            .take(if open { usize::MAX } else { 4 })
            .enumerate()
        {
            let mut link = div()
                .id(("returned-source", index))
                .text_color(theme.secondary)
                .child(source_link_text(&source.title, theme))
                .child(
                    div()
                        .text_size(px(12.))
                        .child(source_link_text(&source.url, theme)),
                );
            if source.url.starts_with("https://") || source.url.starts_with("http://") {
                let url = source.url.clone();
                // The mock's anchors keep their colours on hover/press and have no transition.
                link = link
                    .cursor_pointer()
                    .hover(move |style| style.text_color(theme.secondary))
                    .active(move |style| style.text_color(theme.secondary))
                    .on_click(move |_, _, cx| cx.open_url(&url));
            }
            let mut item = div()
                .py(px(4.))
                .text_size(px(13.))
                .text_color(theme.secondary)
                .child(link);
            if let Some(excerpt) = &source.excerpt {
                item = item.child(
                    div()
                        .mt(px(3.))
                        .mb(px(12.))
                        .text_size(px(12.))
                        .line_height(px(18.6))
                        .child(source_excerpt(excerpt)),
                );
            }
            list = list.child(item);
        }
        let mut column = div().ml(px(22.)).min_w_0().child(list);
        if sources.more {
            column = column.child(note("Not all sources were recorded.", theme));
        }
        if sources.links.len() > 4 && self.interactive {
            column = column.child(
                card_action(("more-sources", self.index).into(), theme)
                    .child(if open {
                        "Show fewer sources".to_owned()
                    } else {
                        format!("Show {} more sources", sources.links.len() - 4)
                    })
                    .on_click(move |_: &ClickEvent, _, cx| {
                        state.update(cx, |open, cx| {
                            *open = !*open;
                            cx.notify();
                        });
                    }),
            );
        }
        column
    }
}

/// CSS underlines sit 4px below the baseline, rather than at GPUI's font-defined position.
fn source_link_text(value: &str, theme: Theme) -> Div {
    let text = StyledText::new(SharedString::from(value.to_owned()));
    let layout = text.layout().clone();
    div().relative().child(text).child(
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let line_height = layout.line_height();
                let mut origin = layout.bounds().origin;
                let mut index = 0;
                for line in layout.text().split('\n') {
                    if let Some(shaped) = layout.line_layout_for_index(index) {
                        let metrics = &shaped.unwrapped_layout;
                        let ends = shaped
                            .wrap_boundaries
                            .iter()
                            .map(|boundary| {
                                metrics.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
                                    .position
                                    .x
                            })
                            .chain(std::iter::once(metrics.width));
                        let mut start = px(0.);
                        for end in ends {
                            let rule = source_underline_bounds(
                                origin,
                                end - start,
                                line_height,
                                metrics.ascent,
                                metrics.descent,
                            );
                            window.paint_quad(gpui::fill(rule, theme.line));
                            start = end;
                            origin.y += line_height;
                        }
                    }
                    index += line.len() + 1;
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

fn source_underline_bounds(
    origin: gpui::Point<gpui::Pixels>,
    width: gpui::Pixels,
    line_height: gpui::Pixels,
    ascent: gpui::Pixels,
    descent: gpui::Pixels,
) -> gpui::Bounds<gpui::Pixels> {
    let baseline = origin.y + (line_height - ascent - descent) / 2. + ascent;
    gpui::Bounds::new(
        gpui::point(origin.x, (baseline + px(4.)).floor()),
        gpui::size(width, px(1.)),
    )
}

#[test]
fn search_underlines_are_one_pixel_four_pixels_below_the_baseline() {
    let rule = source_underline_bounds(
        gpui::point(px(5.), px(7.)),
        px(80.),
        px(20.),
        px(12.),
        px(4.),
    );
    assert_eq!(rule.origin, gpui::point(px(5.), px(25.)));
    assert_eq!(rule.size, gpui::size(px(80.), px(1.)));
}

fn source_excerpt(excerpt: &str) -> String {
    let mut chars = excerpt.chars();
    let mut shown: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        shown.push('…');
    }
    shown
}

#[test]
fn search_excerpt_caps_characters_not_bytes() {
    assert_eq!(
        source_excerpt(&"é".repeat(121)),
        format!("{}…", "é".repeat(120))
    );
    assert_eq!(source_excerpt(&"é".repeat(120)), "é".repeat(120));
}

/// A spawned worker's role and task; the row opens it in the Subagents panel.
fn agent_row(look: &Look<'_>, index: usize, tool: &ToolCall) -> AnyElement {
    let theme = look.theme;
    let agent = tool_views::spawned_agent(tool);
    let worker = agent.run_id.as_deref().and_then(|id| {
        look.workers
            .iter()
            .find(|worker| worker.parent_run_id.is_some() && worker.run_id == id)
    });
    let profile = crate::avatar::agent::profile(look.agents, Some(&agent.agent), &agent.agent);
    let name = worker
        .map(|worker| worker.name.as_str())
        .or_else(|| profile.map(|profile| profile.name.as_str()))
        .unwrap_or(&agent.agent);
    let task = worker
        .map(|worker| worker.assignment.as_str())
        .unwrap_or(&agent.task);
    let live = worker.is_some_and(|worker| worker.status.is_active());
    let failed = tool_views::failed(tool.status);
    let action = agent.run_id.filter(|_| !failed).map(Action::Agent);
    // The mock's WorkMark leads: the spinner while it works, then the ring around how it ended.
    let lead = if live {
        agent_slot(true, ("spawned-agent-spinner", index), theme)
    } else {
        let end = if failed {
            crate::workspace::WorkEnd::Failed
        } else {
            crate::workspace::WorkEnd::Done
        };
        agent_slot(false, ("spawned-agent-spinner", index), theme).child(
            crate::workspace::work_mark(theme, format!("spawned-agent-{index}"), Some(end)),
        )
    };
    // "Sol · Verify the tests": the role, then the task dimmed after one space, as one line.
    head(look, ("agent", index), true, action)
        .child(lead)
        .child(
            div()
                .flex()
                .min_w_0()
                .child(
                    div()
                        .flex_none()
                        .text_color(if live { theme.text } else { theme.muted })
                        .child(name.to_owned()),
                )
                .children((!task.is_empty()).then(|| {
                    div()
                        .min_w_0()
                        .single_line()
                        .text_color(theme.muted)
                        .child(format!(" · {}", task.replace(['\n', '\r'], " ")))
                })),
        )
        .children(failed.then(|| meta(tool_views::status_label(tool.status), theme)))
        .into_any_element()
}

pub(super) fn agent_slot(live: bool, id: impl Into<gpui::ElementId>, theme: Theme) -> Div {
    div()
        .w(px(16.))
        .flex_none()
        .flex()
        .justify_center()
        .children(live.then(|| crate::motion::spinner(id, theme.secondary, theme.motion)))
}

/// Show one page of recorded output at a time, without shaping off-page lines.
#[derive(IntoElement)]
struct ScriptOutput {
    index: usize,
    text: String,
    line_count: usize,
    theme: Theme,
    interactive: bool,
}

impl RenderOnce for ScriptOutput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let pages = self.line_count.div_ceil(SCRIPT_PAGE_LINES);
        let state = window.use_keyed_state(("script-output-page", self.index), cx, |_, _| 0usize);
        let page = (*state.read(cx)).min(pages - 1);
        let first = page * SCRIPT_PAGE_LINES;
        let text = self
            .text
            .split('\n')
            .skip(first)
            .take(SCRIPT_PAGE_LINES)
            .collect::<Vec<_>>()
            .join("\n");
        let mut column = div().child(
            div()
                .id(SharedString::from(format!(
                    "script-output-{}-{page}",
                    self.index
                )))
                .max_h(px(512.))
                .overflow_y_scroll()
                .child(preformatted(text, theme)),
        );
        if pages > 1 {
            let mut controls = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(note(format!("Page {} of {pages}", page + 1), theme));
            if self.interactive {
                for (label, target) in [
                    ("Previous", page.checked_sub(1)),
                    ("Next", (page + 1 < pages).then_some(page + 1)),
                ] {
                    if let Some(target) = target {
                        let state = state.clone();
                        controls = controls.child(
                            card_action((label, self.index).into(), theme)
                                .child(label)
                                .on_click(move |_: &ClickEvent, _, cx| {
                                    state.update(cx, |page, cx| {
                                        *page = target;
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                }
            }
            column = column.child(controls);
        }
        column
    }
}

/// An exec call drawn as the mock's script card: a "Script" head with what the calls changed and
/// how many there were, the code on demand (always while it runs), one row per call with how it
/// ended, then what the script returned.
fn script_card(look: &Look<'_>, index: usize, tool: &ToolCall, calls: &[ToolCall]) -> AnyElement {
    let theme = look.theme;
    let Script {
        code,
        output,
        calls,
    } = tool_views::script(tool, calls);
    let pending = look.active && tool.status.is_running();
    let exec_failed = tool_views::failed(tool.status);
    let failed_calls = calls.iter().filter(|call| call.failed).count();
    // The code folds away once the script ends; the head opens it again.
    let code_open = pending || look.flipped.contains(&index);
    let lead = if pending {
        crate::workspace::status_running(theme, format!("script-{index}"))
    } else if exec_failed {
        crate::workspace::work_mark(
            theme,
            format!("script-{index}"),
            Some(crate::workspace::WorkEnd::Failed),
        )
    } else {
        icons::icon(icons::LU_CODE, px(14.), theme.muted).into_any_element()
    };
    let mut end = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .font_family(theme.mono)
        .text_size(px(12.));
    if failed_calls > 0 {
        end = end.child(
            div()
                .text_color(theme.danger)
                .child(format!("{failed_calls} failed")),
        );
    } else if exec_failed {
        end = end.child(div().text_color(theme.danger).child("Failed"));
    } else {
        let added: usize = calls.iter().map(|call| call.added).sum();
        let removed: usize = calls.iter().map(|call| call.removed).sum();
        end = end.children(line_changes(added, removed, theme));
        if !pending {
            end = end.child(div().text_color(theme.muted).child(format!(
                "{} {}",
                calls.len(),
                if calls.len() == 1 { "call" } else { "calls" }
            )));
        }
    }
    let handler = (!pending)
        .then(|| look.handler(Action::Call(index)))
        .flatten();
    let head = div()
        .id(("script", index))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(9.))
        .h(px(36.))
        .px(px(12.))
        .text_color(theme.secondary)
        .child(
            div()
                .flex_none()
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(lead),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .text_color(theme.text)
                .child("Script"),
        )
        .child(end)
        .when_some(handler, |head, handler| {
            let keyboard = handler.clone();
            head.cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .on_click(move |_: &ClickEvent, window, cx| handler(window, cx))
                .on_key_down(move |event, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        keyboard(window, cx);
                    }
                })
        });
    // Settings' preview (it has no actions) draws the card flat in its band, as the mock does.
    let flat = look.act.is_none();
    let mut card = div()
        .min_w_0()
        .flex()
        .flex_col()
        .rounded(px(11.))
        .border_1()
        .overflow_hidden()
        .map(|card| {
            if flat {
                card.mt(px(4.)).border_color(gpui::transparent_black())
            } else {
                card.my(px(10.)).border_color(theme.line).bg(theme.panel)
            }
        })
        .child(head);
    if let Some(code) = code.filter(|code| code_open && !code.is_empty()) {
        let mut text = div()
            .id(("script-code", index))
            .overflow_x_scroll()
            .px(px(12.))
            .py(px(10.))
            .font_family(theme.mono)
            .text_size(px(12.))
            .line_height(px(20.))
            .text_color(theme.secondary);
        for tokens in tool_views::highlight(&code, "script.ts") {
            text = text.child(script_line(&tokens, theme));
        }
        card = card.child(
            div()
                .relative()
                .border_t_1()
                .border_color(theme.line)
                .child(text)
                .child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(6.))
                        .child(copy_button(
                            look,
                            ("copy-script", index),
                            code.clone(),
                            None,
                        )),
                ),
        );
    }
    if !calls.is_empty() {
        let mut list = div().p(px(4.)).border_t_1().border_color(theme.line);
        for (position, call) in calls.iter().enumerate() {
            let mark = if call.pending && look.active {
                crate::workspace::status_running(theme, format!("script-{index}-{position}"))
            } else {
                crate::workspace::work_mark(
                    theme,
                    format!("script-{index}-{position}"),
                    Some(if call.failed {
                        crate::workspace::WorkEnd::Failed
                    } else {
                        crate::workspace::WorkEnd::Done
                    }),
                )
            };
            // A failed call says why at its end, an edit what it changed, and the others their
            // short result ("2 lines", "4 passed"), or how long they took without one.
            let result = if call.failed {
                div()
                    .flex_none()
                    .max_w(px(240.))
                    .truncate()
                    .text_color(theme.danger)
                    .child(call.error.clone().unwrap_or_else(|| "Failed".to_owned()))
            } else if call.added > 0 || call.removed > 0 {
                div().flex_none().flex().gap(px(4.)).children(line_changes(
                    call.added,
                    call.removed,
                    theme,
                ))
            } else {
                div().flex_none().text_color(theme.muted).child(
                    call.result
                        .clone()
                        .or_else(|| call.duration_ms.map(tool_views::format_duration))
                        .unwrap_or_default(),
                )
            };
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.))
                    .min_h(px(28.))
                    .px(px(8.))
                    .font_family(theme.mono)
                    .text_size(px(12.))
                    .line_height(px(16.8))
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(mark),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text)
                            .child(call.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted)
                            .child(call.target.clone()),
                    )
                    .child(result),
            );
        }
        card = card.child(list);
    }
    if !output.is_empty() && !pending {
        let line_count = output.split('\n').count();
        let unfolded = look.unfolded.contains(&index);
        let shown = if unfolded {
            ScriptOutput {
                index,
                text: output.clone(),
                line_count,
                theme,
                interactive: look.act.is_some(),
            }
            .into_any_element()
        } else {
            let first = output
                .split('\n')
                .take(OUTPUT_FOLD)
                .collect::<Vec<_>>()
                .join("\n");
            preformatted(first, theme)
                .text_color(theme.muted)
                .into_any_element()
        };
        let mut section = div()
            .px(px(12.))
            .py(px(8.))
            .border_t_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.))
                    .font_family(theme.mono)
                    .text_size(px(12.))
                    .line_height(px(19.2))
                    .text_color(theme.muted)
                    .child(div().flex_none().child("\u{2192}"))
                    .child(div().flex_1().min_w_0().child(shown)),
            );
        if line_count > OUTPUT_FOLD {
            let mut more = div()
                .id(("script-more", index))
                .mt(px(6.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(if unfolded {
                    "Show less".to_owned()
                } else {
                    format!("Show all {line_count} lines")
                });
            if let Some(handler) = look.handler(Action::Output(index)) {
                more = more
                    .cursor_pointer()
                    .hover(move |style| style.text_color(theme.text))
                    .on_click(move |_: &ClickEvent, window, cx| handler(window, cx));
            }
            section = section.child(more);
        }
        card = card.child(section);
    }
    card.into_any_element()
}

/// "+added" in green and "−removed" in red, each only when there are any.
fn line_changes(added: usize, removed: usize, theme: Theme) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(
            div()
                .text_color(theme.success)
                .child(format!("+{added}"))
                .into_any_element(),
        );
    }
    if removed > 0 {
        parts.push(
            div()
                .text_color(theme.danger)
                .child(format!("\u{2212}{removed}"))
                .into_any_element(),
        );
    }
    parts
}

/// One line of a script, coloured as the mock colours scripts.
fn script_line(tokens: &[(Option<Syntax>, String)], theme: Theme) -> AnyElement {
    if tokens.is_empty() {
        // An empty line keeps its height.
        return div().h(px(20.)).into_any_element();
    }
    let text: String = tokens.iter().map(|(_, text)| text.as_str()).collect();
    let runs = tokens
        .iter()
        .map(|(kind, text)| {
            let mut face = font(theme.mono);
            let color = match kind {
                Some(Syntax::Keyword | Syntax::Type) => theme.purple,
                Some(Syntax::String | Syntax::Number) => theme.warning,
                Some(Syntax::Function) => {
                    face.weight = FontWeight::MEDIUM;
                    theme.text
                }
                Some(Syntax::Comment) => theme.muted,
                None => theme.secondary,
            };
            TextRun {
                len: text.len(),
                font: face,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }
        })
        .collect();
    div()
        .whitespace_nowrap()
        .child(StyledText::new(SharedString::from(text)).with_runs(runs))
        .into_any_element()
}

/// Settings › Chat's preview: sample calls laid out and drawn exactly as a chat would.
pub(crate) fn tool_preview(
    theme: Theme,
    tools: ToolCallView,
    codemode: CodemodeCallView,
    calls: Vec<ToolCall>,
) -> AnyElement {
    let rows: Vec<Row> = calls.into_iter().map(Row::Tool).collect();
    let (folds, scripts) = fold_rows(&rows, tools, codemode, &HashSet::new());
    // The script's code stays folded, as in a finished chat.
    let none = HashSet::new();
    let look = Look {
        theme,
        tools,
        active: false,
        agents: &[],
        workers: &[],
        act: None,
        flipped: &none,
        unfolded: &none,
    };
    // Calls keep the chat's 10px around them; the script card sets its own margin.
    let mut column = div().flex().flex_col().gap(px(10.));
    if codemode == CodemodeCallView::Tools {
        column = column.py(px(10.));
    }
    for (index, (row, fold)) in rows.iter().zip(&folds).enumerate() {
        if let (Row::Tool(tool), false) = (row, fold.is_gone()) {
            column = column.child(tool_row(&look, index, tool, fold, &rows, &scripts));
        }
    }
    column.into_any_element()
}

/// A bot that started the chat speaks where you would, with its name above and its face beside;
/// the face opens the bot's page.
fn bot_said(
    index: usize,
    bot: &kanto_contracts::bots::Bot,
    message: AnyElement,
    theme: Theme,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let id = bot.id.clone();
    let face = div()
        .id(("bot-said-face", index))
        .flex_none()
        .size(px(30.))
        .mt(px(18.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(crate::avatar::avatar(
            ("bot-said", index),
            crate::avatar::Look::of(bot),
            26.,
            theme,
        ))
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.emit(super::ChatEvent::EditBot(id.clone()))
        }));
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_start()
        .justify_end()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(4.))
                .child(
                    div()
                        .px(px(6.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.secondary)
                        .child(bot.name.clone()),
                )
                .child(message),
        )
        .child(face)
        .into_any_element()
}

fn user_message(
    index: usize,
    text: &str,
    files: &[StoredAttachment],
    thumbnails: &HashMap<String, Arc<Image>>,
    theme: Theme,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    // The column spans the transcript, so the bubble's 76% is of the 840px column.
    let mut column = div().w_full().flex().flex_col();
    if !files.is_empty() {
        let mut strip = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_end()
            .gap(px(8.))
            .pb(px(8.));
        for file in files {
            let target = file.clone();
            strip = strip.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(attachments::tile(
                        &file.name,
                        file.size,
                        &file.content_type,
                        thumbnails.get(&file.id).cloned(),
                        None,
                        theme,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child(file.name.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("save-attachment-{}", file.id)))
                            .text_xs()
                            .text_color(theme.primary)
                            .cursor_pointer()
                            .child("Save file…")
                            .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                                chat.download_file(target.clone(), cx);
                            })),
                    ),
            );
        }
        column = column.child(strip);
    }
    if text.is_empty() {
        return column.into_any_element();
    }
    let bubble = div()
        .max_w(relative(0.76))
        .px(px(14.))
        .py(px(10.))
        .rounded_xl()
        .border_1()
        .border_color(theme.line)
        .bg(theme.raised)
        // `.user-bubble`: 15px on 24px lines, as the answer.
        .text_size(px(15.))
        .line_height(px(24.))
        .child(sent_message_text(index, text, theme));
    column
        .child(div().w_full().flex().flex_row().justify_end().child(bubble))
        .into_any_element()
}

struct SentParts {
    text: String,
    inline: Vec<(std::ops::Range<usize>, ChipKind)>,
    context: Vec<chips::Chip>,
}

fn sent_parts(text: &str) -> Option<SentParts> {
    let (draft, spans) = chips::parse_with_spans(text);
    if draft.chips.is_empty() {
        return None;
    }
    let mut parts = SentParts {
        text: String::new(),
        inline: Vec::new(),
        context: Vec::new(),
    };
    let mut from = 0;
    for (range, chip) in spans.into_iter().zip(&draft.chips) {
        parts.text.push_str(&draft.text[from..range.start]);
        from = range.end;
        if matches!(chip.kind, ChipKind::File { .. } | ChipKind::Agent { .. }) {
            let start = parts.text.len();
            parts.text.push_str(chip.token());
            parts
                .inline
                .push((start..parts.text.len(), chip.kind.clone()));
        } else {
            parts.context.push(chip.clone());
            if draft.text[from..].starts_with(' ') {
                from += 1;
            }
        }
    }
    parts.text.push_str(&draft.text[from..]);
    Some(parts)
}

fn sent_message_text(index: usize, text: &str, theme: Theme) -> AnyElement {
    let Some(parts) = sent_parts(text) else {
        return text.to_owned().into_any_element();
    };
    let mut body = div().flex().flex_col().min_w_0();
    for (chip_index, chip) in parts.context.into_iter().enumerate() {
        let text = match &chip.kind {
            ChipKind::Paste { text }
            | ChipKind::Quote { text, .. }
            | ChipKind::Terminal { text, .. }
            | ChipKind::Editor { text, .. }
            | ChipKind::Browser { text, .. } => text,
            ChipKind::Agent { .. } | ChipKind::File { .. } => unreachable!(),
        };
        let copy = TranscriptCopy {
            id: SharedString::from(format!("sent-context-{index}-{chip_index}")).into(),
            text: text.clone(),
            label: Some("Copy text"),
            copied: "Copied",
            theme,
            interactive: true,
            message: false,
        };
        let (label, excerpt, note) = match &chip.kind {
            ChipKind::Paste { .. } => (chip.label(), None, ""),
            ChipKind::Quote { text, note } => {
                ("Quote".to_owned(), Some(sent_excerpt(text)), note.as_str())
            }
            ChipKind::Terminal { source, text, note } => (
                source.as_deref().unwrap_or("Terminal").to_owned(),
                Some(sent_excerpt(text)),
                note.as_str(),
            ),
            ChipKind::Editor { text, note, .. } => {
                (chip.label(), Some(sent_excerpt(text)), note.as_str())
            }
            ChipKind::Browser { source, text, note } => (
                source.as_deref().unwrap_or("Page").to_owned(),
                Some(sent_excerpt(text)),
                note.as_str(),
            ),
            ChipKind::Agent { .. } | ChipKind::File { .. } => unreachable!(),
        };
        let note = (!note.is_empty()).then(|| format!("· {note}"));
        let kind = chip.kind;
        let quote = matches!(&kind, ChipKind::Quote { .. });
        let editor = matches!(&kind, ChipKind::Editor { .. });
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .mb(px(4.))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(theme.muted)
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            crate::composer::input::paint_chip_face(
                                bounds, &kind, theme, window, cx,
                            );
                        },
                    )
                    .w(px(12.))
                    .h(px(18.))
                    .flex_none(),
                )
                .child(
                    div()
                        .min_w_0()
                        // Keep the kind readable; the variable-length excerpt takes the ellipsis.
                        .when(quote, |label| label.flex_none())
                        .when(editor, |label| label.flex_none().max_w(relative(0.65)))
                        .single_line()
                        .text_color(theme.secondary)
                        .child(label),
                )
                .children(excerpt.map(|text| div().min_w_0().single_line().child(text)))
                .children(note.map(|text| {
                    div()
                        .max_w(relative(0.4))
                        .flex_none()
                        .single_line()
                        .text_color(theme.text)
                        .child(text)
                }))
                .child(copy),
        );
    }
    if !parts.text.trim().is_empty() {
        if parts.inline.is_empty() {
            body = body.child(parts.text.trim_start().to_owned());
        } else {
            body = body.child(markdown::sent_pills(parts.text, parts.inline, theme));
        }
    }
    body.into_any_element()
}

fn sent_excerpt(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(60) {
        Some((end, _)) => format!("\"{}…\"", text[..end].trim_end()),
        None => format!("\"{text}\""),
    }
}

#[test]
fn sent_text_routes_references_to_pills_without_changing_plain_prompts() {
    assert!(sent_parts("A plain prompt\nwith two lines.").is_none());
    let parts =
        sent_parts("See [`notes.md`].\n\n> **Quote**\n> The window is provisional.").unwrap();
    assert!(matches!(&parts.inline[0].1, ChipKind::File { path, .. } if path == "notes.md"));
    assert!(matches!(parts.context[0].kind, ChipKind::Quote { .. }));
    assert!(!parts.text.contains("provisional"));

    let parts =
        sent_parts("> **Pasted**\n> ```\n> test output\n> second line\n> ```\n\nCheck these.")
            .unwrap();
    assert!(matches!(&parts.context[0].kind, ChipKind::Paste { .. }));
    assert_eq!(parts.text.trim(), "Check these.");
}

/// The handler a link in chat text calls: it opens the link in this chat's window.
pub(super) fn link_opener(cx: &mut gpui::Context<ChatView>) -> super::markdown::LinkOpener {
    let chat = cx.entity().downgrade();
    std::rc::Rc::new(
        move |link, _window: &mut gpui::Window, cx: &mut gpui::App| {
            chat.update(cx, |chat, cx| chat.open_link(link, cx)).ok();
        },
    )
}

/// Sample the mock's 200%-wide gradient at a glyph centre. CSS background-position
/// moves from 0 to -200%: one whole gradient width per 1.4s cycle.
fn shimmer_color(muted: Hsla, text: Hsla, x: f32, seconds: f32, motion: bool) -> Hsla {
    if !motion {
        return muted;
    }
    let position = (x / 2. - (seconds / 1.4).fract()).rem_euclid(1.);
    let bright = (1. - (position - 0.5).abs() / 0.15).clamp(0., 1.);
    crate::motion::mix(muted, text, bright)
}

fn thinking_label(theme: Theme, window: &mut Window) -> StyledText {
    const LABEL: &str = "Thinking…";
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let seconds = if theme.motion {
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_secs_f32()
    } else {
        0.
    };
    let base = TextRun {
        len: LABEL.len(),
        font: font(theme.sans),
        color: theme.muted,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(LABEL.into(), px(13.), &[base.clone()], None);
    let runs = LABEL
        .char_indices()
        .map(|(index, ch)| {
            let centre = (line.x_for_index(index) + line.x_for_index(index + ch.len_utf8())) / 2.;
            TextRun {
                len: ch.len_utf8(),
                color: shimmer_color(
                    theme.muted,
                    theme.text,
                    centre / line.width,
                    seconds,
                    theme.motion,
                ),
                ..base.clone()
            }
        })
        .collect();
    StyledText::new(LABEL).with_runs(runs)
}

#[test]
fn shimmer_moves_across_individual_glyphs() {
    let muted = gpui::hsla(0., 0., 0.3, 1.);
    let text = gpui::hsla(0., 0., 0.9, 1.);
    let colors = |time| [0.1, 0.5, 0.9].map(|x| shimmer_color(muted, text, x, time, true));
    assert_ne!(colors(0.), colors(1.05));
    assert_ne!(colors(1.05)[0], colors(1.05)[1]);
}

#[test]
fn reduced_motion_keeps_every_thinking_glyph_muted() {
    let muted = gpui::hsla(0., 0., 0.3, 1.);
    let text = gpui::hsla(0., 0., 0.9, 1.);
    for (x, time) in [(0.1, 0.), (0.5, 0.35), (0.9, 0.7)] {
        assert_eq!(shimmer_color(muted, text, x, time, false), muted);
    }
}

fn run_notice(icon: &'static str, label: String, color: Hsla, theme: Theme) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(10.))
        .gap_y(px(6.))
        .min_h(px(crate::theme::ROW))
        .text_size(px(crate::theme::TEXT_BASE))
        .child(icons::icon(icon, px(14.), color))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child(label),
        )
}

/// The mock's run notice: an icon in a 16 by 24 box, then the body's words, details and buttons
/// on one line when they fit, wrapping beside the icon when they don't.
pub(super) fn run_notice_line(icon: &'static str, color: Hsla, body: Div, theme: Theme) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .text_size(px(crate::theme::TEXT_BASE))
        .line_height(px(20.))
        .text_color(theme.secondary)
        .child(
            div()
                .flex_none()
                .w(px(16.))
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .child(icons::icon(icon, px(14.), color)),
        )
        .child(
            body.flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.))
                .gap_y(px(4.))
                .min_w_0()
                .min_h(px(24.)),
        )
}

/// A run notice's detail: muted and small, as the reset time or a failure's reason.
pub(super) fn notice_meta(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .min_w_0()
        .text_size(px(crate::theme::TEXT_SMALL))
        .text_color(theme.muted)
        .child(text.into())
}

/// A run notice's button: a 24px outline in the line colour, secondary words that turn to text.
pub(super) fn notice_action(
    id: impl Into<ElementId>,
    label: &'static str,
    disabled: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let clear = gpui::transparent_black();
    let hover = if disabled { clear } else { theme.hover };
    let lit = if disabled {
        theme.secondary
    } else {
        theme.text
    };
    crate::motion::feedback(div().id(id), clear, hover, hover, theme.motion)
        .foreground(theme.secondary, lit, lit)
        .flex()
        .flex_none()
        .items_center()
        .h(px(24.))
        .px(px(9.))
        .border_1()
        .border_color(theme.line)
        .rounded(px(crate::theme::RADIUS))
        .text_size(px(crate::theme::TEXT_SMALL))
        .whitespace_nowrap()
        .when(!disabled, |button| button.focus_hover().cursor_pointer())
        .child(label)
}

fn limit_meta(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .font_family(theme.sans)
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(text.into())
}

struct LimitTooltip(SharedString);

impl gpui::Render for LimitTooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::body(self.0.clone(), window)
    }
}

fn limit_button(
    id: &'static str,
    label: &'static str,
    selected: bool,
    expanded: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let base = if expanded {
        theme.hover
    } else {
        gpui::transparent_black()
    };
    let text = if selected || expanded {
        theme.text
    } else {
        theme.secondary
    };
    crate::motion::feedback(div().id(id), base, theme.hover, theme.hover, theme.motion)
        .foreground(text, theme.text, theme.text)
        .focus_hover()
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .px(px(8.))
        .border_1()
        .border_color(if selected {
            crate::motion::mix(theme.line, theme.accent, 0.45)
        } else {
            theme.line
        })
        .rounded(px(crate::theme::RADIUS))
        .text_size(px(crate::theme::TEXT_SMALL))
        .whitespace_nowrap()
        .when(selected, |button| {
            button.child(icons::icon(icons::LU_CHECK, px(12.), theme.accent))
        })
        .child(label)
}

impl ChatView {
    /// The mock's signin notice: "<Provider> is signed out", and on the newest line either
    /// Sign in again (Settings › Providers at that account) or, once it is signed in, Retry.
    fn signed_out_line(
        &self,
        index: usize,
        provider_id: &str,
        account_id: &str,
        label: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = run_notice(
            icons::LU_ALERT,
            format!("{label} is signed out"),
            theme.danger,
            theme,
        )
        .id(("signed-out", index));
        let current = index + 1 == self.rows.len() && self.run.is_none();
        if !current {
            return line.into_any_element();
        }
        let action = if self.sign_in_ready {
            limit_button("signed-out-retry", "Retry", false, false, theme).on_click(
                cx.listener(move |chat, _: &ClickEvent, _, cx| chat.retry_signed_out(index, cx)),
            )
        } else {
            let (provider_id, account_id) = (provider_id.to_owned(), account_id.to_owned());
            limit_button("signed-out-sign-in", "Sign in again", false, false, theme).on_click(
                cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(super::ChatEvent::SignIn {
                        provider_id: provider_id.clone(),
                        account_id: Some(account_id.clone()),
                    })
                }),
            )
        };
        line.child(action).into_any_element()
    }

    fn usage_limit(
        &self,
        index: usize,
        known: bool,
        state: &kanto_contracts::runs::UsageLimitResume,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::dropdown::{self, Placement};
        use kanto_contracts::{
            providers::inventory,
            runs::{ResumeTrigger, RunStop},
        };
        let RunStop::UsageLimit {
            provider,
            account_label,
            model,
            resets_at,
            ..
        } = &state.stop;
        let provider =
            inventory::find_provider(provider).map_or(provider.as_str(), |item| item.label);
        // The mock's limit notice: "Usage limit", the reset as its detail, and the account it
        // ran out on in the tooltip.
        let details = format!("{provider} · {account_label}, {}", self.model_name(model));
        let mut row = run_notice(icons::CLOCK, "Usage limit".into(), theme.muted, theme)
            .id(("usage-limit", index))
            .tooltip(move |_, cx| cx.new(|_| LimitTooltip(details.clone().into())).into());
        if let Some(resumed) = &state.resumed {
            let label = if resumed.trigger == Some(ResumeTrigger::AtReset) {
                "Resumed at reset".into()
            } else if let Some(account) = &resumed.account_label {
                format!("Resumed on {provider}, {account}")
            } else {
                "Resumed".into()
            };
            return row.child(limit_meta(label, theme)).into_any_element();
        }
        if let Some(reset) = resets_at {
            row = row.child(limit_meta(
                kanto_frontend_shared::presentation::resets::resets_in(
                    *reset,
                    super::unix_seconds(),
                ),
                theme,
            ));
        }
        if known
            && self
                .current_limit()
                .is_some_and(|(current, _, _)| current == index)
        {
            if self.limit_saving || self.sending() {
                // Keep the controls in place while the server accepts the change.
                return row
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .opacity(0.5)
                            .when(resets_at.is_some(), |actions| {
                                actions.child(limit_button(
                                    "limit-reset",
                                    "Resume at reset",
                                    state.resume_at_reset,
                                    false,
                                    theme,
                                ))
                            })
                            .child(
                                limit_button(
                                    "limit-account",
                                    "Use another account",
                                    false,
                                    false,
                                    theme,
                                )
                                .child(icons::icon(
                                    icons::LU_CHEVRON_DOWN,
                                    px(12.),
                                    theme.muted,
                                )),
                            ),
                    )
                    .into_any_element();
            }
            let trigger = limit_button(
                "limit-account",
                "Use another account",
                false,
                self.limit_menu,
                theme,
            )
            .child(icons::icon(icons::LU_CHEVRON_DOWN, px(12.), theme.muted))
            .on_click(cx.listener(|chat, _: &ClickEvent, _, cx| chat.open_limit_menu(cx)));
            let menu = self.limit_menu.then(|| {
                let mut menu = dropdown::surface(theme)
                    .min_w(px(260.))
                    .max_w(px(342.))
                    .on_key_down(cx.listener(|chat, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            chat.dismiss_limit_menu(cx);
                        }
                    }));
                if let Some(accounts) = &self.limit_accounts {
                    if accounts.is_empty() {
                        menu = menu.child(
                            dropdown::item(theme)
                                .text_color(theme.muted)
                                .child("No other account"),
                        );
                    }
                    for (i, account) in accounts.iter().enumerate() {
                        let id = account.id.clone();
                        menu = menu.child(
                            dropdown::row(("limit-choice", i), theme)
                                .child(icons::icon(icons::KIT_KEY, px(14.), theme.muted))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .child(format!("{provider} · {}", account.label)),
                                )
                                .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                                    chat.change_limit(Some(id.clone()), cx)
                                })),
                        );
                    }
                }
                menu.child(dropdown::separator(theme))
                    .child(
                        dropdown::row("limit-model-settings", theme)
                            .child(icons::icon(icons::SETTINGS, px(14.), theme.muted))
                            .child("Models")
                            .on_click(cx.listener(|chat, _: &ClickEvent, _, cx| {
                                chat.dismiss_limit_menu(cx);
                                cx.emit(super::ChatEvent::PoolsAndModels);
                            })),
                    )
                    .into_any_element()
            });
            let actions = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .when(resets_at.is_some(), |actions| {
                    actions.child(
                        limit_button(
                            "limit-reset",
                            "Resume at reset",
                            state.resume_at_reset,
                            false,
                            theme,
                        )
                        .on_click(
                            cx.listener(|chat, _: &ClickEvent, _, cx| chat.change_limit(None, cx)),
                        ),
                    )
                })
                .child(dropdown::floating(
                    trigger,
                    menu,
                    Placement::Below { end: false },
                    px(4.),
                    cx.listener(|chat, _: &gpui::MouseDownEvent, _, cx| {
                        chat.dismiss_limit_menu(cx)
                    }),
                ));
            row = row.child(actions);
        }
        row.into_any_element()
    }
}

fn notice(text: &str, theme: Theme) -> AnyElement {
    div()
        .flex()
        .justify_center()
        .text_sm()
        .text_color(theme.muted)
        .child(text.to_owned())
        .into_any_element()
}

/// "Reminded: Budget, Tone", or "Reminded" when the row has no names.
fn reminder_label(names: &[String]) -> String {
    if names.is_empty() {
        "Reminded".to_owned()
    } else {
        format!("Reminded: {}", names.join(", "))
    }
}

/// The reminder prompts went to the model here: a quiet line at the end of the turn's side.
/// The mock's ReminderLine: "Reminded: Stay in budget" at the right under your message, opening
/// to the words the reminders sent. The chevron turns over 160ms (`ease`); reduced motion turns
/// it at once.
fn reminder_line(
    index: usize,
    text: &str,
    names: &[String],
    state: Option<(bool, std::time::Instant)>,
    window: &mut Window,
    theme: Theme,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let open = state.is_some_and(|(open, _)| open);
    let turn = match state {
        Some((open, at)) if theme.motion => {
            let progress = (at.elapsed().as_secs_f32() / REMINDER_TURN).min(1.);
            if progress < 1. {
                window.request_animation_frame();
            }
            let eased = crate::motion::ease(progress);
            if open {
                eased
            } else {
                1. - eased
            }
        }
        _ => f32::from(u8::from(open)),
    };
    let has_text = !text.trim().is_empty();
    let group = SharedString::from(format!("reminder-{index}"));
    let button = div()
        .id(("reminder", index))
        .group(group.clone())
        .max_w_full()
        .min_h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(8.))
        .text_size(px(12.5))
        .text_color(theme.muted)
        .child(icons::icon(icons::KIT_REPEAT, px(13.), theme.muted))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(theme.secondary)
                .when(has_text, |label| {
                    label.group_hover(group.clone(), |style| style.text_color(theme.text))
                })
                .child(reminder_label(names)),
        )
        .when(has_text, |button| {
            button
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .on_click(
                    cx.listener(move |chat, _: &ClickEvent, _, cx| chat.toggle_reminder(index, cx)),
                )
                .child(
                    svg()
                        .path(icons::KIT_CHEVRON)
                        .size(px(13.))
                        .flex_none()
                        .text_color(theme.muted)
                        .with_transformation(gpui::Transformation::rotate(gpui::percentage(
                            turn * 0.5,
                        ))),
                )
        });
    div()
        .flex()
        .flex_col()
        .items_end()
        .min_w_0()
        .mt(px(4.))
        .child(button)
        .when(open && has_text, |line| {
            line.child(
                div()
                    .max_w(px(560.))
                    .px(px(8.))
                    .pt(px(2.))
                    .pb(px(4.))
                    .text_size(px(12.5))
                    .line_height(px(12.5 * 1.5))
                    .text_color(theme.secondary)
                    .child(text.to_owned()),
            )
        })
        .into_any_element()
}

/// The reminder chevron's turn, in seconds.
const REMINDER_TURN: f32 = 0.16;

/// Resolved questions stay in the transcript as a single status line.
fn question_row(
    question: &PendingQuestion,
    name: Option<&str>,
    look: &Look<'_>,
    index: usize,
) -> AnyElement {
    let theme = look.theme;
    let label = question
        .questions
        .first()
        .map_or_else(String::new, |q| q.question.replace(['\n', '\r'], " "));
    let separator = || div().flex_none().child("·");
    let mut row = div()
        .id(("question-summary", index))
        .min_w_0()
        .min_h(px(24.))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(theme.muted);
    match question.status {
        QuestionStatus::Pending => {
            row = row
                .child(crate::workspace::status_running(
                    theme,
                    format!("question-{index}"),
                ))
                .children(name.map(|name| {
                    div()
                        .flex_none()
                        .text_color(theme.text)
                        .child(name.to_owned())
                }))
                .child(div().flex_none().child("Waiting for your answer"))
                .child(separator())
                .child(div().min_w_0().truncate().child(label));
        }
        QuestionStatus::Answered => {
            let answer = question
                .answers
                .as_ref()
                .into_iter()
                .flatten()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" · ")
                .replace(['\n', '\r'], " ");
            row = row
                .child(icons::icon(icons::CHECK, px(13.), theme.success))
                .child(
                    div()
                        .min_w_0()
                        .max_w(gpui::relative(0.55))
                        .truncate()
                        .child(label),
                )
                .child(separator())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text)
                        .child(answer),
                );
        }
        QuestionStatus::Dismissed | QuestionStatus::Cancelled => {
            let status = if question.status == QuestionStatus::Dismissed {
                "Dismissed"
            } else {
                "Not answered"
            };
            row = row
                .child(div().w(px(13.)).flex_none().child("−"))
                .child(div().flex_none().child(status))
                .child(separator())
                .child(div().min_w_0().truncate().child(label));
        }
    }
    row.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reminded_line_names_the_prompts_sent() {
        assert_eq!(reminder_label(&[]), "Reminded");
        let names = ["Stay in budget".to_owned(), "Tone".to_owned()];
        assert_eq!(reminder_label(&names), "Reminded: Stay in budget, Tone");
    }

    #[gpui::test]
    fn attachment_with_a_file_read_header_copies_the_raw_body(cx: &mut gpui::TestAppContext) {
        const RAW: &str = "Read file, lines 1-2. EOF.\n1: first\n2: last";
        struct Attachment;
        impl gpui::Render for Attachment {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let presentation = ToolPresentation {
                    kind: ToolPresentationKind::Read,
                    title: "Read attachment".into(),
                    target: Some("notes.txt".into()),
                    ..Default::default()
                };
                let tool = ToolCall {
                    id: "read".into(),
                    name: "read_attachment".into(),
                    title: presentation.title.clone(),
                    target: presentation.target.clone(),
                    presentation_json: Some(serde_json::to_string(&presentation).unwrap()),
                    arguments_json: "{}".into(),
                    details: RAW.into(),
                    status: ToolStatus::Succeeded,
                    duration_ms: None,
                };
                let look = Look {
                    theme: Theme::dark(),
                    tools: ToolCallView::Full,
                    active: false,
                    agents: &[],
                    workers: &[],
                    act: Some(&|_| Rc::new(|_, _| {})),
                    flipped: &HashSet::new(),
                    unfolded: &HashSet::new(),
                };
                tool_call(&look, 0, &tool, None)
            }
        }

        let (_, cx) = cx.add_window_view(|_, _| Attachment);
        cx.run_until_parked();
        let copy = cx
            .debug_bounds("transcript-copy")
            .expect("the attachment has a copy button");
        cx.simulate_click(copy.center(), gpui::Modifiers::default());
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(RAW)
            );
        });
    }

    #[test]
    fn python_read_lines_have_keyword_tokens() {
        let tokens = tool_views::highlight("from dataclasses import dataclass", "pipeline.py");
        let keywords: Vec<_> = tokens[0]
            .iter()
            .filter(|(kind, _)| *kind == Some(Syntax::Keyword))
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(keywords, ["from", "import"]);
    }

    #[test]
    fn diff_head_counts_added_and_removed_lines() {
        let diff = line_diff_preview(&["old".into()], &["new".into(), "extra".into()]);
        assert_eq!(diff_counts(&diff.ops), (2, 1));
    }

    #[test]
    fn copied_feedback_resets_after_1600ms() {
        let now = std::time::Instant::now();
        let mut state = CopiedState {
            until: Some(now + COPIED_FOR),
            ..Default::default()
        };
        state.reset(now + std::time::Duration::from_millis(1599));
        assert!(state.until.is_some());
        state.reset(now + std::time::Duration::from_millis(1600));
        assert!(state.until.is_none());
    }

    #[test]
    fn a_call_shows_each_recorded_change_as_a_line_diff() {
        let presentation = ToolPresentation {
            project_details: Some(ProjectToolDetails::FileEdits {
                files: vec![kanto_contracts::tools::project::FileChange {
                    path: "src/main.rs".into(),
                    kind: Default::default(),
                    before: "old 雪\n".into(),
                    after: "new 雪\n".into(),
                }],
                omitted_files: 1,
            }),
            ..Default::default()
        };
        let (files, omitted) = changes(&presentation);
        assert_eq!(
            files,
            vec![(
                "src/main.rs".to_owned(),
                LineDiff {
                    ops: vec![
                        LineOp::Remove("old 雪".into()),
                        LineOp::Add("new 雪".into()),
                    ],
                    approximate: false,
                },
            )]
        );
        assert_eq!(omitted, 1);
    }

    #[test]
    fn each_thinking_view_shows_the_text_when_the_mock_does() {
        assert!(thought_shown(ThinkingView::Full, false, false));
        assert!(!thought_shown(ThinkingView::Full, false, true));
        assert!(thought_shown(ThinkingView::Compact, true, false));
        assert!(!thought_shown(ThinkingView::Compact, false, false));
        assert!(!thought_shown(ThinkingView::Compressed, true, false));
        assert!(thought_shown(ThinkingView::Compressed, false, true));
    }

    #[test]
    fn a_summary_splits_its_target_so_it_reads_brighter() {
        assert_eq!(
            split_target(
                "Read src/main.rs",
                Some("src/main.rs"),
                ToolPresentationKind::Read
            ),
            ("Read".to_owned(), Some("src/main.rs".to_owned()))
        );
        assert_eq!(
            split_target("Searched “rust gpui”", None, ToolPresentationKind::Search),
            ("Searched".to_owned(), Some("rust gpui".to_owned()))
        );
        assert_eq!(
            split_target("Ran a tool", None, ToolPresentationKind::Other),
            ("Ran a tool".to_owned(), None)
        );
    }
}

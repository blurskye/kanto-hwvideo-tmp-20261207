//! A pending question attaches to the composer without touching its chat draft.

use crate::{
    chat::ChatView,
    composer::input::{InputEvent, TextInput},
    icons, motion, net,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, transparent_black, AnyElement, ClickEvent, Context, Div, Entity, FocusHandle,
    Focusable, FontWeight, KeyDownEvent, SharedString, Stateful, Subscription, Window,
};
use kanto_client::connection::ClientError;
use kanto_contracts::runs::questions::{
    AnswerQuestion, AskUser, PendingQuestion, Question, QuestionKind, QuestionStatus,
};
use kanto_frontend_shared::conversations::questions::AnswerDraft;
use std::time::Duration;

const ANSWER_HOLD: Duration = Duration::from_millis(1500);
const CHOICE_PLACEHOLDER: &str =
    "Type your own answer, or leave this blank to use the selected option";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKey {
    Option(usize),
    Other,
}

fn choice_key(question: &Question, key: &str) -> Option<ChoiceKey> {
    if question.kind != QuestionKind::Choice {
        return None;
    }
    let [digit @ b'1'..=b'9'] = key.as_bytes() else {
        return None;
    };
    let index = usize::from(digit - b'1');
    if index < question.options.len() {
        Some(ChoiceKey::Option(index))
    } else if index == question.options.len() && question.allow_other {
        Some(ChoiceKey::Other)
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Answer,
    Dismiss,
}

pub(super) struct Form {
    draft: AnswerDraft,
    inputs: Vec<Entity<TextInput>>,
    focus: FocusHandle,
    step: usize,
    other: Vec<bool>,
    folded: bool,
    sending: Option<Resolution>,
    held: bool,
    /// The answer's own check, shown under the question.
    error: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl Form {
    fn input(&self, question: &Question) -> Option<&Entity<TextInput>> {
        match question.kind {
            QuestionKind::Choice if question.allow_other => Some(&self.inputs[self.step]),
            QuestionKind::Text | QuestionKind::Number => Some(&self.inputs[self.step]),
            _ => None,
        }
    }

    fn can_advance(&self, question: &Question) -> bool {
        self.sending.is_none() && self.draft.answer(self.step, question).is_ok()
    }
}

impl ChatView {
    pub(super) fn remember_question_name(&mut self, question: &PendingQuestion) {
        if self.question_names.contains_key(&question.id) {
            return;
        }
        let Some(agents) = &self.agents else { return };
        let id = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.agent_id.as_str())
            .filter(|id| !id.is_empty())
            .or_else(|| {
                kanto_contracts::configuration::default_main_agent_id(
                    agents
                        .iter()
                        .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
                )
            });
        if let Some(agent) = agents.iter().find(|agent| Some(agent.id.as_str()) == id) {
            self.question_names
                .insert(question.id.clone(), agent.name.clone());
        }
    }

    pub(super) fn refresh_question_slot(&self, cx: &mut Context<Self>) {
        let slot = self.questions.first().and_then(|pending| {
            let form = self.forms.get(&pending.id)?;
            let question = pending.questions.get(form.step)?;
            Some((
                form.focus.clone(),
                form.input(question).cloned(),
                form.can_advance(question),
            ))
        });
        self.composer
            .update(cx, |composer, cx| composer.set_question_slot(slot, cx));
        cx.notify();
    }

    /// The same pushed update settles the form if the answer came from another window.
    pub(super) fn on_question_update(&mut self, question: PendingQuestion, cx: &mut Context<Self>) {
        let id = question.id.clone();
        if question.status != QuestionStatus::Pending {
            if !self.questions.iter().any(|pending| {
                pending.id == id
                    && pending.run_id == question.run_id
                    && pending.tool_call_id == question.tool_call_id
            }) {
                return;
            }
            if let Some(form) = self.forms.get_mut(&id) {
                if form.held {
                    return;
                }
                if question.status == QuestionStatus::Answered
                    && form.sending == Some(Resolution::Answer)
                {
                    form.held = true;
                    let epoch = self.epoch;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(ANSWER_HOLD).await;
                        this.update(cx, |chat, cx| {
                            if chat.epoch == epoch {
                                chat.remove_question(&id, cx);
                            }
                        })
                        .ok();
                    })
                    .detach();
                    self.refresh_question_slot(cx);
                    return;
                }
                self.remove_question(&id, cx);
            }
            return;
        }
        if self.forms.get(&id).is_some_and(|form| form.held) {
            return;
        }
        if let Some(index) = self.questions.iter().position(|pending| pending.id == id) {
            let pending = &self.questions[index];
            if pending.questions == question.questions
                && pending.run_id == question.run_id
                && pending.tool_call_id == question.tool_call_id
            {
                self.questions[index] = question;
                return;
            }
        }
        if (AskUser {
            questions: question.questions.clone(),
        })
        .validate()
        .is_err()
        {
            self.remove_question(&id, cx);
            return;
        }
        let form = Self::new_question_form(&question, cx);
        self.forms.insert(id.clone(), form);
        if let Some(pending) = self.questions.iter_mut().find(|pending| pending.id == id) {
            *pending = question;
        } else {
            self.questions.push(question);
        }
        self.refresh_question_slot(cx);
    }

    fn remove_question(&mut self, id: &str, cx: &mut Context<Self>) {
        self.questions.retain(|pending| pending.id != id);
        self.forms.remove(id);
        self.refresh_question_slot(cx);
    }

    fn new_question_form(pending: &PendingQuestion, cx: &mut Context<Self>) -> Form {
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for (index, question) in pending.questions.iter().enumerate() {
            let placeholder = if question.kind == QuestionKind::Choice {
                CHOICE_PLACEHOLDER
            } else {
                "Type your own answer"
            };
            let input = cx.new(|cx| TextInput::new(cx, placeholder, false, false).tab_stop());
            let id = pending.id.clone();
            subscriptions.push(cx.subscribe(
                &input,
                move |this: &mut Self, input, event: &InputEvent, cx| {
                    match event {
                        InputEvent::Changed => {
                            let text = input.read(cx).text().to_owned();
                            let Some(form) = this
                                .forms
                                .get_mut(&id)
                                .filter(|form| form.inputs.get(index) == Some(&input))
                            else {
                                return;
                            };
                            if form.sending.is_some() {
                                let held = form.draft.other[index].clone();
                                cx.defer(move |cx| {
                                    input.update(cx, |input, cx| input.set_text(&held, cx))
                                });
                            } else {
                                form.draft.other[index] = text;
                                form.error = None;
                                this.refresh_question_slot(cx);
                            }
                        }
                        InputEvent::Submit
                            if this
                                .forms
                                .get(&id)
                                .and_then(|form| form.inputs.get(form.step))
                                == Some(&input) =>
                        {
                            this.advance_question(&id, cx);
                        }
                        _ => {}
                    }
                },
            ));
            inputs.push(input);
        }
        Form {
            draft: AnswerDraft::new(&pending.questions),
            inputs,
            focus: cx.focus_handle(),
            step: 0,
            other: vec![false; pending.questions.len()],
            folded: false,
            sending: None,
            held: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn choose_answer(
        &mut self,
        id: &str,
        choice: ChoiceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(pending), Some(form)) = (
            self.questions.first().filter(|pending| pending.id == id),
            self.forms.get_mut(id),
        ) else {
            return;
        };
        let question = &pending.questions[form.step];
        if form.sending.is_some() || question.kind != QuestionKind::Choice {
            return;
        }
        form.error = None;
        form.folded = false;
        let focus = match choice {
            ChoiceKey::Other => {
                form.other[form.step] = true;
                form.draft.selected[form.step].clear();
                form.inputs[form.step].read(cx).focus_handle(cx)
            }
            ChoiceKey::Option(option) => {
                // The choice is a fallback, not a replacement for what the user typed.
                let typed = std::mem::take(&mut form.draft.other[form.step]);
                form.draft.choose(&pending.questions, form.step, option);
                form.draft.other[form.step] = typed;
                form.other[form.step] = false;
                form.focus.clone()
            }
        };
        self.refresh_question_slot(cx);
        window.focus(&focus);
    }

    fn focus_question_card(&self, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.request_focus(cx));
    }

    fn back_question(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(form) = self.forms.get_mut(id).filter(|form| form.sending.is_none()) else {
            return;
        };
        form.step = form.step.saturating_sub(1);
        form.error = None;
        self.refresh_question_slot(cx);
        // Both choice steps share a focus handle; a pointer click can still move focus.
        self.focus_question_card(cx);
    }

    fn fold_question(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(form) = self.forms.get_mut(id) else {
            return;
        };
        form.folded = !form.folded;
        self.focus_question_card(cx);
        cx.notify();
    }

    pub(super) fn answer_current_question(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.questions.first() {
            let id = pending.id.clone();
            if self
                .forms
                .get(&id)
                .is_some_and(|form| form.can_advance(&pending.questions[form.step]))
            {
                self.advance_question(&id, cx);
            }
        }
    }

    fn advance_question(&mut self, id: &str, cx: &mut Context<Self>) {
        let (Some(pending), Some(form)) = (
            self.questions.first().filter(|pending| pending.id == id),
            self.forms.get_mut(id),
        ) else {
            return;
        };
        if form.sending.is_some() {
            return;
        }
        if !form.can_advance(&pending.questions[form.step]) {
            form.error = Some("Check your answer and try again.");
            self.refresh_question_slot(cx);
            return;
        }
        if form.step + 1 < pending.questions.len() {
            form.step += 1;
            form.error = None;
            self.refresh_question_slot(cx);
            self.focus_question_card(cx);
        } else {
            self.resolve_question(id, Resolution::Answer, cx);
        }
    }

    fn resolve_question(&mut self, id: &str, resolution: Resolution, cx: &mut Context<Self>) {
        let (Some(pending), Some(form)) = (
            self.questions.first().filter(|pending| pending.id == id),
            self.forms.get_mut(id),
        ) else {
            return;
        };
        if form.sending.is_some() {
            return;
        }
        let answer = if resolution == Resolution::Answer {
            let Ok(answers) = form.draft.answers(&pending.questions) else {
                form.error = Some("Check your answers and try again.");
                self.refresh_question_slot(cx);
                return;
            };
            Some(AnswerQuestion {
                question_id: id.to_owned(),
                answers,
            })
        } else {
            None
        };
        form.sending = Some(resolution);
        form.error = None;
        let connection = self.session.connection.clone();
        let run = pending.run_id.clone();
        let first_input = form.inputs[0].entity_id();
        let (id, epoch) = (id.to_owned(), self.epoch);
        let target = id.clone();
        let request = net::spawn(cx, async move {
            if let Some(answer) = answer {
                connection.answer_question(answer).await
            } else {
                connection.dismiss_question(&run, &target).await
            }
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch
                    || !chat
                        .forms
                        .get(&id)
                        .is_some_and(|form| form.inputs[0].entity_id() == first_input)
                {
                    return;
                }
                chat.on_question_resolution(&id, resolution, result, cx);
            })
            .ok();
        })
        .detach();
        self.refresh_question_slot(cx);
    }

    fn on_question_resolution(
        &mut self,
        id: &str,
        resolution: Resolution,
        result: Result<PendingQuestion, ClientError>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(question) => self.on_question_update(question, cx),
            Err(_) => {
                if let Some(form) = self.forms.get_mut(id).filter(|form| !form.held) {
                    form.sending = None;
                    crate::toast::show(
                        match resolution {
                            Resolution::Answer => "Couldn't send your answer.",
                            Resolution::Dismiss => "Couldn't dismiss the question.",
                        },
                        cx,
                    );
                    self.refresh_question_slot(cx);
                }
            }
        }
    }

    pub(super) fn question_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.questions.first() else {
            return false;
        };
        let Some(form) = self.forms.get(&pending.id) else {
            return false;
        };
        let key = &event.keystroke;
        if key.modifiers != gpui::Modifiers::default() {
            return false;
        }
        let question = &pending.questions[form.step];
        let on_card = form.focus.is_focused(window);
        let in_input = form
            .input(question)
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
        if !on_card && !in_input && !form.focus.contains_focused(window, cx) {
            return false;
        }
        let id = pending.id.clone();
        match key.key.as_str() {
            "escape" => {
                if !event.is_held {
                    self.resolve_question(&id, Resolution::Dismiss, cx);
                }
            }
            "enter" if on_card => {
                if !event.is_held && form.can_advance(question) {
                    self.advance_question(&id, cx);
                }
            }
            digit if on_card => {
                let Some(choice) = choice_key(question, digit) else {
                    return false;
                };
                if !event.is_held {
                    self.choose_answer(&id, choice, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn render_question(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pending) = self.questions.first() else {
            return div().into_any_element();
        };
        let form = &self.forms[&pending.id];
        let question = &pending.questions[form.step];
        let target = pending.id.clone();
        let enabled = form.sending.is_none();
        let step = form.step;

        let asks = if pending.questions.len() > 1 {
            format!("asks · {} of {}", step + 1, pending.questions.len())
        } else {
            "asks".into()
        };
        let dismiss = header_button("question-dismiss", theme, enabled)
            .size(px(24.))
            .child(icons::icon(icons::CLOSE, px(14.), theme.muted))
            .tooltip(|_, cx| cx.new(|_| super::transcript::CopyTooltip("Dismiss")).into())
            .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                chat.resolve_question(&target, Resolution::Dismiss, cx)
            }));
        let back = (step > 0).then(|| {
            let target = pending.id.clone();
            header_button("question-back", theme, enabled)
                .h(px(24.))
                .px(px(4.))
                .child("‹ Back")
                .on_click(
                    cx.listener(move |chat, _: &ClickEvent, _, cx| chat.back_question(&target, cx)),
                )
        });
        let has_options = matches!(question.kind, QuestionKind::Choice | QuestionKind::Checkbox);
        let fold = has_options.then(|| {
            let target = pending.id.clone();
            let (glyph, label) = if form.folded {
                (icons::CHEVRON_UP, "Show options")
            } else {
                (icons::CHEVRON_DOWN, "Hide options")
            };
            header_button("question-fold", theme, true)
                .size(px(24.))
                .child(icons::icon(glyph, px(14.), theme.muted))
                .tooltip(move |_, cx| cx.new(|_| super::transcript::CopyTooltip(label)).into())
                .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                    chat.fold_question(&target, cx);
                }))
        });
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(24.))
            .text_size(px(12.))
            .text_color(theme.muted)
            .children(self.question_names.get(&pending.id).map(|name| {
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.secondary)
                    .child(name.clone())
            }))
            .child(asks)
            .child(div().flex_1())
            .children(
                (self.questions.len() > 1)
                    .then(|| div().child(format!("+{} more", self.questions.len() - 1))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .children(back)
                    .children(fold)
                    .child(dismiss),
            );

        let card = div()
            .id("question-bar")
            .track_focus(&form.focus)
            .debug_selector(|| "question-bar".into())
            .flex()
            .flex_col()
            .px(px(24.))
            .pt(px(16.))
            .pb(px(26.))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.content)
            .text_color(theme.text)
            .child(header)
            .child(
                div()
                    .id("question-prompt")
                    .mt(px(8.))
                    .max_h(window.viewport_size().height * 0.18)
                    .overflow_y_scroll()
                    .children(question.header.as_ref().map(|header| {
                        div()
                            .text_color(theme.secondary)
                            .text_size(px(12.))
                            .child(header.clone())
                    }))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::NORMAL)
                            .child(question.question.clone()),
                    ),
            );
        let options = if has_options && !form.folded {
            let mut options = div()
                .id("question-options")
                .mt(px(12.))
                .mx(px(-8.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .max_h(window.viewport_size().height * 0.35)
                .overflow_y_scroll();
            if question.kind == QuestionKind::Checkbox {
                let checked = form.draft.is_checked(step);
                let target = pending.id.clone();
                options = options.child(
                    option_row("question-check", theme, enabled)
                        .child(
                            div()
                                .size(px(16.))
                                .rounded(px(3.))
                                .border_1()
                                .border_color(theme.line_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .children(
                                    checked.then(|| icons::icon(icons::CHECK, px(12.), theme.text)),
                                ),
                        )
                        .child("Yes")
                        .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                            if let Some(form) = chat
                                .forms
                                .get_mut(&target)
                                .filter(|form| form.sending.is_none())
                            {
                                form.draft.set_checked(step, !checked);
                                form.error = None;
                                chat.refresh_question_slot(cx);
                            }
                        })),
                );
            } else {
                for (index, option) in question.options.iter().enumerate() {
                    let target = pending.id.clone();
                    let selected = !form.other[step] && form.draft.selected[step].contains(&index);
                    options = options.child(
                        option_row(("question-option", index), theme, enabled)
                            .child(radio(selected, question.multi_select, theme))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(option.label.clone())
                                    .children(option.description.clone().map(|description| {
                                        div()
                                            .mt(px(1.))
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .text_color(theme.muted)
                                            .child(description)
                                    })),
                            )
                            .children((index < 9).then(|| number(index + 1, theme)))
                            .on_click(cx.listener(move |chat, _: &ClickEvent, window, cx| {
                                chat.choose_answer(&target, ChoiceKey::Option(index), window, cx);
                            })),
                    );
                }
                if question.allow_other {
                    let target = pending.id.clone();
                    options = options.child(
                        option_row("question-other", theme, enabled)
                            .child(radio(form.other[step], question.multi_select, theme))
                            .child(div().flex_1().child("Something else"))
                            .children(
                                (question.options.len() < 9)
                                    .then(|| number(question.options.len() + 1, theme)),
                            )
                            .on_click(cx.listener(move |chat, _: &ClickEvent, window, cx| {
                                chat.choose_answer(&target, ChoiceKey::Other, window, cx);
                            })),
                    );
                }
            }
            Some(options)
        } else {
            None
        };
        card.children(options)
            .children(form.error.map(|message| {
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.danger)
                    .child(message)
            }))
            .into_any_element()
    }
}

fn header_button(id: &'static str, theme: Theme, enabled: bool) -> motion::Feedback {
    motion::feedback(
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .when(enabled, |row| row.cursor_pointer()),
        transparent_black(),
        theme.hover,
        theme.hover,
        enabled,
    )
    .text_color(theme.muted)
    .text_size(px(12.))
    .foreground(theme.muted, theme.text, theme.text)
    .when(enabled, |row| row.focus_outline(theme.accent))
    .when(!enabled, |row| row.opacity(0.45))
}

fn option_row(id: impl Into<gpui::ElementId>, theme: Theme, enabled: bool) -> motion::Feedback {
    motion::feedback(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_start()
            .gap(px(12.))
            .px(px(8.))
            .py(px(6.))
            .text_size(px(15.))
            .line_height(px(20.))
            .rounded(px(10.))
            .when(enabled, |row| row.cursor_pointer()),
        transparent_black(),
        theme.hover,
        theme.hover,
        enabled,
    )
    .when(enabled, |row| row.focus_outline(theme.accent))
}

fn radio(selected: bool, multiple: bool, theme: Theme) -> Div {
    div()
        .mt(px(1.5))
        .size(px(17.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if multiple { 4. } else { 8. }))
        .border(px(1.5))
        .border_color(if selected { theme.accent } else { theme.muted })
        .when(selected, |radio| {
            radio
                .bg(theme.accent)
                .child(div().size(px(6.)).rounded_full().bg(gpui::white()))
        })
}

fn number(index: usize, theme: Theme) -> Stateful<Div> {
    div()
        .id(("question-keycap", index))
        .flex_none()
        .size(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(theme.raised)
        .text_color(theme.muted)
        .text_size(px(11.))
        .child(SharedString::from(index.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn rejected_answer_keeps_draft_then_confirmation_holds_the_composer(cx: &mut TestAppContext) {
        super::super::tests::toasts(cx);
        let chat = cx.new(|cx| ChatView::new(super::super::tests::session(), cx));
        chat.update(cx, |chat, cx| {
            let mut question: PendingQuestion = serde_json::from_value(serde_json::json!({
                "id": "question", "chat_id": 7, "run_id": "run", "tool_call_id": "tool",
                "questions": [{"question": "Which name?", "kind": "text"}],
                "created_at": 0, "status": "pending"
            }))
            .unwrap();
            chat.on_question_update(question.clone(), cx);
            let form = chat.forms.get_mut("question").unwrap();
            form.draft.other[0] = "My answer".into();
            form.sending = Some(Resolution::Answer);
            chat.on_question_resolution(
                "question",
                Resolution::Answer,
                Err(ClientError::InvalidResponse),
                cx,
            );
            let form = chat.forms.get_mut("question").unwrap();
            assert_eq!(form.draft.other[0], "My answer");
            assert!(form.sending.is_none() && form.error.is_none());
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't send your answer.")
            );
            form.sending = Some(Resolution::Answer);
            question.status = QuestionStatus::Answered;
            chat.on_question_resolution("question", Resolution::Answer, Ok(question), cx);
            assert!(chat.forms["question"].held);
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(ANSWER_HOLD - Duration::from_millis(1));
        chat.update(cx, |chat, _| assert!(chat.forms["question"].held));
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        chat.update(cx, |chat, _| {
            assert!(chat.forms.is_empty() && chat.questions.is_empty())
        });
    }

    #[gpui::test]
    fn enter_advances_again_after_clicking_back_on_a_choice(cx: &mut TestAppContext) {
        super::super::tests::network(cx);
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            let local = super::super::tests::session();
            crate::workspace::Workspace::new(local.clone(), local, || Some(Vec::new()), None, cx)
        });
        let chat = workspace.read_with(cx, |workspace, _| workspace.active_chat().unwrap().clone());
        chat.update(cx, |chat, cx| {
            chat.on_question_update(
                serde_json::from_value(serde_json::json!({
                    "id": "question", "chat_id": 7, "run_id": "run", "tool_call_id": "tool",
                    "questions": [
                        {"question": "Which name?", "options": [{"label": "Ada"}, {"label": "Sam"}]},
                        {"question": "Where?", "options": [{"label": "Here"}, {"label": "There"}]}
                    ],
                    "created_at": 0, "status": "pending"
                }))
                .unwrap(),
                cx,
            );
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("1");
        let fold = cx
            .debug_bounds("question-fold")
            .expect("Hide options is visible");
        cx.simulate_click(fold.center(), gpui::Modifiers::default());
        chat.update_in(cx, |chat, window, _| {
            let form = &chat.forms["question"];
            assert!(form.folded);
            assert!(form.focus.is_focused(window));
        });

        let answer = cx
            .debug_bounds("composer-answer")
            .expect("Answer is in the composer");
        cx.simulate_click(answer.center(), gpui::Modifiers::default());
        chat.read_with(cx, |chat, _| assert_eq!(chat.forms["question"].step, 1));

        let back = cx.debug_bounds("question-back").expect("Back is visible");
        cx.simulate_click(back.center(), gpui::Modifiers::default());
        chat.read_with(cx, |chat, _| {
            let form = &chat.forms["question"];
            assert_eq!(form.step, 0);
            assert!(form.can_advance(&chat.questions[0].questions[0]));
        });

        cx.simulate_keystrokes("enter");
        chat.read_with(cx, |chat, _| assert_eq!(chat.forms["question"].step, 1));

        cx.simulate_keystrokes("2");
        chat.update_in(cx, |chat, window, cx| {
            let form = chat.forms.get_mut("question").unwrap();
            assert!(!form.folded, "numeric picks reopen the options");
            let question = &chat.questions[0].questions[1];
            assert_eq!(form.draft.answer(1, question).unwrap(), ["There"]);
            form.draft.other[1] = "  Somewhere else  ".into();
            assert_eq!(form.draft.answer(1, question).unwrap(), ["Somewhere else"]);
            // Picking another option must not discard what was typed.
            chat.choose_answer("question", ChoiceKey::Option(0), window, cx);
            let form = &chat.forms["question"];
            assert_eq!(form.draft.selected[1], [0]);
            assert_eq!(
                form.draft
                    .answer(1, &chat.questions[0].questions[1])
                    .unwrap(),
                ["Somewhere else"]
            );
        });
    }

    #[test]
    fn digits_pick_options_and_other_only_when_offered() {
        let mut question: Question = serde_json::from_value(serde_json::json!({
            "question": "Which name?", "options": [{"label": "Ada"}, {"label": "Sam"}]
        }))
        .unwrap();
        assert!(matches!(
            choice_key(&question, "2"),
            Some(ChoiceKey::Option(1))
        ));
        assert!(matches!(choice_key(&question, "3"), Some(ChoiceKey::Other)));
        question.allow_other = false;
        assert!(choice_key(&question, "3").is_none());
    }
}

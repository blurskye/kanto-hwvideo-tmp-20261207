//! Keeps the chat editor mounted while the agent waits for an answer.
use crate::{
    features::settings::kit::SkIcon,
    features::{run_view, tool_message::parse_tool_presentation},
    models::AppState,
    primitives::controls::{Button, Div, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_contracts::runs::questions::{
    AnswerQuestion, PendingQuestion, Question, QuestionKind, QuestionStatus,
};
use kanto_frontend_shared::conversations::questions::AnswerDraft;
use std::{collections::BTreeMap, rc::Rc, time::Duration};

pub(super) fn pending(app: &AppState) -> Option<PendingQuestion> {
    app.chat
        .messages
        .iter()
        .filter_map(|row| {
            let tool = row
                .tool
                .as_ref()
                .filter(|tool| tool.name == "ask_user" && tool.status.is_running())?;
            parse_tool_presentation(tool)?.question
        })
        .filter(|question| {
            question.chat_id == app.chat.selected_chat as i64
                && question.status == QuestionStatus::Pending
                && !question.questions.is_empty()
        })
        .min_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)))
}

fn choice_key(key: &str, count: usize, allow_other: bool) -> Option<usize> {
    let [digit @ b'1'..=b'9'] = key.as_bytes() else {
        return None;
    };
    let index = usize::from(digit - b'1');
    (index < count || (index == count && allow_other)).then_some(index)
}

fn arrow_choice(key: Key, current: Option<usize>, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match key {
        Key::ArrowDown | Key::ArrowRight => Some(current.map_or(0, |i| (i + 1) % count)),
        Key::ArrowUp | Key::ArrowLeft => Some(match current {
            Some(i) if i > 0 => i - 1,
            _ => count - 1,
        }),
        _ => None,
    }
}

fn record(mut app: Signal<AppState>, result: PendingQuestion) {
    for row in &mut app.write().chat.messages {
        let Some(tool) = row
            .tool
            .as_mut()
            .filter(|tool| tool.id == result.tool_call_id)
        else {
            continue;
        };
        let Some(mut presentation) = parse_tool_presentation(tool) else {
            continue;
        };
        if presentation
            .question
            .as_ref()
            .is_some_and(|q| q.id == result.id && q.status == QuestionStatus::Pending)
        {
            presentation.question = Some(result.clone());
            tool.presentation_json = serde_json::to_string(&presentation).ok();
        }
    }
}

#[component]
pub(super) fn RequestBar(
    question: PendingQuestion,
    app: Signal<AppState>,
    phone: bool,
    on_hold: EventHandler<Option<PendingQuestion>>,
    mut editor: Signal<Option<ReplyEditor>>,
) -> Element {
    let mut draft = use_signal(|| AnswerDraft::new(&question.questions));
    let mut step = use_signal(|| 0usize);
    let mut other = use_signal(|| vec![false; question.questions.len()]);
    let mut folded = use_signal(|| false);
    let field = use_signal(|| None::<Rc<MountedData>>);
    let mut choice_nodes = use_signal(BTreeMap::<usize, Rc<MountedData>>::new);
    let mut choice_cursor = use_signal(|| None::<usize>);
    let mut reveal = use_signal(|| None::<(usize, bool)>);
    use_effect(move || {
        if let Some((index, focus)) = reveal() {
            // If the shortcut also unfolded the list, wait for its new row.
            let node = choice_nodes.read().get(&index).cloned();
            if let Some(node) = node {
                spawn(async move {
                    let _ = node
                        .scroll_to_with_options(ScrollToOptions {
                            behavior: ScrollBehavior::Instant,
                            vertical: ScrollLogicalPosition::Nearest,
                            horizontal: ScrollLogicalPosition::Nearest,
                        })
                        .await;
                    if focus {
                        let _ = node.set_focus(true).await;
                    }
                });
            }
        }
    });
    let mount_choice = use_callback(move |(index, node): (usize, Rc<MountedData>)| {
        choice_nodes.write().insert(index, node);
    });
    let mut busy = use_signal(|| false);
    let mut composing = use_signal(|| false);
    let mut bar = use_signal(|| None::<Rc<MountedData>>);
    let source = run_view::capture(app);
    let name = app
        .read()
        .active_agent()
        .map(|agent| agent.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Agent".to_owned());
    let submit_question = question.clone();
    let resolve = use_callback(move |answers: Option<Vec<Vec<String>>>| {
        if *busy.peek() || !source.current() {
            return;
        }
        busy.set(true);
        on_hold.call(Some(submit_question.clone()));
        let source = source.clone();
        let question = submit_question.clone();
        let answering = answers.is_some();
        spawn(async move {
            let result = async {
                source.revalidate().await?;
                let endpoint = source.endpoint()?;
                if let Some(answers) = answers {
                    endpoint
                        .answer_question(AnswerQuestion {
                            question_id: question.id.clone(),
                            answers,
                        })
                        .await
                } else {
                    endpoint
                        .dismiss_question(&question.run_id, &question.id)
                        .await
                }
            }
            .await;
            if source.current() {
                match result {
                    Ok(result) => {
                        record(app, result);
                        if answering {
                            futures_timer::Delay::new(Duration::from_millis(1500)).await;
                        }
                    }
                    Err(_) => crate::features::notice::show(
                        app,
                        if answering {
                            "Couldn't send the answer."
                        } else {
                            "Couldn't dismiss the question."
                        },
                    ),
                }
            }
            busy.set(false);
            on_hold.call(None);
        });
    });

    let questions = question.questions.clone();
    let focus_bar = move || {
        if let Some(node) = bar.peek().clone() {
            spawn(async move {
                let _ = node.set_focus(true).await;
            });
        }
    };
    let move_step = use_callback(move |index: usize| {
        step.set(index);
        choice_cursor.set(None);
        reveal.set(None);
        choice_nodes.write().clear();
        focus_bar();
    });
    let advance = use_callback(move |()| {
        let index = *step.peek();
        if *busy.peek() || *composing.peek() {
            return;
        }
        let form = draft.peek();
        if form.answer(index, &questions[index]).is_err() {
            return;
        }
        if index + 1 == questions.len() {
            if let Ok(answers) = form.answers(&questions) {
                resolve.call(Some(answers));
            }
        } else {
            move_step.call(index + 1);
        }
    });
    let options = question.questions.clone();
    let pick = use_callback(move |(index, focus_other): (usize, bool)| {
        if *busy.peek() {
            return;
        }
        choice_cursor.set(Some(index));
        let at = *step.peek();
        let q = &options[at];
        if index < q.options.len() {
            let mut form = draft.write();
            // Selecting an option doesn't discard a typed answer.
            let typed = std::mem::take(&mut form.other[at]);
            form.choose(&options, at, index);
            form.other[at] = typed;
            other.write()[at] = false;
            focus_bar();
        } else if q.allow_other {
            other.write()[at] = true;
            if focus_other {
                if let Some(node) = field.peek().clone() {
                    spawn(async move {
                        let _ = node.set_focus(true).await;
                    });
                }
            }
        }
    });

    let back = use_callback(move |()| {
        if *busy.peek() {
            return;
        }
        let index = *step.peek();
        if index > 0 {
            move_step.call(index - 1);
        }
    });
    let index = step();
    let q = &question.questions[index];
    let question_id = question.id.clone();
    let current_question = q.clone();
    use_effect(use_reactive!(|(question_id, index, current_question)| {
        editor.set(Some(ReplyEditor {
            question_id,
            index,
            question: current_question,
            draft,
            busy,
            composing,
            advance,
            resolve,
            field,
        }));
    }));
    let disabled = busy();
    let option_count = q.options.len();
    let allow_other = q.allow_other && q.kind == QuestionKind::Choice;
    let active_choices = q.kind == QuestionKind::Choice;
    let multi_select = q.multi_select;
    let option_role = if q.multi_select { "checkbox" } else { "radio" };
    let group_role = if q.multi_select {
        "group"
    } else {
        "radiogroup"
    };
    let show_options = !folded();
    let fold_label = if show_options {
        "Hide options"
    } else {
        "Show options"
    };
    let position = index + 1;
    let total = question.questions.len();
    rsx! {
        Div { class: if phone { "request-bar phone-request" } else { "request-bar" },
            tabindex: "-1", role: "group", aria_label: format!("{name} asks"),
            onmounted: move |event: MountedEvent| {
                bar.set(Some(event.data()));
                if !phone { focus_bar(); }
            },
            onkeydown: move |event: KeyboardEvent| {
                if event.is_auto_repeating() || event.is_composing() || *composing.peek()
                    || event.modifiers().intersects(Modifiers::ALT | Modifiers::CONTROL | Modifiers::META) { return; }
                match event.key() {
                    Key::Escape => {
                        event.prevent_default();
                        event.stop_propagation();
                        resolve.call(None);
                    }
                    Key::Enter if event.modifiers().is_empty() => {
                        event.prevent_default();
                        event.stop_propagation();
                        advance.call(());
                    }
                    Key::Character(key) if active_choices && !*busy.peek() => {
                        if let Some(choice) = choice_key(&key, option_count, allow_other) {
                            event.prevent_default();
                            event.stop_propagation();
                            folded.set(false);
                            pick.call((choice, true));
                            reveal.set(Some((choice, false)));
                        }
                    }
                    key @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight)
                        if active_choices && !*busy.peek() && event.modifiers().is_empty() =>
                    {
                        let current = (*choice_cursor.peek()).or_else(|| {
                            if other.peek()[index] {
                                Some(option_count)
                            } else {
                                draft.peek().selected[index].first().copied()
                            }
                        });
                        if let Some(choice) = arrow_choice(key, current, option_count + usize::from(allow_other)) {
                            event.prevent_default();
                            event.stop_propagation();
                            folded.set(false);
                            if multi_select {
                                // Arrows navigate checkboxes without toggling them.
                                choice_cursor.set(Some(choice));
                            } else {
                                pick.call((choice, false));
                            }
                            reveal.set(Some((choice, multi_select)));
                        }
                    }
                    _ => {}
                }
            },
            div { class: "request-head",
                span { class: "request-who", "{name}" }
                span { class: "request-verb", "asks" }
                if total > 1 { span { class: "request-count", "· {position} of {total}" } }
                Div { class: "request-tools",
                    onkeydown: move |event: KeyboardEvent| {
                        if event.key() == Key::Enter { event.stop_propagation(); }
                    },
                    if index > 0 {
                        Button { class: "request-tool request-back", r#type: "button", disabled, onclick: move |_| back.call(()),
                            SkIcon { name: "chevron", size: 14 } "Back"
                        }
                    }
                    if active_choices || q.kind == QuestionKind::Checkbox {
                        Button { class: "request-tool request-fold", r#type: "button", disabled, title: fold_label,
                            aria_label: fold_label, aria_expanded: show_options,
                            onclick: move |_| {
                                reveal.set(None);
                                if !*folded.peek() { choice_nodes.write().clear(); }
                                folded.toggle();
                                focus_bar();
                            },
                            SkIcon { name: "chevron", size: 14 }
                        }
                    }
                    Button { class: "request-tool request-dismiss", r#type: "button", disabled, title: "Dismiss", aria_label: "Dismiss",
                        onclick: move |_| resolve.call(None), SkIcon { name: "x", size: 14 } }
                }
            }
            p { class: "request-question", {q.question.clone()} }
            if show_options {
                if q.kind == QuestionKind::Checkbox {
                    div { key: "{index}", class: "request-options",
                        label { class: "request-option",
                            Input { r#type: "checkbox", checked: draft.read().is_checked(index), disabled,
                                onchange: move |event: FormEvent| draft.write().set_checked(index, event.checked()) }
                            "Yes"
                        }
                    }
                } else if active_choices {
                    div { key: "{index}", class: "request-options", role: group_role, aria_label: q.question.clone(),
                        for (i, option) in q.options.iter().enumerate() {
                            Button { class: "request-option", r#type: "button", role: option_role,
                                aria_checked: (q.multi_select || !other.read()[index]) && draft.read().selected[index].contains(&i), disabled,
                                onmounted: move |event: MountedEvent| mount_choice.call((i, event.data())),
                                onfocus: move |_| choice_cursor.set(Some(i)),
                                onclick: move |_| {
                                    reveal.set(None);
                                    pick.call((i, true));
                                },
                                span { class: "request-radio", aria_hidden: "true" }
                                span { class: "request-option-copy", span { {option.label.clone()} }
                                    if let Some(description) = &option.description { small { "{description}" } }
                                }
                                if !phone && i < 9 { kbd { "aria-hidden": "true", {(i + 1).to_string()} } }
                            }
                        }
                        if allow_other {
                            Button { class: "request-option", r#type: "button", role: option_role, aria_checked: other.read()[index],
                                disabled, onmounted: move |event: MountedEvent| mount_choice.call((option_count, event.data())),
                                onfocus: move |_| choice_cursor.set(Some(option_count)),
                                onclick: move |_| {
                                    reveal.set(None);
                                    pick.call((option_count, true));
                                },
                                span { class: "request-radio", aria_hidden: "true" }
                                span { class: "request-option-copy", "Something else" }
                                if !phone && option_count < 9 { kbd { "aria-hidden": "true", {(option_count + 1).to_string()} } }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The active question temporarily owns the editor and send slots, leaving the
/// ordinary chat draft mounted and untouched.
#[derive(Clone, PartialEq)]
pub(super) struct ReplyEditor {
    pub(super) question_id: String,
    index: usize,
    question: Question,
    draft: Signal<AnswerDraft>,
    busy: Signal<bool>,
    composing: Signal<bool>,
    pub(super) advance: Callback<()>,
    resolve: Callback<Option<Vec<Vec<String>>>>,
    field: Signal<Option<std::rc::Rc<MountedData>>>,
}

impl ReplyEditor {
    pub(super) fn ready(&self) -> bool {
        !(self.busy)()
            && !(self.composing)()
            && self.draft.read().answer(self.index, &self.question).is_ok()
    }
}

#[component]
pub(super) fn ReplyField(reply: ReplyEditor) -> Element {
    let ReplyEditor {
        index,
        question,
        mut draft,
        busy,
        mut composing,
        advance,
        resolve,
        mut field,
        ..
    } = reply;
    let editable = match question.kind {
        QuestionKind::Choice => question.allow_other,
        QuestionKind::Checkbox => false,
        _ => true,
    };
    rsx! {
        Textarea {
            class: "composer-text-input request-editor",
            rows: "1", maxlength: "500", inputmode: if question.kind == QuestionKind::Number { "decimal" } else { "text" },
            placeholder: "Type your own answer, or leave this blank to use the selected option", aria_label: "Your answer",
            disabled: busy(), readonly: !editable,
            value: if question.kind == QuestionKind::Checkbox { String::new() } else { draft.read().other[index].clone() },
            onmounted: move |event: MountedEvent| field.set(Some(event.data())),
            oninput: move |event: FormEvent| {
                let mut answer = draft.write();
                answer.other[index] = event.value();
            },
            oncompositionstart: move |_| composing.set(true),
            oncompositionend: move |_| composing.set(false),
            onkeydown: move |event: KeyboardEvent| {
                if event.is_auto_repeating() || event.is_composing() || *composing.peek() { return; }
                match event.key() {
                    Key::Enter if event.modifiers().is_empty() => advance.call(()),
                    Key::Escape => resolve.call(None),
                    _ => return,
                }
                event.prevent_default();
                event.stop_propagation();
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_start_from_either_end_and_wrap() {
        assert_eq!(arrow_choice(Key::ArrowDown, None, 4), Some(0));
        assert_eq!(arrow_choice(Key::ArrowUp, None, 4), Some(3));
        assert_eq!(arrow_choice(Key::ArrowRight, Some(1), 4), Some(2));
        assert_eq!(arrow_choice(Key::ArrowDown, Some(3), 4), Some(0));
        assert_eq!(arrow_choice(Key::ArrowLeft, Some(0), 4), Some(3));
        assert_eq!(arrow_choice(Key::ArrowDown, None, 0), None);
    }

    #[test]
    fn number_keys_pick_options_then_other_only_when_offered() {
        assert_eq!(choice_key("1", 2, true), Some(0));
        assert_eq!(choice_key("3", 2, true), Some(2));
        assert_eq!(choice_key("3", 2, false), None);
        assert_eq!(choice_key("9", 8, true), Some(8));
        assert_eq!(choice_key("0", 8, true), None);
    }
}

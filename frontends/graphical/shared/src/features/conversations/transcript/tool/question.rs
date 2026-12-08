//! Inline questions use the same captured chat connection as run controls. One card
//! answers `ask_user` questions and the choices and forms from the `show` tool.
use crate::{
    features::{chat_sessions::state::Key as ChatKey, run_view},
    models::AppState,
    primitives::controls::{Button, Input},
};
use dioxus::prelude::*;
use kanto_contracts::runs::questions::{
    AnswerQuestion, PendingQuestion, QuestionKind, QuestionStatus,
};
use kanto_frontend_shared::conversations::questions::AnswerDraft;

/// A closed question in the transcript: one quiet row per question asked.
/// While it waits, the card above the composer is the only place it shows.
#[component]
pub(super) fn RequestRow(question: PendingQuestion) -> Element {
    let outcome = match question.status {
        QuestionStatus::Pending => return rsx! {},
        QuestionStatus::Answered => "answered",
        QuestionStatus::Dismissed => "dismissed",
        QuestionStatus::Cancelled => "unanswered",
    };
    let answers = question.answers.clone().unwrap_or_default();
    // Like the mock: steps answered before it closed stay answered, the step it
    // closed on gets the one Dismissed or Not answered row, later steps never showed.
    let mut rows = Vec::new();
    for (index, item) in question.questions.iter().enumerate() {
        let picked = answers
            .get(index)
            .map(|picked| picked.join(", "))
            .unwrap_or_default();
        if outcome == "answered" || !picked.is_empty() {
            rows.push((index, "answered", item.question.clone(), picked));
        } else {
            rows.push((index, outcome, item.question.clone(), picked));
            break;
        }
    }
    rsx! {
        for (index, outcome, prompt, picked) in rows {
            div { key: "{index}", class: "asked-row", "data-outcome": outcome,
                svg { view_box: "0 0 24 24", width: "14", height: "14", fill: "none", stroke: "currentColor", stroke_width: "1.75", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
                    if outcome == "answered" { path { d: "M20 6 9 17l-5-5" } } else { path { d: "M5 12h14" } }
                }
                if outcome == "answered" {
                    span { class: "asked-question", "{prompt}" }
                    span { aria_hidden: "true", "·" }
                    span { class: "asked-answer", "{picked}" }
                } else {
                    span { class: "asked-state", if outcome == "dismissed" { "Dismissed" } else { "Not answered" } }
                    span { aria_hidden: "true", "·" }
                    span { class: "asked-question", "{prompt}" }
                }
            }
        }
    }
}

fn chat_key(state: &AppState, question: &PendingQuestion) -> Option<ChatKey> {
    let chat = usize::try_from(question.chat_id)
        .ok()
        .filter(|id| *id > 0)?;
    let key = ChatKey::capture(state, chat)?;
    (state.chat.selected_chat == chat && state.chat_sessions.active_key() == Some(&key))
        .then_some(key)
}

fn edit_draft(
    mut app: Signal<AppState>,
    key: Option<&ChatKey>,
    question: &PendingQuestion,
    edit: impl FnOnce(&mut AnswerDraft),
) {
    if question.status != QuestionStatus::Pending
        || key.is_none()
        || chat_key(&app.peek(), question).as_ref() != key
    {
        return;
    }
    let default = AnswerDraft::new(&question.questions);
    let mut state = app.write();
    let drafts = &mut state.chat.question_drafts;
    let (definition, draft) = drafts
        .entry(question.id.clone())
        .or_insert_with(|| (question.clone(), default.clone()));
    if !definition.same_definition(question) {
        *definition = question.clone();
        *draft = default.clone();
    }
    edit(draft);
    if *draft == default {
        drafts.remove(&question.id);
    }
}

#[component]
pub(crate) fn QuestionCard(
    question: PendingQuestion,
    #[props(default)] title: Option<String>,
) -> Element {
    let mut app = use_context::<Signal<AppState>>();
    let mut answered = use_signal(|| None::<PendingQuestion>);
    let mut submitting = use_signal(|| false);
    let question = answered()
        .filter(|answer| answer.same_definition(&question))
        .unwrap_or(question);
    let pending = question.status == QuestionStatus::Pending;
    let disabled = !pending || submitting();
    let source = run_view::capture(app);
    let state = app.read();
    let key = chat_key(&state, &question);
    let draft = key
        .as_ref()
        .and_then(|_| state.chat.question_drafts.get(&question.id))
        .filter(|(definition, _)| definition.same_definition(&question))
        .map(|(_, draft)| draft.clone())
        .unwrap_or_else(|| AnswerDraft::new(&question.questions));
    drop(state);

    let edit_text = use_callback({
        let question = question.clone();
        let key = key.clone();
        move |(index, value): (usize, String)| {
            edit_draft(app, key.as_ref(), &question, |draft| {
                draft.other[index] = value
            });
        }
    });
    let edit_check = use_callback({
        let question = question.clone();
        let key = key.clone();
        move |(index, checked): (usize, bool)| {
            edit_draft(app, key.as_ref(), &question, |draft| {
                draft.set_checked(index, checked)
            });
        }
    });
    let choose = use_callback({
        let question = question.clone();
        let key = key.clone();
        move |(index, option): (usize, usize)| {
            edit_draft(app, key.as_ref(), &question, |draft| {
                draft.choose(&question.questions, index, option);
            });
        }
    });
    let submit_question = question.clone();
    let submit = EventHandler::new(move |()| {
        if !pending
            || *submitting.peek()
            || key.is_none()
            || chat_key(&app.peek(), &submit_question) != key
            || !source.file_current()
        {
            return;
        }
        let answers = {
            let state = app.peek();
            state
                .chat
                .question_drafts
                .get(&submit_question.id)
                .filter(|(definition, _)| definition.same_definition(&submit_question))
                .map_or_else(
                    || {
                        AnswerDraft::new(&submit_question.questions)
                            .answers(&submit_question.questions)
                    },
                    |(_, draft)| draft.answers(&submit_question.questions),
                )
        };
        let answers = match answers {
            Ok(answers) => answers,
            Err(message) => {
                crate::features::notice::show(app, message);
                return;
            }
        };
        let source = source.clone();
        let question = submit_question.clone();
        let request = AnswerQuestion {
            question_id: question.id.clone(),
            answers,
        };
        submitting.set(true);
        spawn(async move {
            use kanto_client::connection::ClientError;

            let result = async {
                source.revalidate_retained().await?;
                if !source.file_current() {
                    return Err(ClientError::StaleContext);
                }
                let answer = source.owner_endpoint()?.answer_question(request).await?;
                if !answer.same_definition(&question) || answer.status == QuestionStatus::Pending {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(answer)
            }
            .await;
            submitting.set(false);
            if !source.file_current() {
                return;
            }
            match result {
                Ok(question) => {
                    app.write().chat.settle_question(&question);
                    answered.set(Some(question));
                }
                Err(_) => crate::features::notice::show(app, "Couldn't send the answer."),
            }
        });
    });
    rsx! {
        article { class: "tool-message min-w-0 space-y-3 rounded-lg border border-kanto-border p-3", aria_label: "Question from assistant",
            if let Some(title) = title {
                p { class: "text-sm font-medium text-kanto-primary [overflow-wrap:anywhere]", "{title}" }
            }
            for (index, item) in question.questions.iter().enumerate() {
                fieldset { class: "min-w-0 space-y-2 border-0 p-0", disabled,
                    legend { class: if pending { "mb-2 whitespace-pre-wrap text-sm text-kanto-primary [overflow-wrap:anywhere]" } else { "mb-0.5 whitespace-pre-wrap text-xs text-kanto-secondary [overflow-wrap:anywhere]" },
                        if let Some(header) = &item.header {
                            span { class: "mr-2 inline-block rounded bg-kanto-hover px-2 py-1 text-xs text-kanto-secondary", "{header}" }
                        }
                        "{item.question}"
                    }
                    if pending {
                        match item.kind {
                            QuestionKind::Choice => rsx! {
                                for (option_index, option) in item.options.iter().enumerate() {
                                    label { class: "flex min-h-11 cursor-pointer items-start gap-2 rounded-md border border-kanto-border p-2 text-sm text-kanto-primary focus-within:outline-2 focus-within:outline-kanto-accent",
                                        Input {
                                            r#type: if item.multi_select { "checkbox" } else { "radio" },
                                            style: "accent-color:var(--kanto-text-primary);width:16px;height:16px;flex:none;margin:2px 0 0",
                                            name: "question-{question.id}-{index}",
                                            aria_label: option.label.clone(),
                                            checked: draft.other[index].trim().is_empty() && draft.selected[index].contains(&option_index),
                                            disabled,
                                            onchange: move |_| choose.call((index, option_index)),
                                        }
                                        span { class: "min-w-0 whitespace-pre-wrap [overflow-wrap:anywhere]",
                                            "{option.label}"
                                            if let Some(description) = &option.description {
                                                span { class: "block text-xs text-kanto-secondary", "{description}" }
                                            }
                                        }
                                    }
                                }
                                if item.allow_other {
                                    label { class: "block text-sm text-kanto-secondary", "Other"
                                        Input { class: "kanto-field mt-1 w-full", aria_label: format!("Other answer: {}", item.question),
                                            value: draft.other[index].clone(), disabled,
                                            oninput: move |event: FormEvent| edit_text.call((index, event.value())),
                                        }
                                    }
                                }
                            },
                            QuestionKind::Text => rsx! {
                                Input { class: "kanto-field w-full max-[768px]:h-11", aria_label: item.question.clone(), r#type: "text",
                                    value: draft.other[index].clone(), disabled,
                                    oninput: move |event: FormEvent| edit_text.call((index, event.value())),
                                }
                            },
                            QuestionKind::Number => rsx! {
                                Input { class: "kanto-field w-full max-[768px]:h-11", aria_label: item.question.clone(), r#type: "number", step: "any", inputmode: "decimal",
                                    value: draft.other[index].clone(), disabled,
                                    oninput: move |event: FormEvent| edit_text.call((index, event.value())),
                                }
                            },
                            QuestionKind::Checkbox => rsx! {
                                label { class: "flex min-h-11 cursor-pointer items-center gap-2 text-sm text-kanto-primary focus-within:outline-2 focus-within:outline-kanto-accent",
                                    Input { r#type: "checkbox", aria_label: item.question.clone(), checked: draft.is_checked(index), disabled,
                                        onchange: move |event: FormEvent| edit_check.call((index, event.checked())),
                                    }
                                    "Yes"
                                }
                            },
                        }
                    } else if let Some(answers) = question.answers.as_ref().and_then(|answers| answers.get(index)) {
                        p { class: "whitespace-pre-wrap text-sm text-kanto-primary [overflow-wrap:anywhere]", {answers.join(", ")} }
                    }
                }
            }
            if pending {
                Button { r#type: "button", class: "min-h-11 rounded-md bg-kanto-primary px-4 text-kanto-canvas focus-visible:outline-2 focus-visible:outline-kanto-accent", disabled,
                    onclick: move |_| submit.call(()),
                    if submitting() { "Submitting…" } else { "Submit" }
                }
            } else {
                p { class: "text-xs text-kanto-muted", role: "status",
                    if question.status == QuestionStatus::Answered { "Answered" } else { "Question closed." }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_row_shows_one_row_for_each_closed_question() {
        for (status, lead) in [
            (QuestionStatus::Answered, "Which color?"),
            (QuestionStatus::Dismissed, "Dismissed"),
            (QuestionStatus::Cancelled, "Not answered"),
        ] {
            let question: PendingQuestion = serde_json::from_value(serde_json::json!({
                "id":"q", "run_id":"run", "chat_id":1, "tool_call_id":"call", "created_at":1,
                "status":status, "answers": if status == QuestionStatus::Answered { Some(vec![vec!["Green"]]) } else { None },
                "questions":[{"question":"Which color?", "options":[{"label":"Red"},{"label":"Blue"}]}]
            })).unwrap();
            let mut dom = VirtualDom::new_with_props(
                |question: PendingQuestion| rsx! { RequestRow { question } },
                question,
            );
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            assert!(
                html.contains(lead),
                "{status:?}: missing {lead:?} in {html}"
            );
            assert_eq!(html.matches("class=\"asked-row\"").count(), 1, "{html}");
            if status == QuestionStatus::Answered {
                assert!(html.contains("Green"), "{html}");
            }
        }
    }

    #[test]
    fn a_closed_question_keeps_answered_steps_and_one_closing_row() {
        for (answers, expected) in [
            (serde_json::json!(null), vec!["dismissed"]),
            (serde_json::json!([["Red"]]), vec!["answered", "dismissed"]),
        ] {
            let question: PendingQuestion = serde_json::from_value(serde_json::json!({
                "id":"q", "run_id":"run", "chat_id":1, "tool_call_id":"call", "created_at":1,
                "status":QuestionStatus::Dismissed, "answers": answers,
                "questions":[
                    {"question":"Which color?", "options":[{"label":"Red"},{"label":"Blue"}]},
                    {"question":"Which size?", "options":[{"label":"Small"},{"label":"Large"}]},
                    {"question":"Which shop?", "options":[{"label":"Near"},{"label":"Far"}]}
                ]
            }))
            .unwrap();
            let mut dom = VirtualDom::new_with_props(
                |question: PendingQuestion| rsx! { RequestRow { question } },
                question,
            );
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            let outcomes = html
                .match_indices("data-outcome=\"")
                .map(|(at, _)| html[at + 14..].split('"').next().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(outcomes, expected, "{html}");
            assert_eq!(html.matches("Dismissed").count(), 1, "{html}");
            assert!(!html.contains("Which shop?"), "{html}");
        }
    }

    #[test]
    fn a_waiting_question_has_no_transcript_row() {
        let question: PendingQuestion = serde_json::from_value(serde_json::json!({
            "id":"q", "run_id":"run", "chat_id":1, "tool_call_id":"call", "created_at":1,
            "status":QuestionStatus::Pending, "answers": null,
            "questions":[{"question":"Which color?", "options":[{"label":"Red"},{"label":"Blue"}]}]
        }))
        .unwrap();
        let mut dom = VirtualDom::new_with_props(
            |question: PendingQuestion| rsx! { RequestRow { question } },
            question,
        );
        dom.rebuild_in_place();
        assert!(!dioxus::ssr::render(&dom).contains("asked-row"));
    }

    fn render(status: QuestionStatus) -> String {
        let mut dom = VirtualDom::new_with_props(
            |status: QuestionStatus| {
                use_context_provider(|| Signal::new(AppState::default()));
                let question = serde_json::from_value(serde_json::json!({
                "id":"q", "run_id":"run", "chat_id":1, "tool_call_id":"call", "created_at":1,
                "status":status, "answers": if status == QuestionStatus::Answered { Some(vec![vec!["Green"]]) } else { None },
                "questions":[{"question":"Which color?", "header":"Color", "options":[{"label":"Red","description":"Warm"},{"label":"Blue"}]}]
            })).unwrap();
                rsx! { QuestionCard { question } }
            },
            status,
        );
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }
    fn render_form(status: QuestionStatus) -> String {
        let mut dom = VirtualDom::new_with_props(
            |status: QuestionStatus| {
                use_context_provider(|| Signal::new(AppState::default()));
                let question = serde_json::from_value(serde_json::json!({
                "id":"f", "run_id":"run", "chat_id":1, "tool_call_id":"call", "created_at":1,
                "status":status, "answers": if status == QuestionStatus::Answered { Some(vec![vec!["Ada"], vec!["36"], vec!["yes"], vec!["Pro"]]) } else { None },
                "questions":[
                    {"question":"Your name","kind":"text"},
                    {"question":"Your age","kind":"number"},
                    {"question":"Send news","kind":"checkbox"},
                    {"question":"Plan","options":[{"label":"Free"},{"label":"Pro"}],"allow_other":false}
                ]
            })).unwrap();
                rsx! { QuestionCard { question, title: Some("Sign up".to_owned()) } }
            },
            status,
        );
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }
    #[test]
    fn form_card_renders_each_field_kind_and_no_typed_answer_for_a_select() {
        let pending = render_form(QuestionStatus::Pending);
        for text in [
            "Sign up",
            "Your name",
            "type=\"text\"",
            "type=\"number\"",
            "step=\"any\"",
            "Send news",
            "type=\"checkbox\"",
            "Free",
            "type=\"radio\"",
            "Submit",
        ] {
            assert!(pending.contains(text), "{pending}");
        }
        assert!(!pending.contains("Other"), "{pending}");
        let answered = render_form(QuestionStatus::Answered);
        assert!(answered.contains("Ada") && answered.contains("36") && answered.contains("Pro"));
        assert!(!answered.contains("<input") && !answered.contains("Submit"));
    }
    #[test]
    fn question_card_renders_accessible_choices_and_read_only_answer() {
        let pending = render(QuestionStatus::Pending);
        for text in [
            "Which color?",
            "Color",
            "Red",
            "Warm",
            "Blue",
            "Other",
            "Submit",
            "type=\"radio\"",
        ] {
            assert!(pending.contains(text), "{pending}");
        }
        let answered = render(QuestionStatus::Answered);
        assert!(answered.contains("Green") && answered.contains("Answered"));
        assert!(!answered.contains("<input") && !answered.contains("Submit"));
        let cancelled = render(QuestionStatus::Cancelled);
        assert!(cancelled.contains("Question closed."));
        assert!(!cancelled.contains("user stopped"));
        assert!(!cancelled.contains("<input"));
    }
}

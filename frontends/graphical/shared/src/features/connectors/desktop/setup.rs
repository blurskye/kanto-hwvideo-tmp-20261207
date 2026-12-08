//! Add connection: a three-step dialog over the bot's page. Step 2 saves the
//! connection so step 3 can hand out its pairing code.
use super::*;
use crate::features::connectors::state::Pairing;

/// Add connection: tokens, then who answers and how, then people.
#[component]
pub(super) fn ConnectionSetup(app: Signal<AppState>, connections: Connections) -> Element {
    let Some(step) = (connections.step)() else {
        return rsx! {};
    };
    let mut panel = connections.panel;
    let mut step_signal = connections.step;
    let (mut token, mut app_token) = (connections.token, connections.app_token);
    let state = panel.read();
    let Some(editor) = state.editor.clone() else {
        return rsx! {};
    };
    let bots = state.bots.clone();
    let pending = state.pending;
    drop(state);
    let service = editor.draft.service;
    let slack = service == ConnectorService::Slack;
    // A saved connection keeps its tokens; typing new ones replaces them.
    let missing_token = editor.id.is_none()
        && (token().trim().is_empty() || (slack && app_token().trim().is_empty()));
    let (steps, link, placeholder) = match service {
        ConnectorService::Telegram => (
            [
                "Open BotFather",
                "Send /newbot and pick a name",
                "Copy the token it gives you",
            ],
            "https://t.me/BotFather",
            "123456789:AA…",
        ),
        ConnectorService::Discord => (
            [
                "Create an application",
                "Under Bot, reset and copy the token",
                "Invite the bot to your server",
            ],
            "https://discord.com/developers/applications",
            "MTA…",
        ),
        ConnectorService::Slack => (
            [
                "Create an app",
                "Turn on Socket Mode and copy the app token",
                "Install it and copy the bot token",
            ],
            "https://api.slack.com/apps",
            "xoxb-…",
        ),
    };
    let bot_options = bots
        .iter()
        .map(|bot| DropdownOption {
            value: bot.id.clone(),
            label: bot.name.clone(),
        })
        .collect::<Vec<_>>();
    let mention = editor.draft.access.response_mode == ResponseMode::MentionOrDirect;
    let all_messages = service != ConnectorService::Discord;
    let saved = editor.id.clone().map(|id| {
        let handle = panel
            .peek()
            .saved_connection(&id)
            .and_then(|view| view.platform_identity.clone())
            .filter(|handle| !handle.is_empty())
            .unwrap_or_else(|| "the bot".to_owned());
        (id, editor.revision.unwrap_or_default(), handle)
    });
    let footer = rsx! {
        if step > 1 { Button { r#type: "button", class: "sk-btn ghost", disabled: pending, onclick: move |_| step_signal.set(Some(step - 1)), "Back" } }
        span { class: "grow" }
        if step == 1 {
            Button { r#type: "button", class: "sk-btn primary", disabled: missing_token, onclick: move |_| step_signal.set(Some(2)), "Next" }
        } else if step == 2 {
            Button { r#type: "button", class: "sk-btn primary", disabled: pending || editor.draft.bot_id.is_empty(),
                onclick: move |_| connections.save_then(app, 3), if pending { "Saving…" } else { "Next" } }
        } else {
            Button { r#type: "button", class: "sk-btn primary", disabled: pending,
                onclick: move |_| connections.save_then(app, 0), if pending { "Adding…" } else { "Add" } }
        }
    };
    rsx! {
        crate::features::dialogs::SettingsDialog { title: format!("Connect {}", service.label()), subtitle: format!("Step {step} of 3"),
            desktop: true, blocked: pending, footer, on_close: move |_| connections.close(),
            div { class: "sk-form",
                oncompositionstart: move |_| panel.write().activity.composition(true),
                oncompositionend: move |_| panel.write().activity.composition(false),
                if step == 1 {
                    ol { class: "sk-steps",
                        for (index, text) in steps.into_iter().enumerate() {
                            li { key: "{index}",
                                span { class: "sk-step-n", "{index + 1}" }
                                div { class: "sk-step-body",
                                    if index == 0 {
                                        Anchor { class: "cs-link", href: link, target: "_blank", rel: "noopener noreferrer", "{text}" SkIcon { name: "external", size: 12 } }
                                    } else {
                                        span { class: "sk-step-text", "{text}" }
                                    }
                                }
                            }
                        }
                    }
                    if slack {
                        label { class: "sk-field", span { "App token" }
                            Input { class: "sk-input mono", r#type: "password", autocomplete: "new-password", placeholder: "xapp-…", value: app_token(),
                                oninput: move |event: FormEvent| { app_token.set(event.value()); panel.write().activity.edited(); } }
                        }
                    }
                    label { class: "sk-field", span { "Bot token" }
                        Input { class: "sk-input mono", r#type: "password", autocomplete: "new-password", placeholder: placeholder, value: token(),
                            oninput: move |event: FormEvent| { token.set(event.value()); panel.write().activity.edited(); } }
                    }
                } else if step == 2 {
                    div { class: "sk-field", span { "Which bot answers" }
                        Dropdown { aria_label: "Kanto bot", value: editor.draft.bot_id.clone(), options: bot_options,
                            on_change: move |id: String| {
                                let names = panel.peek().bots.iter().map(|bot| (bot.id.clone(), bot.name.clone())).collect::<Vec<_>>();
                                panel.write().edit(|editor| {
                                    let name = |id: &str| names.iter().find(|(bot, _)| bot == id).map(|(_, name)| name.clone());
                                    // The default name follows the bot; a name you typed stays.
                                    if name(&editor.draft.bot_id).is_some_and(|old| editor.draft.label == format!("{old} on {}", editor.draft.service.label())) {
                                        if let Some(new) = name(&id) { editor.draft.label = format!("{new} on {}", editor.draft.service.label()); }
                                    }
                                    editor.draft.bot_id = id;
                                });
                            } }
                    }
                    div { class: "sk-field", span { "Reply to" }
                        div { class: "sk-choices",
                            Button { r#type: "button", class: if mention { "sk-choice on" } else { "sk-choice" }, aria_pressed: mention.to_string(),
                                onclick: move |_| panel.write().edit(|editor| editor.draft.access.response_mode = ResponseMode::MentionOrDirect),
                                strong { "Mentions and DMs" } small { "Quiet in groups" } }
                            Button { r#type: "button", class: if mention { "sk-choice" } else { "sk-choice on" }, aria_pressed: (!mention).to_string(), disabled: !all_messages,
                                onclick: move |_| panel.write().edit(|editor| editor.draft.access.response_mode = ResponseMode::AllPermitted),
                                strong { "Every message" } small { if all_messages { "From allowed people" } else { "Not on {service.label()}" } } }
                        }
                    }
                } else if let Some((id, revision, handle)) = saved {
                    PairStep { key: "{id}", app, connections, id: id.clone(), revision, handle }
                }
            }
        }
    }
}

/// Step 3: the bot's pairing code. Each person who sends it from a chat is
/// added with that chat; Add by hand takes a user ID.
#[component]
fn PairStep(
    app: Signal<AppState>,
    connections: Connections,
    id: String,
    revision: i64,
    handle: String,
) -> Element {
    let mut panel = connections.panel;
    let mut person = connections.person;
    let mut pairing = use_signal(Pairing::default);
    let mut task = use_signal({
        let id = id.clone();
        move || {
            let request = ConnectorRevision {
                id,
                expected_revision: revision,
            };
            controller::pair(app, panel, request, pairing)
        }
    });
    let restart = move |_: MouseEvent| {
        task.peek().cancel();
        pairing.with_mut(|pairing| {
            pairing.code = None;
            pairing.failed = false;
            pairing.expired = false;
        });
        let expected_revision = panel
            .peek()
            .editor
            .as_ref()
            .and_then(|editor| editor.revision)
            .unwrap_or(revision);
        let request = ConnectorRevision {
            id: id.clone(),
            expected_revision,
        };
        task.set(controller::pair(app, panel, request, pairing));
    };
    let state = pairing.read();
    let (code, failed, expired) = (state.code.clone(), state.failed, state.expired);
    let found = state.found.clone();
    drop(state);
    let people = panel
        .read()
        .editor
        .as_ref()
        .map(|editor| senders(&editor.senders))
        .unwrap_or_default()
        .into_iter()
        .map(|sender| {
            let chat = found
                .iter()
                .find(|candidate| candidate.sender_id == sender)
                .map(|candidate| {
                    if candidate.destination.direct {
                        "Direct chat".to_owned()
                    } else {
                        destination_name(&candidate.destination)
                    }
                })
                .unwrap_or_default();
            (sender, chat)
        })
        .collect::<Vec<_>>();
    let pair_line = code.as_ref().map(|code| format!("/pair {code}"));
    rsx! {
        div { class: "sk-field", span { "Send this to {handle} from each chat you want to use" }
            if failed || expired {
                div { class: "sk-copy",
                    span { class: "sk-empty-line grow", if failed { "Couldn't make a code" } else { "This code expired" } }
                    Button { r#type: "button", class: "sk-btn ghost", onclick: restart, "Create a new code" }
                }
            } else if let Some(line) = pair_line {
                div { class: "sk-copy",
                    code { "{line}" }
                    crate::components::shared::copy_button::CopyButton { content: line.clone(), label: "Copy", copied_label: "Copied", show_label: true, class: "sk-btn ghost" }
                }
            } else {
                div { class: "sk-copy", span { class: "sk-empty-line grow", "Making a code…" } }
            }
        }
        if people.is_empty() {
            p { class: "sk-empty", "Waiting for your message…" }
        } else {
            SkCard {
                for (sender, chat) in people {
                    SkRow { key: "{sender}", title: sender.clone(), icon: "users", meta: chat,
                        end: rsx! { Button { r#type: "button", class: "sk-modal-close", aria_label: "Remove {sender}",
                            onclick: {
                                let (sender, found) = (sender.clone(), found.clone());
                                move |_| {
                                    panel.write().edit(|editor| editor.remove_person(&sender, &found));
                                    pairing.write().removed.push(sender.clone());
                                }
                            },
                            SkIcon { name: "x" } } } }
                }
            }
        }
        details { class: "sk-disclosure",
            summary { SkIcon { name: "right" } "Add by hand" }
            Form { onsubmit: move |event: FormEvent| { event.prevent_default(); add_person(connections); },
                div { class: "sk-field", span { "User ID" }
                    span { class: "sk-field-pair",
                        Input { class: "sk-input mono", aria_label: "User ID", value: person(),
                            oninput: move |event: FormEvent| person.set(event.value()) }
                        Button { r#type: "submit", class: "sk-btn", disabled: person().trim().is_empty(), "Add" }
                    }
                }
            }
        }
    }
}

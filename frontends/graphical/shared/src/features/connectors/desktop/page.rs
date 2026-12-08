//! A connection's own page under its bot: General, People & chats, Test, Activity.
use super::*;

/// A connection's own page, drawn over its bot's page.
#[component]
pub(crate) fn ConnectionPage(app: Signal<AppState>, connections: Connections) -> Element {
    let Some(tab) = (connections.tab)() else {
        return rsx! {};
    };
    let mut panel = connections.panel;
    let mut tab_signal = connections.tab;
    let (mut token, mut app_token, mut person) =
        (connections.token, connections.app_token, connections.person);
    let state = panel.read();
    let Some(editor) = state.editor.clone() else {
        return rsx! {};
    };
    let view = editor
        .id
        .as_deref()
        .and_then(|id| state.saved_connection(id))
        .cloned();
    let tab = if view.is_none() && matches!(tab, Tab::Test | Tab::Activity) {
        Tab::General
    } else {
        tab
    };
    let pending = state.pending;
    let composing = state.activity.composing;
    let notice = state.notice.clone();
    let changed = view.as_ref().is_some_and(|view| {
        editor
            .revision
            .is_some_and(|revision| revision < view.definition.revision)
    });
    let bots = state.bots.clone();
    let events = state.events.clone();
    let has_more = state.has_more;
    let test_text = state.test_text.clone();
    let selected = state.selected_destination;
    let delivery = state.test_delivery.clone();
    let test_used = state.test_operation.is_some();
    let confirmation = state.confirmation.clone();
    drop(state);
    let dirty = connections.dirty();
    let service = editor.draft.service;
    let slack = service == ConnectorService::Slack;
    let bot_name = |id: &str| {
        bots.iter()
            .find(|bot| bot.id == id)
            .map_or_else(|| id.to_owned(), |bot| bot.name.clone())
    };
    let bot_label = bot_name(&editor.draft.bot_id);
    let bot_options = bots
        .iter()
        .map(|bot| DropdownOption {
            value: bot.id.clone(),
            label: bot.name.clone(),
        })
        .collect::<Vec<_>>();
    let mention = editor.draft.access.response_mode == ResponseMode::MentionOrDirect;
    let bound = view
        .as_ref()
        .is_some_and(|view| view.binding.connection_id.as_ref() == Some(&view.definition.id));
    let connected = view
        .as_ref()
        .is_some_and(|view| view.status == ConnectorStatus::Connected);
    let people = senders(&editor.senders);
    let (source_label, conversation_label, thread_label) = chat_fields(service);
    let one_field = source_label == conversation_label;
    let destinations = view.as_ref().map_or(&[][..], |view| {
        view.definition.draft.access.destinations.as_slice()
    });
    let destination_options = destinations
        .iter()
        .enumerate()
        .map(|(index, destination)| DropdownOption {
            value: index.to_string(),
            label: destination_name(destination),
        })
        .collect::<Vec<_>>();
    let settled = delivery.as_ref().is_some_and(|delivery| {
        matches!(
            delivery.state,
            DeliveryState::Sent | DeliveryState::Rejected | DeliveryState::Blocked
        )
    });
    let title = if editor.draft.label.trim().is_empty() {
        service.label().to_owned()
    } else {
        editor.draft.label.clone()
    };
    let blocked = pending || composing;
    let footer = {
        let view = view.as_ref();
        rsx! {
            if let Some(view) = view {
                Button { r#type: "button", class: "sk-btn danger", disabled: blocked,
                    onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(super::super::state::Confirm::Lifecycle(view.clone(), LifecycleAction::Remove)) },
                    "Remove" }
                span { class: "grow" }
                if changed {
                    Button { r#type: "button", class: "sk-btn", disabled: blocked,
                        onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(super::super::state::Confirm::Resolve(view.clone())) },
                        "Compare with saved settings" }
                }
                Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| connections.close(), "Cancel" }
                Button { r#type: "button", class: "sk-btn primary", disabled: !dirty || blocked || changed,
                    onclick: move |_| controller::save(app, panel, token, app_token), if pending { "Saving…" } else { "Save" } }
            } else {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| connections.close(), "Discard changes" }
            }
        }
    };
    let body = match (tab, view.as_ref()) {
        (Tab::General, _) => rsx! {
            div { class: "sk-form",
                div { class: "sk-grid",
                    label { class: "sk-field", span { "Name" }
                        Input { class: "sk-input", value: editor.draft.label.clone(),
                            oninput: move |event: FormEvent| panel.write().edit(|editor| editor.draft.label = event.value()) }
                    }
                    div { class: "sk-field", span { "Bot" }
                        Dropdown { aria_label: "Kanto bot", value: editor.draft.bot_id.clone(), options: bot_options,
                            on_change: move |id: String| panel.write().edit(|editor| editor.draft.bot_id = id) }
                    }
                    if slack {
                        label { class: "sk-field", span { "Replace app token" }
                            Input { class: "sk-input mono", r#type: "password", autocomplete: "new-password", placeholder: "Saved", value: app_token(),
                                oninput: move |event: FormEvent| { app_token.set(event.value()); panel.write().activity.edited(); } }
                        }
                    }
                    label { class: "sk-field", span { "Replace bot token" }
                        Input { class: "sk-input mono", r#type: "password", autocomplete: "new-password", placeholder: "Saved", value: token(),
                            oninput: move |event: FormEvent| { token.set(event.value()); panel.write().activity.edited(); } }
                    }
                }
                div { class: "sk-field", span { "Reply to" }
                    div { class: "sk-seg", role: "group", aria_label: "Reply to",
                        Button { r#type: "button", class: if mention { "on" } else { "" }, aria_pressed: mention.to_string(),
                            onclick: move |_| panel.write().edit(|editor| editor.draft.access.response_mode = ResponseMode::MentionOrDirect), "Mentions and DMs" }
                        Button { r#type: "button", class: if mention { "" } else { "on" }, aria_pressed: (!mention).to_string(), disabled: service == ConnectorService::Discord,
                            onclick: move |_| panel.write().edit(|editor| editor.draft.access.response_mode = ResponseMode::AllPermitted), "Every message" }
                    }
                }
                div { class: "sk-toolbar",
                    if let Some(view) = view.as_ref() {
                        Button { r#type: "button", class: "sk-btn", disabled: dirty || blocked,
                            onclick: { let view = view.clone(); move |_| controller::check(app, panel, view.clone()) }, "Check connection" }
                        Button { r#type: "button", class: "sk-btn", disabled: dirty || blocked,
                            onclick: { let view = view.clone(); move |_| controller::lifecycle(app, panel, view.clone(), if connected { LifecycleAction::Pause } else { LifecycleAction::Reconnect }) },
                            if connected { "Pause" } else { "Reconnect" } }
                        if connected {
                            Button { r#type: "button", class: "sk-btn", disabled: dirty || blocked,
                                onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(super::super::state::Confirm::Lifecycle(view.clone(), LifecycleAction::Disconnect)) }, "Disconnect" }
                        }
                        if !bound {
                            Button { r#type: "button", class: "sk-btn", disabled: dirty || blocked,
                                onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(super::super::state::Confirm::Bind(view.clone())) }, "Use for {bot_label}" }
                        }
                    }
                    if let Some(notice) = notice { span { class: "sk-note", role: "status", "{notice}" } }
                }
            }
            SkSection { title: "Actions",
                SkCard {
                    for (action, label) in [(ConnectorAction::ReceiveText, "Receive text"), (ConnectorAction::SendText, "Send text"), (ConnectorAction::ReplyInThread, "Reply in the permitted thread")] {
                        SkRow { key: "{label}", title: label,
                            end: rsx! { SkSwitch { label, value: editor.draft.access.actions.contains(&action),
                                on_change: move |on: bool| panel.write().edit(|editor| {
                                    editor.draft.access.actions.retain(|entry| entry != &action);
                                    if on { editor.draft.access.actions.push(action); }
                                }) } } }
                    }
                }
            }
        },
        (Tab::People, view) => rsx! {
            SkSection { title: "People",
                SkCard {
                    for sender in people.clone() {
                        SkRow { key: "{sender}", title: sender.clone(), icon: "users",
                            end: rsx! { Button { r#type: "button", class: "sk-modal-close", aria_label: "Remove {sender}",
                                onclick: { let sender = sender.clone(); move |_| panel.write().edit(|editor| editor.senders = senders(&editor.senders).into_iter().filter(|row| row != &sender).collect::<Vec<_>>().join("\n")) },
                                SkIcon { name: "x" } } } }
                    }
                    if people.is_empty() { div { class: "sk-empty", "No people" } }
                }
                Form { class: "sk-toolbar conn-add",
                    onsubmit: move |event: FormEvent| { event.prevent_default(); add_person(connections); },
                    Input { class: "sk-input mono", aria_label: "User ID", placeholder: "User ID", value: person(),
                        oninput: move |event: FormEvent| person.set(event.value()) }
                    Button { r#type: "submit", class: "sk-btn", disabled: person().trim().is_empty(), "Add" }
                }
            }
            SkSection { title: "Chats",
                actions: rsx! { Button { r#type: "button", class: "sk-btn",
                    onclick: move |_| panel.write().edit(|editor| editor.draft.access.destinations.push(ExternalDestination { source_id: String::new(), conversation_id: String::new(), thread_id: None, direct: false })),
                    SkIcon { name: "plus" } "Add chat" } },
                if editor.draft.access.destinations.is_empty() {
                    div { class: "sk-card sk-empty", "No chats" }
                } else {
                    div { class: "sk-form",
                        for (index, destination) in editor.draft.access.destinations.clone().into_iter().enumerate() {
                            div { key: "{index}", class: "conn-chat",
                                if index > 0 { hr { class: "sk-divider" } }
                                div { class: "sk-grid",
                                    if !one_field {
                                        label { class: "sk-field", span { "{source_label}" }
                                            Input { class: "sk-input mono", value: destination.source_id.clone(),
                                                oninput: move |event: FormEvent| edit_chat(panel, index, |chat| chat.source_id = event.value()) }
                                        }
                                    }
                                    label { class: "sk-field", span { "{conversation_label}" }
                                        Input { class: "sk-input mono", value: destination.conversation_id.clone(),
                                            oninput: move |event: FormEvent| edit_chat(panel, index, |chat| {
                                                chat.conversation_id = event.value();
                                                if one_field { chat.source_id = event.value(); }
                                            }) }
                                    }
                                    label { class: "sk-field", span { "{thread_label}" }
                                        Input { class: "sk-input mono", placeholder: "Optional", value: destination.thread_id.clone().unwrap_or_default(),
                                            oninput: move |event: FormEvent| edit_chat(panel, index, |chat| chat.thread_id = (!event.value().is_empty()).then(|| event.value())) }
                                    }
                                }
                                div { class: "sk-toolbar conn-chat-foot",
                                    span { class: "sk-inline", span { "Direct chat" }
                                        SkSwitch { label: "Direct chat", value: destination.direct,
                                            on_change: move |on: bool| edit_chat(panel, index, |chat| chat.direct = on) }
                                    }
                                    Button { r#type: "button", class: "sk-btn danger",
                                        onclick: move |_| panel.write().edit(|editor| if index < editor.draft.access.destinations.len() { editor.draft.access.destinations.remove(index); }), "Remove" }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(view) = view {
                grants::SenderGrants { app, view: view.clone(), active: !blocked && !dirty }
            }
        },
        (Tab::Test, Some(view)) => rsx! {
            if destinations.is_empty() {
                div { class: "sk-empty", "No chats" }
            } else {
                div { class: "sk-form",
                    div { class: "sk-field", span { "Send to" }
                        Dropdown { aria_label: "Test message destination", value: selected.to_string(), options: destination_options,
                            on_change: move |value: String| if let Ok(index) = value.parse::<usize>() { panel.write().selected_destination = index; } }
                    }
                    label { class: "sk-field", span { "Message" }
                        Textarea { class: "sk-input", rows: "3", aria_label: "Test message text", value: test_text.clone(),
                            oninput: move |event: FormEvent| panel.with_mut(|state| {
                                // A settled message can be followed by a new one.
                                if state.test_delivery.as_ref().is_some_and(|delivery| matches!(delivery.state, DeliveryState::Sent | DeliveryState::Rejected | DeliveryState::Blocked)) {
                                    state.test_operation = None;
                                    state.test_delivery = None;
                                    state.test_source = None;
                                }
                                state.test_text = event.value();
                            }) }
                    }
                    div { class: "sk-toolbar",
                        Button { r#type: "button", class: "sk-btn primary",
                            disabled: dirty || blocked || test_text.trim().is_empty() || test_used || !bound || !connected,
                            onclick: { let view = view.clone(); move |_| controller::review_test(app, panel, &view, selected, &test_text) },
                            SkIcon { name: "send", size: 13 } "Send" }
                        if let Some(delivery) = delivery.as_ref().filter(|_| settled) {
                            span { class: "sk-note", role: "status",
                                if delivery.state == DeliveryState::Sent { "Sent. Check the chat." } else { "{delivery.explanation}" } }
                        } else if test_used {
                            span { class: "sk-note", role: "status", "Not confirmed yet. It won't be sent again." }
                            Button { r#type: "button", class: "sk-btn ghost", disabled: pending, onclick: move |_| controller::inspect_test(app, panel), "Check again" }
                        }
                    }
                }
            }
        },
        (Tab::Activity, Some(view)) => rsx! {
            if events.is_empty() {
                if pending { crate::components::shared::loading::Loading { label: "Loading" } } else { div { class: "sk-empty", "No activity" } }
            } else {
                div {
                    div { class: "sk-card",
                        for event in events {
                            SkRow { key: "{event.sequence}", title: if event.explanation.is_empty() { event.kind.clone() } else { event.explanation.clone() } }
                        }
                    }
                }
            }
            Button { r#type: "button", class: "sk-btn ghost conn-more", disabled: pending,
                onclick: { let id = view.definition.id.clone(); move |_| controller::activity(app, panel, id.clone()) },
                if has_more { "Show more" } else { "Refresh activity" } }
        },
        (_, None) => rsx! {},
    };
    let activity_id = view.as_ref().map(|view| view.definition.id.clone());
    rsx! {
        SubDetailPage { title, footer, on_close: move |_| connections.close(),
            if view.is_none() {
                p { class: "sk-alert", role: "status", "This connection is no longer available. Your edits were kept." }
            }
            div { class: "sk-tabs", role: "tablist",
                for (each, label) in TABS {
                    Button { key: "{label}", r#type: "button", role: "tab", class: if each == tab { "on" } else { "" }, aria_selected: (each == tab).to_string(),
                        disabled: view.is_none() && matches!(each, Tab::Test | Tab::Activity),
                        onclick: {
                            let id = activity_id.clone();
                            move |_| {
                                tab_signal.set(Some(each));
                                if each == Tab::Activity && panel.peek().events.is_empty() {
                                    if let Some(id) = &id {
                                        controller::activity(app, panel, id.clone());
                                    }
                                }
                            }
                        },
                        "{label}" }
                }
            }
            div { class: "conn-tab",
                oncompositionstart: move |_| panel.write().activity.composition(true),
                oncompositionend: move |_| panel.write().activity.composition(false),
                {body}
            }
        }
        if let Some(confirmation) = confirmation.filter(|_| view.is_some()) {
            {confirm_dialog(app, connections, confirmation, &editor, &bot_label)}
        }
    }
}

fn confirm_dialog(
    app: Signal<AppState>,
    connections: Connections,
    confirmation: super::super::state::Confirm,
    editor: &super::super::state::Editor,
    bot: &str,
) -> Element {
    use super::super::state::Confirm;
    let mut panel = connections.panel;
    let label = &editor.draft.label;
    let test_id = confirmation.test_id().map(str::to_owned);
    let (title, description, action) = match &confirmation {
        Confirm::Lifecycle(_, LifecycleAction::Remove) => (
            "Remove this connection?".to_owned(),
            format!("{label} stops receiving messages and its token is deleted."),
            "Remove",
        ),
        Confirm::Lifecycle(_, _) => (
            format!("Disconnect {label}?"),
            "It stops receiving messages until you reconnect it.".to_owned(),
            "Disconnect",
        ),
        Confirm::Bind(_) => (
            format!("Use this for {bot}?"),
            "Its other connections stop. Replies to old messages stay where they were.".to_owned(),
            "Switch",
        ),
        Confirm::Test(request) => (
            "Send a test message?".to_owned(),
            super::super::test_description(request),
            "Send",
        ),
        Confirm::Resolve(view) => (
            "Compare connector changes".to_owned(),
            super::super::compare_description(view, Some(editor)),
            "Keep my edits on the new version",
        ),
        Confirm::Select(_) | Confirm::New(_) => (
            "Discard changes?".to_owned(),
            "Your changes to this connection are lost.".to_owned(),
            "Discard",
        ),
    };
    rsx! {
        crate::features::dialogs::ConfirmSettingsActionDialog { title, description, action: action.to_owned(),
            multiline: matches!(&confirmation, Confirm::Test(_) | Confirm::Resolve(_)),
            on_cancel: move |_| panel.write().confirmation = None,
            on_confirm: move |_| controller::confirm(app, panel, connections.token, connections.app_token, test_id.as_deref()) }
    }
}

//! Reusable selected-machine connector list/editor/activity. Kept mounted by
//! Settings; refresh never replaces an unsaved draft or remounts text controls.
mod controller;
pub(crate) mod desktop;
mod grants;
mod state;
use crate::components::mobile::settings::PhoneConnectorServices;
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Fieldset, Input, Section, Select, Textarea},
};
use dioxus::prelude::*;
use kanto_contracts::connectors::*;
use kanto_frontend_shared::presentation::connectors::status_label;
use state::*;
const CONTROL: &str = "min-h-11 rounded border border-kanto-border bg-kanto-input px-3 text-sm text-kanto-primary focus-visible:outline-2 focus-visible:outline-kanto-accent";
const ACTION: &str = "kanto-button";

#[component]
pub(crate) fn ConnectorsSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
) -> Element {
    let mut panel = use_signal(PanelState::default);
    let mut editor_open = use_signal(|| false);
    // Protected input memory only. Never part of PanelState/Debug/cache/AppState.
    let mut token = use_signal(String::new);
    let mut app_token = use_signal(String::new);
    let context = use_memo(move || {
        let state = app.read();
        (
            state.auth.binding.clone(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
        )
    });
    use_effect(move || {
        let _ = context();
        panel.with_mut(|state| {
            state.loaded = false;
            state.loading = false;
            state.refresh_again = false;
            state.confirmation = None;
            state.pending = false;
            state.items.clear();
            state.bots.clear();
            state.generation = state.generation.wrapping_add(1);
        });
    });
    use_effect(use_reactive!(|active| {
        let _ = context();
        if active && !panel.peek().loaded && !panel.peek().loading {
            controller::refresh(app, panel);
        }
    }));
    let state = panel.read();
    let items = state.items.clone();
    let editor = state.editor.clone();
    let bots = state.bots.clone();
    let pending = state.pending;
    let composing = state.activity.composing;
    let retired = editor.as_ref().is_some_and(|e| {
        items.iter().any(|v| {
            Some(&v.definition.id) == e.id.as_ref() && v.status == ConnectorStatus::Retired
        })
    });
    let blocked = !active || pending || retired || !state.editor_current();
    let error = state.error.clone();
    let notice = state.notice.clone();
    let confirmation = state.confirmation.clone();
    let view = editor.as_ref().and_then(|e| {
        items
            .iter()
            .find(|v| Some(&v.definition.id) == e.id.as_ref())
            .cloned()
    });
    let events = state.events.clone();
    let loaded = state.loaded;
    let loading = state.loading;
    let dirty = state.dirty() || !token().is_empty() || !app_token().is_empty();
    let test_text = state.test_text.clone();
    let selected_destination = state.selected_destination;
    let test_used = state.test_operation.is_some();
    drop(state);
    rsx! {
        Section { class: "space-y-4", aria_label: "Connectors", inert: (!active).then_some("true"),
            Section { class: "phone-settings-section", aria_label: "Add a connection",
                h2 { "Add a connection" }
                PhoneConnectorServices { disabled: !active || pending || composing,
                    on_select: move |service| {
                        editor_open.set(true);
                        new_connection(app, panel, token, app_token, service);
                    }
                }
            }
            if !editor_open() && editor.is_some() {
                Button { class: ACTION, onclick: move |_| editor_open.set(true), "Continue editing" }
            }
            if error.is_some() { Button { class: ACTION, disabled: !active || loading || pending, onclick: move |_| controller::refresh(app, panel), "Retry" } }
            if !loaded && !loading { p { "Connector status is unavailable." } }
            if let Some(error) = error { p { role: "alert", class: "text-sm text-kanto-danger", "{error}" } }
            if let Some(notice) = notice { p { role: "status", class: "text-sm text-kanto-secondary", "{notice}" } }
            for item in items {
                { let select_item = item.clone(); rsx! {
                    Button { key: "{item.definition.id}", class: "phone-connector-connection", disabled: !active || pending || composing,
                        onclick: move |_| { editor_open.set(true); select(app, panel, token, app_token, Some(select_item.clone())); },
                        span {
                            strong { "{item.definition.draft.label}" }
                            small { "{item.definition.draft.service.label()}" }
                        }
                        if item.status != ConnectorStatus::Connected {
                            small { "{status_label(item.status)}" }
                        }
                        crate::features::settings_controls::SettingsChevronIcon {}
                    }
                } }
            }
            if editor_open() {
            if let Some(editor) = editor {
                PhoneConnectorEditor {
                    title: if editor.id.is_some() { "Connection & access".to_owned() } else { "Add connection".to_owned() },
                    blocked: pending || composing, on_close: move |_| editor_open.set(false),
                if let Some(notice) = panel.read().notice.clone() { p { role: "status", "{notice}" } }
                Button { class: ACTION, disabled: !active || loading || pending, onclick: move |_| controller::refresh(app, panel), "Refresh" }
                if !panel.read().editor_current() { p { role: "status", "This draft is from another machine or session. Discard it to edit here." } }
                Fieldset { class: "settings-connector-form space-y-3 border-0 p-0", disabled: blocked, oncompositionstart: move |_| panel.write().activity.composition(true), oncompositionend: move |_| panel.write().activity.composition(false),
                    legend { class: "text-base font-semibold", if editor.id.is_some() { "Connection & access" } else { "Add connection" } }
                    label { class: "flex flex-col gap-1", "Service"
                        Select { class: CONTROL, value: editor.draft.service.key(), disabled: editor.id.is_some(), onchange: move |event: FormEvent| {
                            let service = match event.value().as_str() { "telegram" => ConnectorService::Telegram, "slack" => ConnectorService::Slack, _ => ConnectorService::Discord };
                            // A token typed for one service must never be sent to another service.
                            if panel.peek().editor.as_ref().is_some_and(|e| e.draft.service != service) { token.set(String::new()); app_token.set(String::new()); }
                            panel.write().edit(|e| e.draft.service = service);
                        },
                            option { value: "discord", "Discord" } option { value: "telegram", "Telegram" } option { value: "slack", "Slack" }
                        }
                    }
                    label { class: "flex flex-col gap-1", "Connection label"
                        Input { class: CONTROL, value: editor.draft.label, oninput: move |event: FormEvent| panel.write().edit(|e| e.draft.label = event.value()), oncompositionstart: move |_| panel.write().activity.composition(true), oncompositionend: move |_| panel.write().activity.composition(false) }
                    }
                    label { class: "flex flex-col gap-1", "Kanto bot"
                        Select { class: CONTROL, value: editor.draft.bot_id.clone(), onchange: move |event: FormEvent| panel.write().edit(|e| e.draft.bot_id = event.value()),
                            option { value: "", "Choose a bot" }
                            for bot in bots { option { key: "{bot.id}", value: bot.id.clone(), "{bot.name}" } }
                        }
                    }
                    label { class: "flex flex-col gap-1", if editor.id.is_some() { "Replace bot token (empty keeps existing)" } else { "Protected bot token" }
                        Input { class: CONTROL, r#type: "password", autocomplete: "new-password", value: token(), oninput: move |event: FormEvent| { token.set(event.value()); panel.write().activity.edited(); }, oncompositionstart: move |_| panel.write().activity.composition(true), oncompositionend: move |_| panel.write().activity.composition(false) }
                    }
                    if editor.draft.service == ConnectorService::Slack {
                        label { class: "flex flex-col gap-1", "Slack app token (connections:write)"
                            Input { class: CONTROL, r#type: "password", autocomplete: "new-password", value: app_token(), oninput: move |event: FormEvent| { app_token.set(event.value()); panel.write().activity.edited(); } }
                        }
                    }
                    p { class: "text-xs text-kanto-secondary", "Tokens are never shown after saving. Empty sender or destination lists block everything." }
                    AccessEditor { panel, access: editor.draft.access.clone(), senders: editor.senders }
                    Div { class: "flex flex-wrap gap-2",
                        Button { class: ACTION, disabled: !dirty, onclick: move |_| { let baseline = panel.peek().baseline.clone(); if let Some(baseline) = baseline { panel.write().editor = Some(baseline); panel.write().activity.edited(); token.set(String::new()); app_token.set(String::new()); } }, "Discard changes" }
                        Button { class: ACTION, disabled: !dirty || blocked || composing, onclick: move |_| controller::save(app, panel, token, app_token), "Save connection" }
                    }
                }
                if let Some(view) = view {
                    p { class: "text-sm text-kanto-secondary", "{view.explanation}" }
                    grants::SenderGrants { app, view: view.clone(), active: active && !blocked && !dirty }
                    if panel.read().editor.as_ref().is_some_and(|e| e.revision!=Some(view.definition.revision)) {
                        Button { class: ACTION, disabled: blocked || composing, onclick: { let view=view.clone(); move |_| panel.write().confirmation=Some(Confirm::Resolve(view.clone())) }, "Compare with saved settings" }
                    }
                    Div { class: "flex flex-wrap gap-2",
                        Button { class: ACTION, disabled: blocked || dirty, onclick: { let view = view.clone(); move |_| controller::check(app, panel, view.clone()) }, "Test connection" }
                        Button { class: ACTION, disabled: blocked || dirty, onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(Confirm::Bind(view.clone())) }, "Switch this bot to this connection" }
                        Button { class: ACTION, disabled: blocked || dirty, onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(Confirm::Lifecycle(view.clone(), LifecycleAction::Reconnect)) }, "Reconnect" }
                        Button { class: ACTION, disabled: blocked, onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(Confirm::Lifecycle(view.clone(), LifecycleAction::Pause)) }, "Pause" }
                        Button { class: ACTION, disabled: blocked, onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(Confirm::Lifecycle(view.clone(), LifecycleAction::Disconnect)) }, "Disconnect" }
                        Button { class: ACTION, disabled: blocked, onclick: { let view = view.clone(); move |_| panel.write().confirmation = Some(Confirm::Lifecycle(view.clone(), LifecycleAction::Remove)) }, "Remove" }
                    }
                    Fieldset { class: "space-y-2 border-0 p-0", disabled: blocked || dirty || test_used,
                        legend { "Send a test message" }
                        p { class: "text-xs text-kanto-secondary", "Sends one test message to the selected destination." }
                        Select { class: CONTROL, aria_label: "Test message destination", value: "{selected_destination}", onchange: move |event: FormEvent| { if let Ok(index) = event.value().parse::<usize>() { panel.write().selected_destination = index; } },
                            for (index, dest) in view.definition.draft.access.destinations.iter().enumerate() { option { value: "{index}", "{dest.source_id} / {dest.conversation_id} / {dest.thread_id:?}" } }
                        }
                        Textarea { class: "min-h-24 w-full rounded border border-kanto-border bg-kanto-input p-3 text-sm", aria_label: "External test message text", value: test_text.clone(), oninput: move |event: FormEvent| { panel.write().test_text = event.value(); }, oncompositionstart: move |_| panel.write().activity.composition(true), oncompositionend: move |_| panel.write().activity.composition(false) }
                        Button { class: ACTION, disabled: composing || test_text.trim().is_empty() || view.binding.connection_id.as_ref() != Some(&view.definition.id), onclick: { let view = view.clone(); move |_| controller::review_test(app, panel, &view, selected_destination, &test_text) }, "Review & send test message" }
                    }
                    if test_used {
                        p { role: "status", class: "text-sm text-kanto-secondary",
                            if let Some(delivery) = panel.read().test_delivery.as_ref() { "Test message {delivery.state:?}: {delivery.explanation}" }
                            else { "The message may not have been sent; reload its status to find out." }
                        }
                        Button { class: ACTION, disabled: !active || pending, onclick: move |_| controller::inspect_test(app,panel), "Reload message status" }
                        Button { class: ACTION, disabled: blocked || !panel.read().test_delivery.as_ref().is_some_and(|d| matches!(d.state,DeliveryState::Sent|DeliveryState::Rejected|DeliveryState::Blocked)), onclick: move |_| {
                            panel.write().test_operation = None; panel.write().test_delivery = None; panel.write().test_source = None; panel.write().test_text.clear();
                        }, "New test message" }
                    }
                    Div { class: "space-y-2",
                        Button { class: ACTION, disabled: !active || pending, onclick: { let id = view.definition.id.clone(); move |_| controller::activity(app, panel, id.clone()) }, if panel.read().has_more { "More activity" } else { "Refresh activity" } }
                        for event in events { p { key: "{event.sequence}", class: "border-b border-kanto-border py-2 text-sm", "{event.at} · {event.kind} · {event.explanation}" } }
                    }
                }
            }
            }
            details { class: "text-sm text-kanto-secondary",
                summary { "Support & permissions" }
                p { "Discord: mentions and DMs. Telegram: groups and forum topics. Slack: Socket Mode with app and bot tokens." }
                p { "Incoming work needs sender permissions: a model, a project when needed, allowed tools and usage limits. Connecting alone does not allow work." }
                p { "Attachments and role-based sender lists aren't supported yet." }
            }
            }
        }
        if active {
            crate::primitives::motion::Presented { open: confirmation.is_some(),
                if let Some(confirmation) = confirmation {
                    crate::features::dialogs::ConfirmSettingsActionDialog {
                        title: match &confirmation { Confirm::Resolve(_) => "Compare connector changes", Confirm::Select(_) | Confirm::New(_) => "Discard connector edits?",  Confirm::Bind(_) => "Switch the bot's external connection?", Confirm::Test(_) => "Send an external test message?", Confirm::Lifecycle(_, LifecycleAction::Remove) => "Remove this connection and its saved tokens?", Confirm::Lifecycle(_, _) => "Change external connection lifecycle?" }.to_owned(),
                        description: match &confirmation { Confirm::Resolve(view) => compare_description(view, panel.read().editor.as_ref()), Confirm::Select(_) | Confirm::New(_) => "Your connector edits and entered tokens will be discarded.".to_owned(), Confirm::Test(request) => test_description(request), Confirm::Bind(view) => format!("Bot {} will use {} only. Its previous connection is removed.", view.definition.draft.bot_id, view.definition.draft.label), Confirm::Lifecycle(view, _) => format!("Applies to {} on the selected machine. Running work isn't stopped.", view.definition.draft.label) },
                        multiline: matches!(&confirmation, Confirm::Test(_) | Confirm::Resolve(_)),
                        action: match &confirmation { Confirm::Resolve(_) => "Keep my edits on the new version", Confirm::Test(_) => "Send externally", Confirm::Select(_) | Confirm::New(_) => "Discard edits", _ => "Confirm change" }.to_owned(),
                        on_cancel: move |_| panel.write().confirmation = None,
                        on_confirm: { let test_id = confirmation.test_id().map(str::to_owned); move |_| controller::confirm(app, panel, token, app_token, test_id.as_deref()) },
                    }
                }
            }
        }
    }
}
fn new_connection(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    mut token: Signal<String>,
    mut app_token: Signal<String>,
    service: ConnectorService,
) {
    if panel.peek().dirty()
        || !token.peek().is_empty()
        || !app_token.peek().is_empty()
        || (!panel.peek().test_text.is_empty() && panel.peek().test_operation.is_none())
    {
        panel.write().confirmation = Some(Confirm::New(service));
    } else {
        panel
            .write()
            .new_connection(service, crate::features::run_view::capture(app));
        token.set(String::new());
        app_token.set(String::new());
    }
}

#[component]
fn PhoneConnectorEditor(
    title: String,
    blocked: bool,
    on_close: EventHandler<()>,
    children: Element,
) -> Element {
    rsx! {
        Div { class: "phone-connector-backdrop", onclick: move |_| if !blocked { on_close.call(()); },
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default(); event.stop_propagation(); if !blocked { on_close.call(()); }
            },
            Section { class: "kanto-dialog phone-connector-editor", role: "dialog", aria_modal: "true", aria_label: title.clone(),
                onclick: move |event: MouseEvent| event.stop_propagation(),
                Div { class: "phone-connector-head",
                    h2 { "{title}" }
                    Button { class: "settings-release-action", autofocus: true, disabled: blocked, onclick: move |_| on_close.call(()), "Close" }
                }
                {children}
            }
        }
    }
}

fn destination_scope(destination: &ExternalDestination) -> String {
    let kind = if destination.direct {
        "direct"
    } else {
        "not direct"
    };
    let thread = destination.thread_id.as_deref().unwrap_or("None");
    format!(
        "source {}, chat {}, thread {} ({kind})",
        destination.source_id, destination.conversation_id, thread
    )
}

fn test_description(request: &TestConnectorMessage) -> String {
    let destination = destination_scope(&request.destination);
    format!("Send to {destination}:\n\n{}", request.text)
}

fn compare_description(view: &ConnectorView, editor: Option<&Editor>) -> String {
    let saved = serde_json::to_string_pretty(&view.definition.draft)
        .unwrap_or_else(|_| "Saved settings unavailable.".into());
    let draft = editor
        .and_then(|editor| serde_json::to_string_pretty(&editor.request_draft()).ok())
        .unwrap_or_else(|| "Draft unavailable.".into());
    format!(
        "Saved (version {}): {saved}\n\nYours: {draft}\n\nCheck every access change before keeping your edits.",
        view.definition.revision
    )
}

fn select(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    mut token: Signal<String>,
    mut app_token: Signal<String>,
    view: Option<ConnectorView>,
) {
    if panel.peek().dirty()
        || (!panel.peek().test_text.is_empty() && panel.peek().test_operation.is_none())
        || !token.peek().is_empty()
        || !app_token.peek().is_empty()
    {
        panel.write().confirmation = Some(Confirm::Select(view));
    } else {
        panel
            .write()
            .select(view, crate::features::run_view::capture(app));
        token.set(String::new());
        app_token.set(String::new());
    }
}
#[component]
fn AccessEditor(
    mut panel: Signal<PanelState>,
    access: ConnectorAccess,
    senders: String,
) -> Element {
    rsx! {
        label { class: "flex flex-col gap-1", "Permitted sender IDs (one per line)"
            Textarea { class: "min-h-24 w-full rounded border border-kanto-border bg-kanto-input p-3 text-sm", value: senders, oninput: move |event: FormEvent| panel.write().edit(|e| e.senders = event.value()), oncompositionstart: move |_| panel.write().activity.composition(true), oncompositionend: move |_| panel.write().activity.composition(false) }
        }
        for (index, destination) in access.destinations.iter().enumerate() {
            Div { key: "{index}", class: "grid gap-2 border-b border-kanto-border py-2",
                label { "Source / workspace / guild ID" Input { class: CONTROL, value: destination.source_id.clone(), oninput: move |event: FormEvent| panel.write().edit(|e| e.draft.access.destinations[index].source_id = event.value()) } }
                label { "Conversation / channel / chat ID" Input { class: CONTROL, value: destination.conversation_id.clone(), oninput: move |event: FormEvent| panel.write().edit(|e| e.draft.access.destinations[index].conversation_id = event.value()) } }
                label { "Optional thread or forum topic ID" Input { class: CONTROL, value: destination.thread_id.clone().unwrap_or_default(), oninput: move |event: FormEvent| panel.write().edit(|e| e.draft.access.destinations[index].thread_id = (!event.value().is_empty()).then(|| event.value())) } }
                label { Input { r#type: "checkbox", checked: destination.direct, onchange: move |event: FormEvent| panel.write().edit(|e| e.draft.access.destinations[index].direct = event.checked()) } " Direct message" }
                Button { class: ACTION, onclick: move |_| panel.write().edit(|e| { e.draft.access.destinations.remove(index); }), "Remove destination" }
            }
        }
        Button { class: ACTION, onclick: move |_| panel.write().edit(|e| e.draft.access.destinations.push(ExternalDestination { source_id: String::new(), conversation_id: String::new(), thread_id: None, direct: false })), "Add allowed destination" }
        for (action, label) in [(ConnectorAction::ReceiveText, "Receive text"), (ConnectorAction::SendText, "Send text"), (ConnectorAction::ReplyInThread, "Reply in the allowed thread")] {
            label { class: "flex min-h-11 items-center gap-2", Input { r#type: "checkbox", checked: access.actions.contains(&action), onchange: move |event: FormEvent| panel.write().edit(|e| { e.draft.access.actions.retain(|a| a != &action); if event.checked() { e.draft.access.actions.push(action); } }) } "{label}" }
        }
        ResponseEditor { panel, access }
        p { class: "text-xs text-kanto-secondary", "List exact sender IDs. Roles aren't supported yet." }
    }
}

#[component]
fn ResponseEditor(mut panel: Signal<PanelState>, access: ConnectorAccess) -> Element {
    rsx! {
        label { class: "flex flex-col gap-1", "Response policy"
            Select { class: CONTROL, value: if access.response_mode == ResponseMode::MentionOrDirect { "mention" } else { "all" }, onchange: move |event: FormEvent| panel.write().edit(|e| e.draft.access.response_mode = if event.value() == "all" { ResponseMode::AllPermitted } else { ResponseMode::MentionOrDirect }),
                option { value: "mention", "Mention / reply to bot / direct message" }
                option { value: "all", disabled: panel.read().editor.as_ref().is_some_and(|e| e.draft.service == ConnectorService::Discord), "All allowed messages (not on Discord)" }
            }
        }
    }
}

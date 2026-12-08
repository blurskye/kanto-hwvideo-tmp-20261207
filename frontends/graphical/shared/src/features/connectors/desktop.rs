//! Wide layout: one bot's chat connections on its own page (`Bots / Kanto`),
//! each opening as a page under it (`Bots / Kanto / Kanto on Telegram`), and
//! Add connection as a three-step dialog. Tokens are typed into password fields
//! and never shown again. Settings → Connectors lists every bot's connections
//! (`AllConnections`). The phone keeps `ConnectorsSettingsPanel`.
use super::{controller, grants, state::PanelState};
use crate::components::shared::avatar::BotAvatar;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::run_view;
use crate::features::settings::kit::{
    MenuButton, MenuItem, SkCard, SkIcon, SkPage, SkRow, SkSection, SkSwitch, SubDetailPage,
};
use crate::models::AppState;
use crate::primitives::controls::{Anchor, Button, Form, Input, Textarea};
use dioxus::prelude::*;
use kanto_contracts::connectors::*;

mod page;
mod setup;

pub(crate) use page::ConnectionPage;
use setup::ConnectionSetup;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Tab {
    General,
    People,
    Test,
    Activity,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::General, "General"),
    (Tab::People, "People & chats"),
    (Tab::Test, "Test"),
    (Tab::Activity, "Activity"),
];

const SERVICES: [ConnectorService; 3] = [
    ConnectorService::Telegram,
    ConnectorService::Discord,
    ConnectorService::Slack,
];

/// One bot page's connections: the loaded list, the open editor, and the
/// tokens typed for it (input memory only, never stored).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Connections {
    panel: Signal<PanelState>,
    token: Signal<String>,
    app_token: Signal<String>,
    /// The open connection page's tab.
    tab: Signal<Option<Tab>>,
    /// The Add connection dialog's step.
    step: Signal<Option<u8>>,
    /// A user ID being typed into People.
    person: Signal<String>,
    /// Add connection saves at step 2 and at the end: the step that follows
    /// once that save lands (0 opens the saved connection).
    after_save: Signal<Option<u8>>,
}

impl Connections {
    fn clear_inputs(mut self) {
        self.token.set(String::new());
        self.app_token.set(String::new());
        self.person.set(String::new());
        self.after_save.set(None);
    }
    fn open(mut self, app: Signal<AppState>, view: ConnectorView) {
        if self.panel.peek().pending {
            return;
        }
        self.panel
            .write()
            .select(Some(view), run_view::capture(app));
        self.clear_inputs();
        self.step.set(None);
        self.tab.set(Some(Tab::General));
    }
    /// Add a connection; with no bot yet, the setup asks which bot answers.
    fn start(mut self, app: Signal<AppState>, service: ConnectorService, bot_id: &str, bot: &str) {
        let mut panel = self.panel;
        if panel.peek().pending {
            return;
        }
        panel
            .write()
            .new_connection(service, run_view::capture(app));
        panel.write().edit(|editor| {
            editor.draft.bot_id = bot_id.to_owned();
            editor.draft.label = if bot.is_empty() {
                service.label().to_owned()
            } else {
                format!("{bot} on {}", service.label())
            };
            editor.draft.access.actions = vec![
                ConnectorAction::ReceiveText,
                ConnectorAction::SendText,
                ConnectorAction::ReplyInThread,
            ];
        });
        self.clear_inputs();
        self.tab.set(None);
        self.step.set(Some(1));
    }
    /// Close the page or dialog; its unsaved edits and typed tokens go with it.
    fn close(mut self) {
        if self.panel.peek().pending {
            return;
        }
        self.panel.with_mut(|state| {
            state.editor = None;
            state.baseline = None;
            state.confirmation = None;
            state.notice = None;
            state.error = None;
        });
        self.clear_inputs();
        self.tab.set(None);
        self.step.set(None);
    }
    /// Go to an Add connection step; 0 leaves the dialog for the saved connection's Test tab.
    fn advance(mut self, target: u8) {
        if target == 0 {
            self.step.set(None);
            self.tab.set(Some(Tab::Test));
        } else {
            self.step.set(Some(target));
        }
    }
    /// Save the new connection, then go to `target`; a clean saved one just goes.
    fn save_then(mut self, app: Signal<AppState>, target: u8) {
        let state = self.panel.peek();
        let saved = state
            .editor
            .as_ref()
            .is_some_and(|editor| editor.id.is_some())
            && !state.dirty();
        drop(state);
        if saved && self.token.peek().is_empty() && self.app_token.peek().is_empty() {
            self.advance(target);
            return;
        }
        self.after_save.set(Some(target));
        controller::save(app, self.panel, self.token, self.app_token);
    }
    fn dirty(&self) -> bool {
        self.panel.read().dirty()
            || !self.token.read().is_empty()
            || !self.app_token.read().is_empty()
    }
}

pub(crate) fn use_connections(app: Signal<AppState>) -> Connections {
    let mut panel = use_signal(PanelState::default);
    let connections = Connections {
        panel,
        token: use_signal(String::new),
        app_token: use_signal(String::new),
        tab: use_signal(|| None),
        step: use_signal(|| None),
        person: use_signal(String::new),
        after_save: use_signal(|| None),
    };
    let context = use_memo(move || {
        let state = app.read();
        (
            state.auth.binding.clone(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
        )
    });
    // Another machine or session: start over from its list.
    use_effect(move || {
        let _ = context();
        panel.with_mut(|state| {
            state.loaded = false;
            state.loading = false;
            state.refresh_again = false;
            state.pending = false;
            state.items.clear();
            state.bots.clear();
            state.generation = state.generation.wrapping_add(1);
        });
        connections.close();
        controller::refresh(app, panel);
    });
    // An Add connection save landed: go on to its next step. A removed
    // connection closes only a clean editor.
    let tab = connections.tab;
    let mut after_save = connections.after_save;
    use_effect(move || {
        let state = panel.read();
        let id = state.editor.as_ref().and_then(|editor| editor.id.clone());
        if let Some(target) = after_save() {
            if state.pending {
                return;
            }
            let saved = id.is_some() && !state.save_failed && !state.dirty();
            drop(state);
            after_save.set(None);
            if saved {
                connections.advance(target);
            }
            return;
        }
        let gone = id.is_some_and(|id| state.saved_connection(&id).is_none());
        let close_if_clean = tab().is_some() && state.loaded && !state.pending && gone;
        drop(state);
        if close_if_clean && !connections.dirty() {
            connections.close();
        }
    });
    connections
}

/// The service's mark, in its colour.
#[component]
fn ServiceMark(service: ConnectorService) -> Element {
    let (color, path) = match service {
        ConnectorService::Telegram => ("#2aabee", "M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11zM21.854 2.147l-10.94 10.939"),
        ConnectorService::Discord => ("#5865f2", "M6 11h4M8 9v4M15 12h.01M18 10h.01M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z"),
        ConnectorService::Slack => ("#611f69", "M4 9h16M4 15h16M10 3 8 21M16 3l-2 18"),
    };
    rsx! {
        span { class: "sk-row-icon sk-service-mark", style: "color:{color}", aria_hidden: "true",
            svg { width: "16", height: "16", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.8",
                stroke_linecap: "round", stroke_linejoin: "round", path { d: path } }
        }
    }
}

fn service_from_key(key: &str) -> ConnectorService {
    match key {
        "telegram" => ConnectorService::Telegram,
        "slack" => ConnectorService::Slack,
        _ => ConnectorService::Discord,
    }
}

/// The row's chip: nothing while connected.
fn status_chip(status: ConnectorStatus) -> Option<(&'static str, &'static str)> {
    match status {
        ConnectorStatus::Connected => None,
        ConnectorStatus::Paused => Some(("sk-chip", "Paused")),
        _ => Some(("sk-chip bad", "Not connected")),
    }
}

/// Field names for a chat on each service: source, conversation, thread.
/// Telegram's source and conversation are the same chat.
fn chat_fields(service: ConnectorService) -> (&'static str, &'static str, &'static str) {
    match service {
        ConnectorService::Telegram => ("Chat ID", "Chat ID", "Topic ID"),
        ConnectorService::Discord => ("Server ID", "Channel ID", "Thread ID"),
        ConnectorService::Slack => ("Workspace ID", "Channel ID", "Thread ID"),
    }
}

pub(super) fn destination_name(destination: &ExternalDestination) -> String {
    if destination.direct {
        format!("Direct chat {}", destination.conversation_id)
    } else if let Some(thread) = &destination.thread_id {
        format!("{} / {thread}", destination.conversation_id)
    } else {
        destination.conversation_id.clone()
    }
}

fn senders(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn add_person(connections: Connections) {
    let mut person = connections.person;
    let id = person.peek().trim().to_owned();
    if id.is_empty() {
        return;
    }
    let mut panel = connections.panel;
    panel.write().edit(|editor| {
        let mut list = senders(&editor.senders);
        if !list.contains(&id) {
            list.push(id);
        }
        editor.senders = list.join("\n");
    });
    person.set(String::new());
}

fn edit_chat(
    mut panel: Signal<PanelState>,
    index: usize,
    change: impl FnOnce(&mut ExternalDestination),
) {
    panel.write().edit(|editor| {
        if let Some(chat) = editor.draft.access.destinations.get_mut(index) {
            change(chat);
        }
    });
}

/// The bot page's Connections section.
#[component]
pub(crate) fn BotConnections(
    app: Signal<AppState>,
    connections: Connections,
    bot_id: String,
    bot_name: String,
) -> Element {
    let panel = connections.panel;
    let state = panel.read();
    let rows = state
        .items
        .iter()
        .filter(|view| {
            view.definition.draft.bot_id == bot_id && view.status != ConnectorStatus::Retired
        })
        .cloned()
        .collect::<Vec<_>>();
    let (loaded, loading, pending) = (state.loaded, state.loading, state.pending);
    let error = state
        .error
        .clone()
        .filter(|_| (connections.tab)().is_none() && (connections.step)().is_none());
    drop(state);
    let items = SERVICES
        .iter()
        .map(|service| MenuItem::new(service.key().to_owned(), service.label().to_owned()))
        .collect::<Vec<_>>();
    let empty = rows.is_empty();
    rsx! {
        SkSection { title: "Connections",
            actions: rsx! { MenuButton { label: "Add connection", items, disabled: !loaded || pending, pick_moves_focus: true,
                on_pick: move |key: String| connections.start(app, service_from_key(&key), &bot_id, &bot_name) } },
            SkCard {
                for view in rows {
                    ConnectionRow { key: "{view.definition.id}", app, connections, view: view.clone(), pending }
                }
                if empty { if loading && !loaded { crate::components::shared::loading::Loading { label: "Loading" } } else { div { class: "sk-empty", "No connections" } } }
            }
            if let Some(error) = error {
                p { class: "sk-alert", role: "alert", "{error}" }
                if !loaded {
                    div { class: "sk-toolbar",
                        Button { r#type: "button", class: "sk-btn", disabled: loading, onclick: move |_| controller::refresh(app, panel), "Retry" }
                    }
                }
            }
        }
        ConnectionSetup { app, connections }
    }
}

/// Settings → Connectors on the wide layout, as the mock: every channel, bot
/// by bot. The row leads with the bot that answers; the line under it says
/// where. A channel whose bot is gone stays listed by its own name. It ends in
/// the one add row; the setup asks which bot answers.
#[component]
pub(crate) fn AllConnections(app: Signal<AppState>) -> Element {
    let connections = use_connections(app);
    let panel = connections.panel;
    let state = panel.read();
    let live = || {
        state
            .items
            .iter()
            .filter(|view| view.status != ConnectorStatus::Retired)
    };
    let rows = state
        .bots
        .iter()
        .flat_map(|bot| {
            live()
                .filter(move |view| view.definition.draft.bot_id == bot.id)
                .map(move |view| (bot.id.clone(), bot.name.clone(), view.clone()))
        })
        .collect::<Vec<_>>();
    let orphans = live()
        .filter(|view| {
            !state
                .bots
                .iter()
                .any(|bot| bot.id == view.definition.draft.bot_id)
        })
        .cloned()
        .collect::<Vec<_>>();
    let (loaded, loading, pending) = (state.loaded, state.loading, state.pending);
    let error = state
        .error
        .clone()
        .filter(|_| (connections.tab)().is_none() && (connections.step)().is_none());
    drop(state);
    let count = rows.len() + orphans.len();
    let items = SERVICES
        .iter()
        .map(|service| MenuItem::new(service.key().to_owned(), service.label().to_owned()))
        .collect::<Vec<_>>();
    rsx! {
        SkPage { label: "Connectors",
            SkSection { title: "Integrations", count: (count > 0).then_some(count),
                SkCard {
                    for (bot_id, bot_name, view) in rows {
                        IntegrationRow { key: "{view.definition.id}", app, connections, view: view.clone(), pending,
                            title: bot_name,
                            leading: rsx! { span { class: "sk-row-icon sk-bot-face", BotAvatar { id: bot_id, size: 20, row: true, badge: false } } } }
                    }
                    for view in orphans {
                        IntegrationRow { key: "{view.definition.id}", app, connections, view: view.clone(), pending,
                            title: view.definition.draft.label.clone(), no_bot: true,
                            leading: rsx! { span { class: "sk-row-icon", SkIcon { name: "messages", size: 16 } } } }
                    }
                    if count == 0 {
                        if loading && !loaded { crate::components::shared::loading::Loading { label: "Loading" } }
                        else { p { class: "sk-empty-line", "No integrations yet" } }
                    }
                    MenuButton { label: "Add integration", row: true, items, disabled: !loaded || pending, pick_moves_focus: true,
                        on_pick: move |key: String| connections.start(app, service_from_key(&key), "", "") }
                }
                if let Some(error) = error {
                    p { class: "sk-alert", role: "alert", "{error}" }
                    if !loaded {
                        div { class: "sk-toolbar",
                            Button { r#type: "button", class: "sk-btn", disabled: loading, onclick: move |_| controller::refresh(app, panel), "Retry" }
                        }
                    }
                }
            }
        }
        ConnectionSetup { app, connections }
        ConnectionPage { app, connections }
    }
}

/// A Connectors page row: who answers, then the service and handle (or that
/// no bot answers), its status and the receive switch.
#[component]
fn IntegrationRow(
    app: Signal<AppState>,
    connections: Connections,
    view: ConnectorView,
    pending: bool,
    title: String,
    leading: Element,
    #[props(default)] no_bot: bool,
) -> Element {
    let service = view.definition.draft.service.label();
    let place = if no_bot {
        "No bot".to_owned()
    } else {
        view.platform_identity.clone().unwrap_or_default()
    };
    let meta = if place.is_empty() {
        service.to_owned()
    } else {
        format!("{service} · {place}")
    };
    let label = view.definition.draft.label.clone();
    let chip = status_chip(view.status);
    let connected = view.status == ConnectorStatus::Connected;
    let open = view.clone();
    rsx! {
        SkRow { title, meta, leading,
            onclick: (!pending).then(|| EventHandler::new(move |_: ()| connections.open(app, open.clone()))),
            end: rsx! {
                if let Some((class, text)) = chip { span { class, "{text}" } }
                if !no_bot {
                    SkSwitch { label: "Receive messages on {label}", value: connected, disabled: pending,
                        on_change: move |on: bool| controller::lifecycle(app, connections.panel, view.clone(),
                            if on { LifecycleAction::Reconnect } else { LifecycleAction::Pause }) }
                }
            }
        }
    }
}

#[component]
fn ConnectionRow(
    app: Signal<AppState>,
    connections: Connections,
    view: ConnectorView,
    pending: bool,
) -> Element {
    let service = view.definition.draft.service;
    let label = view.definition.draft.label.clone();
    let handle = view.platform_identity.clone().unwrap_or_default();
    let chip = status_chip(view.status);
    let connected = view.status == ConnectorStatus::Connected;
    let open = view.clone();
    rsx! {
        SkRow { title: service.label(), meta: handle,
            leading: rsx! { ServiceMark { service } },
            onclick: (!pending).then(|| EventHandler::new(move |_: ()| connections.open(app, open.clone()))),
            end: rsx! {
                if let Some((class, text)) = chip { span { class, "{text}" } }
                SkSwitch { label: "Receive messages on {label}", value: connected, disabled: pending,
                    on_change: move |on: bool| controller::lifecycle(app, connections.panel, view.clone(),
                        if on { LifecycleAction::Reconnect } else { LifecycleAction::Pause }) }
            }
        }
    }
}

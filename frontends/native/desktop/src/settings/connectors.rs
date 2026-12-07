//! Service connections, their protected credentials and explicit chat permissions.

use super::layout::{
    add_row, card, change_failure, chevron, compact_row, compact_section, danger_button, empty,
    footer, ghost_button, input_box, labelled, note, outline_button, remove_button, row, row_text,
    run, section_title, segment, switch, tall_box,
};
use super::modal::render as modal;
use crate::composer::input::{InputEvent, TextInput};
use crate::net;
use crate::session::Session;
use crate::theme::{px, Theme};
use futures_util::StreamExt;
use gpui::{div, prelude::*, App, ClickEvent, Context, Div, Entity, Render, Task, Window};
use kanto_client::{
    bots::BotConnection,
    connectors::ConnectorConnection,
    events::{subscribe, tokio_sleeper, Update},
};
use kanto_contracts::{
    bots::Bot,
    connectors::*,
    events::{AppEvent, ChangeDomain},
};
use std::collections::HashMap;

mod editor;
mod messages;
use editor::{ConnectorEditor, Tab};

/// Test sends for one authenticated connection, retained when Settings closes.
#[derive(Default)]
pub(crate) struct TestMessages(HashMap<String, TestMessage>);

struct TestMessage {
    operation_id: String,
    delivery: Option<DeliveryView>,
}

pub(super) struct ConnectorsPage {
    session: Session,
    connectors: Vec<ConnectorView>,
    bots: Option<Vec<Bot>>,
    bots_failed: bool,
    editor: Option<ConnectorEditor>,
    confirming: Option<LifecycleAction>,
    /// A bot page's × on an integration, waiting for Delete: its id and name.
    removing: Option<(String, String)>,
    discard: bool,
    confirming_switch: bool,
    confirming_test: bool,
    test_messages: Entity<TestMessages>,
    _test_message_changes: gpui::Subscription,
    watch: Option<Task<()>>,
    reading: bool,
    // Notifications queue another read; only local writes invalidate one in flight.
    read_outdated: bool,
    reading_bots: bool,
    refresh_pending: bool,
    loaded: bool,
    load_failed: bool,
    busy: bool,
    message: Option<String>,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    /// The Add integration menu is open.
    adding: bool,
    /// On a bot's page: only that bot's integrations, and new ones answer as it.
    only: Option<String>,
}

impl ConnectorsPage {
    pub(super) fn new(
        session: Session,
        test_messages: Entity<TestMessages>,
        cx: &mut Context<Self>,
    ) -> Self {
        let test_message_changes = cx.observe(&test_messages, |_, _, cx| cx.notify());
        Self {
            session,
            connectors: Vec::new(),
            bots: None,
            bots_failed: false,
            editor: None,
            confirming: None,
            removing: None,
            discard: false,
            confirming_switch: false,
            confirming_test: false,
            test_messages,
            _test_message_changes: test_message_changes,
            watch: None,
            reading: false,
            read_outdated: false,
            reading_bots: false,
            refresh_pending: false,
            loaded: false,
            load_failed: false,
            busy: false,
            message: None,
            focus: cx.focus_handle(),
            focus_pending: false,
            adding: false,
            only: None,
        }
    }

    /// The bot page's Integrations tab: that bot's integrations only.
    pub(super) fn show_bot(&mut self, bot: String, cx: &mut Context<Self>) {
        if self.only.as_ref() != Some(&bot) {
            self.only = Some(bot);
            self.adding = false;
        }
        self.on_open(cx);
    }

    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            let connection = self.session.connection.clone();
            let (mut send, mut changes) = futures_channel::mpsc::channel(1);
            let stream = net::spawn(cx, async move {
                let mut events = subscribe(move || Ok(connection.clone()), tokio_sleeper());
                while let Some(update) = events.next().await {
                    if matches!(
                        update,
                        Update::Event(AppEvent::DataChanged {
                            domain: ChangeDomain::All,
                        })
                    ) && send
                        .try_send(())
                        .is_err_and(|error| error.is_disconnected())
                    {
                        break;
                    }
                }
            });
            self.watch = Some(cx.spawn(async move |this, cx| {
                let _stream = stream;
                while changes.next().await.is_some() {
                    if this.update(cx, |page, cx| page.reload(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        self.reload(cx);
        self.reload_bots(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reading || self.busy {
            self.refresh_pending = true;
            return;
        }
        self.reading = true;
        self.refresh_pending = false;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move { connection.connectors().await.map_err(change_failure) },
            |page, result, cx| {
                page.reading = false;
                if !std::mem::take(&mut page.read_outdated) {
                    match result {
                        Ok(connectors) => {
                            page.apply_connections(connectors, cx);
                            page.loaded = true;
                            page.load_failed = false;
                        }
                        Err(_) => page.load_failed = true,
                    }
                }
                if page.refresh_pending && !page.busy {
                    page.reload(cx);
                }
                cx.notify();
            },
        );
    }

    fn reload_bots(&mut self, cx: &mut Context<Self>) {
        if self.reading_bots {
            return;
        }
        self.reading_bots = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move { connection.bots().await.map_err(change_failure) },
            |page, result, cx| {
                page.reading_bots = false;
                page.bots_failed = result.is_err();
                if let Ok(bots) = result {
                    page.bots = Some(bots);
                }
                cx.notify();
            },
        );
    }

    fn begin_change(&mut self) {
        self.busy = true;
        self.read_outdated = self.reading;
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        if self.refresh_pending {
            self.reload(cx);
        }
        cx.notify();
    }

    fn apply_connections(&mut self, connectors: Vec<ConnectorView>, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            if let Some(saved) = &editor.saved {
                let current = connectors
                    .iter()
                    .find(|view| view.definition.id == saved.definition.id);
                if current.is_none_or(|view| {
                    view.definition.revision != saved.definition.revision
                        || view.binding != saved.binding
                        || view.status != saved.status
                }) {
                    self.confirming = None;
                    self.confirming_switch = false;
                    self.confirming_test = false;
                }
                if let Some(view) = current {
                    if view.definition.revision == saved.definition.revision {
                        editor.saved = Some(view.clone());
                    } else if !editor.dirty(cx) {
                        editor.load_saved(view.clone(), cx);
                    }
                }
            }
        }
        self.connectors = connectors;
    }

    fn editor_conflict(&self) -> bool {
        self.editor
            .as_ref()
            .and_then(|editor| editor.saved.as_ref())
            .is_some_and(|saved| {
                self.selected_index().is_none_or(|index| {
                    self.connectors[index].definition.revision != saved.definition.revision
                })
            })
    }

    fn open(&mut self, id: Option<&str>, service: ConnectorService, cx: &mut Context<Self>) {
        if self.busy || self.editor.is_some() {
            return;
        }
        let saved = match id {
            Some(id) => {
                let Some(view) = self.connectors.iter().find(|view| view.definition.id == id)
                else {
                    return;
                };
                Some(view.clone())
            }
            None => None,
        };
        let bot = self.only.clone().unwrap_or_else(|| {
            self.bots
                .as_deref()
                .filter(|_| !self.bots_failed)
                .and_then(|bots| bots.first())
                .map(|bot| bot.id.clone())
                .unwrap_or_default()
        });
        let editor = ConnectorEditor::new(saved, service, bot, cx);
        self.editor = Some(editor);
        self.message = None;
        self.confirming = None;
        self.discard = false;
        self.confirming_switch = false;
        self.confirming_test = false;
        self.focus_pending = true;
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.editor.as_ref().is_some_and(|editor| editor.dirty(cx)) && !self.discard {
            self.discard = true;
        } else {
            self.editor = None;
            self.discard = false;
            self.confirming = None;
            self.message = None;
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let conflict = self.editor_conflict();
        let Some(editor) = &mut self.editor else {
            return;
        };
        if !editor.can_save(conflict, cx) {
            return;
        }
        let request = match editor.request(cx) {
            Ok(request) => request,
            Err(error) => {
                self.message = Some(error.into());
                cx.notify();
                return;
            }
        };
        let submitted = editor.snapshot(cx);
        self.begin_change();
        self.message = None;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .save_connector(request)
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(view) => {
                        let current = page
                            .connectors
                            .iter_mut()
                            .find(|current| current.definition.id == view.definition.id);
                        if let Some(editor) = &mut page.editor {
                            editor.accept(view.clone(), &submitted, cx);
                            // A retried save can return a result older than the list.
                            if let Some(current) = current.as_deref().filter(|_| conflict) {
                                if current.definition.revision == view.definition.revision {
                                    editor.saved = Some(current.clone());
                                } else if !editor.dirty(cx) {
                                    editor.load_saved(current.clone(), cx);
                                }
                            }
                        }
                        page.confirming_test = false;
                        if !conflict {
                            if let Some(current) = current {
                                *current = view;
                            } else {
                                page.connectors.push(view);
                            }
                        }
                    }
                    Err(error) => crate::toast::show(
                        format!("Couldn't save: {error}. Your edits were kept."),
                        cx,
                    ),
                }
                page.reload(cx);
                cx.notify();
            },
        );
    }

    fn lifecycle(&mut self, id: &str, action: LifecycleAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(view) = self.connectors.iter().find(|view| view.definition.id == id) else {
            return;
        };
        let request = ConnectorLifecycle {
            id: view.definition.id.clone(),
            expected_revision: view.definition.revision,
            action,
        };
        self.begin_change();
        self.message = None;
        self.confirming_test = false;
        let id = id.to_owned();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .connector_lifecycle(request)
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(()) => {
                        if action == LifecycleAction::Remove {
                            page.connectors.retain(|view| view.definition.id != id);
                            page.test_messages.update(cx, |messages, cx| {
                                messages.0.remove(&id);
                                cx.notify();
                            });
                            if page
                                .editor
                                .as_ref()
                                .and_then(|editor| editor.saved.as_ref())
                                .is_some_and(|view| view.definition.id == id)
                            {
                                page.editor = None;
                            }
                        }
                        page.confirming = None;
                    }
                    Err(error) => {
                        crate::toast::show(format!("Couldn't change the connection: {error}"), cx)
                    }
                }
                page.reload(cx);
                cx.notify();
            },
        );
    }

    fn selected_index(&self) -> Option<usize> {
        let saved = self.editor.as_ref()?.saved.as_ref()?;
        self.connectors
            .iter()
            .position(|view| view.definition.id == saved.definition.id)
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.editor_conflict() {
            return;
        }
        let Some(editor) = &self.editor else { return };
        if editor.dirty(cx) {
            return;
        }
        let Some(saved) = &editor.saved else { return };
        let request = ConnectorRevision {
            id: saved.definition.id.clone(),
            expected_revision: saved.definition.revision,
        };
        let connection = self.session.connection.clone();
        self.begin_change();
        run(
            cx,
            async move {
                connection
                    .check_connector(request)
                    .await
                    .map_err(change_failure)
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(check) => page.message = Some(check.explanation),
                    Err(error) => {
                        crate::toast::show(format!("Couldn't check the connection: {error}"), cx)
                    }
                }
                page.reload(cx);
                cx.notify();
            },
        );
    }

    fn activity(&mut self, more: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &self.editor else { return };
        let Some(saved) = &editor.saved else { return };
        let request = ConnectorActivityRequest {
            id: saved.definition.id.clone(),
            after: if more { editor.cursor } else { 0 },
            limit: 20,
        };
        let connection = self.session.connection.clone();
        self.busy = true;
        run(
            cx,
            async move {
                connection
                    .connector_activity(request)
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                match result {
                    Ok(events) => {
                        if let Some(editor) = &mut page.editor {
                            if !more {
                                editor.events.clear();
                            }
                            editor.events.extend(events.items);
                            editor.cursor = events.next;
                            editor.has_more = events.has_more;
                        }
                    }
                    Err(error) => page.message = Some(format!("Couldn't load activity: {error}")),
                }
                page.finish(cx);
            },
        );
    }
}

fn is_bound(view: &ConnectorView) -> bool {
    view.binding.connection_id.as_deref() == Some(view.definition.id.as_str())
}

impl Render for ConnectorsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let mut page = div()
            .id("connectors-page")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(px(28.))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.editor.is_some() {
                    if this.confirming.take().is_none() {
                        this.close(cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }
            }));
        if self.load_failed {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(note(
                        if self.loaded {
                            "Couldn't refresh connections. Showing the last loaded list."
                        } else {
                            "Couldn't load connections."
                        },
                        theme,
                    ))
                    .child(
                        outline_button("connections-retry", "Try again", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.reload(cx);
                                this.reload_bots(cx);
                            }),
                        ),
                    ),
            );
        } else if !self.loaded {
            page = page.child(crate::motion::loading("Loading", theme));
        }
        if !self.loaded {
            return page;
        }
        if self.editor.is_none() {
            if let Some(message) = &self.message {
                page = page.child(note(message.clone(), theme));
            }
        }
        let mut connections = card(theme);
        let only = self.only.clone();
        let shown = self
            .connectors
            .iter()
            .filter(|view| {
                only.as_ref()
                    .is_none_or(|bot| &view.definition.draft.bot_id == bot)
            })
            .count();
        for (index, view) in self.connectors.iter().enumerate() {
            let draft = &view.definition.draft;
            if only.as_ref().is_some_and(|bot| &draft.bot_id != bot) {
                continue;
            }
            let bot = self
                .bots
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|bot| bot.id == draft.bot_id);
            let title = bot.map_or_else(|| draft.label.clone(), |bot| bot.name.clone());
            let look = bot.map_or_else(
                || crate::avatar::Look::face(draft.bot_id.clone()),
                crate::avatar::Look::of,
            );
            let id = view.definition.id.clone();
            let row_id = id.clone();
            let bound = is_bound(view);
            let reconnect_id = id.clone();
            let remove = only.is_some().then(|| (id.clone(), draft.label.clone()));
            // Only a channel that needs something says how it is; a working one is quiet.
            let status = (view.status != ConnectorStatus::Connected && bound).then(|| {
                kanto_frontend_shared::presentation::connectors::status_label(view.status)
            });
            let controls = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .when_some(status, |controls, status| {
                    controls.child(note(status, theme))
                })
                .when(
                    bound && view.status == ConnectorStatus::ReconnectRequired,
                    |controls| {
                        controls.child(Self::reconnect_button(
                            ("connector-reconnect", index),
                            reconnect_id,
                            theme,
                            cx,
                        ))
                    },
                )
                // A bot's page lists only its own, so pausing stays in the integration.
                .when(only.is_none(), |controls| {
                    controls.child(switch(("connector-enabled", index), bound, theme).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let action = if bound {
                                LifecycleAction::Pause
                            } else {
                                LifecycleAction::Reconnect
                            };
                            this.lifecycle(&id, action, cx);
                        }),
                    ))
                })
                // A bot's integration ends in × to take it away; the Connectors page opens it.
                .map(|controls| match remove {
                    Some((id, label)) => {
                        controls.child(remove_button(("connector-remove", index), theme).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if !this.busy {
                                    this.removing = Some((id.clone(), label.clone()));
                                    cx.notify();
                                }
                            }),
                        ))
                    }
                    None => controls.child(chevron(theme)),
                });
            let row = row(theme, false)
                .id(("connector", index))
                .cursor_pointer()
                .hover(move |row| row.bg(theme.hover))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open(Some(&row_id), ConnectorService::Discord, cx)
                }));
            let row = if only.is_some() {
                // On the bot's page the row is the integration: where, and who can use it.
                let service = draft.service.label();
                let name = if draft.label.contains(service) {
                    draft.label.clone()
                } else {
                    format!("{service} · {}", draft.label)
                };
                let people = match draft.access.sender_ids.len() {
                    0 => "Nobody can start work yet".to_owned(),
                    1 => "1 person can start work".to_owned(),
                    count => format!("{count} people can start work"),
                };
                row.child(super::layout::row_icon(crate::icons::KIT_MESSAGES, theme))
                    .child(row_text(name, people, theme))
            } else {
                row.child(crate::avatar::avatar(
                    ("connector-face", index),
                    look,
                    20.,
                    theme,
                ))
                .child(row_text(
                    title,
                    format!("{} · {}", draft.service.label(), draft.label),
                    theme,
                ))
            };
            connections = connections.child(row.child(controls));
        }
        if shown == 0 {
            connections = connections.child(
                empty("No integrations yet", theme)
                    .pl(px(40.))
                    .border_b_1()
                    .border_color(theme.line),
            );
        }
        let add_menu = self.adding.then(|| {
            let mut menu = crate::dropdown::surface(theme).w(px(220.));
            for (index, service) in [
                ConnectorService::Telegram,
                ConnectorService::Discord,
                ConnectorService::Slack,
            ]
            .into_iter()
            .enumerate()
            {
                menu = menu.child(
                    crate::dropdown::row(("connector-add", index), theme)
                        .child(crate::dropdown::label(service.label(), None, theme))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.adding = false;
                            this.open(None, service, cx)
                        })),
                );
            }
            menu.into_any_element()
        });
        let add = crate::dropdown::floating(
            add_row("connector-add-channel", "Add integration", theme)
                .w_full()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.adding = !this.adding;
                    cx.notify();
                })),
            add_menu,
            crate::dropdown::Placement::Below { end: false },
            px(4.),
            cx.listener(|this, _, _, cx| {
                this.adding = false;
                cx.notify();
            }),
        );
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mb(px(8.))
            .child(section_title("Integrations", theme))
            .when(self.only.is_none() && !self.connectors.is_empty(), |head| {
                head.child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme.muted)
                        .child(self.connectors.len().to_string()),
                )
            });
        page = page.child(
            div()
                .flex()
                .flex_col()
                .child(head)
                .child(connections.child(add)),
        );
        if self.editor.is_some() {
            page = page.child(self.editor_dialog(window, cx, theme));
        }
        if let Some((id, label)) = self.removing.clone() {
            let buttons = footer()
                .child(
                    ghost_button("connector-remove-cancel", "Cancel", theme).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.removing = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    danger_button("connector-remove-confirm", "Delete", theme).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.removing = None;
                            this.lifecycle(&id, LifecycleAction::Remove, cx);
                        }),
                    ),
                );
            page = page.child(modal(
                "Delete this integration?",
                note(
                    format!("{label} stops receiving messages and its token is deleted."),
                    theme,
                ),
                buttons,
                theme,
                window,
                cx,
                |this, cx| {
                    this.removing = None;
                    cx.notify();
                },
            ));
        }
        page
    }
}

impl ConnectorsPage {
    fn reconnect_button(
        element_id: impl Into<gpui::ElementId>,
        id: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        outline_button(element_id, "Reconnect", theme).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.lifecycle(&id, LifecycleAction::Reconnect, cx);
            },
        ))
    }

    fn editor_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> gpui::AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let mut body = div().flex().flex_col().gap(px(16.));
        let mut tabs = div().flex().gap(px(6.));
        for (index, (tab, label)) in [
            (Tab::General, "General"),
            (Tab::People, "People & chats"),
            (Tab::Test, "Test"),
            (Tab::Activity, "Activity"),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                segment(("connector-tab", index), label, editor.tab == tab, theme).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.busy {
                            return;
                        }
                        if let Some(editor) = &mut this.editor {
                            editor.tab = tab;
                            if tab == Tab::Test {
                                editor.reconcile_test_destination(cx);
                            }
                        }
                        this.confirming_test = false;
                        if tab == Tab::Activity {
                            this.activity(false, cx);
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        body = body.child(tabs);
        body = body.child(match editor.tab {
            Tab::General => editor.general(
                self.bots.as_deref().filter(|_| !self.bots_failed),
                self.bots_failed,
                theme,
                cx,
            ),
            Tab::People => editor.people(theme, cx),
            Tab::Test => self.test_form(theme, cx),
            Tab::Activity => {
                let mut list = card(theme);
                if editor.events.is_empty() && self.busy {
                    list = list.child(crate::motion::loading("Loading", theme));
                } else if editor.events.is_empty() {
                    list = list.child(empty("Nothing yet", theme));
                }
                for event in &editor.events {
                    list = list.child(compact_row(
                        &event.explanation,
                        &format!("{} · {}", event.kind, event.at),
                        div(),
                        theme,
                    ));
                }
                if editor.has_more {
                    list = list.child(
                        outline_button("connector-more", "Show more", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.activity(true, cx)),
                        ),
                    );
                }
                list
            }
        });
        let conflict = self.editor_conflict();
        if conflict {
            body = body.child(note(
                "This integration changed elsewhere. Your edits were kept.",
                theme,
            ));
        }
        if let Some(message) = &self.message {
            body = body.child(note(message.clone(), theme));
        }
        if editor.saved.is_some() && editor.tab == Tab::General {
            let mut actions = div().flex().flex_wrap().gap(px(8.));
            let can_check = !self.busy && !conflict && !editor.dirty(cx);
            actions = actions.child(
                outline_button("connector-check", "Check connection", theme)
                    .when(!can_check, |button| button.cursor_default().opacity(0.5))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check(cx))),
            );
            if let Some(index) = self.selected_index() {
                let view = &self.connectors[index];
                if !is_bound(view) {
                    actions = actions.child(
                        outline_button(
                            "connector-use",
                            if self.confirming_switch {
                                "Confirm switch"
                            } else {
                                "Use for bot"
                            },
                            theme,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.use_for_bot(cx))),
                    );
                } else if view.status == ConnectorStatus::ReconnectRequired {
                    actions = actions.child(Self::reconnect_button(
                        "connector-dialog-reconnect",
                        view.definition.id.clone(),
                        theme,
                        cx,
                    ));
                }
                let id = view.definition.id.clone();
                actions = actions.child(
                    outline_button("connector-disconnect", "Disconnect", theme).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if this.confirming == Some(LifecycleAction::Disconnect) {
                                this.lifecycle(&id, LifecycleAction::Disconnect, cx);
                            } else {
                                this.confirming = Some(LifecycleAction::Disconnect);
                                cx.notify();
                            }
                        }),
                    ),
                );
            }
            body = body.child(actions);
        }
        if self.confirming_switch {
            body = body.child(note("Use this integration for the bot? Its other integration stops. Replies to old messages stay where they were.", theme));
        }
        if let Some(action) = self.confirming {
            body = body.child(note(if action == LifecycleAction::Remove { "Delete this integration? It stops receiving messages and its token is deleted. Click Remove again to confirm." } else { "Disconnect this integration? Click Disconnect again to confirm." }, theme));
        }
        if self.discard {
            body = body.child(note(
                "Discard integration edits? Your changes to this integration are lost.",
                theme,
            ));
        }
        let mut footer = div().flex().items_center().gap(px(8.));
        if let Some(index) = self.selected_index() {
            let id = self.connectors[index].definition.id.clone();
            footer = footer.child(
                outline_button("connector-remove", "Remove", theme)
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.confirming == Some(LifecycleAction::Remove) {
                            this.lifecycle(&id, LifecycleAction::Remove, cx);
                        } else {
                            this.confirming = Some(LifecycleAction::Remove);
                            cx.notify();
                        }
                    })),
            );
        }
        let can_save = !self.busy && editor.can_save(conflict, cx);
        footer = footer
            .child(div().flex_1())
            .child(
                outline_button(
                    "connector-close",
                    if self.discard { "Discard" } else { "Close" },
                    theme,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
            )
            .child(
                super::layout::primary_action("connector-save", "Save", self.busy, theme)
                    .when(!can_save, |button| button.cursor_default().opacity(0.5))
                    .when(can_save, |button| {
                        button.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)))
                    }),
            );
        modal(
            editor.service.label(),
            body,
            footer,
            theme,
            window,
            cx,
            Self::close,
        )
    }
}

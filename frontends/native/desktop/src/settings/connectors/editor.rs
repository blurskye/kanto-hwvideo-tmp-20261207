//! Mounted connector form. Saved credentials are never read back into inputs.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    General,
    People,
    Test,
    Activity,
}

struct DestinationInputs {
    source: Entity<TextInput>,
    conversation: Entity<TextInput>,
    thread: Entity<TextInput>,
    direct: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Snapshot {
    draft: ConnectorDraft,
    token: String,
    app_token: String,
}

struct SaveAttempt {
    snapshot: Snapshot,
    operation_id: String,
    connection: Option<ConnectorRevision>,
}

pub(super) struct ConnectorEditor {
    pub saved: Option<ConnectorView>,
    pub service: ConnectorService,
    pub tab: Tab,
    name: Entity<TextInput>,
    bot: String,
    token: Entity<TextInput>,
    app_token: Entity<TextInput>,
    senders: Entity<TextInput>,
    destinations: Vec<DestinationInputs>,
    actions: Vec<ConnectorAction>,
    response_mode: ResponseMode,
    baseline: Snapshot,
    operation: Option<SaveAttempt>,
    pub events: Vec<ConnectorActivity>,
    pub cursor: i64,
    pub has_more: bool,
    pub test_text: Entity<TextInput>,
    pub test_destination: Option<ExternalDestination>,
}

fn field(
    cx: &mut Context<ConnectorsPage>,
    placeholder: &str,
    text: &str,
    multiline: bool,
    masked: bool,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        let mut input =
            TextInput::new(cx, placeholder.to_owned(), multiline, masked).faint_placeholder();
        input.set_text(text, cx);
        input
    });
    cx.subscribe(&input, |page: &mut ConnectorsPage, _, event, cx| {
        if matches!(event, InputEvent::Changed) {
            page.confirming_test = false;
            cx.notify();
        }
    })
    .detach();
    input
}

pub(super) fn operation_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "desktop-connector-{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn destination_inputs(
    destination: &ExternalDestination,
    cx: &mut Context<ConnectorsPage>,
) -> DestinationInputs {
    DestinationInputs {
        source: field(cx, "Source ID", &destination.source_id, false, false),
        conversation: field(cx, "Chat ID", &destination.conversation_id, false, false),
        thread: field(
            cx,
            "Optional",
            destination.thread_id.as_deref().unwrap_or(""),
            false,
            false,
        ),
        direct: destination.direct,
    }
}

impl ConnectorEditor {
    pub fn new(
        saved: Option<ConnectorView>,
        service: ConnectorService,
        bot: String,
        cx: &mut Context<ConnectorsPage>,
    ) -> Self {
        let draft = saved
            .as_ref()
            .map(|view| view.definition.draft.clone())
            .unwrap_or(ConnectorDraft {
                service,
                label: service.label().into(),
                bot_id: bot,
                access: ConnectorAccess::default(),
            });
        let test_destination = draft.access.destinations.first().cloned();
        Self {
            service: draft.service,
            tab: Tab::General,
            name: field(cx, "Name", &draft.label, false, false),
            bot: draft.bot_id.clone(),
            token: field(
                cx,
                if saved.is_some() {
                    "Saved"
                } else {
                    "Bot token"
                },
                "",
                false,
                true,
            ),
            app_token: field(
                cx,
                if saved.is_some() {
                    "Saved"
                } else {
                    "App token"
                },
                "",
                false,
                true,
            ),
            senders: field(
                cx,
                "One person ID per line",
                &draft.access.sender_ids.join("\n"),
                true,
                false,
            ),
            destinations: draft
                .access
                .destinations
                .iter()
                .map(|destination| destination_inputs(destination, cx))
                .collect(),
            actions: draft.access.actions.clone(),
            response_mode: draft.access.response_mode,
            baseline: Snapshot {
                draft,
                token: String::new(),
                app_token: String::new(),
            },
            operation: None,
            saved,
            events: Vec::new(),
            cursor: 0,
            has_more: false,
            test_text: field(cx, "Test message text", "", true, false),
            test_destination,
        }
    }

    pub fn snapshot(&self, cx: &App) -> Snapshot {
        Snapshot {
            draft: ConnectorDraft {
                service: self.service,
                label: self.name.read(cx).text().trim().into(),
                bot_id: self.bot.clone(),
                access: ConnectorAccess {
                    sender_ids: self
                        .senders
                        .read(cx)
                        .text()
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    destinations: self
                        .destinations
                        .iter()
                        .map(|destination| ExternalDestination {
                            source_id: destination.source.read(cx).text().trim().into(),
                            conversation_id: destination.conversation.read(cx).text().trim().into(),
                            thread_id: match destination.thread.read(cx).text().trim() {
                                "" => None,
                                value => Some(value.into()),
                            },
                            direct: destination.direct,
                        })
                        .collect(),
                    actions: self.actions.clone(),
                    response_mode: self.response_mode,
                },
            },
            token: self.token.read(cx).text().into(),
            app_token: self.app_token.read(cx).text().into(),
        }
    }

    pub fn dirty(&self, cx: &App) -> bool {
        self.snapshot(cx) != self.baseline
    }

    fn matching_attempt(&self, snapshot: &Snapshot) -> Option<&SaveAttempt> {
        self.operation
            .as_ref()
            .filter(|attempt| &attempt.snapshot == snapshot)
    }

    pub fn can_save(&self, conflict: bool, cx: &App) -> bool {
        if conflict {
            self.matching_attempt(&self.snapshot(cx)).is_some()
        } else {
            self.saved.is_none() || self.dirty(cx)
        }
    }

    pub fn request(&mut self, cx: &App) -> Result<SaveConnector, &'static str> {
        let snapshot = self.snapshot(cx);
        if snapshot.draft.label.is_empty() || snapshot.draft.bot_id.is_empty() {
            return Err("Add a name and choose a bot.");
        }
        if snapshot
            .draft
            .access
            .destinations
            .iter()
            .any(|destination| {
                destination.source_id.is_empty() || destination.conversation_id.is_empty()
            })
        {
            return Err("Fill in each chat destination.");
        }
        if self.saved.is_none() && snapshot.token.is_empty() {
            return Err("Enter the credentials to add this integration.");
        }
        if self.service == ConnectorService::Slack
            && snapshot.token.is_empty() != snapshot.app_token.is_empty()
        {
            return Err("Re-enter both the bot token and app token for Slack.");
        }
        let (operation_id, connection) = match self.matching_attempt(&snapshot) {
            Some(attempt) => (attempt.operation_id.clone(), attempt.connection.clone()),
            None => {
                let connection = self.saved.as_ref().map(|view| ConnectorRevision {
                    id: view.definition.id.clone(),
                    expected_revision: view.definition.revision,
                });
                (operation_id(), connection)
            }
        };
        self.operation = Some(SaveAttempt {
            snapshot: snapshot.clone(),
            operation_id: operation_id.clone(),
            connection: connection.clone(),
        });
        Ok(SaveConnector {
            operation_id,
            expected_revision: connection.as_ref().map(|target| target.expected_revision),
            id: connection.map(|target| target.id),
            draft: snapshot.draft,
            replacement: if snapshot.token.is_empty() {
                None
            } else {
                Some(ConnectorCredentialWrite {
                    bot_token: snapshot.token,
                    app_token: (self.service == ConnectorService::Slack)
                        .then_some(snapshot.app_token),
                })
            },
        })
    }

    fn record_saved(&mut self, saved: ConnectorView) {
        if self.test_destination.as_ref().is_some_and(|destination| {
            !saved
                .definition
                .draft
                .access
                .destinations
                .contains(destination)
        }) {
            self.test_destination = None;
        }
        self.baseline = Snapshot {
            draft: saved.definition.draft.clone(),
            token: String::new(),
            app_token: String::new(),
        };
        self.saved = Some(saved);
        self.operation = None;
    }

    pub fn accept(
        &mut self,
        saved: ConnectorView,
        submitted: &Snapshot,
        cx: &mut Context<ConnectorsPage>,
    ) {
        for (field, sent) in [
            (&self.token, &submitted.token),
            (&self.app_token, &submitted.app_token),
        ] {
            field.update(cx, |input, cx| {
                if input.text() == sent.as_str() {
                    input.set_text("", cx);
                }
                input.set_placeholder("Saved", cx);
            });
        }
        self.record_saved(saved);
    }

    pub fn load_saved(&mut self, saved: ConnectorView, cx: &mut Context<ConnectorsPage>) {
        let draft = &saved.definition.draft;
        if draft.label != self.baseline.draft.label {
            self.name
                .update(cx, |input, cx| input.set_text(&draft.label, cx));
        }
        self.bot = draft.bot_id.clone();
        if draft.access.sender_ids != self.baseline.draft.access.sender_ids {
            self.senders.update(cx, |input, cx| {
                input.set_text(&draft.access.sender_ids.join("\n"), cx)
            });
        }
        if draft.access.destinations != self.baseline.draft.access.destinations {
            self.destinations = draft
                .access
                .destinations
                .iter()
                .map(|destination| destination_inputs(destination, cx))
                .collect();
        }
        self.actions = draft.access.actions.clone();
        self.response_mode = draft.access.response_mode;
        self.record_saved(saved);
    }

    pub fn reconcile_test_destination(&mut self, cx: &App) {
        if self.test_destination.as_ref().is_some_and(|destination| {
            !self
                .snapshot(cx)
                .draft
                .access
                .destinations
                .contains(destination)
        }) {
            self.test_destination = None;
        }
    }

    pub fn general(
        &self,
        bots: Option<&[Bot]>,
        bots_failed: bool,
        theme: Theme,
        cx: &mut Context<ConnectorsPage>,
    ) -> Div {
        let mut choices = div().flex().flex_wrap().gap(px(6.));
        for (index, bot) in bots.unwrap_or_default().iter().enumerate() {
            let id = bot.id.clone();
            choices = choices.child(
                segment(
                    ("connector-bot", index),
                    &bot.name,
                    self.bot == bot.id,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(editor) = &mut this.editor {
                        editor.bot = id.clone();
                    }
                    cx.notify();
                })),
            );
        }
        if bots_failed {
            choices = choices.child(note("Couldn't load bots.", theme)).child(
                outline_button("connector-reload-bots", "Retry", theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload_bots(cx))),
            );
        } else if bots.is_some_and(|bots| bots.is_empty()) {
            choices = choices.child(note("Create a bot before adding an integration.", theme));
        } else if bots.is_none() {
            choices = choices.child(crate::motion::loading("Loading", theme));
        }
        let mut form = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(labelled("Name", input_box(self.name.clone(), theme), theme))
            .child(labelled("Bot", choices, theme))
            .child(labelled(
                if self.saved.is_some() {
                    "Replace bot token"
                } else {
                    "Bot token"
                },
                input_box(self.token.clone(), theme),
                theme,
            ));
        if self.service == ConnectorService::Slack {
            form = form.child(labelled(
                if self.saved.is_some() {
                    "Replace app token"
                } else {
                    "App token"
                },
                input_box(self.app_token.clone(), theme),
                theme,
            ));
        }
        let mut modes = div().flex().gap(px(6.));
        for (index, (mode, label)) in [
            (ResponseMode::MentionOrDirect, "Mentions and DMs"),
            (ResponseMode::AllPermitted, "Every message"),
        ]
        .into_iter()
        .filter(|(mode, _)| self.service.supports_response_mode(*mode))
        .enumerate()
        {
            modes = modes.child(
                segment(
                    ("connector-mode", index),
                    label,
                    self.response_mode == mode,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(editor) = &mut this.editor {
                        editor.response_mode = mode;
                    }
                    cx.notify();
                })),
            );
        }
        form.child(labelled("Reply to", modes, theme))
    }

    pub fn people(&self, theme: Theme, cx: &mut Context<ConnectorsPage>) -> Div {
        let mut form = div().flex().flex_col().gap(px(16.)).child(compact_section(
            "People",
            div(),
            tall_box(self.senders.clone(), theme),
            theme,
        ));
        let mut destinations = div().flex().flex_col().gap(px(10.));
        if self.destinations.is_empty() {
            destinations = destinations.child(card(theme).child(empty("No chats yet", theme)));
        }
        for (index, destination) in self.destinations.iter().enumerate() {
            let source_label = match self.service {
                ConnectorService::Discord => "Server ID",
                ConnectorService::Slack => "Workspace ID",
                ConnectorService::Telegram => "Source chat ID",
            };
            destinations = destinations.child(
                card(theme)
                    .p(px(12.))
                    .gap(px(10.))
                    .child(labelled(
                        source_label,
                        input_box(destination.source.clone(), theme),
                        theme,
                    ))
                    .child(labelled(
                        "Chat ID",
                        input_box(destination.conversation.clone(), theme),
                        theme,
                    ))
                    .child(labelled(
                        "Thread ID",
                        input_box(destination.thread.clone(), theme),
                        theme,
                    ))
                    .child(labelled(
                        "Direct chat",
                        switch(("connector-direct", index), destination.direct, theme).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(destination) = this
                                    .editor
                                    .as_mut()
                                    .and_then(|editor| editor.destinations.get_mut(index))
                                {
                                    destination.direct = !destination.direct;
                                }
                                cx.notify();
                            }),
                        ),
                        theme,
                    ))
                    .child(
                        outline_button(("connector-destination-remove", index), "Remove", theme)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(editor) = &mut this.editor {
                                    if index < editor.destinations.len() {
                                        editor.destinations.remove(index);
                                        editor.reconcile_test_destination(cx);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        form = form.child(compact_section(
            "Chats",
            outline_button("connector-chat-add", "Add chat", theme).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    let destination = destination_inputs(
                        &ExternalDestination {
                            source_id: String::new(),
                            conversation_id: String::new(),
                            thread_id: None,
                            direct: false,
                        },
                        cx,
                    );
                    if let Some(editor) = &mut this.editor {
                        editor.destinations.push(destination);
                    }
                    cx.notify();
                },
            )),
            destinations,
            theme,
        ));
        let mut actions = card(theme);
        for (index, (action, label)) in [
            (ConnectorAction::ReceiveText, "Receive messages"),
            (ConnectorAction::SendText, "Send messages"),
            (ConnectorAction::ReplyInThread, "Reply in threads"),
        ]
        .into_iter()
        .enumerate()
        {
            actions = actions.child(compact_row(
                label,
                "",
                switch(
                    ("connector-action", index),
                    self.actions.contains(&action),
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(editor) = &mut this.editor {
                        if editor.actions.contains(&action) {
                            editor.actions.retain(|saved| saved != &action);
                        } else {
                            editor.actions.push(action);
                        }
                    }
                    cx.notify();
                })),
                theme,
            ));
        }
        form.child(compact_section("Permissions", div(), actions, theme))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    fn session() -> Session {
        Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
                .unwrap()
                .into(),
            runtime_id: "test".into(),
        }
    }

    #[gpui::test]
    fn credentials_are_required_and_slack_replacement_is_complete(cx: &mut gpui::TestAppContext) {
        let test_messages = cx.new(|_| TestMessages::default());
        let page = cx.new(|cx| ConnectorsPage::new(session(), test_messages, cx));
        page.update(cx, |_page, cx| {
            let mut editor =
                ConnectorEditor::new(None, ConnectorService::Slack, "bot-1".into(), cx);
            assert!(editor.request(cx).is_err());
            editor
                .token
                .update(cx, |input, cx| input.set_text("secret", cx));
            assert!(editor.request(cx).is_err());
            editor
                .app_token
                .update(cx, |input, cx| input.set_text("app-secret", cx));
            let first = editor.request(cx).unwrap();
            let retry = editor.request(cx).unwrap();
            assert_eq!(first.operation_id, retry.operation_id);
            assert_eq!(first.draft.bot_id, "bot-1");
            assert!(first.draft.access.sender_ids.is_empty());
            assert!(first.draft.access.actions.is_empty());
            assert_eq!(
                first.replacement.unwrap().app_token.as_deref(),
                Some("app-secret")
            );
            editor
                .name
                .update(cx, |input, cx| input.set_text("Renamed", cx));
            assert_ne!(editor.request(cx).unwrap().operation_id, first.operation_id);
        });
    }

    #[gpui::test]
    fn destinations_and_permissions_are_explicit(cx: &mut gpui::TestAppContext) {
        let test_messages = cx.new(|_| TestMessages::default());
        let page = cx.new(|cx| ConnectorsPage::new(session(), test_messages, cx));
        page.update(cx, |_page, cx| {
            let mut editor =
                ConnectorEditor::new(None, ConnectorService::Telegram, "bot-1".into(), cx);
            editor
                .token
                .update(cx, |input, cx| input.set_text("secret", cx));
            editor.destinations.push(destination_inputs(
                &ExternalDestination {
                    source_id: "chat-1".into(),
                    conversation_id: "".into(),
                    thread_id: None,
                    direct: true,
                },
                cx,
            ));
            assert!(editor.request(cx).is_err());
            editor.destinations[0]
                .conversation
                .update(cx, |input, cx| input.set_text("chat-1", cx));
            editor
                .senders
                .update(cx, |input, cx| input.set_text("person-1\n\n person-2 ", cx));
            editor.actions.push(ConnectorAction::ReceiveText);
            let request = editor.request(cx).unwrap();
            assert_eq!(request.draft.access.sender_ids, ["person-1", "person-2"]);
            assert_eq!(request.draft.access.actions, [ConnectorAction::ReceiveText]);
            assert!(request.draft.access.destinations[0].direct);
            assert_eq!(
                request.draft.access.destinations[0].conversation_id,
                "chat-1"
            );
        });
    }
}

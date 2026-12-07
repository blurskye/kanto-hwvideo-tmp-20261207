//! Explicit bot switching and one-shot test messages. Unknown sends are inspected, never retried.

use super::*;
use kanto_client::connection::ClientError;

impl ConnectorsPage {
    pub(super) fn use_for_bot(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.editor_conflict()
            || self.editor.as_ref().is_none_or(|editor| editor.dirty(cx))
        {
            return;
        }
        let Some(index) = self.selected_index() else {
            return;
        };
        if !self.confirming_switch {
            self.confirming_switch = true;
            cx.notify();
            return;
        }
        let view = &self.connectors[index];
        let request = SwitchConnector {
            bot_id: view.definition.draft.bot_id.clone(),
            expected_binding_revision: view.binding.revision,
            expected_connection_id: view.binding.connection_id.clone(),
            connection_id: Some(view.definition.id.clone()),
            expected_connection_revision: Some(view.definition.revision),
        };
        let connection = self.session.connection.clone();
        self.begin_change();
        self.confirming_test = false;
        run(
            cx,
            async move {
                connection
                    .switch_connector(request)
                    .await
                    .map_err(change_failure)
            },
            |page, result, cx| {
                page.busy = false;
                page.confirming_switch = false;
                if let Err(error) = result {
                    crate::toast::show(format!("Couldn't switch the connection: {error}"), cx);
                }
                page.reload(cx);
                cx.notify();
            },
        );
    }

    fn test_target<'a>(
        &'a self,
        cx: &'a App,
    ) -> Result<(&'a ConnectorView, &'a ExternalDestination, &'a str), &'static str> {
        let editor = self.editor.as_ref().ok_or("Save the integration first.")?;
        let index = self.selected_index().ok_or("Save the integration first.")?;
        let view = &self.connectors[index];
        if editor.dirty(cx) || self.editor_conflict() {
            return Err("Save your edits before sending a test message.");
        }
        if !is_bound(view) || view.status != ConnectorStatus::Connected {
            return Err("Connect before sending a test message.");
        }
        let access = &view.definition.draft.access;
        let destination = editor.test_destination.as_ref().ok_or("Choose a chat.")?;
        if !access.permits_message(destination) {
            return Err("Sending to this chat is not allowed.");
        }
        let text = editor.test_text.read(cx).text();
        if !view.definition.draft.service.accepts_message(text) {
            return Err(if text.trim().is_empty() {
                ""
            } else {
                "This message is too long."
            });
        }
        Ok((view, destination, text))
    }

    fn test_message<'a>(&'a self, cx: &'a App) -> Option<&'a TestMessage> {
        let saved = self.editor.as_ref()?.saved.as_ref()?;
        self.test_messages.read(cx).0.get(&saved.definition.id)
    }

    fn send_test(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.test_message(cx).is_some() {
            return;
        }
        let Ok((view, destination, text)) = self.test_target(cx) else {
            return;
        };
        if !self.confirming_test {
            self.confirming_test = true;
            cx.notify();
            return;
        }
        let request = TestConnectorMessage {
            operation_id: editor::operation_id(),
            connection: ConnectorRevision {
                id: view.definition.id.clone(),
                expected_revision: view.definition.revision,
            },
            expected_binding_revision: view.binding.revision,
            destination: destination.clone(),
            text: text.into(),
        };
        let id = request.connection.id.clone();
        let operation_id = request.operation_id.clone();
        let messages = self.test_messages.clone();
        messages.update(cx, |messages, cx| {
            messages.0.insert(
                id.clone(),
                TestMessage {
                    operation_id: operation_id.clone(),
                    delivery: None,
                },
            );
            cx.notify();
        });
        self.confirming_test = false;
        self.message = None;
        self.busy = true;
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move {
            connection.test_connector_message(request).await
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let message = match &result {
                Ok(_) => None,
                Err(error) if *error == ClientError::Conflict || error.definitely_rejected() => {
                    Some(format!("Couldn't send: {}", change_failure(error.clone())))
                }
                Err(_) => Some("Couldn't confirm the send. Check its status.".into()),
            };
            // The send can finish after Settings has closed or changed machines.
            cx.update(|cx| {
                messages.update(cx, |messages, cx| {
                    let Some(test) = messages.0.get_mut(&id).filter(|test| {
                        test.operation_id == operation_id && test.delivery.is_none()
                    }) else {
                        return;
                    };
                    match result {
                        Ok(delivery) => test.delivery = Some(delivery),
                        Err(error)
                            if error == ClientError::Conflict || error.definitely_rejected() =>
                        {
                            messages.0.remove(&id);
                        }
                        Err(_) => return,
                    }
                    cx.notify();
                });
            })
            .ok();
            this.update(cx, |page, cx| {
                if let Some(message) = message {
                    crate::toast::show(message, cx);
                }
                page.finish(cx);
            })
            .ok();
        })
        .detach();
    }

    fn inspect_test(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(saved) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.saved.as_ref())
        else {
            return;
        };
        let Some(test) = self.test_message(cx) else {
            return;
        };
        let id = saved.definition.id.clone();
        let operation_id = test.operation_id.clone();
        let inspect_operation_id = operation_id.clone();
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .connector_delivery(ConnectorDeliveryRequest { operation_id })
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                match result {
                    Ok(Some(delivery)) => {
                        page.test_messages.update(cx, |messages, cx| {
                            if let Some(test) = messages
                                .0
                                .get_mut(&id)
                                .filter(|test| test.operation_id == inspect_operation_id)
                            {
                                test.delivery = Some(delivery);
                                cx.notify();
                            }
                        });
                        page.message = None;
                    }
                    Ok(None) => {
                        page.message = Some("No record of this message was found yet.".into())
                    }
                    Err(error) => {
                        crate::toast::show(format!("Couldn't check the message: {error}"), cx)
                    }
                }
                page.finish(cx);
            },
        );
    }

    pub(super) fn test_form(&self, theme: Theme, cx: &Context<Self>) -> Div {
        let editor = self.editor.as_ref().unwrap();
        if let Some(test) = self.test_message(cx) {
            return self.test_status(test, theme, cx);
        }
        let Some(index) = self.selected_index() else {
            return card(theme).child(empty("Save the integration first", theme));
        };
        let view = &self.connectors[index];
        if view.definition.draft.access.destinations.is_empty() {
            return card(theme).child(empty("Add a chat first", theme));
        }
        let mut destinations = div().flex().flex_wrap().gap(px(6.));
        for (index, destination) in view.definition.draft.access.destinations.iter().enumerate() {
            let label = format!(
                "{}{}",
                destination.conversation_id,
                destination
                    .thread_id
                    .as_ref()
                    .map(|thread| format!(" / {thread}"))
                    .unwrap_or_default()
            );
            let destination = destination.clone();
            destinations = destinations.child(
                segment(
                    ("connector-test-destination", index),
                    &label,
                    editor.test_destination.as_ref() == Some(&destination),
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.busy {
                        return;
                    }
                    this.confirming_test = false;
                    if let Some(editor) = &mut this.editor {
                        editor.test_destination = Some(destination.clone());
                    }
                    cx.notify();
                })),
            );
        }
        let target = self.test_target(cx);
        let ready = !self.busy && target.is_ok();
        let mut form = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(labelled("Send to", destinations, theme))
            .child(note("Message", theme))
            .child(tall_box(editor.test_text.clone(), theme));
        form = form.child(
            outline_button(
                "connector-test-send",
                if self.confirming_test {
                    "Confirm send"
                } else {
                    "Send"
                },
                theme,
            )
            .when(!ready, |style| style.opacity(0.45))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send_test(cx))),
        );
        if self.confirming_test && ready {
            form = form.child(note(
                "Send a test message? Posts your text to the selected chat.",
                theme,
            ));
        }
        if let Err(reason) = target {
            if !reason.is_empty() {
                form = form.child(note(reason, theme));
            }
        }
        form
    }

    fn test_status(&self, test: &TestMessage, theme: Theme, cx: &Context<Self>) -> Div {
        let mut status = div().flex().flex_col().gap(px(12.));
        if let Some(delivery) = &test.delivery {
            status = status.child(note(delivery.explanation.clone(), theme));
        } else if !self.busy {
            status = status.child(note(
                "Check the previous test message before sending another.",
                theme,
            ));
        }
        status = status.child(
            outline_button("connector-test-status", "Check status", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.inspect_test(cx))),
        );
        if test.delivery.as_ref().is_some_and(|delivery| {
            matches!(
                delivery.state,
                DeliveryState::Sent | DeliveryState::Rejected | DeliveryState::Blocked
            )
        }) {
            let operation_id = test.operation_id.clone();
            status = status.child(
                outline_button("connector-test-another", "New message", theme).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.busy
                            || this
                                .test_message(cx)
                                .is_none_or(|test| test.operation_id != operation_id)
                        {
                            return;
                        }
                        if let Some(editor) = &this.editor {
                            if let Some(saved) = &editor.saved {
                                this.test_messages.update(cx, |messages, cx| {
                                    messages.0.remove(&saved.definition.id);
                                    cx.notify();
                                });
                            }
                            editor
                                .test_text
                                .update(cx, |input, cx| input.set_text("", cx));
                        }
                        this.message = None;
                        cx.notify();
                    }),
                ),
            );
        }
        status
    }
}

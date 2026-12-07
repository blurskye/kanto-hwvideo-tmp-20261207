use super::*;
use crate::features::run_view;
use kanto_client::{bots::BotConnection, connection::ClientError, connectors::ConnectorConnection};

pub(super) fn refresh(app: Signal<AppState>, panel: Signal<PanelState>) {
    if panel.peek().loading {
        return;
    }
    load_roster(run_view::capture(app), panel);
}

fn refresh_after_change(source: run_view::Source, mut panel: Signal<PanelState>) {
    if panel.peek().loading {
        // Its connector rows may predate the mutation, even if the bot read hasn't finished.
        panel.write().refresh_again = true;
    } else {
        load_roster(source, panel);
    }
}

fn load_roster(source: run_view::Source, mut panel: Signal<PanelState>) {
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        panel.write().error =
            Some("Connect to the selected machine first. Your connector drafts were kept.".into());
        return;
    };
    panel.write().loading = true;
    source.clone().spawn(async move {
        let result = async {
            Ok::<_, kanto_client::connection::ClientError>((
                endpoint.connectors().await?,
                endpoint.bots().await?,
            ))
        }
        .await;
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        state.loading = false;
        if std::mem::take(&mut state.refresh_again) {
            drop(state);
            load_roster(source, panel);
            return;
        }
        match result {
            Ok((items, bots)) => state.publish_snapshot(items, bots),
            Err(error) => state.error = Some(error.to_string()),
        }
    });
}
pub(super) fn save(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    mut token: Signal<String>,
    mut app_token: Signal<String>,
) {
    let state = panel.peek();
    if state.pending || state.activity.composing || !state.editor_current() {
        return;
    }
    let Some(editor) = state.editor.clone() else {
        return;
    };
    let edit = state.activity.edit.clone();
    let generation = state.generation;
    drop(state);
    let source = run_view::capture(app);
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        return;
    };
    if let Err(error) = validate_replacement(editor.draft.service, &token.peek(), &app_token.peek())
    {
        panel.write().save_failed = true;
        crate::features::notice::show(app, error);
        return;
    }
    let replacement = if token.peek().is_empty() {
        None
    } else {
        Some(ConnectorCredentialWrite {
            bot_token: token.peek().clone(),
            app_token: (editor.draft.service == ConnectorService::Slack)
                .then(|| app_token.peek().clone()),
        })
    };
    if editor.id.is_none() && replacement.is_none() {
        panel.write().save_failed = true;
        crate::features::notice::show(app, "Enter the credentials to add this connector.");
        return;
    }
    let draft = editor.request_draft();
    let previous_id = panel
        .peek()
        .save_operation
        .as_ref()
        .filter(|(old, _)| old == &edit)
        .map(|(_, id)| id.clone());
    let id = previous_id.map_or_else(crate::platform::submission_identity::nonce, Ok);
    let Ok(operation_id) = id else {
        panel.write().save_failed = true;
        crate::features::notice::show(app, "Couldn't start the save.");
        return;
    };
    panel.with_mut(|state| {
        state.save_operation = Some((edit.clone(), operation_id.clone()));
        state.save_failed = false;
    });
    let request = SaveConnector {
        operation_id,
        id: editor.id.clone(),
        expected_revision: editor.revision,
        draft,
        replacement: replacement
            .as_ref()
            .map(|credentials| ConnectorCredentialWrite {
                bot_token: credentials.bot_token.clone(),
                app_token: credentials.app_token.clone(),
            }),
    };
    panel.write().pending = true;
    source.clone().spawn(async move {
        let result = endpoint.save_connector(request).await;
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        if state.generation != generation {
            return;
        }
        state.pending = false;
        let needs_refresh = matches!(
            &result,
            Ok(_) | Err(kanto_client::connection::ClientError::Conflict)
        );
        match result {
            Ok(view) => {
                state.acknowledge_saved(&view, &editor, &edit);
                if let Some(sent) = replacement {
                    let unchanged = token.try_peek().is_ok_and(|value| *value == sent.bot_token)
                        && sent.app_token.as_ref().is_none_or(|sent| {
                            app_token.try_peek().is_ok_and(|value| &*value == sent)
                        });
                    if unchanged {
                        if let Ok(mut value) = token.try_write() {
                            value.clear();
                        }
                        if let Ok(mut value) = app_token.try_write() {
                            value.clear();
                        }
                    }
                }
            }
            Err(error) => {
                state.save_failed = true;
                crate::features::notice::show(
                    app,
                    format!(
                        "{error} Your draft was kept. Check the saved state before trying again."
                    ),
                );
            }
        }
        drop(state);
        if needs_refresh {
            refresh_after_change(source, panel);
        }
    });
}
/// Ask for the saved connection's pairing code and, until it expires, add each
/// person who sends it, with that chat. Spawned in the caller's scope, so it
/// stops when Add connection moves on.
pub(super) fn pair(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    request: ConnectorRevision,
    mut pairing: Signal<Pairing>,
) -> dioxus::core::Task {
    let source = run_view::capture(app);
    spawn(async move {
        let Ok(endpoint) = source.connection.endpoint.clone() else {
            pairing.write().failed = true;
            return;
        };
        let issued = endpoint.issue_connector_pair_code(request.clone()).await;
        if !source.runtime_current() {
            return;
        }
        let expires_at = match issued {
            Ok(code) => {
                pairing.write().code = Some(code.code);
                code.expires_at
            }
            Err(_) => {
                pairing.write().failed = true;
                return;
            }
        };
        while crate::platform::clock::now_seconds() < expires_at {
            futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
            let found = endpoint.connector_pair_candidates(request.clone()).await;
            if !source.runtime_current() {
                return;
            }
            let (Ok(found), false) = (found, panel.peek().pending) else {
                continue;
            };
            let fresh = {
                let seen = pairing.peek();
                found
                    .into_iter()
                    .filter(|candidate| {
                        !seen.removed.contains(&candidate.sender_id)
                            && !seen.found.contains(candidate)
                    })
                    .collect::<Vec<_>>()
            };
            if fresh.is_empty() {
                continue;
            }
            panel.write().edit(|editor| {
                fresh
                    .iter()
                    .for_each(|candidate| editor.add_pair(candidate))
            });
            pairing.write().found.extend(fresh);
        }
        pairing.write().expired = true;
    })
}
fn validate_replacement(
    service: ConnectorService,
    token: &str,
    app_token: &str,
) -> Result<(), &'static str> {
    if service == ConnectorService::Slack && token.is_empty() != app_token.is_empty() {
        return Err("To replace Slack credentials, re-enter both the bot token and app token. Your inputs are kept.");
    }
    Ok(())
}

#[cfg(test)]
mod credential_tests {
    use super::*;
    #[test]
    fn test_confirmation_keeps_the_displayed_destination_text_and_revisions() {
        let destination = ExternalDestination {
            source_id: "workspace".into(),
            conversation_id: "original".into(),
            thread_id: Some("thread".into()),
            direct: false,
        };
        let mut view = ConnectorView {
            definition: ConnectorDefinition {
                id: "connection".into(),
                revision: 4,
                draft: ConnectorDraft {
                    service: ConnectorService::Slack,
                    label: "Support".into(),
                    bot_id: "bot".into(),
                    access: ConnectorAccess {
                        destinations: vec![destination.clone()],
                        ..Default::default()
                    },
                },
            },
            binding: BotConnectorBinding {
                bot_id: "bot".into(),
                revision: 7,
                connection_id: Some("connection".into()),
            },
            status: ConnectorStatus::Connected,
            credential_configured: true,
            platform_identity: None,
            last_activity_at: None,
            explanation: String::new(),
        };
        let request = test_request(&view, 0, "exact\nmessage", "test-id".into()).unwrap();
        view.definition.draft.access.destinations[0].conversation_id = "new".into();
        view.definition.revision += 1;
        view.binding.revision += 1;
        let refreshed = test_request(&view, 0, "different", "new-id".into()).unwrap();
        assert_eq!(request.destination, destination);
        assert_ne!(request.destination, refreshed.destination);
        assert_eq!(request.text, "exact\nmessage");
        assert_eq!(request.connection.expected_revision, 4);
        assert_eq!(request.expected_binding_revision, 7);
    }

    #[test]
    fn incomplete_slack_rotation_is_refused_before_metadata_save() {
        assert!(validate_replacement(ConnectorService::Slack, "", "xapp-new").is_err());
        assert!(validate_replacement(ConnectorService::Slack, "xoxb-new", "").is_err());
        assert!(validate_replacement(ConnectorService::Slack, "xoxb-new", "xapp-new").is_ok());
        assert!(validate_replacement(ConnectorService::Slack, "", "").is_ok());
    }
}

pub(super) fn check(app: Signal<AppState>, mut panel: Signal<PanelState>, view: ConnectorView) {
    if panel.peek().pending || !panel.peek().editor_current() {
        return;
    }
    let source = run_view::capture(app);
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        return;
    };
    let generation = panel.peek().generation;
    panel.write().pending = true;
    source.clone().spawn(async move {
        let result = endpoint
            .check_connector(ConnectorRevision {
                id: view.definition.id,
                expected_revision: view.definition.revision,
            })
            .await;
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        if state.generation != generation {
            return;
        }
        state.pending = false;
        match result {
            Ok(check) => {
                state.notice = Some(format!(
                    "{} Issued scopes: {}",
                    check.explanation,
                    if check.scopes.is_empty() {
                        "Not reported".into()
                    } else {
                        check.scopes.join(", ")
                    }
                ))
            }
            Err(error) => crate::features::notice::show(app, error.to_string()),
        }
        drop(state);
        refresh_after_change(source, panel);
    });
}
pub(super) fn review_test(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    view: &ConnectorView,
    selected: usize,
    text: &str,
) {
    if panel.peek().pending
        || panel.peek().activity.composing
        || !panel.peek().editor_current()
        || panel.peek().test_operation.is_some()
        || panel.peek().confirmation.is_some()
    {
        return;
    }
    let Ok(operation_id) = crate::platform::submission_identity::nonce() else {
        crate::features::notice::show(app, "Couldn't prepare the test message.");
        return;
    };
    if let Some(request) = test_request(view, selected, text, operation_id) {
        panel.write().confirmation = Some(Confirm::Test(request));
    }
}

fn test_request(
    view: &ConnectorView,
    selected: usize,
    text: &str,
    operation_id: String,
) -> Option<TestConnectorMessage> {
    if text.trim().is_empty() || view.binding.connection_id.as_ref() != Some(&view.definition.id) {
        return None;
    }
    Some(TestConnectorMessage {
        operation_id,
        connection: ConnectorRevision {
            id: view.definition.id.clone(),
            expected_revision: view.definition.revision,
        },
        expected_binding_revision: view.binding.revision,
        destination: view
            .definition
            .draft
            .access
            .destinations
            .get(selected)?
            .clone(),
        text: text.to_owned(),
    })
}

fn test_request_current(view: &ConnectorView, request: &TestConnectorMessage) -> bool {
    view.definition.revision == request.connection.expected_revision
        && view.binding.revision == request.expected_binding_revision
        && view.binding.connection_id.as_ref() == Some(&request.connection.id)
        && view
            .definition
            .draft
            .access
            .destinations
            .contains(&request.destination)
}

pub(super) fn confirm(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    mut token: Signal<String>,
    mut app_token: Signal<String>,
    reviewed_test: Option<&str>,
) {
    if panel.peek().pending || panel.peek().activity.composing {
        return;
    }
    if panel
        .peek()
        .confirmation
        .as_ref()
        .and_then(Confirm::test_id)
        != reviewed_test
    {
        return;
    }
    let Some(action) = panel.write().confirmation.take() else {
        return;
    };
    if let Confirm::Select(view) = action {
        panel.write().select(view, run_view::capture(app));
        token.set(String::new());
        app_token.set(String::new());
        return;
    }
    if let Confirm::New(service) = action {
        panel
            .write()
            .new_connection(service, run_view::capture(app));
        token.set(String::new());
        app_token.set(String::new());
        return;
    }
    if !panel.peek().editor_current() {
        return;
    }
    if let Confirm::Resolve(view) = &action {
        let mut state = panel.write();
        if state.resolve_compared_revision(view) {
            state.notice = Some("Compared with the saved version. Your edits were kept.".into());
        }
        return;
    }
    let source = run_view::capture(app);
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        return;
    };
    let generation = panel.peek().generation;
    let testing = if let Confirm::Test(request) = &action {
        let mut state = panel.write();
        let current = state
            .saved_connection(&request.connection.id)
            .is_some_and(|view| test_request_current(view, request));
        if !current {
            crate::features::notice::show(
                app,
                "The connection changed. Review a new test message.",
            );
            return;
        }
        state.test_operation = Some(request.operation_id.clone());
        state.test_source = Some(source.clone());
        true
    } else {
        false
    };
    panel.write().pending = true;
    source.clone().spawn(async move {
        let result = match action {
            Confirm::Bind(view) => endpoint
                .switch_connector(SwitchConnector {
                    bot_id: view.definition.draft.bot_id,
                    expected_binding_revision: view.binding.revision,
                    expected_connection_id: view.binding.connection_id,
                    connection_id: Some(view.definition.id),
                    expected_connection_revision: Some(view.definition.revision),
                })
                .await
                .map(|_| {
                    (
                        "Connection saved."
                            .to_owned(),
                        None,
                    )
                }),
            Confirm::Lifecycle(view, action) => endpoint
                .connector_lifecycle(ConnectorLifecycle {
                    id: view.definition.id,
                    expected_revision: view.definition.revision,
                    action,
                })
                .await
                .map(|_| {
                    (
                        "Saved."
                            .to_owned(),
                        None,
                    )
                }),
            Confirm::Test(request) => endpoint
                .test_connector_message(request)
                .await
                .map(|view| (view.explanation.clone(), Some(view))),
            Confirm::Select(_) | Confirm::New(_) | Confirm::Resolve(_) => return,
        };
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        if state.generation != generation {
            return;
        }
        state.pending = false;
        match result {
            Ok((notice, delivery)) => {
                state.notice = Some(notice);
                if let Some(delivery) = delivery {
                    state.test_delivery = Some(delivery);
                }
            }
            Err(ClientError::Conflict) if testing => {
                state.test_operation = None;
                state.test_source = None;
                state.test_delivery = None;
                crate::features::notice::show(app, "The connection changed. Review a new test message.");
            }
            Err(error) => {
                crate::features::notice::show(app, format!(
                    "{error} Check the saved state and activity before trying again; nothing is resent automatically."
                ))
            }
        }
        drop(state);
        refresh_after_change(source, panel);
    });
}
pub(super) fn inspect_test(app: Signal<AppState>, mut panel: Signal<PanelState>) {
    if panel.peek().pending
        || !panel
            .peek()
            .test_source
            .as_ref()
            .is_some_and(crate::features::run_view::Source::runtime_current)
    {
        return;
    }
    let Some(operation_id) = panel.peek().test_operation.clone() else {
        return;
    };
    let source = run_view::capture(app);
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        return;
    };
    panel.write().pending = true;
    source.clone().spawn(async move {
        let result = endpoint
            .connector_delivery(ConnectorDeliveryRequest {
                operation_id: operation_id.clone(),
            })
            .await;
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        if state.test_operation.as_ref() != Some(&operation_id) {
            return;
        }
        state.pending = false;
        match result {
            Ok(Some(delivery)) => {
                state.test_delivery = Some(delivery);
            }
            Ok(None) => {
                state.notice = Some("No record of this message was found.".into());
            }
            Err(error) => crate::features::notice::show(app, error.to_string()),
        }
    });
}
pub(super) fn activity(app: Signal<AppState>, mut panel: Signal<PanelState>, id: String) {
    if panel.peek().pending {
        return;
    }
    let source = run_view::capture(app);
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        return;
    };
    let generation = panel.peek().generation;
    let after = panel.peek().cursor;
    panel.write().pending = true;
    source.clone().spawn(async move {
        let result = endpoint
            .connector_activity(ConnectorActivityRequest {
                id,
                after,
                limit: 50,
            })
            .await;
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        if state.generation != generation {
            return;
        }
        state.pending = false;
        match result {
            Ok(page) => {
                state.events.extend(page.items);
                state.cursor = page.next;
                state.has_more = page.has_more;
            }
            Err(error) => crate::features::notice::show(app, error.to_string()),
        }
    });
}

/// Pause or resume a connection from its row: no editor needed, no confirm.
pub(super) fn lifecycle(
    app: Signal<AppState>,
    mut panel: Signal<PanelState>,
    view: ConnectorView,
    action: LifecycleAction,
) {
    if panel.peek().pending {
        return;
    }
    let source = run_view::capture(app);
    let Ok(endpoint) = source.connection.endpoint.clone() else {
        return;
    };
    panel.write().pending = true;
    source.clone().spawn(async move {
        let result = endpoint
            .connector_lifecycle(ConnectorLifecycle {
                id: view.definition.id,
                expected_revision: view.definition.revision,
                action,
            })
            .await;
        if !source.runtime_current() {
            return;
        }
        let Ok(mut state) = panel.try_write() else {
            return;
        };
        state.pending = false;
        if let Err(error) = result {
            crate::features::notice::show(app, error.to_string());
        }
        drop(state);
        refresh_after_change(source, panel);
    });
}

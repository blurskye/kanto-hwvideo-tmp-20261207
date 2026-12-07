use super::*;
use crate::tui::events::TabId;
use crate::tui::{RequestKind, RetainedSessions};
use kanto_client::{connection::ResourceContext, http::HttpConnection};

fn request(generation: u64) -> RequestOwner {
    let session = crate::connection::Session::new(
        HttpConnection::new("http://127.0.0.1:1", "fixture-only")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        },
    );
    RequestOwner::capture(TabId(1), &session, 1, generation, 7)
}
fn key(owner: &mut Owner, code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
    owner.input(&Event::Key(crossterm::event::KeyEvent::new(
        code, modifiers,
    )))
}
fn secret(name: &str, id: &str, revision: i64) -> SecretView {
    SecretView {
        reference: SecretRef {
            id: id.into(),
            revision,
        },
        definition: kanto_contracts::secrets::SecretDefinition {
            metadata: None,
            name: name.into(),
            owner: SecretOwner::You,
            consumers: vec![kanto_contracts::secrets::SecretConsumer {
                kind: SecretConsumerKind::McpEnvironment,
                id: "local".into(),
                slot: if id == "bearer" {
                    "BEARER_TOKEN".into()
                } else {
                    "API_KEY".into()
                },
            }],
            expires_at: None,
        },
        state: SecretState::Configured,
        updated_at: 0,
    }
}
fn edited() -> Owner {
    let mut owner = Owner {
        visible: true,
        secrets: vec![
            secret("Server key", "key", 1),
            secret("Remote sign-in", "bearer", 2),
        ],
        ..Default::default()
    };
    owner.install(None, true);
    for (i, text) in [
        "local",
        "Local server",
        "python3",
        "server.py 'argument with spaces 雪'",
        "'API_KEY=Server key'",
        "",
        "",
        "",
    ]
    .iter()
    .enumerate()
    {
        owner.fields[i].set(text);
    }
    owner
}
#[test]
fn named_secret_prefers_the_project_without_using_bot_or_space_secrets() {
    let mut owner = edited();
    let mut project = secret("Server key", "project", 1);
    project.definition.owner = SecretOwner::Project { id: "lab".into() };
    let mut bot = secret("Server key", "bot", 1);
    bot.definition.owner = SecretOwner::Bot { id: "scout".into() };
    let mut space = secret("Server key", "space", 1);
    space.definition.owner = SecretOwner::Space { id: "team".into() };
    owner.secrets.extend([project.clone(), bot, space]);

    assert_eq!(
        owner.named_secret("Server key", "lab", "API_KEY"),
        Some(project.reference)
    );
    assert_eq!(
        owner.named_secret("Server key", "other", "API_KEY"),
        Some(owner.secrets[0].reference.clone())
    );
}

fn saved(owner: &Owner) -> McpServerView {
    McpServerView {
        reference: McpRef {
            id: "local".into(),
            revision: 1,
        },
        definition: owner.save().unwrap().definition,
        enabled: false,
        policy_revision: 0,
        allowed_tools: vec![],
        tools: vec![],
        discovery: DiscoveryState::Never,
    }
}

#[test]
fn stdio_fields_preserve_arguments_and_credential_references_without_inline_values() {
    let mut owner = edited();
    let save = owner.save().unwrap();
    let McpTransport::Stdio {
        executable,
        arguments,
        environment,
        project_id,
    } = save.definition.transport
    else {
        panic!()
    };
    assert_eq!(executable, "python3");
    assert_eq!(arguments, ["server.py", "argument with spaces 雪"]);
    assert_eq!(environment[0].secret.id, "key");
    assert!(project_id.is_empty());
    let view = saved(&owner);
    owner.install(Some(view.clone()), true);
    assert_eq!(owner.save().unwrap().definition, view.definition);
    owner.fields[4].set(r#"[{"name":"API_KEY","value":"not-allowed"}]"#);
    assert!(owner.save().is_err());
}

#[test]
fn retained_editor_hides_without_losing_draft_or_undo_and_read_does_not_replace_edits() {
    let mut owner = edited();
    owner.selected = 1;
    owner.input(&Event::Paste(" changed".into()));
    assert!(matches!(
        key(&mut owner, KeyCode::Esc, KeyModifiers::NONE),
        Some(Action::Closed)
    ));
    assert!(!owner.visible);
    assert!(owner.blockers().dirty);
    owner.visible = true;
    key(&mut owner, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(owner.fields[1].text(), "Local server");
    let raw = owner.raw();
    let job = owner.begin(request(1), Operation::Load(None)).unwrap();
    owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::Page(
            McpPage {
                items: vec![],
                next_after: None,
            },
            Some(SecretCatalog {
                items: vec![],
                projects: vec![None],
            }),
        )),
    });
    assert_eq!(owner.raw(), raw);
}

#[test]
fn enable_discovery_and_remove_require_explicit_confirmation_and_save_stays_disabled() {
    let mut owner = edited();
    let view = saved(&owner);
    owner.install(Some(view), true);
    for control in ['e', 'l', 'r'] {
        assert!(key(&mut owner, KeyCode::Char(control), KeyModifiers::CONTROL).is_none());
        assert!(owner.confirm.is_some());
        assert!(key(&mut owner, KeyCode::Esc, KeyModifiers::NONE).is_none());
        assert!(owner.confirm.is_none());
    }
    key(&mut owner, KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert!(key(&mut owner, KeyCode::Char('y'), KeyModifiers::CONTROL).is_none());
    assert!(owner.confirm.is_some());
    let Some(Action::Request(Operation::Configure(request))) =
        key(&mut owner, KeyCode::Char('y'), KeyModifiers::NONE)
    else {
        panic!()
    };
    assert!(request.enabled);
    assert!(request.allowed_tools.is_empty());
    assert_eq!(owner.save().unwrap().expected_revision, Some(1));
}

#[test]
fn enabling_waits_for_pending_changes_to_allowed_tools() {
    let mut owner = edited();
    let mut view = saved(&owner);
    view.allowed_tools = vec!["read".into(), "write".into()];
    owner.install(Some(view), true);
    owner.fields[7].set("read");

    assert!(key(&mut owner, KeyCode::Char('e'), KeyModifiers::CONTROL).is_none());
    assert!(owner.confirm.is_none());
    assert_eq!(
        owner.selected, 7,
        "enable focuses the unsaved allowed tools"
    );
    assert!(key(&mut owner, KeyCode::Char('y'), KeyModifiers::NONE).is_none());
    owner.fields[7].undo(); // With no confirmation armed, y edited the field.

    key(&mut owner, KeyCode::Char('g'), KeyModifiers::CONTROL);
    let Some(Action::Request(Operation::Configure(change))) =
        key(&mut owner, KeyCode::Char('y'), KeyModifiers::NONE)
    else {
        panic!("expected an allowed-tools update");
    };
    assert!(!change.enabled);
    assert_eq!(change.allowed_tools, ["read"]);
}

#[test]
fn pending_request_freezes_edits_and_stale_reply_does_not_acknowledge_it() {
    let mut owner = edited();
    let raw = owner.raw();
    let job = owner
        .begin(request(1), Operation::Save(owner.save().unwrap()))
        .unwrap();
    owner.input(&Event::Paste("must not erase or race the save".into()));
    assert_eq!(owner.raw(), raw);
    owner.accept(Outcome {
        owner: request(2),
        result: Ok(Data::Removed),
    });
    assert!(owner.pending.is_some());
    let view = saved(&owner);
    owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::Server(view)),
    });
    assert!(owner.pending.is_none());
    assert!(!owner.dirty());
}

#[test]
fn http_fields_share_the_same_form_without_losing_transport_on_edit() {
    let mut owner = edited();
    owner.local = false;
    owner.fields[2].set("https://example.test/mcp");
    owner.fields[6].set("Remote sign-in");
    let save = owner.save().unwrap();
    let McpTransport::StreamableHttp { endpoint, bearer } = save.definition.transport else {
        panic!()
    };
    assert_eq!(endpoint, "https://example.test/mcp");
    assert_eq!(bearer.unwrap().revision, 2);
    owner.fields[6].set("bearer");
    assert_eq!(owner.save().unwrap_err(), "Check the sign-in details.");
}

#[test]
fn read_expires_on_navigation_and_refresh_loads_after_return() {
    let session = crate::connection::Session::new(
        HttpConnection::new("http://127.0.0.1:1", "fixture-only")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        },
    );
    let mut registry: RetainedSessions<Owner, ()> = RetainedSessions::default();
    let tab = registry
        .open_chat(&session, 7, || (Owner::default(), ()))
        .unwrap();
    let other = registry
        .open_chat(&session, 8, || (Owner::default(), ()))
        .unwrap();

    // Load, then navigate away and back before the reply arrives.
    let load = registry.capture_request(tab, RequestKind::View).unwrap();
    assert!(registry
        .get_mut(tab)
        .unwrap()
        .transcript
        .begin(load.clone(), Operation::Load(None))
        .is_ok());
    registry.activate(other, &session).unwrap();
    registry.activate(tab, &session).unwrap();

    // The registry refuses the reply of an expired read, so the panel must clear its own pending read.
    assert!(registry.with_request(&load, |_| ()).is_none());
    let selection = registry.get(tab).unwrap().selection_generation();
    let panel = &mut registry.get_mut(tab).unwrap().transcript;
    panel.invalidate_read(&session, selection);
    assert!(
        !panel.blockers().pending_effect,
        "an expired read must not block the form"
    );
    assert!(matches!(
        key(panel, KeyCode::F(5), KeyModifiers::NONE),
        Some(Action::Request(Operation::Load(None)))
    ));

    // The refresh loads again after the return.
    let refresh = registry.capture_request(tab, RequestKind::View).unwrap();
    assert!(registry
        .get_mut(tab)
        .unwrap()
        .transcript
        .begin(refresh, Operation::Load(None))
        .is_ok());
}

#[test]
fn small_mcp_pane_keeps_each_focused_field_visible() {
    let mut owner = edited();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    for &selected in owner.form_fields() {
        owner.selected = selected;
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    ratatui::layout::Rect::new(20, 3, 53, 18),
                    ratatui::layout::Rect::ZERO,
                    &owner,
                    false,
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer.content.iter().any(|cell| cell.symbol() == "▌"),
            "field {selected}"
        );
    }
}

#[test]
fn remove_modal_names_the_server_and_cancel_keeps_it() {
    let mut owner = edited();
    owner.install(Some(saved(&owner)), true);
    key(&mut owner, KeyCode::Char('r'), KeyModifiers::CONTROL);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| {
            draw(
                frame,
                ratatui::layout::Rect::new(20, 3, 53, 18),
                ratatui::layout::Rect::ZERO,
                &owner,
                false,
            )
        })
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(text.contains("Remove Local server? Its tools stop working."));
    assert!(text.contains("Remove / Cancel"));
    assert!(!text.contains("Discovery runs"));
    for choice in [KeyCode::Enter, KeyCode::Char('y')] {
        if owner.confirm.is_none() {
            key(&mut owner, KeyCode::Char('r'), KeyModifiers::CONTROL);
        }
        key(&mut owner, KeyCode::Tab, KeyModifiers::NONE);
        assert!(key(&mut owner, choice, KeyModifiers::NONE).is_none());
        assert!(owner.view.is_some() && owner.confirm.is_none());
    }
}

#[test]
fn long_fields_scroll_with_the_editing_position_at_80_columns() {
    for field in [3, 7] {
        let mut owner = edited();
        owner.selected = field;
        owner.fields[field].set(&format!("[\"{}Ω\"]", "界".repeat(400)));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        for code in [KeyCode::End, KeyCode::Home] {
            key(&mut owner, code, KeyModifiers::NONE);
            terminal
                .draw(|frame| {
                    draw(
                        frame,
                        ratatui::layout::Rect::new(20, 3, 53, 18),
                        ratatui::layout::Rect::ZERO,
                        &owner,
                        false,
                    );
                    assert_eq!(
                        frame
                            .buffer_mut()
                            .content
                            .iter()
                            .any(|cell| cell.symbol() == "Ω"),
                        code == KeyCode::End
                    );
                })
                .unwrap();
            let cursor = terminal.get_cursor_position().unwrap();
            assert!(ratatui::layout::Rect::new(20, 3, 53, 18).contains(cursor));
            let buffer = terminal.backend().buffer();
            assert_eq!(
                buffer[(cursor.x, cursor.y)].symbol(),
                if code == KeyCode::Home { "[" } else { " " }
            );
        }
    }
}

pub(in crate::tui::settings) fn dump_scene(dir: &std::path::Path, app: &mut crate::tui::TuiApp) {
    let mut owner = edited();
    owner.fields[3].set("server.py");
    let view = saved(&owner);
    owner.local = false;
    owner.fields[0].set("remote");
    owner.fields[1].set("Remote server");
    owner.fields[2].set("https://example.test/mcp");
    owner.fields[6].set("Remote sign-in");
    owner.secrets[1].definition.consumers[0].id = "remote".into();
    let mut remote = saved(&owner);
    remote.reference.id = remote.definition.id.clone();
    owner.page = vec![view.clone(), remote.clone()];
    owner.install(Some(view), true);
    owner.loaded = true;
    owner.form = false;
    app.selected_mut().transcript.settings.mcp = owner;
    crate::tui::test_support::dump_scene(dir, "settings-mcp", app);
    let panel = &mut app.selected_mut().transcript.settings.mcp;
    panel.form = true;
    crate::tui::test_support::dump_scene(dir, "settings-mcp-local", app);
    app.selected_mut()
        .transcript
        .settings
        .mcp
        .install(Some(remote), false);
    crate::tui::test_support::dump_scene(dir, "settings-mcp-remote", app);
    let panel = &mut app.selected_mut().transcript.settings.mcp;
    panel.form = false;
    panel.page.clear();
    crate::tui::test_support::dump_scene(dir, "settings-mcp-empty", app);
    let panel = &mut app.selected_mut().transcript.settings.mcp;
    key(panel, KeyCode::Char('r'), KeyModifiers::NONE);
    crate::tui::test_support::dump_scene(dir, "settings-mcp-new-remote", app);
}

#[test]
fn mcp_failure_retains_edits_and_only_requests_a_saved_read() {
    let mut owner = edited();
    let fields = owner.raw();
    let identity = request(1);
    let ticket = |n| RequestOwner {
        request_generation: n,
        ..identity.clone()
    };
    let job = owner.begin(ticket(1), Operation::Load(None)).unwrap();
    assert!(!owner.accept(Outcome {
        owner: job.owner,
        result: Err(ClientError::Offline)
    }));
    assert_eq!(owner.read_error, Operation::Load(None).failure());
    assert_eq!(owner.raw(), fields);
    let save = Operation::Save(owner.save().unwrap());
    let job = owner.begin(ticket(2), save.clone()).unwrap();
    assert!(owner.accept(Outcome {
        owner: job.owner,
        result: Err(ClientError::Offline)
    }));
    assert_eq!(owner.status, "Couldn't save.");
    assert!(owner.begin(ticket(3), save).is_err());
    let job = owner.begin(ticket(4), Operation::Load(None)).unwrap();
    owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::Page(
            McpPage {
                items: vec![],
                next_after: None,
            },
            Some(SecretCatalog {
                items: vec![],
                projects: vec![None],
            }),
        )),
    });
    assert!(owner.raw() == fields && !owner.reread_before_change);
    assert!(owner.read_error.is_empty());
}

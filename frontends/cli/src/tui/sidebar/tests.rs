use super::*;
mod navigation_keys;
use crate::connection::Session;
use crate::tui::palette::{PickerContext, PickerData, PickerQuery, PickerTicket};
use crate::tui::{ComposerContext, ContextPin, TuiState, WorkbenchSection};
use crossterm::event::{KeyEvent, MouseEvent};
use kanto_client::{connection::ResourceContext, http::HttpConnection};
use kanto_contracts::conversations::{
    browse::ChatPage,
    sessions::{StoredChatSummary, StoredProject},
};

fn app() -> TuiApp {
    TuiApp::new(TuiState {
        runtime: None,
        no_color: false,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
        connection: Session::new(
            HttpConnection::new("http://localhost:8192", "fixture-token")
                .unwrap()
                .into(),
            ResourceContext {
                runtime_id: "fixture".into(),
                principal_id: "fixture".into(),
                project_directory_id: Some("project".into()),
            },
        ),
    })
}
fn key(app: &mut TuiApp, code: KeyCode, modifiers: KeyModifiers) {
    assert!(
        !crate::tui::terminal::dispatch(app, Event::Key(KeyEvent::new(code, modifiers))).unwrap()
    );
}
fn paste(app: &mut TuiApp, text: &str) {
    crate::tui::terminal::dispatch(app, Event::Paste(text.into())).unwrap();
}
fn mouse(app: &mut TuiApp, x: u16, y: u16, kind: MouseEventKind) {
    crate::tui::terminal::dispatch(
        app,
        Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }),
    )
    .unwrap();
}
fn paint(app: &mut TuiApp, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    crate::tui::terminal::draw(&mut terminal, app).unwrap();
    terminal.backend().buffer().clone()
}
fn catalog(app: &mut TuiApp, data: PickerData) -> PickerTicket {
    // Synthetic PUBLIC responses enter the production completion reducer with
    // a real retained read owner. No HTTP/provider/filesystem effect is run.
    let mut context = app.picker_context(true);
    context.chat_group = app.sidebar.group.clone();
    let request = app
        .sidebar
        .palette
        .open(
            app.sidebar.scope,
            app.sidebar.owner.clone().unwrap(),
            context,
        )
        .unwrap();
    let ticket = request.ticket.clone();
    app.apply_completion(Completion::Sidebar(
        PickerReply {
            ticket: request.ticket,
            result: Ok(data),
        },
        None,
    ))
    .unwrap();
    ticket
}
fn chats(ids: &[i64]) -> PickerData {
    PickerData::Chats(ChatPage {
        project_count: None,
        solo_threads: Vec::new(),
        chats: ids
            .iter()
            .map(|id| StoredChatSummary {
                started_by: None,
                running_since: None,
                queued: false,
                unread: 0,
                order: None,
                id: *id,
                title: format!("Chat {id}"),
                updated_at: "fixture".into(),
                seen_through: None,
                last_message_id: None,
                project_id: None,
                bot_ids: Vec::new(),
                limited: false,
                resets_at: None,
                stop: None,
            })
            .collect(),
        next: None,
        revision: 1,
    })
}
fn query(app: &TuiApp) -> String {
    let rows = app.sidebar.palette.rows();
    app.sidebar.palette.projection(&rows).unwrap().query.into()
}

#[test]
fn production_control_b_and_slash_toggle_keep_actual_editor_and_unknown_admission() {
    let mut app = app();
    let id = app.selected_id();
    app.selected_mut().editor.insert("draft 👩‍💻");
    app.selected_mut().editor.insert(" suffix");
    app.selected_mut().editor.left();
    app.selected_mut().context = ComposerContext {
        project: ContextPin::Pinned("project".into()),
        model: Some("exact-model".into()),
        account: Some("exact-account".into()),
        attachments: vec!["owned-file".into()],
        selected_access: Some(kanto_contracts::runs::access::AccessScope::ReadOnly),
        ..Default::default()
    };
    let context = app.selected().context.clone();
    let address = &app.selected().editor as *const _;
    let cursor = app.selected().editor.cursor_byte();
    let revision = app.selected().editor.revision();
    let owner = app
        .sessions
        .begin_submission(id, "captured request".into())
        .unwrap();
    app.sessions
        .submission_failed(&owner, false, "unconfirmed".into())
        .unwrap();
    app.selected_mut().transcript.running = true;
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(app.sidebar.visible && app.sidebar.focused);
    assert!(
        !app.selected().transcript.palette.is_open(),
        "navigation must not be the centered modal"
    );
    paste(&mut app, "bot query");
    assert_eq!(query(&app), "bot query");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.sidebar.visible && !app.selected().transcript.cancel_requested);
    assert!(app.selected().pending().unwrap().uncertain);
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.cursor_byte(), cursor);
    assert_eq!(app.selected().editor.revision(), revision);
    assert_eq!(app.selected().context, context);
    assert!(app.handle_command("/sidebar").unwrap());
    assert!(app.sidebar.visible);
    assert!(app.handle_command("/sidebar").unwrap());
    app.selected_mut().editor.undo();
    assert_eq!(app.selected().editor.text(), "draft 👩‍💻");
    app.selected_mut().editor.redo();
    assert_eq!(app.selected().editor.text(), "draft 👩‍💻 suffix");
}

#[test]
fn wide_navigation_is_nonmodal_and_queries_and_selection_are_independent() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(
        &mut app,
        PickerData::ProjectRecords(vec![StoredProject {
            made_by: None,
            id: 51,
            title: "Project alpha".into(),
            location: None,
        }]),
    );
    paste(&mut app, "alpha");
    paint(&mut app, 186, 46);
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    catalog(&mut app, chats(&[7, 8]));
    paste(&mut app, "chat query");
    // Install actual server hits, including titles without the query words.
    catalog(&mut app, chats(&[7, 8]));
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    let rows = app.sidebar.palette.rows();
    assert_eq!(app.sidebar.palette.projection(&rows).unwrap().selected, 1);
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    assert_eq!(query(&app), "");
    paste(&mut app, "bots query");
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    assert_eq!(query(&app), "alpha");
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    assert_eq!(query(&app), "chat query");
    catalog(&mut app, chats(&[7, 8]));
    let rows = app.sidebar.palette.rows();
    assert_eq!(app.sidebar.palette.projection(&rows).unwrap().selected, 1);
    key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert!(app.sidebar.visible && !app.sidebar.focused);
    paste(&mut app, "composer text");
    assert_eq!(app.selected().editor.text(), "composer text");
    let scope = app.sidebar.scope;
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    key(&mut app, KeyCode::Right, KeyModifiers::ALT);
    assert_eq!(
        app.sidebar.scope, scope,
        "category keys must not act from the composer"
    );
    key(&mut app, KeyCode::F(8), KeyModifiers::NONE);
    assert!(app.sidebar.focused);
    assert_eq!(query(&app), "chat query");
}

#[test]
fn project_navigation_browses_typed_groups_without_retargeting_dirty_context() {
    let mut app = app();
    app.selected_mut().editor.insert("dirty draft");
    app.selected_mut().context.project = ContextPin::Pinned("retained-project".into());
    let context = app.selected().context.clone();
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(
        &mut app,
        PickerData::ProjectRecords(vec![StoredProject {
            made_by: None,
            id: 51,
            title: "Authorized project".into(),
            location: None,
        }]),
    );
    key(&mut app, KeyCode::Home, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.sidebar.scope, PickerKind::Chats.into());
    assert_eq!(app.sidebar.group, ChatGroup::Project(51));
    assert_eq!(app.selected().context, context);
    assert_eq!(app.selected().editor.text(), "dirty draft");
    key(&mut app, KeyCode::Backspace, KeyModifiers::CONTROL);
    assert_eq!(app.sidebar.scope, PickerKind::Projects.into());
    assert_eq!(app.sidebar.group, ChatGroup::All);
}

#[test]
fn chat_choice_refreshes_new_owner_and_retains_old_draft_workbench_and_pins() {
    let mut app = app();
    app.open_chat(7).unwrap();
    let original = app.selected_id();
    app.selected_mut().editor.insert("original draft");
    app.selected_mut().context.model = Some("original-model".into());
    let address = &app.selected().editor as *const _;
    let session = app.state.connection.clone();
    app.selected_mut()
        .workbench
        .mount(&session, 7, "project", original)
        .unwrap();
    app.selected_mut()
        .workbench
        .pane
        .as_mut()
        .unwrap()
        .open(WorkbenchSection::Editor);
    let workbench = app.selected().workbench.pane.as_ref().unwrap() as *const _;
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[9]));
    paint(&mut app, 186, 46);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.selected().chat_id(), 9);
    assert!(app.sidebar.visible && app.sidebar.focused);
    let new_owner = app.sidebar.owner.as_ref().unwrap();
    assert_eq!(new_owner.tab, app.selected_id());
    assert_eq!(new_owner.source_chat, 9);
    assert_eq!(
        new_owner.selection_generation,
        app.selected().selection_generation()
    );
    assert!(
        app.sidebar.palette.rows().is_empty(),
        "old chat's catalog cannot stand in for the new read"
    );
    app.dispatch_intent(UiIntent::ActivateTab(original))
        .unwrap();
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.text(), "original draft");
    assert_eq!(
        app.selected().context.model.as_deref(),
        Some("original-model")
    );
    assert_eq!(
        app.selected().workbench.pane.as_ref().unwrap() as *const _,
        workbench
    );
    assert!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .open
    );
}

#[test]
fn production_mouse_routes_toggle_sections_rows_and_outside_focus_once() {
    let mut app = app();
    paint(&mut app, 186, 46);
    mouse(&mut app, 2, 0, MouseEventKind::Down(MouseButton::Left));
    assert!(app.sidebar.visible);
    mouse(&mut app, 2, 0, MouseEventKind::Up(MouseButton::Left));
    assert!(app.sidebar.visible, "release cannot replay the toggle");
    paint(&mut app, 186, 46);
    let navigation = app.sidebar.painted.as_ref().unwrap().geometry;
    let g = RailGeometry::calculate(navigation.rail.unwrap());
    mouse(
        &mut app,
        g.sections[2].x + 1,
        g.sections[2].y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.sidebar.scope, PickerKind::Chats.into());
    catalog(&mut app, chats(&[7, 8]));
    paint(&mut app, 186, 46);
    mouse(
        &mut app,
        g.rows.x + 1,
        g.rows.y + 1,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.selected().chat_id(), 8);
    assert!(app.sidebar.visible);
    paint(&mut app, 186, 46);
    mouse(
        &mut app,
        navigation.remaining.x + 2,
        navigation.remaining.bottom() - 3,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(!app.sidebar.focused && app.sidebar.visible);
    paste(&mut app, "new draft");
    assert_eq!(app.selected().editor.text(), "new draft");
    paint(&mut app, 186, 46);
    mouse(
        &mut app,
        navigation.toggle.x + 2,
        navigation.toggle.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(!app.sidebar.visible);
}

#[test]
fn stale_painted_query_selection_scope_owner_and_resize_cannot_pick() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[7, 8]));
    paint(&mut app, 186, 46);
    let g = RailGeometry::calculate(app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap());
    for change in 0..3 {
        paint(&mut app, 186, 46);
        match change {
            0 => key(&mut app, KeyCode::Down, KeyModifiers::NONE),
            1 => paste(&mut app, "changed query"),
            _ => {
                app.sidebar_section(PickerKind::Projects.into()).unwrap();
            }
        }
        mouse(
            &mut app,
            g.rows.x,
            g.rows.y,
            MouseEventKind::Down(MouseButton::Left),
        );
        assert_eq!(app.selected().chat_id(), 0);
    }
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[7]));
    paint(&mut app, 186, 46);
    crate::tui::terminal::dispatch(&mut app, Event::Resize(80, 24)).unwrap();
    mouse(
        &mut app,
        g.rows.x,
        g.rows.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.selected().chat_id(), 0);
    paint(&mut app, 186, 46);
    app.open_chat(9).unwrap();
    mouse(
        &mut app,
        g.rows.x,
        g.rows.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(
        app.selected().chat_id(),
        9,
        "old painted owner must not navigate the new chat"
    );
}

#[test]
fn sidebar_replies_reject_a_b_a_query_scope_and_epoch_changes() {
    let mut app = app();
    let a = app.selected_id();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    let stale = catalog(&mut app, chats(&[7]));
    paste(&mut app, "new query");
    app.sidebar_completion(
        PickerReply {
            ticket: stale.clone(),
            result: Ok(chats(&[99])),
        },
        None,
    );
    assert!(app.sidebar.palette.rows().is_empty());
    app.sidebar_section(PickerKind::Projects.into()).unwrap();
    app.sidebar_completion(
        PickerReply {
            ticket: stale.clone(),
            result: Err(ClientError::Forbidden),
        },
        None,
    );
    assert!(app.sidebar.palette.rows().is_empty());
    app.open_chat(8).unwrap();
    app.dispatch_intent(UiIntent::ActivateTab(a)).unwrap();
    app.sidebar_completion(
        PickerReply {
            ticket: stale,
            result: Ok(chats(&[99])),
        },
        None,
    );
    assert!(app.sidebar.palette.rows().is_empty());
    let mut ticket = catalog(&mut app, PickerData::ProjectRecords(Vec::new()));
    ticket.owner.session = Session::new(
        ticket.owner.session.connection().clone(),
        ticket.owner.session.context().clone(),
    );
    app.sidebar_completion(
        PickerReply {
            ticket,
            result: Err(ClientError::Forbidden),
        },
        None,
    );
    assert_eq!(
        app.sidebar.palette.rows().len(),
        2,
        "same labels with a new session epoch are not authority"
    );
}

#[test]
fn late_bot_thread_cannot_navigate_after_query_or_selection_change() {
    let mut app = app();
    app.open_sidebar(None).unwrap();
    for change in 0..3 {
        app.sidebar.focused = true;
        paint(&mut app, 186, 46);
        let owner = app
            .sessions
            .capture_request(app.selected_id(), RequestKind::View)
            .unwrap();
        app.sidebar.pending_bot = Some(owner.clone());
        let generation = app.sidebar.generation;
        match change {
            0 => paste(&mut app, "changed bot query"),
            1 => {
                app.open_chat(7).unwrap();
            }
            _ => key(&mut app, KeyCode::Tab, KeyModifiers::NONE),
        }
        let selected = app.selected_id();
        let status = app.selected().transcript.status.clone();
        app.selected_mut().editor.insert("keep this draft");
        app.apply_completion(Completion::SidebarBot(
            owner,
            generation,
            if change == 2 {
                Ok(Some(99))
            } else {
                Err(ClientError::Forbidden)
            },
        ))
        .unwrap();
        assert_ne!(app.sidebar.status(), BOT_OPEN_FAILURE);
        assert_eq!(app.selected().transcript.status, status);
        assert!(app.selected().editor.text().ends_with("keep this draft"));
        assert_eq!(app.selected_id(), selected);
        assert_ne!(app.selected().chat_id(), 99);
    }
    let owner = app
        .sessions
        .capture_request(app.selected_id(), RequestKind::View)
        .unwrap();
    app.sidebar.pending_bot = Some(owner.clone());
    let generation = app.sidebar.generation;
    paint(&mut app, 186, 46);
    app.apply_completion(Completion::SidebarBot(owner, generation, Ok(Some(8))))
        .unwrap();
    assert_eq!(app.selected().chat_id(), 8);
    assert!(app.sidebar.visible);
}

#[test]
fn narrow_navigation_closes_on_chat_choice_and_keeps_retained_editor() {
    let mut app = app();
    app.selected_mut().editor.insert("kept narrow draft");
    let original = app.selected_id();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[7]));
    paint(&mut app, 80, 24);
    assert!(app.sidebar.painted.as_ref().unwrap().geometry.narrow);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.sidebar.visible);
    assert_eq!(app.selected().chat_id(), 7);
    app.dispatch_intent(UiIntent::ActivateTab(original))
        .unwrap();
    assert_eq!(app.selected().editor.text(), "kept narrow draft");
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[99]));
    paint(&mut app, 3, 2);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.selected().chat_id(),
        0,
        "tiny view must not choose an invisible row"
    );
}

#[test]
fn reserved_rail_and_drawer_bounds_clamp_at_tiny_nonzero_origins() {
    for (x, y, width, height) in [
        (3, 5, 186, 46),
        (3, 5, 120, 36),
        (3, 5, 110, 24),
        (3, 5, 80, 24),
        (3, 5, 13, 7),
        (3, 5, 3, 2),
        (3, 5, 1, 1),
        (3, 5, 0, 0),
        (65520, 65520, 186, 46),
    ] {
        for open in [false, true] {
            let area = Rect::new(x, y, width, height);
            let g = NavigationGeometry::calculate(area, open);
            for rect in [g.toggle, g.tabs, g.remaining].into_iter().chain(g.rail) {
                if rect.is_empty() {
                    continue;
                }
                assert!(
                    rect.x >= area.x
                        && rect.y >= area.y
                        && rect.right() <= area.right()
                        && rect.bottom() <= area.bottom(),
                    "{rect:?} outside {area:?}"
                );
            }
            if let Some(rail) = g.rail {
                let r = RailGeometry::calculate(rail);
                for rect in [r.search, r.query, r.rows, r.status, r.help, r.back]
                    .into_iter()
                    .chain(r.sections)
                {
                    assert!(
                        rect.x >= rail.x
                            && rect.y >= rail.y
                            && rect.right() <= rail.right()
                            && rect.bottom() <= rail.bottom(),
                        "{rect:?} outside {rail:?}"
                    );
                }
                if !g.narrow {
                    assert_eq!(rail.right(), g.remaining.x);
                    assert_eq!(rail.width + g.remaining.width, area.width);
                } else {
                    assert_eq!(rail, g.remaining);
                }
            }
        }
    }
}

#[test]
fn production_rail_does_not_dim_chat_and_closed_workspace_geometry_is_exact() {
    let mut app = app();
    app.selected_mut().editor.insert("visible composer");
    let area = Rect::new(0, 0, 186, 46);
    let closed = NavigationGeometry::calculate(area, false);
    assert_eq!(closed.remaining, Rect::new(0, 1, 186, 44));
    let closed_workspace = app.selected().workbench.geometry(closed.remaining);
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(&mut app, PickerData::ProjectRecords(Vec::new()));
    let buffer = paint(&mut app, 186, 46);
    let text = buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    for expected in [
        "≡",
        "Bots",
        "Projects",
        "Chats",
        "visible composer",
        "All chats",
        "Unassigned",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
    assert!(!buffer
        .content
        .iter()
        .any(|cell| cell.modifier.contains(ratatui::style::Modifier::DIM)));
    app.close_sidebar();
    let after = NavigationGeometry::calculate(area, false);
    let workspace = app.selected().workbench.geometry(after.remaining);
    assert_eq!(after, closed);
    assert_eq!(workspace.chat, closed_workspace.chat);
    assert_eq!(workspace.pane, closed_workspace.pane);
}

#[test]
fn actual_fixed_viewport_origin_is_captured_for_production_mouse_hits() {
    let mut app = app();
    let area = Rect::new(3, 4, 186, 46);
    let mut terminal = ratatui::Terminal::with_options(
        ratatui::backend::TestBackend::new(200, 60),
        ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(area),
        },
    )
    .unwrap();
    crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
    assert_eq!(app.viewport, area);
    mouse(
        &mut app,
        area.x + 2,
        area.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.sidebar.visible);
    app.sidebar_section(PickerKind::Chats.into()).unwrap();
    catalog(&mut app, chats(&[7]));
    crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
    let g = RailGeometry::calculate(app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap());
    mouse(
        &mut app,
        g.rows.x + 1,
        g.rows.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.selected().chat_id(), 7);
}

#[test]
fn exact_source_copy_modal_blocks_toolbar_and_control_b_without_clipboard_effects() {
    let mut app = app();
    let owner = app
        .sessions
        .begin_submission(app.selected_id(), "fixture read".into())
        .unwrap();
    app.apply_runtime_envelope(crate::tui::events::RuntimeEnvelope {
        owner: owner.clone(),
        payload: crate::tui::events::RuntimeEvent::Started {
            generation: owner.request_generation,
            run_id: "fixture-run".into(),
            chat_id: 7,
        },
    })
    .unwrap();
    let ticket = app.selected().run().unwrap().ticket.clone();
    for (index, event) in [
        kanto_contracts::runs::AgentEvent::ToolStarted {
            call_id: "captured-read".into(),
            name: "file_read".into(),
            target: Some("src/exact.rs".into()),
            presentation_json: None,
        },
        kanto_contracts::runs::AgentEvent::ToolResult {
            call_id: "captured-read".into(),
            name: "file_read".into(),
            target: Some("src/exact.rs".into()),
            presentation_json: None,
            output: "exact source".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: Some(1),
        },
    ]
    .into_iter()
    .enumerate()
    {
        app.apply_runtime_envelope(crate::tui::events::RuntimeEnvelope {
            owner: owner.clone(),
            payload: crate::tui::events::RuntimeEvent::SequencedAgent(
                owner.request_generation,
                ticket.clone(),
                kanto_contracts::runs::SequencedAgentEvent {
                    sequence: index as i64 + 1,
                    event,
                },
            ),
        })
        .unwrap();
    }
    let target = app
        .selected()
        .transcript
        .transcript
        .lines()
        .iter()
        .find_map(|line| {
            app.selected()
                .transcript
                .transcript
                .tool_target(crate::tui::transcript::BlockId(line.anchor.block))
        })
        .unwrap();
    app.open_sidebar(None).unwrap();
    paint(&mut app, 186, 46);
    app.open_tool_copy(target, None).unwrap();
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    mouse(&mut app, 2, 0, MouseEventKind::Down(MouseButton::Left));
    assert!(app.sidebar.visible && app.copy_menu.is_some());
    assert!(app.clipboard_request.is_none());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.sidebar.visible && app.copy_menu.is_none());
    assert!(app.clipboard_request.is_none());
}

fn rail_text(buffer: &ratatui::buffer::Buffer, area: Rect) -> String {
    (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_rounded_box(buffer: &ratatui::buffer::Buffer, area: Rect) {
    assert!(area.width >= 2 && area.height >= 2);
    for (x, y, glyph) in [
        (area.x, area.y, "╭"),
        (area.right() - 1, area.y, "╮"),
        (area.x, area.bottom() - 1, "╰"),
        (area.right() - 1, area.bottom() - 1, "╯"),
    ] {
        assert_eq!(buffer[(x, y)].symbol(), glyph);
    }
    for x in area.x + 1..area.right() - 1 {
        assert_eq!(buffer[(x, area.bottom() - 1)].symbol(), "─");
    }
    for y in area.y + 1..area.bottom() - 1 {
        assert_eq!(buffer[(area.x, y)].symbol(), "│");
        assert_eq!(buffer[(area.right() - 1, y)].symbol(), "│");
    }
}

#[test]
fn approved_rail_has_rounded_title_and_filled_selection_without_metadata() {
    use crate::tui::theme;
    use ratatui::style::{Color, Modifier};
    for (width, height) in [(186, 46), (110, 24), (80, 24)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
            app.sidebar.group = ChatGroup::Project(51);
            app.sidebar.group_title = Some("Greeting project".into());
            catalog(&mut app, chats(&[7, 8]));
            let buffer = paint(&mut app, width, height);
            let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
            let g = RailGeometry::calculate(rail);
            assert_rounded_box(&buffer, rail);
            assert!(rail_text(&buffer, g.search).contains("Search"));
            let text = rail_text(&buffer, rail);
            for expected in [
                "Bots",
                "Projects",
                "Chats",
                "Search",
                "Chat 7",
                "Chat 8",
                "Projects / Greeting",
            ] {
                assert!(text.contains(expected), "{expected}: {text}");
            }
            for rejected in [
                "Navigation",
                "Close",
                "· chats",
                "fixture",
                "page 1",
                "loaded",
            ] {
                assert!(!text.contains(rejected), "{rejected}: {text}");
            }
            for rect in [
                g.sections[2],
                Rect::new(g.rows.x, g.rows.y, g.rows.width, 1),
            ] {
                for x in rect.x..rect.right() {
                    let cell = &buffer[(x, rect.y)];
                    if no_color {
                        assert!(cell.modifier.contains(Modifier::REVERSED));
                    } else {
                        assert_eq!(cell.bg, theme::SELECTED);
                    }
                }
            }
            if no_color {
                for y in rail.y..rail.bottom() {
                    for x in rail.x..rail.right() {
                        assert_eq!(buffer[(x, y)].fg, Color::Reset);
                        assert_eq!(buffer[(x, y)].bg, Color::Reset);
                    }
                }
            } else {
                assert_eq!(buffer[(g.query.x, g.query.y)].bg, theme::SIDEBAR);
                assert_eq!(buffer[(g.rows.x, g.rows.bottom() - 1)].bg, theme::SIDEBAR);
            }
        }
    }
}

#[test]
fn project_paths_and_bot_model_metadata_are_not_navigation_chrome() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(
        &mut app,
        PickerData::ProjectRecords(vec![StoredProject {
            made_by: None,
            id: 51,
            title: "Named project".into(),
            location: Some("/hidden/metadata/path".into()),
        }]),
    );
    key(&mut app, KeyCode::End, KeyModifiers::NONE);
    let buffer = paint(&mut app, 186, 46);
    let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
    let text = rail_text(&buffer, rail);
    assert!(text.contains("Named project"));
    assert!(!text.contains("/hidden/metadata/path"));
    app.sidebar_section(PickerScope::Bots).unwrap();
    catalog(
        &mut app,
        PickerData::Bots(
            serde_json::from_value(serde_json::json!([
                {"id":"review", "name":"Code reviewer", "icon":"R", "instructions":"Review",
                 "agent_id":"hidden-agent", "provider":"hidden-provider", "model":"hidden-model",
                 "thinking_variant":"low", "machine":"hidden-machine", "created_at":0}
            ]))
            .unwrap(),
        ),
    );
    let buffer = paint(&mut app, 186, 46);
    let text = rail_text(&buffer, rail);
    assert!(text.contains("Code reviewer"));
    assert!(!text.contains("hidden-"));
}

#[test]
fn search_row_hits_focus_without_opening_rows_and_unicode_tail_cursor_stays_inside() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    let needle = "Long search café 世界 👩‍💻 e\u{301} 終";
    paste(&mut app, needle);
    catalog(&mut app, chats(&[7]));
    paint(&mut app, 110, 24);
    let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
    let g = RailGeometry::calculate(rail);
    key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert!(!app.sidebar.focused);
    paint(&mut app, 110, 24);
    for (x, y) in [
        (g.search.x, g.search.y),
        (g.query.x, g.query.y),
        (g.search.right() - 1, g.search.bottom() - 1),
        (g.rows.x, g.rows.y - 1),
    ] {
        mouse(&mut app, x, y, MouseEventKind::Down(MouseButton::Left));
        assert!(app.sidebar.focused);
        assert_eq!(
            app.selected().chat_id(),
            0,
            "Search borders/padding cannot pick a row"
        );
        assert_eq!(query(&app), needle);
        paint(&mut app, 110, 24);
    }
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 24)).unwrap();
    crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
    let cursor = terminal.get_cursor_position().unwrap();
    assert!(contains(g.query, cursor.x, cursor.y));
    let text = rail_text(terminal.backend().buffer(), g.query);
    for cluster in ["👩‍💻", "e\u{301}", "終"] {
        assert!(
            text.contains(cluster),
            "complete grapheme missing from query tail: {text}"
        );
    }
    assert!(
        !text.contains("Long search"),
        "long input shows its editable tail"
    );
    assert_eq!(
        terminal.backend().buffer()[(g.search.x, g.search.y)].symbol(),
        "›"
    );
    mouse(
        &mut app,
        g.rows.x + 1,
        g.rows.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(
        app.selected().chat_id(),
        7,
        "first row hit starts below the enclosed Search"
    );
}

#[test]
fn compact_back_click_uses_captured_scope_without_retargeting_the_draft() {
    let mut app = app();
    app.selected_mut().editor.insert("retained draft");
    let context = app.selected().context.clone();
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(
        &mut app,
        PickerData::ProjectRecords(vec![StoredProject {
            made_by: None,
            id: 51,
            title: "Scoped project".into(),
            location: None,
        }]),
    );
    key(&mut app, KeyCode::Home, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    catalog(&mut app, chats(&[7]));
    paint(&mut app, 80, 24);
    let g = RailGeometry::calculate(app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap());
    paste(&mut app, "new query");
    mouse(
        &mut app,
        g.back.x,
        g.back.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(
        app.sidebar.group,
        ChatGroup::Project(51),
        "old painted Back is rejected too"
    );
    paint(&mut app, 80, 24);
    mouse(
        &mut app,
        g.back.x,
        g.back.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.sidebar.scope, PickerKind::Projects.into());
    assert_eq!(app.sidebar.group, ChatGroup::All);
    assert!(app.sidebar.visible);
    assert_eq!(app.selected().editor.text(), "retained draft");
    assert_eq!(app.selected().context, context);
}

#[test]
fn navigation_reports_load_failures_without_losing_empty_results_or_more_pages() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    let buffer = paint(&mut app, 110, 24);
    let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
    let inner = Rect::new(rail.x + 1, rail.y + 1, rail.width - 2, rail.height - 2);
    let compact = |buffer: &ratatui::buffer::Buffer| {
        rail_text(buffer, inner)
            .split_whitespace()
            .collect::<String>()
    };
    assert!(!compact(&buffer).contains("Loading…"));
    assert_eq!(app.sidebar.status(), "");
    for error in [
        ClientError::Forbidden,
        ClientError::Offline,
        ClientError::ResponseTooLarge,
    ] {
        let mut context = app.picker_context(true);
        context.chat_group = app.sidebar.group.clone();
        let request = app
            .sidebar
            .palette
            .open(
                app.sidebar.scope,
                app.sidebar.owner.clone().unwrap(),
                context,
            )
            .unwrap();
        app.sidebar_completion(
            PickerReply {
                ticket: request.ticket,
                result: Err(error.clone()),
            },
            None,
        );
        let buffer = paint(&mut app, 110, 24);
        assert!(
            !compact(&buffer).contains(&error.to_string().split_whitespace().collect::<String>())
        );
        assert_eq!(app.sidebar.status(), "Couldn't load the chats.");
        assert!(compact(&buffer).contains("Couldn'tloadthechats."));
        assert!(app.sidebar.palette.rows().is_empty());
        assert_rounded_box(&buffer, rail);
    }
    catalog(&mut app, chats(&[]));
    assert!(compact(&paint(&mut app, 110, 24)).contains("Nochatsyet."));
    let PickerData::Chats(mut page) = chats(&[7]) else {
        unreachable!()
    };
    page.next = Some(kanto_contracts::conversations::browse::ChatCursor {
        bucket: 0,
        position: 0,
        updated_at: "fixture".into(),
        id: 7,
        revision: 1,
    });
    catalog(&mut app, PickerData::Chats(page));
    let buffer = paint(&mut app, 110, 24);
    assert!(
        compact(&buffer).contains("Ctrl+↓more"),
        "next-page omission must stay discoverable"
    );
    assert_eq!(app.sidebar.status(), "");
    assert!(!compact(&buffer).contains("page1"));
}

#[test]
fn failed_bot_action_shows_once_in_the_sidebar_and_retains_the_draft() {
    let mut app = app();
    app.open_sidebar(None).unwrap();
    let owner = app
        .sessions
        .capture_request(app.selected_id(), RequestKind::View)
        .unwrap();
    app.selected_mut().editor.insert("keep this draft");
    app.sidebar.pending_bot = Some(owner.clone());
    let generation = app.sidebar.generation;
    assert_eq!(app.sidebar.status(), "");
    app.apply_completion(Completion::SidebarBot(
        owner,
        generation,
        Err(ClientError::Forbidden),
    ))
    .unwrap();
    assert_eq!(app.sidebar.status(), BOT_OPEN_FAILURE);
    assert!(app.sidebar.pending_bot.is_none());
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let buffer = paint(&mut app, width, height);
            let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
            let text = rail_text(&buffer, rail);
            assert!(!text.contains("Opening bot") && !text.contains("Not connected"));
            let notice = Rect::new(rail.x + 1, rail.y + 1, rail.width - 2, rail.height - 2);
            let all = rail_text(&buffer, Rect::new(0, 0, width, height));
            let expected = BOT_OPEN_FAILURE.split_whitespace().collect::<String>();
            assert_eq!(
                rail_text(&buffer, notice)
                    .split_whitespace()
                    .collect::<String>()
                    .matches(&expected)
                    .count(),
                1
            );
            assert!(!text.contains(&ClientError::Forbidden.to_string()));
            assert_eq!(all.matches("Couldn't open").count(), 1);
            let phrase = "Couldn't open";
            let cells = buffer
                .content
                .windows(phrase.len())
                .find(|cells| cells.iter().map(|cell| cell.symbol()).collect::<String>() == phrase)
                .expect("painted bot-open failure");
            let tone = crate::tui::theme::color(no_color, crate::tui::theme::RED);
            assert!(cells.iter().all(|cell| cell.fg == tone));
            assert!(!app.selected().transcript.status.contains("Couldn't open"));
        }
    }
    assert_eq!(app.selected().editor.text(), "keep this draft");
    assert_eq!(app.selected().chat_id(), 0);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    assert_ne!(app.sidebar.status(), BOT_OPEN_FAILURE);
}

#[test]
fn long_unicode_labels_elide_only_the_projection_and_keep_the_exact_captured_chat_name() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    let title = "Review café 👩‍💻 e\u{301} 世界 and the complete original title";
    catalog(
        &mut app,
        PickerData::Chats(ChatPage {
            project_count: None,
            solo_threads: Vec::new(),
            chats: vec![StoredChatSummary {
                started_by: None,
                running_since: None,
                queued: false,
                unread: 0,
                order: None,
                id: 7,
                title: title.into(),
                updated_at: "hidden timestamp".into(),
                seen_through: None,
                last_message_id: None,
                project_id: None,
                bot_ids: Vec::new(),
                limited: false,
                resets_at: None,
                stop: None,
            }],
            next: None,
            revision: 1,
        }),
    );
    let buffer = paint(&mut app, 110, 24);
    let g = RailGeometry::calculate(app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap());
    let text = rail_text(&buffer, Rect::new(g.rows.x, g.rows.y, g.rows.width, 1));
    for expected in ["Review café", "👩‍💻", "e\u{301}", "…"] {
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(app.sidebar.palette.rows()[0].label, title);
    mouse(
        &mut app,
        g.rows.x + 1,
        g.rows.y,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.selected().title(), title);
    assert_eq!(app.selected().chat_id(), 7);
}

#[test]
fn resized_boxed_search_keeps_loading_selection_and_never_opens_an_unpainted_tiny_row() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[7, 8, 9]));
    key(&mut app, KeyCode::End, KeyModifiers::NONE);
    app.refresh_sidebar().unwrap();
    for (width, height) in [(186, 46), (13, 7), (3, 2), (80, 24)] {
        paint(&mut app, width, height);
        assert!(app.sidebar.palette.rows().is_empty());
    }
    catalog(&mut app, chats(&[7, 8, 9]));
    paint(&mut app, 186, 46);
    let rows = app.sidebar.palette.rows();
    let selected = app.sidebar.palette.projection(&rows).unwrap().selected;
    assert_eq!(rows[selected].label, "Chat 9");
    paint(&mut app, 13, 7);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.selected().chat_id(), 0);
    paint(&mut app, 186, 46);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.selected().chat_id(), 9);
}

#[test]
fn narrow_navigation_is_opaque_and_leaves_cells_outside_its_bounds_untouched() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    catalog(&mut app, chats(&[7]));
    let area = Rect::new(3, 4, 70, 20);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 28)).unwrap();
    terminal
        .draw(|frame| {
            for y in 0..28 {
                frame.render_widget(
                    ratatui::widgets::Paragraph::new("X".repeat(80)),
                    Rect::new(0, y, 80, 1),
                );
            }
            crate::tui::views::sidebar::draw(frame, area, &app.sidebar, false, true);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert!(!rail_text(buffer, area).contains('X'));
    for y in 0..28 {
        for x in 0..80 {
            if !contains(area, x, y) {
                assert_eq!(buffer[(x, y)].symbol(), "X");
            }
        }
    }
    assert_rounded_box(buffer, area);
}

#[test]
fn every_tiny_cell_is_bounded_and_borders_never_overlap_row_hits() {
    for width in 0..=34 {
        for height in 0..=20 {
            let area = Rect::new(3, 5, width, height);
            let g = RailGeometry::calculate(area);
            for rect in [g.search, g.query, g.rows, g.status, g.help, g.back]
                .into_iter()
                .chain(g.sections)
            {
                assert!(
                    rect.x >= area.x
                        && rect.y >= area.y
                        && rect.right() <= area.right()
                        && rect.bottom() <= area.bottom()
                );
                if rect.is_empty() {
                    continue;
                }
                assert!(rect.x > area.x && rect.right() < area.right());
                assert!(rect.y > area.y && rect.bottom() < area.bottom());
            }
            if !g.query.is_empty() {
                assert_eq!(g.search.height, 1);
                assert_eq!(g.query.y, g.search.y);
                assert_eq!(g.query.x, g.search.x + 2);
                assert_eq!(g.query.right(), g.search.right());
            }
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    if x == area.x
                        || x + 1 == area.right()
                        || y == area.y
                        || y + 1 == area.bottom()
                        || contains(g.search, x, y)
                    {
                        assert!(!contains(g.rows, x, y));
                    }
                }
            }
            let mut app = app();
            app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
            catalog(&mut app, chats(&[7]));
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 28)).unwrap();
            terminal
                .draw(|frame| {
                    crate::tui::views::sidebar::draw(frame, area, &app.sidebar, false, true)
                })
                .unwrap();
        }
    }
}

#[test]
fn scoped_sidebar_catalog_requests_use_existing_typed_queries_not_local_catalogs() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    let owner = app.sidebar.owner.clone().unwrap();
    let request = app
        .sidebar
        .palette
        .open(
            PickerKind::Projects.into(),
            owner.clone(),
            PickerContext {
                navigation: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(matches!(request.query, PickerQuery::ProjectRecords));
    let request = app
        .sidebar
        .palette
        .open(
            PickerKind::Chats.into(),
            owner,
            PickerContext {
                navigation: true,
                chat_group: ChatGroup::Unassigned,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        matches!(request.query, PickerQuery::Chats(request) if request.group == ChatGroup::Unassigned && request.limit == 10)
    );
}

#[test]
fn chat_rows_join_real_run_states_and_push_refresh_keeps_the_draft() {
    use kanto_contracts::runs::history::{RunKind, RunOrigin, RunRecord};
    let active = RunRecord {
        run_id: "active".into(),
        chat_id: 7,
        parent_run_id: None,
        kind: RunKind::Chat,
        title: "Chat 7".into(),
        agent_id: None,
        agent_name: None,
        assignment: None,
        model: None,
        project_id: None,
        bot_id: None,
        origin: RunOrigin::Session,
        created_at: 100,
        settled_at: None,
        status: RunLifecycleState::Running,
        worker_count: 0,
        step: None,
        report: None,
    };
    let runs = RunPage {
        runs: vec![
            RunRecord {
                run_id: "idle".into(),
                chat_id: 9,
                status: RunLifecycleState::Completed,
                ..active.clone()
            },
            RunRecord {
                run_id: "failed".into(),
                chat_id: 8,
                status: RunLifecycleState::Failed,
                ..active.clone()
            },
            active,
        ],
        next_before: None,
    };
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.selected_mut().editor.insert("retained draft");
            app.open_sidebar(None).unwrap();
            let PickerData::Chats(page) = chats(&[7, 8, 9, 10]) else {
                unreachable!()
            };
            catalog(&mut app, PickerData::SidebarChats(page, runs.clone()));
            let buffer = paint(&mut app, width, height);
            let g = RailGeometry::calculate(
                app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap(),
            );
            for (index, expected) in ["▌ Chat 7", "  Chat 8", "  Chat 9", "  Chat 10"]
                .iter()
                .enumerate()
            {
                let text = rail_text(&buffer, g.rows);
                assert!(
                    text.lines().any(|row| row.starts_with(expected)),
                    "{index}: {text}"
                );
            }
            let text = rail_text(&buffer, g.rows);
            let working = text.lines().find(|row| row.contains("Chat 7")).unwrap();
            assert!(working.contains(['◐', '◓', '◑', '◒']));
            assert!(
                !text
                    .lines()
                    .find(|row| row.contains("Chat 8"))
                    .unwrap()
                    .contains('×'),
                "a history failure alone does not establish that it is unseen"
            );
            eprintln!(
                "chat states {width}x{height} NO_COLOR={no_color}\n{}",
                rail_text(&buffer, g.rows)
            );
            let (sender, updates) = tokio::sync::mpsc::channel(32);
            let (cancel, _) = tokio::sync::oneshot::channel();
            app.sidebar.push = Some(SidebarPush {
                session: app.selected().session().clone(),
                updates,
                _cancel: cancel,
            });
            sender.try_send(Ok(())).unwrap();
            let pending = paint(&mut app, width, height);
            assert!(app.sidebar.palette.sidebar_loading());
            assert_eq!(app.sidebar.status(), "");
            assert_eq!(app.sidebar.palette.rows().len(), 4);
            let pending_text = rail_text(&pending, g.rows);
            assert!(pending_text.contains("Chat 7") && !pending_text.contains("Loading…"));
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            assert_eq!(app.selected().chat_id(), 0);
            let ticket = app.sidebar.palette.sidebar_reload().unwrap().ticket;
            app.apply_completion(Completion::Sidebar(
                PickerReply {
                    ticket,
                    result: Err(ClientError::Offline),
                },
                None,
            ))
            .unwrap();
            assert_eq!(app.sidebar.palette.rows().len(), 4);
            assert_eq!(app.sidebar.status(), "");
            let failed = paint(&mut app, width, height);
            let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
            let text = rail_text(&failed, rail);
            assert!(text.contains("Chat 7") && !text.contains(&ClientError::Offline.to_string()));
            assert!(app.sidebar.chats.contains_key(&7));
            if no_color {
                assert!(failed
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
            eprintln!("quiet read {width}x{height} NO_COLOR={no_color}\n{text}");
            sender.try_send(Ok(())).unwrap();
            paint(&mut app, width, height);
            assert!(app.sidebar.palette.sidebar_loading());
            let ticket = app.sidebar.palette.sidebar_reload().unwrap().ticket;
            app.apply_completion(Completion::Sidebar(
                PickerReply {
                    ticket,
                    result: Ok(chats(&[7, 8, 9, 10])),
                },
                None,
            ))
            .unwrap();
            assert!(!app.sidebar.palette.sidebar_loading());
            assert_eq!(app.selected().editor.text(), "retained draft");
            assert_eq!(app.selected().chat_id(), 0);
        }
    }
}

#[test]
fn chat_activity_time_renders_beside_titles_with_a_fixed_clock() {
    const NOW: i64 = 1_794_657_600;
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.open_sidebar(None).unwrap();
            let PickerData::Chats(mut page) = chats(&[7, 8, 9, 10, 11]) else {
                unreachable!()
            };
            for (chat, seconds) in page
                .chats
                .iter_mut()
                .zip([40, 720, 10_800, 172_800, 2_592_000])
            {
                chat.updated_at = (NOW - seconds).to_string();
            }
            catalog(&mut app, PickerData::Chats(page));
            paint(&mut app, width, height);
            let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
            let g = RailGeometry::calculate(rail);
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    crate::tui::views::sidebar::draw_at(
                        frame,
                        rail,
                        &app.sidebar,
                        no_color,
                        true,
                        NOW,
                        &jiff::tz::TimeZone::UTC,
                    )
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text = rail_text(buffer, g.rows);
            assert!(text
                .lines()
                .any(|line| line.trim_start().starts_with("Today ─")));
            let utc_plus_twelve = jiff::tz::TimeZone::fixed(jiff::tz::offset(12));
            assert_eq!(app.sidebar.day(0, NOW, &utc_plus_twelve), Some("Yesterday"));
            for (index, when) in ["now", "12m", "3h", "2d", "Oct 15"].iter().enumerate() {
                assert!(
                    text.lines()
                        .any(|row| row.contains(&format!("Chat {}", index + 7))
                            && row.ends_with(when)),
                    "{text}"
                );
            }
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
            eprintln!(
                "chat times {width}x{height} NO_COLOR={no_color}\n{}",
                rail_text(buffer, g.rows)
            );
        }
    }
}

#[test]
fn project_rows_open_the_project_before_its_chats_are_loaded() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(
        &mut app,
        PickerData::ProjectRecords(vec![
            StoredProject {
                made_by: None,
                id: 51,
                title: "Research lab".into(),
                location: None,
            },
            StoredProject {
                made_by: None,
                id: 52,
                title: "Personal".into(),
                location: None,
            },
        ]),
    );
    assert_eq!(
        app.sidebar
            .palette
            .rows()
            .iter()
            .map(|row| row.label)
            .collect::<Vec<_>>(),
        ["Research lab", "Personal", "All chats", "Unassigned"]
    );
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.sidebar.group, ChatGroup::Project(51));
    assert_eq!(app.selected().chat_id(), 0);
    catalog(&mut app, chats(&[9, 7]));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.selected().chat_id(), 9);
    assert_eq!(app.selected().title(), "Chat 9");
}

#[test]
fn open_project_and_back_retain_overview_and_each_project_selection() {
    let mut app = app();
    app.selected_mut().editor.insert("retained draft");
    let context = app.selected().context.clone();
    let projects = || {
        PickerData::ProjectRecords(
            [51, 52]
                .into_iter()
                .map(|id| StoredProject {
                    made_by: None,
                    id,
                    title: "Research lab".into(),
                    location: None,
                })
                .collect(),
        )
    };
    app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
    catalog(&mut app, projects());
    paste(&mut app, "Research");
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.sidebar.group, ChatGroup::Project(52));
    catalog(&mut app, chats(&(1..=10).collect::<Vec<_>>()));
    paste(&mut app, "project query");
    catalog(&mut app, chats(&(1..=10).collect::<Vec<_>>()));
    paint(&mut app, 80, 24);
    key(&mut app, KeyCode::End, KeyModifiers::NONE);
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let buffer = paint(&mut app, width, height);
            let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
            let text = rail_text(&buffer, rail);
            assert!(text.contains("Projects / Research lab") && text.contains("‹ Back"));
            eprintln!("OPEN PROJECT {width}x{height} NO_COLOR={no_color}\n{text}");
        }
    }
    paint(&mut app, 80, 24);
    let first = app.sidebar.palette.rows()[0].label.to_owned();
    key(&mut app, KeyCode::Backspace, KeyModifiers::CONTROL);
    catalog(&mut app, projects());
    assert_eq!(app.sidebar.scope, PickerKind::Projects.into());
    assert_eq!(app.sidebar.group, ChatGroup::All);
    assert_eq!(query(&app), "Research");
    let rows = app.sidebar.palette.rows();
    assert_eq!(app.sidebar.palette.projection(&rows).unwrap().selected, 1);
    key(&mut app, KeyCode::Home, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.sidebar.group, ChatGroup::Project(51));
    assert_eq!(query(&app), "");
    catalog(&mut app, chats(&[7]));
    key(&mut app, KeyCode::Backspace, KeyModifiers::CONTROL);
    catalog(&mut app, projects());
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.sidebar.group, ChatGroup::Project(52));
    assert_eq!(query(&app), "project query");
    catalog(&mut app, chats(&(1..=10).collect::<Vec<_>>()));
    assert_eq!(app.sidebar.palette.rows()[0].label, first);
    let rows = app.sidebar.palette.rows();
    assert_eq!(
        rows[app.sidebar.palette.projection(&rows).unwrap().selected].label,
        "Chat 10"
    );
    assert_eq!(app.selected().editor.text(), "retained draft");
    assert_eq!(app.selected().context, context);
}

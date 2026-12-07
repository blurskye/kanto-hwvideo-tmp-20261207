use super::*;

#[test]
fn sidebar_tab_row_clamps_arrows_and_home_end_with_visible_focus() {
    use ratatui::style::{Color, Modifier};
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.open_sidebar(None).unwrap();
            key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
            for (code, index) in [
                (KeyCode::Home, 0),
                (KeyCode::Left, 0),
                (KeyCode::Right, 1),
                (KeyCode::End, 2),
                (KeyCode::Right, 2),
                (KeyCode::Left, 1),
            ] {
                key(&mut app, code, KeyModifiers::NONE);
                assert_eq!(app.sidebar.scope, SECTIONS[index]);
                catalog(
                    &mut app,
                    match index {
                        0 => PickerData::Bots(vec![]),
                        1 => PickerData::ProjectRecords(vec![]),
                        _ => chats(&[7]),
                    },
                );
                let buffer = paint(&mut app, width, height);
                let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
                let g = RailGeometry::calculate(rail);
                let cell = &buffer[(g.sections[index].x, g.sections[index].y)];
                assert!(cell
                    .modifier
                    .contains(Modifier::UNDERLINED | Modifier::BOLD));
                assert!(!buffer[(g.query.x, g.query.y)]
                    .modifier
                    .contains(Modifier::UNDERLINED));
                if no_color {
                    assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
                    assert!(cell.modifier.contains(Modifier::REVERSED));
                }
                eprintln!(
                    "focused tabs {width}x{height} NO_COLOR={no_color} {}\n{}",
                    SECTION_LABELS[index],
                    rail_text(&buffer, rail)
                );
            }
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            assert!(!app.sidebar.tabs_focused && app.sidebar.focused);
            assert_eq!(app.selected().chat_id(), 0);
        }
    }
}

#[test]
fn search_list_owns_navigation_and_sections_retain_query_and_scroll() {
    let mut app = app();
    app.open_sidebar(None).unwrap();
    paste(&mut app, "chat query");
    let ids = (1..=10).collect::<Vec<_>>();
    catalog(&mut app, chats(&ids));
    paint(&mut app, 80, 18);
    for code in [KeyCode::Left, KeyCode::Right, KeyCode::Home, KeyCode::End] {
        key(&mut app, code, KeyModifiers::NONE);
        assert_eq!(app.sidebar.scope, PickerKind::Chats.into());
        assert!(!app.sidebar.tabs_focused);
    }
    let first = app.sidebar.palette.rows()[0].label.to_owned();
    assert_ne!(first, "Chat 1");
    key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    key(&mut app, KeyCode::Left, KeyModifiers::NONE);
    catalog(&mut app, PickerData::ProjectRecords(vec![]));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    paste(&mut app, "project query");
    key(&mut app, KeyCode::F(6), KeyModifiers::SHIFT);
    catalog(&mut app, PickerData::Bots(vec![]));
    paste(&mut app, "bot query");
    key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    key(&mut app, KeyCode::End, KeyModifiers::NONE);
    catalog(&mut app, chats(&ids));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(query(&app), "chat query");
    assert_eq!(app.sidebar.palette.rows()[0].label, first);
    let rows = app.sidebar.palette.rows();
    assert_eq!(
        rows[app.sidebar.palette.projection(&rows).unwrap().selected].label,
        "Chat 10"
    );
    assert_eq!(app.selected().chat_id(), 0);
    key(&mut app, KeyCode::F(6), KeyModifiers::SHIFT);
    assert_eq!(query(&app), "project query");
    key(&mut app, KeyCode::F(6), KeyModifiers::SHIFT);
    assert_eq!(query(&app), "bot query");
}

#[test]
fn focused_rail_keeps_query_and_back_stack_when_control_keys_transfer_focus() {
    for (back, next) in [
        (KeyCode::Left, KeyCode::Right),
        (KeyCode::Char('h'), KeyCode::Char('l')),
    ] {
        let mut app = app();
        app.selected_mut().editor.insert("retained draft");
        app.open_sidebar(Some(PickerKind::Projects.into())).unwrap();
        catalog(&mut app, PickerData::ProjectRecords(vec![]));
        paste(&mut app, "project query");
        paint(&mut app, 186, 46);
        for code in [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Char('h'),
            KeyCode::Char('l'),
        ] {
            key(&mut app, code, KeyModifiers::ALT);
        }
        assert_eq!(app.sidebar.scope, PickerKind::Projects.into());
        assert_eq!(query(&app), "project query");
        key(&mut app, back, KeyModifiers::CONTROL);
        assert!(app.sidebar.focused, "no wrap at the left edge");
        key(&mut app, next, KeyModifiers::CONTROL);
        assert!(!app.sidebar.focused && app.sidebar.visible);
        assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
        assert_eq!(app.sidebar.scope, PickerKind::Projects.into());
        key(&mut app, back, KeyModifiers::CONTROL);
        assert!(app.sidebar.focused && app.sidebar.visible);
        assert_eq!(query(&app), "project query");
        key(&mut app, next, KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        assert_eq!(
            app.sidebar.scope,
            PickerKind::Projects.into(),
            "shifted navigation belongs to the right pane only"
        );
        key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
        assert_eq!(app.sidebar.scope, PickerKind::Chats.into());
        key(&mut app, KeyCode::Backspace, KeyModifiers::CONTROL);
        assert_eq!(app.sidebar.scope, PickerKind::Projects.into());
        assert_eq!(query(&app), "project query");
        assert_eq!(app.selected().editor.text(), "retained draft");
        key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(
            query(&app),
            "project quer",
            "Backspace is query editing, not Ctrl+H navigation"
        );
        assert!(app.sidebar.visible && app.sidebar.focused);
    }
}

#[test]
fn control_down_requests_the_next_page_without_activating_a_chat_or_switching_tabs() {
    let mut app = app();
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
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
    let id = app.selected_id();
    key(&mut app, KeyCode::Down, KeyModifiers::ALT);
    assert!(
        app.sidebar.palette.has_next(),
        "Alt+Down must not consume the next-page cursor"
    );
    assert_eq!(app.sidebar.status(), "");
    assert_eq!(app.sidebar.palette.rows()[0].label, "Chat 7");
    let stamp = app.sidebar.palette.stamp().unwrap();
    key(&mut app, KeyCode::Down, KeyModifiers::CONTROL);
    assert!(!app.sidebar.palette.has_next());
    assert_eq!(app.sidebar.status(), "");
    assert!(app.sidebar.palette.sidebar_loading());
    assert!(
        !app.sidebar.palette.matches_stamp(
            &stamp,
            id,
            app.selected().session(),
            app.selected().selection_generation(),
            app.selected().chat_id()
        ),
        "next page must invalidate old painted choices"
    );
    assert_eq!(app.selected_id(), id);
    assert_eq!(app.selected().chat_id(), 0);
    assert!(app.sidebar.visible && app.sidebar.focused);
    assert!(app.selected().pending().is_none());
}

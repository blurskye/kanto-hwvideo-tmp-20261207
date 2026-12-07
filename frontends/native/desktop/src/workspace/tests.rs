use super::*;
use gpui::{AppContext, TestAppContext};
use kanto_client::http::HttpConnection;

fn dashboard_workspace(cx: &mut TestAppContext) -> Entity<Workspace> {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    cx.new(|cx| test_workspace(cx))
}

#[gpui::test]
fn back_to_app_preserves_the_selected_chat_and_tab(cx: &mut TestAppContext) {
    let workspace = dashboard_workspace(cx);
    let (view, index, count, settings) = workspace.update(cx, |workspace, cx| {
        workspace.open_chat(23, cx);
        let view = workspace.active_chat().unwrap().clone();
        let index = workspace.active;
        let count = workspace.tabs.len();
        workspace.open_settings_page(Page::Shortcuts, cx);
        (
            view,
            index,
            count,
            workspace.settings.as_ref().unwrap().0.clone(),
        )
    });
    settings.update(cx, |_, cx| cx.emit(SettingsEvent::Close));
    workspace.update(cx, |workspace, _| {
        assert!(workspace.settings.is_none());
        assert_eq!(workspace.active, index);
        assert_eq!(workspace.tabs.len(), count);
        assert_eq!(workspace.active_chat(), Some(&view));
        assert_eq!(
            workspace.current_saved_chat().map(|(_, chat)| chat),
            Some(23)
        );
    });
}

#[gpui::test]
fn sidebar_footer_orders_controls_and_opens_usage(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    cx.run_until_parked();
    let machine = cx.debug_bounds("sidebar-machine").unwrap();
    let dashboard = cx.debug_bounds("sidebar-dashboard").unwrap();
    let usage = cx.debug_bounds("sidebar-usage").unwrap();
    let settings = cx.debug_bounds("sidebar-settings").unwrap();
    assert!(machine.size.width > dashboard.size.width);
    assert!(machine.center().x < dashboard.center().x);
    assert!(dashboard.center().x < usage.center().x);
    assert!(usage.center().x < settings.center().x);
    assert!(cx.debug_bounds("sidebar-dashboard-badge").is_none());

    cx.simulate_click(usage.center(), gpui::Modifiers::default());
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace.settings.as_ref().unwrap().0.read(cx).page(),
            Page::Usage
        );
    });
}

#[gpui::test]
fn dashboard_opens_in_the_workspace_strip(cx: &mut TestAppContext) {
    let workspace = dashboard_workspace(cx);
    workspace.update(cx, |workspace, cx| {
        let index = workspace.tabs.len();
        workspace.open_dashboard(cx);
        assert_eq!(workspace.active, index);
        assert_eq!(workspace.tab_title(index, cx), "Dashboard");
        assert!(workspace.dashboard_focused());
        assert!(workspace.active_chat().is_none());
    });
}

#[gpui::test]
fn dashboard_reuses_its_existing_tab(cx: &mut TestAppContext) {
    let workspace = dashboard_workspace(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.open_dashboard(cx);
        let index = workspace.active;
        workspace.push_tab(None, cx);
        let count = workspace.tabs.len();
        workspace.open_dashboard(cx);
        workspace.open_dashboard(cx);
        assert_eq!(workspace.tabs.len(), count);
        assert_eq!(workspace.active, index);
    });
}

#[gpui::test]
fn dashboard_closes_to_its_neighbour(cx: &mut TestAppContext) {
    let workspace = dashboard_workspace(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.open_dashboard(cx);
        let index = workspace.active;
        workspace.push_tab(None, cx);
        let right = workspace.active_chat().unwrap().clone();
        workspace.open_dashboard(cx);
        workspace.close_tab(index, cx);
        assert_eq!(workspace.active_chat(), Some(&right));
        assert!(!workspace
            .tabs
            .iter()
            .any(|tab| matches!(tab, OpenTab::Dashboard { .. })));
        assert!(!workspace
            .closed
            .iter()
            .any(|tab| matches!(tab, OpenTab::Dashboard { .. })));
    });
}

#[gpui::test]
fn switching_back_restores_the_dashboard_view_in_place(cx: &mut TestAppContext) {
    let workspace = dashboard_workspace(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.open_dashboard(cx);
        let index = workspace.active;
        let OpenTab::Dashboard { view, .. } = &workspace.tabs[index] else { panic!("Dashboard tab") };
        let view = view.clone();
        workspace.select_tab(0, cx);
        assert!(!workspace.dashboard_focused());
        workspace.select_tab(index, cx);
        assert!(workspace.dashboard_focused());
        assert!(matches!(&workspace.tabs[index], OpenTab::Dashboard { view: restored, .. } if restored == &view));
    });
}

#[gpui::test]
fn scheduled_opens_as_a_tab_beside_the_chat_tabs(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let workspace = cx.new(|cx| test_workspace(cx));
    let scheduled_of = |workspace: &Workspace, machine: &MachineKey| {
        workspace
            .tabs
            .iter()
            .find_map(|tab| tab.schedules_of(machine))
            .map(|page| page.entity_id())
    };
    let paired = workspace.update(cx, |workspace, cx| {
        workspace.open_machine_chat(session("paired"), 1, cx);
        let paired = workspace.tabs[workspace.active]
            .chat()
            .unwrap()
            .view
            .clone();
        let chats = workspace.tabs.len();
        workspace.open_scheduled(cx);
        assert!(workspace.scheduled_focused());
        assert_eq!(workspace.tabs.len(), chats + 1);
        assert_eq!(workspace.tab_title(workspace.active, cx), "Scheduled");
        assert!(workspace.active_chat().is_none());
        let scheduled = scheduled_of(workspace, &None).unwrap();
        workspace.open_dashboard(cx);
        assert!(workspace.dashboard_focused());
        assert!(!workspace.scheduled_focused());
        // Opening it again shows the same tab.
        workspace.open_scheduled(cx);
        assert_eq!(workspace.tabs.len(), chats + 2);
        assert_eq!(scheduled_of(workspace, &None), Some(scheduled));
        // Each machine has its own.
        workspace.open_scheduled_on(session("paired"), None, cx);
        assert_eq!(workspace.tabs.len(), chats + 3);
        assert_ne!(
            scheduled_of(workspace, &Some("paired".into())),
            Some(scheduled)
        );
        // A closed Scheduled tab comes back as it was.
        workspace.close_tab(workspace.active, cx);
        assert!(scheduled_of(workspace, &Some("paired".into())).is_none());
        workspace.open_scheduled_on(session("paired"), None, cx);
        assert!(workspace.scheduled_focused());
        let page = workspace.tabs[workspace.active]
            .schedules_of(&Some("paired".into()))
            .unwrap()
            .clone();
        page.update(cx, |page, cx| {
            cx.emit(ScheduleEvent::OpenChat(page.session().clone(), 1));
        });
        paired
    });
    workspace.update(cx, |workspace, cx| {
        assert!(!workspace.scheduled_focused());
        assert_eq!(
            workspace.tabs[workspace.active].chat().unwrap().view,
            paired
        );
        workspace.open_scheduled(cx);
        workspace.new_chat(cx);
        assert!(!workspace.scheduled_focused());
        workspace.open_settings_page(Page::Usage, cx);
        assert!(workspace.settings.is_some());
        assert_eq!(
            workspace.chat_session(&paired).machine.as_deref(),
            Some("paired")
        );
    });
}

#[gpui::test]
fn model_shortcut_opens_from_the_composer_after_leader_escape(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.execute(Command::FocusComposer, window, cx);
    });
    cx.simulate_keystrokes("ctrl-space escape");
    workspace.update_in(cx, |workspace, window, cx| {
        assert!(!workspace.leader);
        assert!(workspace.tabs[workspace.active]
            .chat()
            .unwrap()
            .view
            .read(cx)
            .editing_composer(window, cx));
    });
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.execute(Command::FocusComposer, window, cx);
        });
    });
    cx.simulate_keystrokes("ctrl-space escape ctrl-shift-m");
    assert!(
        cx.debug_bounds("runtime-panel").is_some(),
        "Ctrl+Shift+M must draw the model search with composer focus"
    );
}

#[gpui::test]
fn agent_shortcut_opens_from_the_composer(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.execute(Command::FocusComposer, window, cx);
    });
    cx.simulate_input("draft");
    cx.simulate_keystrokes("ctrl-shift-a");
    assert!(cx.debug_bounds("runtime-panel").is_some());
}

#[gpui::test]
fn effort_shortcut_opens_from_the_composer(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.execute(Command::FocusComposer, window, cx);
    });
    cx.simulate_input("draft");
    cx.simulate_keystrokes("ctrl-shift-t");
    assert!(cx.debug_bounds("runtime-panel").is_some());
}

#[gpui::test]
fn picker_shortcuts_require_exact_modifiers(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.execute(Command::FocusComposer, window, cx);
    });
    cx.simulate_keystrokes("ctrl-alt-shift-a ctrl-alt-shift-t ctrl-alt-shift-m");
    assert!(cx.debug_bounds("runtime-panel").is_none());
}

#[gpui::test]
fn leader_opens_while_the_palette_is_closing(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_palette(cx);
        let palette = workspace.palette.as_ref().unwrap().0.clone();
        palette.update(cx, |palette, cx| {
            palette.close_with_motion(PaletteEvent::Close, false, cx);
        });
        // No frame can finish the exit between closing and dispatching the shortcut.
        assert!(palette.read(cx).is_closing());
        workspace.on_key_down(
            &KeyDownEvent {
                keystroke: gpui::Keystroke::parse("ctrl-space").unwrap(),
                is_held: false,
            },
            window,
            cx,
        );
        assert!(workspace.leader);
        assert!(workspace.palette.is_some());
    });
}

#[gpui::test]
fn leader_moves_between_tabs_from_a_clicked_sidebar_row(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    let sidebar = workspace.read_with(cx, |workspace, _| workspace.sidebar.clone());
    sidebar.update(cx, |sidebar, cx| sidebar.show_project_chats(&[7, 8], cx));
    cx.run_until_parked();
    let tabs = workspace.read_with(cx, |workspace, _| workspace.tabs.len());
    let row = cx
        .debug_bounds("sidebar-chat-preview-7")
        .expect("the project's chat is listed");
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.tabs.len(), tabs + 1);
        assert_eq!(workspace.active, tabs);
        assert_eq!(
            workspace.current_saved_chat().map(|(_, chat)| chat),
            Some(7)
        );
    });
    let clicked = sidebar
        .read_with(cx, |sidebar, _| sidebar.project_row_focus(7))
        .expect("the row has a focus handle");
    assert!(
        cx.update(|window, _| clicked.is_focused(window)),
        "the clicked row holds focus"
    );
    let (clicked, strong) = (clicked.downgrade(), clicked);
    drop(strong);

    // A refresh rebuilds the row: it stays listed and selected, under a new focus handle, so
    // the focused handle is no longer in the window. No other frame comes between it and the
    // keys, as in the idle app.
    sidebar.update(cx, |sidebar, cx| sidebar.rebuild_project_row(7, cx));
    let rebuilt = sidebar
        .read_with(cx, |sidebar, _| sidebar.project_row_focus(7))
        .expect("the row is still listed");
    assert_ne!(rebuilt, clicked);
    assert!(
        cx.update(|window, cx| workspace.read(cx).focus.contains_focused(window, cx)),
        "the workspace takes focus back from the row that went away"
    );

    cx.simulate_keystrokes("ctrl-space h");
    workspace.read_with(cx, |workspace, _| {
        assert!(!workspace.leader);
        assert_eq!(
            workspace.active,
            tabs - 1,
            "Ctrl+Space then H goes to the previous tab"
        );
    });
    cx.simulate_keystrokes("ctrl-space w");
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.tabs.len(), tabs, "Ctrl+Space then W closes it");
        assert_eq!(
            workspace.current_saved_chat().map(|(_, chat)| chat),
            Some(7)
        );
    });
}

#[gpui::test]
fn leader_works_while_the_clicked_sidebar_row_keeps_focus(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    let sidebar = workspace.read_with(cx, |workspace, _| workspace.sidebar.clone());
    sidebar.update(cx, |sidebar, cx| sidebar.show_project_chats(&[7, 8], cx));
    cx.run_until_parked();
    let tabs = workspace.read_with(cx, |workspace, _| workspace.tabs.len());
    let row = cx
        .debug_bounds("sidebar-chat-preview-7")
        .expect("the project's chat is listed");
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    let clicked = sidebar
        .read_with(cx, |sidebar, _| sidebar.project_row_focus(7))
        .expect("the row has a focus handle");
    assert!(cx.update(|window, _| clicked.is_focused(window)));
    cx.simulate_keystrokes("ctrl-space h");
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace.active,
            tabs - 1,
            "Ctrl+Space then H goes to the previous tab"
        );
    });
}

#[gpui::test]
fn leader_survives_ctrl_let_go_before_space_on_a_clicked_sidebar_row(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    // The app's own keymaps, as main binds them.
    cx.update(|cx| {
        cx.bind_keys(crate::composer::input::key_bindings());
        cx.bind_keys(crate::editor::input::key_bindings());
    });
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    let sidebar = workspace.read_with(cx, |workspace, _| workspace.sidebar.clone());
    sidebar.update(cx, |sidebar, cx| sidebar.show_project_chats(&[7, 8], cx));
    cx.run_until_parked();
    let tabs = workspace.read_with(cx, |workspace, _| workspace.tabs.len());
    let row = cx
        .debug_bounds("sidebar-chat-preview-7")
        .expect("the project's chat is listed");
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    let clicked = sidebar
        .read_with(cx, |sidebar, _| sidebar.project_row_focus(7))
        .expect("the row has a focus handle");
    assert!(
        cx.update(|window, _| clicked.is_focused(window)),
        "the click focuses the row"
    );
    // xdotool, and many people, let go of Ctrl before Space. GPUI clicks the focused row on an
    // unmodified Space key-up, which reopened the chat and closed the leader.
    let leader_keys = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes("ctrl-space");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("space").unwrap(),
        });
        cx.run_until_parked();
    };
    leader_keys(&mut *cx);
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.leader, "the leader stays open")
    });
    assert!(
        cx.debug_bounds("leader-menu").is_some(),
        "the leader menu is drawn"
    );
    cx.simulate_keystrokes("h");
    workspace.read_with(cx, |workspace, _| {
        assert!(!workspace.leader);
        assert_eq!(
            workspace.active,
            tabs - 1,
            "Ctrl+Space then H goes to the previous tab"
        );
    });
    leader_keys(&mut *cx);
    workspace.read_with(cx, |workspace, _| assert!(workspace.leader));
    cx.simulate_keystrokes("w");
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.tabs.len(), tabs, "Ctrl+Space then W closes it");
        assert_eq!(
            workspace.current_saved_chat().map(|(_, chat)| chat),
            Some(7)
        );
    });
}

#[gpui::test]
fn leader_then_i_opens_add_project(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-space");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| assert!(workspace.leader));
    cx.simulate_keystrokes("i");
    cx.run_until_parked();
    let sidebar = workspace.read_with(cx, |workspace, _| {
        assert!(!workspace.leader);
        workspace.sidebar.clone()
    });
    assert!(
        sidebar.read_with(cx, |sidebar, _| sidebar.has_dialog()),
        "Ctrl+Space then I opens the Add project dialog"
    );
}

#[gpui::test]
fn escape_reaches_settings_while_focus_sits_outside_it(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (workspace, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    workspace.update(cx, |workspace, cx| {
        workspace.open_settings_page(Page::Shortcuts, cx)
    });
    cx.run_until_parked();
    let settings = workspace.read_with(cx, |workspace, _| {
        workspace.settings.as_ref().unwrap().0.clone()
    });
    // Focus on the workspace itself, outside Settings: Settings' own Escape never sees the key.
    workspace.update_in(cx, |workspace, window, _| window.focus(&workspace.focus));
    cx.simulate_keystrokes("escape");
    let closed = workspace.read_with(cx, |workspace, _| workspace.settings.is_none());
    assert!(
        closed || settings.read_with(cx, |settings, _| settings.is_leaving()),
        "Escape goes on to Settings, which closes or asks about unsaved changes"
    );
}

fn test_workspace(cx: &mut Context<Workspace>) -> Workspace {
    let local = session("local");
    Workspace::new(local.clone(), local, || Some(Vec::new()), None, cx)
}

fn session(machine: &str) -> Session {
    Session {
        machine: (machine != "local").then(|| machine.to_owned()),
        runtime_id: "shared-runtime".into(),
        connection: HttpConnection::new("http://localhost:9", "test-token")
            .unwrap()
            .into(),
    }
}

#[gpui::test]
fn opening_paired_chats_preserves_local_tabs_and_namespaces_ids(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let workspace = cx.new(|cx| test_workspace(cx));
    workspace.update(cx, |workspace, cx| {
        workspace.open_chat(1, cx);
        let local = workspace.tabs[workspace.active]
            .chat()
            .unwrap()
            .view
            .entity_id();
        workspace.open_machine_chat(session("paired"), 1, cx);
        let paired = workspace.tabs[workspace.active]
            .chat()
            .unwrap()
            .view
            .entity_id();
        assert_ne!(local, paired);
        assert_eq!(workspace.tabs.len(), 3);
        assert!(workspace.session.machine.is_none());
        workspace.open_chat(1, cx);
        assert_eq!(
            workspace.tabs[workspace.active]
                .chat()
                .unwrap()
                .view
                .entity_id(),
            local
        );
        workspace.open_machine_chat(session("paired"), 1, cx);
        assert_eq!(
            workspace.tabs[workspace.active]
                .chat()
                .unwrap()
                .view
                .entity_id(),
            paired
        );
        workspace.close_tab(workspace.active, cx);
        workspace.open_machine_chat(session("paired"), 1, cx);
        assert_eq!(
            workspace.tabs[workspace.active]
                .chat()
                .unwrap()
                .view
                .entity_id(),
            paired
        );
        assert_eq!(
            workspace
                .chat_session(&workspace.tabs[workspace.active].chat().unwrap().view)
                .machine
                .as_deref(),
            Some("paired")
        );
    });
}

#[gpui::test]
fn one_title_row_then_the_inset_panel_with_no_header_row(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let (_, cx) = cx.add_window_view(|_, cx| test_workspace(cx));
    cx.run_until_parked();
    let window = cx.update(|window, _| window.viewport_size());
    let bounds = |cx: &mut gpui::VisualTestContext, name: &'static str| {
        cx.debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} is drawn"))
    };
    let px = gpui::px;

    // The 47px title row reaches 1px over the panel's top edge, so the active tab joins it.
    let title = bounds(cx, "title-row");
    assert_eq!((title.top(), title.size.height), (px(0.), px(48.)));
    let tab = bounds(cx, "tab-0");
    assert_eq!(tab.size.height, px(41.));
    assert_eq!(tab.top(), px(7.));
    assert_eq!(tab.left(), px(320. + 20.));
    let toggle = bounds(cx, "sidebar-toggle");
    assert_eq!(toggle.size, gpui::size(px(28.), px(28.)));
    assert_eq!(toggle.right(), px(320. - 8.));

    // The panel starts right under the title row, 8px in from the window's other edges.
    let panel = bounds(cx, "content-panel");
    assert_eq!(panel.top(), px(47.));
    assert_eq!(panel.left(), px(320.));
    assert_eq!(panel.right(), window.width - px(8.));
    assert_eq!(panel.bottom(), window.height - px(8.));
    // The chat fills the panel inside its hairline: no header row above it.
    let chat = bounds(cx, "chat-view");
    assert_eq!(chat.top(), panel.top() + px(1.));
    assert_eq!(chat.size.height, panel.size.height - px(2.));
    // The right panel's toggle is a 28px button in the panel's top-right corner.
    let surfaces = bounds(cx, "conversation-surfaces");
    assert_eq!(surfaces.size, gpui::size(px(28.), px(28.)));
    assert_eq!(surfaces.top(), chat.top() + px(8.));
    assert_eq!(surfaces.right(), chat.right() - px(8.));
}

#[test]
fn a_dragged_tab_takes_the_drop_targets_place_and_the_active_tab_follows() {
    // Tabs a b c d; b (1) dropped on d (3) gives a c d b.
    assert_eq!(moved_index(1, 1, 3), 3);
    assert_eq!(moved_index(2, 1, 3), 1);
    assert_eq!(moved_index(3, 1, 3), 2);
    assert_eq!(moved_index(0, 1, 3), 0);
    // d (3) dropped on a (0) gives d a b c.
    assert_eq!(moved_index(3, 3, 0), 0);
    assert_eq!(moved_index(0, 3, 0), 1);
    assert_eq!(moved_index(2, 3, 0), 3);
}

#[gpui::test]
fn moving_a_tab_keeps_the_same_tab_active(cx: &mut TestAppContext) {
    let workspace = dashboard_workspace(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.open_chat(23, cx);
        workspace.open_chat(24, cx);
        let active = workspace.tabs[workspace.active].key();
        let last = workspace.tabs.len() - 1;
        workspace.move_tab(last, 0, cx);
        assert_eq!(workspace.tabs[workspace.active].key(), active);
        assert_eq!(workspace.tabs[0].key(), active);
        // A drop on itself or past the end changes nothing.
        workspace.move_tab(0, 0, cx);
        workspace.move_tab(0, 99, cx);
        assert_eq!(workspace.tabs[0].key(), active);
    });
}

//! The phone drawer shares rows, the switcher, the machine row and the chat
//! sheet with the wide sidebar. This renders the wide sidebar to check that the
//! phone's pieces never reach it.
use crate::components::desktop::sidebar::Sidebar;
use crate::features::projects::state::SidebarItem;
use crate::models::{AppState, SidebarMode};
use dioxus::prelude::*;

fn render(mode: SidebarMode) -> String {
    #[component]
    fn Fixture(mode: SidebarMode) -> Element {
        let app = use_signal(|| {
            let mut app = AppState::default();
            app.auth.username = Some("alice".into());
            app.machine_name = "studio".into();
            app.ui.sidebar_mode = mode;
            app.ui.bootstrap_loading = false;
            app.bots.items = vec![serde_json::from_value(serde_json::json!({
                "id": "b1", "name": "Researcher", "icon": "", "instructions": "",
                "agent_id": "a", "provider": "p", "model": "m",
                "thinking_variant": "Default", "created_at": 1,
            }))
            .unwrap()];
            app
        });
        use_context_provider(|| app);
        crate::components::shared::sidebar::provide_account();
        let projects = vec![
            SidebarItem {
                directory_id: None,
                id: 1,
                title: "kanto".into(),
                location: None,
                made_by: None,
            },
            SidebarItem {
                directory_id: Some("dir".into()),
                id: 0,
                title: "notes".into(),
                location: None,
                made_by: None,
            },
        ];
        rsx! { Sidebar {
            app, active_modal: None, projects,
            selected_chat: 0, selected_project: String::new(), on_new_chat: |_| {},
            on_load_chat: |_| {}, on_open_modal: |_| {},
            dashboard: true,
        } }
    }
    let mut dom = VirtualDom::new_with_props(Fixture, FixtureProps { mode });
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn the_desktop_sidebar_wears_none_of_the_phone_pieces() {
    for mode in SidebarMode::ALL {
        let html = render(mode);
        assert!(html.contains("class=\"sidebar-machine\""), "{html}");
        assert!(html.contains("sidebar-tool"), "{html}");
        for absent in [
            "phone-machine",
            "phone-tool",
            "phone-drawer-actions",
            "phone-bot-row",
            "data-sheet",
            "sheet-grabber",
            "mobile-drawer",
        ] {
            assert!(!html.contains(absent), "{absent}: {html}");
        }
    }
}

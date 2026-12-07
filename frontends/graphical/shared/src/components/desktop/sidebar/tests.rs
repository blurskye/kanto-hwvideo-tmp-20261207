use super::*;

fn render(mode: SidebarMode, dashboard: bool, offline: bool) -> String {
    render_with(mode, dashboard, offline, vec![])
}

fn render_with(
    mode: SidebarMode,
    dashboard: bool,
    offline: bool,
    projects: Vec<SidebarItem>,
) -> String {
    #[component]
    fn Fixture(
        mode: SidebarMode,
        dashboard: bool,
        offline: bool,
        projects: Vec<SidebarItem>,
    ) -> Element {
        let app = use_signal(|| {
            let mut app = AppState::default();
            app.auth.username = Some("alice".into());
            app.machine_name = "studio".into();
            app.ui.sidebar_mode = mode;
            app.ui.bootstrap_loading = false;
            app
        });
        use_context_provider(|| app);
        let error = use_signal(|| offline.then(|| "Couldn't refresh".to_owned()));
        use_context_provider(|| crate::features::bootstrap::notice::RefreshStatus {
            error,
            retry: None,
        });
        crate::components::shared::sidebar::provide_account();
        rsx! { Sidebar {
            app,
            active_modal: None, projects,
            selected_chat: 0, selected_project: String::new(), on_new_chat: |_| {},
            on_load_chat: |_| {}, on_open_modal: |_| {},
            dashboard,
        } }
    }
    let mut dom = VirtualDom::new_with_props(
        Fixture,
        FixtureProps {
            mode,
            dashboard,
            offline,
            projects,
        },
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn sidebar_rows_and_labels_match_the_design() {
    let html = render(SidebarMode::Bots, true, false);
    for absent in [
        "Skills",
        "Tasks",
        "Workflows",
        "Usage and quota",
        "Account: ",
        "account-settings",
        "account-avatar",
        "Find a project",
        "Recent chats",
    ] {
        assert!(!html.contains(absent), "unexpected sidebar piece: {absent}");
    }
    for label in [
        ">New chat</span>",
        ">Search chats</span>",
        ">Scheduled</span>",
        ">New bot</span>",
        "No bots yet",
        ">New project</span>",
    ] {
        assert!(html.contains(label), "missing: {label}");
    }
    assert!(!html.contains("aria-label=\"Search projects\""));
    // The switcher: three text tabs, the open one raised and focusable.
    assert!(html.contains("class=\"sidebar-segments\""));
    assert!(html.contains("sidebar-tab-indicator"));
    for tab in ["Bots", "Projects", "Chats"] {
        assert!(html.contains(&format!("id=\"sidebar-tab-{tab}\"")));
    }
    let bots = html
        .split('>')
        .find(|tag| tag.contains("id=\"sidebar-tab-Bots\""))
        .unwrap()
        .to_owned();
    assert!(
        bots.contains("aria-selected=\"true\"") && bots.contains("tabindex=\"0\""),
        "{bots}"
    );
    let footer = html.split_once("class=\"sidebar-footer\"").unwrap().1;
    let machine = footer.find("aria-label=\"Machine: studio\"").unwrap();
    let dashboard = footer.find("aria-label=\"Dashboard\"").unwrap();
    let usage = footer.find("aria-label=\"Usage\"").unwrap();
    let settings = footer.find("aria-label=\"Settings\"").unwrap();
    assert!(machine < dashboard && dashboard < usage && usage < settings);
    let machine_control = footer[machine..].split_once("</button>").unwrap().0;
    assert!(machine_control.contains(">studio</span>"));
    assert_eq!(machine_control.matches("<svg").count(), 2);
    assert!(!machine_control.contains("sidebar-machine-offline"));
    assert!(!footer[dashboard..usage].contains(">Dashboard<"));
    assert!(footer[usage..settings].contains("M18 20V10M12 20V4M6 20v-6"));
    assert!(
        !html.contains("need you"),
        "the count stays hidden until the list loads"
    );
    assert!(
        !html.contains("aria-label=\"Offline\""),
        "no always-OK status"
    );
    // The stylesheet never reaches outside the wide sidebar.
    let css = include_str!("sidebar.css");
    assert!(css
        .lines()
        .filter(|line| line.contains('{'))
        .all(|line| line.starts_with(".kanto-app[data-phone=false] .desktop-navigation")
            || line.starts_with("@keyframes sidebar-")
            || line.starts_with("@keyframes project-row-")
            || line.starts_with("@container (max-width: 210px) { .kanto-app[data-phone=false] .desktop-navigation ")));
}

#[test]
fn projects_fold_in_place_with_one_add_button() {
    let project = |id: usize, title: &str| SidebarItem {
        id,
        title: title.into(),
        location: Some(format!("/work/{title}")),
        directory_id: Some(format!("dir-{id}")),
        made_by: None,
    };
    let html = render_with(
        SidebarMode::Projects,
        true,
        false,
        vec![project(1, "kanto"), project(2, "site"), project(3, "notes")],
    );
    // The first two start open; the rest start folded. There is no separate project page.
    assert_eq!(html.matches("class=\"project-branch-heading\"").count(), 3);
    let open = html
        .split("<button")
        .filter_map(|tag| tag.split('>').next())
        .filter(|tag| {
            tag.contains("class=\"project-branch-heading\"") && tag.contains("aria-expanded=true")
        })
        .count();
    assert_eq!(open, 2);
    assert!(html.contains("title=\"/work/notes\""));
    assert!(html.contains("aria-label=\"New chat in kanto\""));
    assert!(!html.contains("Edit project"));
    assert!(!html.contains("sidebar-crumb"));
    assert!(!html.contains("All projects"));
    assert!(html.contains("class=\"new-project-row\""));
}

#[test]
fn the_machine_switcher_keeps_its_name_and_shows_offline() {
    let html = render(SidebarMode::Chats, true, true);
    let (_, rest) = html
        .split_once("aria-label=\"Machine: studio (offline)\"")
        .unwrap();
    let machine = rest.split_once("</button>").unwrap().0;
    assert!(machine.contains("class=\"sidebar-machine-offline\""));
    assert!(machine.contains(">studio</span>"));
}

#[test]
fn inactive_sidebar_panels_are_inert() {
    let html = render(SidebarMode::Chats, false, false);
    let panel = |name: &str| {
        html.split('>')
            .find(|tag| tag.contains(&format!("id=\"sidebar-{name}\"")))
            .unwrap_or_else(|| panic!("missing {name} panel"))
    };
    assert!(panel("Bots").contains("inert"));
    assert!(panel("Projects").contains("inert"));
    assert!(!panel("Chats").contains("inert"));
    assert!(
        !html.contains("aria-label=\"Dashboard\""),
        "the narrow window has no Dashboard switch"
    );
}

#[test]
fn the_dashboard_count_shows_only_when_something_needs_you() {
    use kanto_contracts::attention::AttentionFeed;
    let empty = AttentionFeed {
        rows: vec![],
        count: 0,
    };
    assert_eq!(
        footer::needs_count(None),
        None,
        "unknown until the list loads"
    );
    assert_eq!(footer::needs_count(Some(&empty)), None);
    assert_eq!(
        footer::needs_count(Some(&AttentionFeed {
            rows: vec![],
            count: 3,
        }),),
        Some(3)
    );
}

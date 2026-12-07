//! Owner fixtures use no canonical files, providers or apps.
use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[test]
fn inventory_has_distinct_titles_slugs_and_groups() {
    let tabs: Vec<_> = SettingsTab::all().collect();
    assert_eq!(tabs.len(), 31);
    let titles: std::collections::BTreeSet<_> = tabs.iter().map(|t| t.title()).collect();
    assert_eq!(titles.len(), 31);
    let slugs: std::collections::BTreeSet<_> = tabs.iter().map(|t| t.slug()).collect();
    assert_eq!(slugs.len(), 31);
    assert_eq!(
        GROUPS.iter().map(|g| g.title).collect::<Vec<_>>(),
        ["App", "AI", "Tools", "Machine", "Data & updates"]
    );
    assert_eq!(
        GROUPS
            .iter()
            .map(|g| g.destinations.len())
            .collect::<Vec<_>>(),
        [4, 10, 7, 3, 3]
    );
    assert_eq!(
        tabs.iter()
            .filter(|t| t.listed())
            .map(|t| t.title())
            .collect::<Vec<_>>(),
        [
            "General",
            "Appearance",
            "Notifications",
            "Shortcuts",
            "Providers",
            "Models",
            "Model overrides",
            "Model serving",
            "Agents",
            "Bots",
            "Prompts",
            "Memory",
            "Media & voice",
            "Usage",
            "Tools & permissions",
            "Extensions & MCP",
            "Skills",
            "Connectors",
            "Hooks",
            "Editor & terminal",
            "Browser",
            "Machines",
            "Projects",
            "Secrets",
            "Storage",
            "Import & export",
            "About",
        ]
    );
    // Folded sections keep their links but sit on another page.
    for tab in [
        SettingsTab::Devices,
        SettingsTab::NetworkProxies,
        SettingsTab::Diagnostics,
        SettingsTab::Schedules,
    ] {
        assert!(!tab.listed(), "{tab:?}");
    }
}
fn nav_fixture(query: String) -> Element {
    rsx! { crate::components::mobile::settings::PhoneSettingsNav { query, on_select: |_| {} } }
}
fn render_nav(query: &str) -> String {
    let mut dom = VirtualDom::new_with_props(nav_fixture, query.to_owned());
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}
#[test]
fn search_indexes_control_terms_all_words_and_real_destinations() {
    for (query, tab) in [
        ("quiet HOURS", SettingsTab::Notifications),
        ("expiry consumer", SettingsTab::Secrets),
        ("pool failover", SettingsTab::PoolsModels),
        ("discord bot", SettingsTab::Connectors),
        ("filter timeout", SettingsTab::Hooks),
        ("first token", SettingsTab::QuotaUsage),
        ("custom instructions", SettingsTab::Agents),
        ("retention cleanup", SettingsTab::Storage),
    ] {
        let html = render_nav(query);
        assert!(
            html.contains(&format!("id=\"phone-settings-destination-{}\"", tab.slug())),
            "{query}: {html}"
        );
        assert!(catalog::matches(query, tab.metadata()));
    }
    let html = render_nav("unmatched-📄");
    assert!(html.contains("No settings found"));
    assert!(!html.contains("phone-settings-link"));
    assert!(crate::features::settings_controls::settings_match(
        "日本語",
        "日本語 設定"
    ));
    assert!(crate::features::settings_controls::settings_match(
        "ÖVER",
        "över inställning"
    ));
}
#[test]
fn phone_sections_parse_their_slugs_and_old_names_are_gone() {
    for tab in SettingsTab::all() {
        assert_eq!(SettingsTab::parse(tab.slug()), Some(tab));
        let nav = Navigation::new(tab.slug(), true);
        assert!(!nav.unknown_route && nav.visited == [tab]);
    }
    for slug in ["interface", "personalization", "connections", "not-a-route"] {
        assert_eq!(SettingsTab::parse(slug), None, "{slug}");
    }
    // A desktop page link opens the phone section that holds it.
    assert_eq!(SettingsTab::parse("general"), Some(SettingsTab::App));
    assert_eq!(SettingsTab::parse("chat"), Some(SettingsTab::App));
    assert_eq!(SettingsTab::parse("models"), Some(SettingsTab::PoolsModels));
    assert_eq!(SettingsTab::parse(""), Some(SettingsTab::App));
    let unknown = Navigation::new("not-a-route", true);
    assert!(unknown.unknown_route && unknown.visited.is_empty());
}
#[test]
fn desktop_catalog_has_twenty_four_pages_in_four_groups_and_data() {
    use catalog::{DesktopPage, DESKTOP_GROUPS};
    let pages: Vec<_> = DesktopPage::all().collect();
    assert_eq!(pages.len(), 24);
    assert_eq!(
        pages.iter().map(|p| p.title()).collect::<Vec<_>>(),
        [
            "General",
            "Chat",
            "Appearance",
            "Notifications",
            "Shortcuts",
            "Providers",
            "Models",
            "Agents",
            "Bots",
            "Prompts",
            "Memory",
            "Media & voice",
            "Usage",
            "Tools & permissions",
            "Extensions & MCP",
            "Skills",
            "Connectors",
            "Hooks",
            "Editor & terminal",
            "Browser",
            "Machines",
            "Projects",
            "Secrets",
            "Data & updates",
        ]
    );
    assert_eq!(
        DESKTOP_GROUPS.iter().map(|g| g.label).collect::<Vec<_>>(),
        ["App", "AI", "Tools", "Machine", "Data & updates"]
    );
    assert_eq!(
        pages.iter().map(|p| p.slug()).collect::<Vec<_>>(),
        [
            "general",
            "chat",
            "appearance",
            "notifications",
            "shortcuts",
            "providers",
            "models",
            "agents",
            "bots",
            "prompts",
            "memory",
            "media",
            "usage",
            "tools",
            "extensions",
            "skills",
            "connectors",
            "hooks",
            "editor-terminal",
            "browser",
            "machines",
            "projects",
            "secrets",
            "data",
        ]
    );
    for page in pages {
        assert_eq!(DesktopPage::parse(page.slug()), Some(page));
        // App pages use this device; every other page follows the chosen machine.
        let app = [
            "general",
            "chat",
            "appearance",
            "notifications",
            "shortcuts",
        ];
        assert_eq!(page.entry().machine, !app.contains(&page.slug()));
    }
    assert_eq!(DesktopPage::parse(""), Some(DesktopPage::General));
    assert_eq!(DesktopPage::parse("quota-usage"), Some(DesktopPage::Usage));
    assert_eq!(DesktopPage::parse("schedules"), None);
    // Network & proxies moved under Machines; there is no Network page.
    assert_eq!(DesktopPage::parse("network"), None);
    assert_eq!(
        DesktopPage::parse("network-proxies"),
        Some(DesktopPage::Machines)
    );
    assert_eq!(
        DesktopPage::parse("connectors"),
        Some(DesktopPage::Connectors)
    );
    // Bots, Projects and Model serving are phone sections too.
    assert_eq!(SettingsTab::parse("bots"), Some(SettingsTab::Bots));
    assert_eq!(SettingsTab::parse("projects"), Some(SettingsTab::Projects));
    assert_eq!(DesktopPage::parse("serving"), Some(DesktopPage::Models));
    assert_eq!(
        DesktopPage::holding(SettingsTab::Bots),
        Some(DesktopPage::Bots)
    );
    assert_eq!(
        DesktopPage::holding(SettingsTab::Projects),
        Some(DesktopPage::Projects)
    );
    assert_eq!(DesktopPage::parse("interface"), None);
}
#[test]
fn desktop_search_finds_rows_by_the_title_shown() {
    use catalog::{row_hits, DesktopPage};
    for (query, title, page) in [
        ("your name", "Your name", DesktopPage::General),
        ("Send with", "Send with", DesktopPage::Chat),
        ("thinking", "Show thinking", DesktopPage::Chat),
        ("proxy", "Network & proxies", DesktopPage::Machines),
        ("auto-review", "New chats start with", DesktopPage::General),
        ("serve to other", "Serve to other apps", DesktopPage::Models),
        ("api keys", "API keys", DesktopPage::Models),
        ("new prompt", "New prompt", DesktopPage::Prompts),
    ] {
        let hits = row_hits(query);
        assert!(
            hits.iter()
                .any(|row| row.title == title && row.page == page),
            "{query}"
        );
    }
    assert!(row_hits("").is_empty() && row_hits("zz-no-such-row").is_empty());
    // The model rule page's fields are searchable again.
    for title in [
        "Model prompts",
        "Context limit",
        "Summary model",
        "Summary prompt",
    ] {
        assert!(
            catalog::DESKTOP_ROWS
                .iter()
                .any(|row| row.title == title && row.page == catalog::DesktopPage::Models),
            "{title}"
        );
    }
    // Dropped rows (decisions 4 and 7) are gone from search.
    for gone in [
        "Accent color",
        "Diff colors",
        "Composer motion",
        "Copy buttons",
        "Developer mode",
        "Filters",
        "Use the microphone",
        // No page shows these.
        "Language tools",
        "Cost by type",
        "Run tests before git push",
        "New bot",
    ] {
        assert!(
            !catalog::DESKTOP_ROWS.iter().any(|row| row.title == gone),
            "{gone}"
        );
    }
}
#[test]
fn wide_routes_open_a_pool_as_its_own_page() {
    use catalog::DesktopPage;
    let mut nav = Navigation::new("", false);
    nav.route("models", true, false, Some("pool-7".into()));
    assert_eq!(nav.page, DesktopPage::Models);
    assert_eq!(nav.item.as_deref(), Some("pool-7"));
    for (path, item) in [
        ("/settings/models/pool-7", "pool-7"),
        ("/settings/models/unsaved-0", "unsaved-0"),
    ] {
        match path.parse::<crate::routes::AppRoute>() {
            Ok(crate::routes::AppRoute::SettingsDetail {
                section,
                item: parsed,
            }) => assert_eq!((section.as_str(), parsed.as_str()), ("models", item)),
            _ => panic!("{path} did not parse as a pool page"),
        }
    }
}

#[test]
fn wide_routes_open_a_provider_account_as_its_own_page() {
    use catalog::DesktopPage;
    let mut nav = Navigation::new("", false);
    nav.route("providers", true, false, Some("account-3".into()));
    assert_eq!(nav.page, DesktopPage::Providers);
    assert_eq!(nav.item.as_deref(), Some("account-3"));
    nav.route("providers", true, false, None);
    assert_eq!(nav.item, None);
    match "/settings/providers/account-3".parse::<crate::routes::AppRoute>() {
        Ok(crate::routes::AppRoute::SettingsDetail { section, item }) => {
            assert_eq!(
                (section.as_str(), item.as_str()),
                ("providers", "account-3")
            )
        }
        _ => panic!("/settings/providers/account-3 did not parse as a provider page"),
    }
}

#[test]
fn phone_routes_open_bots_and_projects_items_and_back_closes_them() {
    let mut nav = Navigation::new("", false);
    nav.route("bots", true, true, Some("kanto".into()));
    assert_eq!(nav.selected, SettingsTab::Bots);
    assert_eq!(nav.item.as_deref(), Some("kanto"));
    nav.route("bots", true, true, None);
    assert_eq!(nav.item, None);
    nav.route("projects", true, true, Some("dir-1".into()));
    assert_eq!(nav.selected, SettingsTab::Projects);
    assert_eq!(nav.item.as_deref(), Some("dir-1"));
    // Sections that open no items on the phone drop the item.
    nav.route("agents", true, true, Some("helper".into()));
    assert_eq!(nav.selected, SettingsTab::Agents);
    assert_eq!(nav.item, None);
    nav.route("projects", true, true, Some("dir-1".into()));
    nav.select(SettingsTab::Secrets);
    assert_eq!(nav.item, None);
}

#[test]
fn wide_routes_open_pages_and_list_items() {
    use catalog::DesktopPage;
    let mut nav = Navigation::new("", false);
    nav.route("bots", true, false, Some("kanto".into()));
    assert_eq!(nav.page, DesktopPage::Bots);
    assert_eq!(nav.item.as_deref(), Some("kanto"));
    nav.route("bots", true, false, None);
    assert_eq!(nav.item, None);
    nav.route("nope", true, false, Some("x".into()));
    assert!(nav.unknown_route && nav.item.is_none());
    for (path, section, item) in [
        ("/settings/bots/kanto", "bots", Some("kanto")),
        ("/settings/bots", "bots", None),
    ] {
        match (path.parse::<crate::routes::AppRoute>(), item) {
            (
                Ok(crate::routes::AppRoute::SettingsDetail {
                    section: s,
                    item: i,
                }),
                Some(item),
            ) => {
                assert_eq!((s.as_str(), i.as_str()), (section, item));
            }
            (Ok(crate::routes::AppRoute::SettingsSection { section: s }), None) => {
                assert_eq!(s, section);
            }
            _ => panic!("{path} did not parse as a settings route"),
        }
    }
}
#[test]
fn compact_back_and_history_preserve_selection_visited_and_query_owner() {
    let mut nav = Navigation::new("", false);
    nav.select(SettingsTab::Providers);
    nav.select(SettingsTab::PoolsModels);
    let visited = nav.visited.clone();
    nav.back();
    assert_eq!(nav.selected, SettingsTab::PoolsModels);
    assert_eq!(nav.visited, visited);
    assert!(!nav.panel_active(SettingsTab::PoolsModels, true, true));
    nav.route("providers", true, true, None);
    assert_eq!(nav.selected, SettingsTab::Providers);
    nav.route("", false, true, None);
    assert_eq!(nav.selected, SettingsTab::Providers);
    assert!(!nav.section_open);
    nav.route("providers", true, false, None);
    assert!(nav.panel_active(SettingsTab::Providers, true, false));
    nav.route("bad", true, true, None);
    assert!(nav.unknown_route && nav.visited == visited);
}
#[test]
fn scopes_distinguish_device_machine_and_project_without_platform_routing_changes() {
    assert_eq!(SettingsTab::App.metadata().scope, SettingsScope::Device);
    assert_eq!(
        SettingsTab::Providers.metadata().scope,
        SettingsScope::Machine
    );
    assert_eq!(SettingsTab::Hooks.metadata().scope, SettingsScope::Project);
}

#[derive(Clone)]
struct Fixture {
    navigation: Signal<Navigation>,
    compact: Signal<bool>,
    active: Signal<bool>,
    query: Signal<String>,
    app: Signal<AppState>,
    draft: Rc<RefCell<Option<Signal<String>>>>,
    mounts: Rc<Cell<usize>>,
}
#[derive(Clone)]
struct Probe {
    draft: Rc<RefCell<Option<Signal<String>>>>,
    mounts: Rc<Cell<usize>>,
}
fn retained_editor(props: SettingsPanelProps) -> Element {
    let probe = use_context::<Probe>();
    use_hook(|| probe.mounts.set(probe.mounts.get() + 1));
    let mut text = use_signal(String::new);
    *probe.draft.borrow_mut() = Some(text);
    rsx! { crate::primitives::controls::Textarea { aria_label: "Retained owner draft", value: text(), oninput: move |e: FormEvent| text.set(e.value()) }
    span { "Active {props.active}" } }
}
fn other_panel(_props: SettingsPanelProps) -> Element {
    rsx! { p { "Other real owner fixture" } }
}
fn retained_fixture(control: Rc<RefCell<Option<Fixture>>>) -> Element {
    crate::primitives::focus::provide();
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    let navigation = use_signal(|| Navigation::new("providers", true));
    let compact = use_signal(|| false);
    let active = use_signal(|| true);
    let query = use_signal(String::new);
    let app = use_signal(|| {
        let mut app = AppState::default();
        app.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "1".repeat(64),
        });
        app.chat.input = "原文\r\n🙂e\u{301}\n\r\n".into();
        app.chat.draft_activity.composition(true);
        app.preferences.prompts.set_personal_text(
            kanto_contracts::configuration::SISYPHUS_AGENT_ID,
            "\r\nKeep  spaces  日本語\n".into(),
        );
        app
    });
    use_hook(move || {
        assert!(
            crate::features::run_view::capture(app).runtime_current(),
            "retention fixture starts under a current authenticated root"
        )
    });
    let probe = use_context_provider(|| Probe {
        draft: Default::default(),
        mounts: Rc::new(Cell::new(0)),
    });
    use_context_provider(|| SettingsPanelAssembly {
        providers_accounts: Some(retained_editor),
        diagnostics: Some(other_panel),
        ..Default::default()
    });
    *control.borrow_mut() = Some(Fixture {
        navigation,
        compact,
        active,
        query,
        app,
        draft: probe.draft,
        mounts: probe.mounts,
    });
    let nav = navigation.read().clone();
    rsx! {
        crate::components::mobile::settings::PhoneSettingsNav { query: query(), on_select: |_| {} }
        for tab in SettingsTab::all().filter(|t| nav.visited.contains(t)) {
        RetainedPanel { key: "{tab.slug()}", tab, app, compact: compact(), active: nav.panel_active(tab, active(), compact()), visible: !nav.unknown_route && tab == nav.selected, on_navigate: |_| {} }
    } }
}
#[test]
fn mounted_feature_and_exact_unsaved_bytes_survive_search_route_compact_and_close() {
    let control = Rc::new(RefCell::new(None));
    let mut dom = VirtualDom::new_with_props(retained_fixture, control.clone());
    dom.rebuild_in_place();
    let mut fixture = control.borrow().as_ref().unwrap().clone();
    let mut text = fixture.draft.borrow().unwrap();
    let exact = "秘密ではない設定\r\n👩‍💻e\u{301}\n  keep trailing  \r\n";
    text.set(exact.into());
    dom.render_immediate_to_vec();
    let before = fixture.app.peek().clone();
    fixture.query.set("NO MATCH 🔎".into());
    dom.render_immediate_to_vec();
    assert_eq!(fixture.mounts.get(), 1);
    fixture
        .navigation
        .with_mut(|n| n.select(SettingsTab::Diagnostics));
    dom.render_immediate_to_vec();
    assert_eq!(fixture.mounts.get(), 1);
    fixture.compact.set(true);
    fixture.navigation.with_mut(Navigation::back);
    fixture.active.set(false);
    dom.render_immediate_to_vec();
    assert_eq!(&*text.peek(), exact);
    assert!(*fixture.app.peek() == before);
    fixture.active.set(true);
    fixture
        .navigation
        .with_mut(|n| n.select(SettingsTab::Providers));
    dom.render_immediate_to_vec();
    assert_eq!(fixture.mounts.get(), 1);
    assert_eq!(&*fixture.draft.borrow().unwrap().peek(), exact);
    assert!(fixture.app.peek().chat.draft_activity.composing);
    assert_eq!(
        fixture
            .app
            .peek()
            .preferences
            .prompts
            .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
            .as_bytes(),
        before
            .preferences
            .prompts
            .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
            .as_bytes()
    );
    let html = dioxus::ssr::render(&dom);
    assert_eq!(
        html.matches("aria-label=\"Retained owner draft\"").count(),
        1
    );
}
#[test]
fn inactive_panels_are_dom_inert_but_remain_mounted_for_reversed_exit() {
    let control = Rc::new(RefCell::new(None));
    let mut dom = VirtualDom::new_with_props(retained_fixture, control.clone());
    dom.rebuild_in_place();
    let mut fixture = control.borrow().as_ref().unwrap().clone();
    fixture.compact.set(true);
    fixture.navigation.with_mut(Navigation::back);
    dom.render_immediate_to_vec();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("inert") && html.contains("aria-hidden=\"true\""));
    assert!(
        html.contains("Retained owner draft"),
        "outgoing content is not disposed during exit"
    );
    fixture
        .navigation
        .with_mut(|n| n.select(SettingsTab::Providers));
    dom.render_immediate_to_vec();
    assert_eq!(fixture.mounts.get(), 1);
}
#[test]
fn scope_change_retains_and_isolates_old_form_without_automatic_remount() {
    let control = Rc::new(RefCell::new(None));
    let mut dom = VirtualDom::new_with_props(retained_fixture, control.clone());
    dom.rebuild_in_place();
    let mut fixture = control.borrow().as_ref().unwrap().clone();
    let mut draft = fixture.draft.borrow().unwrap();
    draft.set("Kept previous scope\r\n設定".into());
    fixture.app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "b".repeat(32),
        principal_id: "other".into(),
        session_id: "3".repeat(64),
    });
    dom.render_immediate_to_vec();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("a machine or project you left") && html.contains("Discard these edits"));
    assert!(
        html.contains("settings-release-body") && html.contains("hidden") && html.contains("inert")
    );
    assert_eq!(fixture.mounts.get(), 1);
    assert_eq!(&*draft.peek(), "Kept previous scope\r\n設定");
}

#[test]
fn default_assembly_keeps_bots_inert_without_an_authenticated_machine() {
    #[derive(Clone, Debug, PartialEq, Routable)]
    enum FixtureRoute {
        #[route("/")]
        BotsFixture {},
    }

    #[component]
    fn BotsFixture() -> Element {
        let app = use_context::<Signal<AppState>>();
        rsx! { RetainedPanel { tab: SettingsTab::Connectors, app, compact: false, active: true, visible: true, on_navigate: |_| {} } }
    }

    fn scene(probe: Rc<Cell<Option<Signal<AppState>>>>) -> Element {
        let app = use_signal(AppState::default);
        use_context_provider(|| app);
        probe.set(Some(app));
        rsx! { Router::<FixtureRoute> {} }
    }

    let probe = Rc::new(Cell::new(None));
    let mut dom = VirtualDom::new_with_props(scene, probe.clone());
    dom.rebuild_in_place();
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    let app = probe.get().unwrap();
    assert!(!app.peek().bots.loaded && !app.peek().bots.loading);
    let html = dioxus::ssr::render(&dom);
    // Bot defaults live on their own Bots page now; Connectors lists every
    // bot's integrations and ends in its add row, as the mock.
    assert!(html.contains("Add integration"), "{html}");
    let body = html
        .split("class=\"settings-release-body\"")
        .nth(1)
        .unwrap();
    let (attributes, content) = body.split_once('>').unwrap();
    assert!(
        attributes.contains("hidden") && attributes.contains("inert"),
        "{html}"
    );
    assert!(content.contains("Add integration"));
    assert!(
        !html.contains("Connected</") && !html.contains("Success") && !html.contains("0 requests")
    );
    assert!(!html.contains("type=\"password\""));
}

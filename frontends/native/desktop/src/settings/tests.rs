use super::*;
use gpui::TestAppContext;

pub(super) fn session() -> Session {
    Session {
        machine: None,
        connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
            .unwrap()
            .into(),
        runtime_id: "test".into(),
    }
}

/// The Tokio handle the app installs at startup, for pages that load over the network (a new
/// bot's prompt stack fetches the library). Keep the returned runtime alive for the test.
pub(super) fn net_runtime(cx: &mut TestAppContext) -> tokio::runtime::Runtime {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    cx.update(|cx| cx.set_global(crate::net::Runtime(runtime.handle().clone())));
    runtime
}

#[test]
fn page_fade_uses_the_web_curve_and_stops_at_full_opacity() {
    use crate::motion::ease_out as fade;

    assert_eq!(fade(0.), 0.);
    assert_eq!(fade(1.), 1.);
    assert_eq!(fade(2.), 1.);
    assert!((fade(0.3425) - 0.875).abs() < 0.0001);
    let values: Vec<_> = (0..=100).map(|step| fade(step as f32 / 100.)).collect();
    assert!(values.windows(2).all(|pair| pair[0] <= pair[1]));
}

#[gpui::test]
fn settings_page_layouts_render(cx: &mut TestAppContext) {
    macro_rules! render {
        ($new:expr) => {{
            let page = cx.add_window($new);
            page.update(cx, |page, window, cx| {
                let _ = page.render(window, cx);
            })
            .unwrap();
        }};
    }
    render!(|_, cx| {
        let trail = cx.new(|_| super::detail::Trail::default());
        PoolsPage::new(session(), trail, cx)
    });
    render!(|_, cx| {
        let trail = cx.new(|_| super::detail::Trail::default());
        ProjectsPage::new(session(), trail, cx)
    });
    render!(|_, cx| SkillsPage::new(session(), cx));
    render!(|_, cx| {
        let test_messages = cx.new(|_| TestMessages::default());
        ConnectorsPage::new(session(), test_messages, cx)
    });
}

pub(super) fn runtime(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| {
        cx.set_global(crate::net::Runtime(RUNTIME.handle().clone()));
        crate::toast::install(cx);
    });
}

pub(super) fn new_settings(_: &mut Window, cx: &mut Context<Settings>) -> Settings {
    let hook_tests = cx.new(|_| PendingHookTests::default());
    let test_messages = cx.new(|_| TestMessages::default());
    Settings::new(
        session(),
        test_messages,
        PendingUpdate::default(),
        hook_tests,
        cx,
    )
}

#[gpui::test]
fn every_settings_page_renders_in_the_shell(cx: &mut TestAppContext) {
    runtime(cx);
    let settings = cx.add_window(new_settings);
    settings
        .update(cx, |settings, window, cx| {
            for page in Page::all() {
                settings.show(page, cx);
                settings.page_opened =
                    std::time::Instant::now() - std::time::Duration::from_secs(1);
                let _ = settings.render(window, cx);
                assert_eq!(settings.page(), page);
            }
            settings.show(Page::Appearance, cx);
            settings.toggle_menu(Menu::Scale, true, cx);
            let _ = settings.render(window, cx);
        })
        .unwrap();
}

#[gpui::test]
fn search_lists_hits_and_says_when_nothing_matches(cx: &mut TestAppContext) {
    runtime(cx);
    let (settings, cx) = cx.add_window_view(new_settings);
    let set_query = |query, cx: &mut gpui::VisualTestContext| {
        settings.update_in(cx, |settings, _, cx| {
            settings
                .search
                .update(cx, |input, cx| input.set_text(query, cx));
            cx.notify();
        });
        cx.run_until_parked();
    };
    set_query("reduce motion", cx);
    let hit = cx
        .debug_bounds("Settings result: Reduce motion")
        .expect("the Reduce motion result is drawn");
    cx.simulate_click(hit.center(), gpui::Modifiers::default());
    settings.read_with(cx, |settings, _| {
        assert_eq!(settings.page(), Page::Appearance);
    });

    set_query("no such setting", cx);
    let label = cx
        .debug_bounds("No results for no such setting")
        .expect("the empty search message is drawn");
    assert!(label.size.width > gpui::px(0.) && label.size.height > gpui::px(0.));
    // GPUI retains debug bounds for previously painted selectors. Check the
    // current query's result list, not whether the earlier selector was recorded.
    settings.read_with(cx, |settings, cx| {
        let query = settings.search.read(cx).text().trim();
        assert_eq!(query, "no such setting");
        assert!(hits(query).is_empty());
    });
}

#[gpui::test]
fn escape_closes_the_open_detail_before_settings(cx: &mut TestAppContext) {
    runtime(cx);
    let settings = cx.add_window(new_settings);
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = closed.clone();
    let entity = settings.root(cx).unwrap();
    cx.update(|cx| {
        cx.subscribe(&entity, move |_, event: &SettingsEvent, _| {
            if matches!(event, SettingsEvent::Close) {
                seen.set(true);
            }
        })
        .detach()
    });
    settings
        .update(cx, |settings, window, cx| {
            settings.show(Page::Bots, cx);
            settings
                .trail()
                .update(cx, |trail, cx| trail.open(Page::Bots, "Reviewer", cx));
            let _ = settings.render(window, cx);
            settings.escape(window, cx);
            assert_eq!(settings.trail().read(cx).crumbs().len(), 0);
            settings.escape(window, cx);
        })
        .unwrap();
    assert!(closed.get());
}

#[gpui::test]
fn providers_and_agents_render_tree_smoke(cx: &mut TestAppContext) {
    let providers = cx.add_window(|_, cx| ProvidersPage::new(session(), cx));
    providers
        .update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
        })
        .unwrap();
    let agents = cx.add_window(|_, cx| {
        let trail = cx.new(|_| super::detail::Trail::default());
        AgentsPage::new(session(), trail, cx)
    });
    agents
        .update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
        })
        .unwrap();
}

#[gpui::test]
fn provider_action_label(cx: &mut TestAppContext) {
    let (page, cx) = cx.add_window_view(|_, cx| ProvidersPage::new(session(), cx));
    cx.run_until_parked();
    let label = cx
        .debug_bounds("Add provider")
        .expect("the Add provider label is drawn");
    assert!(label.size.width > gpui::px(0.) && label.size.height > gpui::px(0.));
    cx.simulate_click(label.center(), gpui::Modifiers::default());
    page.update_in(cx, |page, _, cx| assert!(page.dismiss_dialog(cx)));
}

#[test]
fn agent_action_label() {
    assert_eq!(AgentsPage::ADD_LABEL, "Add agent");
}

#[gpui::test]
fn models_sections_show_new_chats_then_pools_then_defaults(cx: &mut TestAppContext) {
    runtime(cx);
    let (settings, cx) = cx.add_window_view(new_settings);
    settings.update_in(cx, |settings, _, cx| {
        settings.show(Page::Models, cx);
        settings.page_opened = std::time::Instant::now() - std::time::Duration::from_secs(1);
    });
    cx.run_until_parked();
    let positions = [
        "settings-section-Default for new chats",
        "settings-section-Pools",
        "settings-section-Defaults",
    ]
    .map(|selector| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("the {selector} section is drawn"))
            .origin
            .y
    });
    assert!(positions[0] < positions[1] && positions[1] < positions[2]);
}

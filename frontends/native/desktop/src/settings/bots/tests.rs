use super::*;
use gpui::TestAppContext;

#[gpui::test]
fn sidebar_new_bot_waits_for_data_and_opens_once(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        BotsPage::new(super::super::tests::session(), trail, cx)
    });
    page.update(cx, |page, window, cx| {
        page.request_new(cx);
        page.open_pending(window, cx);
        assert!(page.editor.is_none());
        page.on_configuration(Ok(Configuration::default()), cx);
        page.on_roster(Ok(Vec::new()), cx);
        page.open_pending(window, cx);
        assert!(page.editor.is_some());
        page.editor = None;
        page.open_pending(window, cx);
        assert!(page.editor.is_none());
    })
    .unwrap();
}

#[gpui::test]
fn sidebar_edit_bot_resolves_identity_after_roster_reorders(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    let bot = |id| {
        serde_json::from_value::<Bot>(serde_json::json!({
            "id": id, "name": id, "icon": "agent", "instructions": "", "agent_id": "",
            "provider": "", "model": "", "thinking_variant": "", "created_at": 0
        }))
        .unwrap()
    };
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        BotsPage::new(super::super::tests::session(), trail, cx)
    });
    page.update(cx, |page, window, cx| {
        page.configuration = Some(Configuration::default());
        page.bots = Some(vec![bot("requested"), bot("other")]);
        page.roster_read = Some(cx.spawn(async |_, _| std::future::pending::<()>().await));
        page.request_edit("requested".into(), cx);
        page.open_pending(window, cx);
        assert!(page.editor.is_none());
        page.on_roster(Ok(vec![bot("other"), bot("requested")]), cx);
        page.open_pending(window, cx);
        assert_eq!(
            page.editor.as_ref().unwrap().update_request(cx).unwrap().id,
            "requested"
        );
        page.editor = None;
        page.open_pending(window, cx);
        assert!(page.editor.is_none());
    })
    .unwrap();
}

#[gpui::test]
fn defaults_precede_the_bot_list_with_mock_labels(cx: &mut TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        BotsPage::new(super::super::tests::session(), trail, cx)
    });
    page.update(cx, |page, window, cx| {
        let titles = page
            .sections(Theme::for_appearance(window.appearance()), cx)
            .map(|(title, _)| title);
        assert_eq!(titles, ["Bot defaults", "Bots"]);
    })
    .unwrap();
}

#[gpui::test]
fn failed_secret_refresh_keeps_what_was_read_and_reports_error(cx: &mut TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        BotsPage::new(super::super::tests::session(), trail, cx)
    });
    let secret = |name: &str| -> SecretView {
        serde_json::from_value(serde_json::json!({
            "reference": {"id": format!("id-{name}"), "revision": 1},
            "definition": {"name": name, "owner": SecretOwner::You, "consumers": []},
            "state": "configured",
            "updated_at": 0
        }))
        .unwrap()
    };
    page.update(cx, |page, _, cx| {
        let projects = HashMap::from([("p".to_owned(), vec![secret("DEPLOY")])]);
        page.on_secrets(Ok((vec![secret("API_KEY")], projects.clone())), cx);
        page.on_secrets(Err(ClientError::Forbidden), cx);
        assert_eq!(page.machine_secrets, [secret("API_KEY")]);
        assert_eq!(page.project_secrets, projects);
        assert_eq!(page.secrets_error, Some(ClientError::Forbidden));
    })
    .unwrap();
}

#[gpui::test]
fn failed_project_refresh_keeps_last_list_and_reports_error(cx: &mut TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        BotsPage::new(super::super::tests::session(), trail, cx)
    });
    page.update(cx, |page, _, cx| {
        let projects = vec![kanto_contracts::projects::ProjectDirectory {
            id: "project".into(),
            label: "Project".into(),
            path: "/project".into(),
            record_id: None,
        }];
        page.on_projects(Ok(projects.clone()), cx);
        page.on_projects(Err(ClientError::Forbidden), cx);
        assert_eq!(page.projects, Some(projects));
        assert_eq!(page.projects_error, Some(ClientError::Forbidden));
    })
    .unwrap();
}

#[test]
fn delete_text_names_what_goes_with_the_bot() {
    use kanto_contracts::bots::BotBelongings;
    let goes = |schedules, channels, secrets| BotBelongings {
        schedules,
        channels,
        secrets,
        projects: 0,
    };
    assert_eq!(
        removal_text(&goes(2, 1, 1)),
        "Its chats stay. Deleted with it: 2 schedules, 1 integration and 1 secret."
    );
    assert_eq!(
        removal_text(&goes(0, 0, 0)),
        "Its chats stay. It stops answering."
    );
    assert_eq!(
        removal_text(&goes(0, 3, 0)),
        "Its chats stay. Deleted with it: 3 integrations."
    );
}

/// The mock's way back from a saved bot: its "Bots" crumb shows the list again, for a bot that
/// runs with an agent like the sample Kanto bot.
#[gpui::test]
fn bots_crumb_closes_a_saved_bot_that_runs_with_an_agent(cx: &mut TestAppContext) {
    super::super::tests::runtime(cx);
    let (settings, cx) = cx.add_window_view(super::super::tests::new_settings);
    let agent =
        serde_json::from_value::<kanto_contracts::configuration::StoredAgent>(serde_json::json!({
            "id": "sisyphus", "name": "Sisyphus", "description": "", "icon": "agent",
            "provider": "", "model": "", "default_thinking_variant": "", "prompt": ""
        }))
        .unwrap();
    let bot = serde_json::from_value::<Bot>(serde_json::json!({
        "id": "kanto", "name": "Kanto", "icon": "agent", "instructions": "",
        "agent_id": "sisyphus", "provider": "", "model": "", "thinking_variant": "",
        "created_at": 0
    }))
    .unwrap();
    settings.update_in(cx, |settings, window, cx| {
        settings.show(Page::Bots, cx);
        settings.bots_page.update(cx, |page, cx| {
            page.on_configuration(
                Ok(Configuration {
                    agents: vec![agent],
                    ..Default::default()
                }),
                cx,
            );
            page.on_roster(Ok(vec![bot]), cx);
            page.open(Some(0), window, cx);
        });
    });
    cx.run_until_parked();
    settings.read_with(cx, |settings, cx| {
        assert_eq!(settings.trail.read(cx).on(Page::Bots).count(), 1);
        assert!(settings.bots_page.read(cx).editor.is_some());
    });

    let crumb = cx
        .debug_bounds("settings-crumb-0")
        .expect("the Bots crumb is drawn over the open bot");
    cx.simulate_click(crumb.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    settings.read_with(cx, |settings, cx| {
        assert_eq!(
            settings.trail.read(cx).on(Page::Bots).count(),
            0,
            "the Bots crumb closes the bot"
        );
        assert!(!settings.bots_page.read(cx).detail_open(cx));
    });
}

/// Escape as the app sends it: the workspace's key backstop gives Settings the key when focus
/// sits on nothing, such as a dialog that just closed.
fn escape(settings: &Entity<super::super::Settings>, cx: &mut gpui::VisualTestContext) {
    settings.update_in(cx, |settings, window, cx| {
        let home = settings.focus_handle();
        if !home.contains_focused(window, cx) {
            window.focus(&home);
        }
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

/// The mock's Escape on a new bot that was typed into: the first asks "Discard this bot?", a
/// second keeps editing, Discard shows the Bots list, and one more Escape closes Settings.
#[gpui::test]
fn escape_on_a_changed_new_bot_asks_before_discarding(cx: &mut TestAppContext) {
    super::super::tests::runtime(cx);
    cx.update(|cx| cx.bind_keys(crate::composer::input::key_bindings()));
    let (settings, cx) = cx.add_window_view(super::super::tests::new_settings);
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = closed.clone();
    cx.update(|_, cx| {
        cx.subscribe(
            &settings,
            move |_, event: &super::super::SettingsEvent, _| {
                if matches!(event, super::super::SettingsEvent::Close) {
                    seen.set(true);
                }
            },
        )
        .detach()
    });
    settings.update_in(cx, |settings, window, cx| {
        settings.show(Page::Bots, cx);
        settings.bots_page.update(cx, |page, cx| {
            page.on_configuration(Ok(Configuration::default()), cx);
            page.on_roster(Ok(Vec::new()), cx);
            page.open(None, window, cx);
        });
    });
    cx.run_until_parked();
    // The name field has focus, so typing names the bot.
    cx.simulate_input("Scout");
    cx.run_until_parked();
    settings.read_with(cx, |settings, cx| {
        let page = settings.bots_page.read(cx);
        assert_eq!(page.editor.as_ref().unwrap().request(cx).name, "Scout");
        assert_eq!(settings.trail.read(cx).on(Page::Bots).count(), 1);
    });
    escape(&settings, cx);
    assert!(
        cx.debug_bounds("bot-discard").is_some(),
        "Escape asks Discard this bot?"
    );
    settings.read_with(cx, |settings, cx| {
        assert!(settings.bots_page.read(cx).editor.is_some());
        assert!(!closed.get());
    });

    escape(&settings, cx);
    assert!(
        cx.debug_bounds("bot-discard").is_none(),
        "a second Escape keeps editing"
    );
    settings.read_with(cx, |settings, cx| {
        assert_eq!(
            settings
                .bots_page
                .read(cx)
                .editor
                .as_ref()
                .unwrap()
                .request(cx)
                .name,
            "Scout"
        );
        assert_eq!(settings.trail.read(cx).on(Page::Bots).count(), 1);
    });

    escape(&settings, cx);
    let discard = cx
        .debug_bounds("bot-discard")
        .expect("Escape asks again while the draft is changed");
    cx.simulate_click(discard.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    settings.read_with(cx, |settings, cx| {
        assert!(
            settings.bots_page.read(cx).editor.is_none(),
            "Discard closes the bot"
        );
        assert_eq!(settings.trail.read(cx).on(Page::Bots).count(), 0);
        assert_eq!(settings.page, Page::Bots, "Discard shows the Bots list");
        assert!(!closed.get());
    });

    escape(&settings, cx);
    assert!(closed.get(), "Escape on the Bots list closes Settings");
}

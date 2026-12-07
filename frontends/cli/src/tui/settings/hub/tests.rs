//! The settings window through the same event and completion paths the terminal uses.
use super::*;
use crate::tui::settings::tests::session;
use crate::tui::TuiState;
use crate::tui::{Completion, RequestKind, TuiApp};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use kanto_client::connection::ClientError;
use kanto_contracts::{
    configuration::{
        AppPreferences, Codemode, Configuration, SearchMode, SearchModel, SearchSettings,
    },
    conversations::sessions::DefaultRuntimeSelection,
    providers::{accounts::ProviderAccountView, operations::ProviderOperation, ThinkingVariant},
    runs::access::AccessScope,
    tools::policy::{ToolApproval, ToolPolicy, ToolPolicyView},
};
use ratatui::{backend::TestBackend, layout::Rect, Terminal};

#[test]
fn agents_roster_add_saves_on_the_opened_revision_and_renders_facts() {
    let mut app = app();
    app.open_settings_hub(Section::Agents).unwrap();
    let mut saved = config(7);
    for (name, main, sub, model) in [
        ("Reviewer", true, true, "ready"),
        ("Writer", false, true, ""),
        ("Planner", false, true, "missing"),
        ("Helper", false, false, "pinned"),
    ] {
        let mut profile: StoredAgent = serde_json::from_value(serde_json::json!({
            "id":name, "name":name, "is_main_agent":main, "is_subagent":sub,
            "description":"", "icon":"", "provider":"openai", "model":model,
            "default_thinking_variant":"", "prompt":""
        }))
        .unwrap();
        if matches!(model, "ready" | "missing") {
            profile.model_selection = Some(ModelSelection::Direct {
                provider_id: "openai".into(),
                account_id: "work".into(),
                model_id: model.into(),
                protocol: ModelProtocol::OpenAiResponses,
            });
        }
        saved.agents.push(profile);
    }
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    complete(
        &mut app,
        Kind::LoadAgentModels,
        RequestKind::View,
        Ok(Data::AgentModels(
            vec![AgentModelChoice {
                selection: ModelSelection::Direct {
                    provider_id: "openai".into(),
                    account_id: "work".into(),
                    model_id: "ready".into(),
                    protocol: ModelProtocol::OpenAiResponses,
                },
                label: "Friendly model".into(),
                efforts: Vec::new(),
            }],
            false,
        )),
    );
    key(&mut app, KeyCode::Right);
    for (width, height) in [(80, 24), (120, 32), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let shown = screen(&mut app, width, height);
            for label in [
                "Reviewer",
                "Chats",
                "Subagent",
                "Friendly model",
                "Needs a model",
                "Model unavailable",
                "Off",
                "Add agent",
            ] {
                assert!(shown.contains(label), "{width}x{height}: {label}\n{shown}");
            }
            println!("ROSTER FRAME {width}x{height} NO_COLOR={no_color}\n{shown}");
        }
    }
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    open_agent_field(&mut app, AgentField::Name);
    type_text(&mut app, "Researcher");
    key(&mut app, KeyCode::Enter);
    open_agent_field(&mut app, AgentField::Main);
    let profile = hub(&app).agent_draft.as_ref().unwrap().profile.clone();
    assert!(profile.is_main_agent && profile.is_subagent);
    open_agent_field(&mut app, AgentField::Save);
    saved.agents.push(profile);
    assert_eq!(sent_config(&app), saved);
    acknowledge_write(&mut app);
    saved.revision += 1;
    assert_eq!(hub(&app).config(), Some(&saved));
    assert!(hub(&app).agent_draft.is_none());
}

#[test]
fn agent_model_choices_round_trip_the_retained_profile_and_fit_terminal_sizes() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::providers::catalog::*;
    let mut initial = config(2);
    let profile: StoredAgent = serde_json::from_value(serde_json::json!({
        "id": "review", "name": "Reviewer", "is_main_agent": true, "is_subagent": true,
        "description": "Review changes", "icon": "", "provider": "old", "model": "keep-exact",
        "default_thinking_variant": "future-effort", "prompt": "Keep instructions",
        "tools": ["file_read", "future_tool", "web_fetch"], "tail": {"path": "tail.md", "every_turns": 17}
    }))
    .unwrap();
    initial.agents.push(profile.clone());
    let saved = std::sync::Mutex::new(initial.clone());
    let original = initial.clone();
    let daemon = Loopback::new(move |path, body| {
        let value = match path {
            "/api/app/configuration/load" => {
                assert_eq!(*body, serde_json::json!({}));
                serde_json::to_value(&*saved.lock().unwrap()).unwrap()
            }
            kanto_contracts::configuration::operations::SUBMIT => {
                let submitted: SubmitConfigurationOperation =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                let request = submitted.configuration.clone();
                let mut saved = saved.lock().unwrap();
                let mut expected = original.clone();
                expected.revision = saved.revision;
                expected.agents[0].prompt =
                    format!("  Review changes\n{}\n", "Keep exact words. ".repeat(30));
                expected.agents[0].tail = Some(kanto_contracts::configuration::TailFile {
                    path: "guides/review.md".into(),
                    every_turns: 23,
                });
                expected.agents[0].tools = Some(
                    vec![
                        "file_read",
                        "future_tool",
                        "web_fetch",
                        "file_patch",
                        "file_write",
                    ]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                );
                expected.agents[0].name = "Review".into();
                expected.agents[0].description = "Check changes".into();
                expected.agents[0].is_main_agent = false;
                expected.agents[0].default_thinking_variant = "High".into();
                expected.agents[0].model_selection = Some(if saved.revision == 2 {
                    expected.agents[0].provider = "openai".into();
                    expected.agents[0].model = "exact-model".into();
                    ModelSelection::Direct {
                        provider_id: "openai".into(),
                        account_id: "work".into(),
                        model_id: "exact-model".into(),
                        protocol: ModelProtocol::OpenAiResponses,
                    }
                } else {
                    expected.agents[0].provider.clear();
                    expected.agents[0].model.clear();
                    ModelSelection::PoolAlias {
                        pool_id: "pool".into(),
                        alias_id: "alias".into(),
                        revision: 7,
                    }
                });
                assert_eq!(request, expected);
                *saved = request;
                saved.revision += 1;
                serde_json::to_value(accepted_config(&submitted, saved.clone())).unwrap()
            }
            "/api/settings/permissions/load" => {
                assert_eq!(*body, serde_json::json!({}));
                serde_json::to_value(ToolPolicyView {
                    revision: 1,
                    policy: ToolPolicy::default(),
                    tools: vec![
                        "file_read",
                        "glob",
                        "grep",
                        "file_patch",
                        "file_write",
                        "command_run",
                        "web_search",
                        "web_fetch",
                        "subagent_start",
                    ]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                })
                .unwrap()
            }
            "/api/provider/accounts/list" => {
                if body["provider_id"] == "openai" {
                    serde_json::to_value(vec![account("openai", "work", "Work")]).unwrap()
                } else {
                    serde_json::json!([])
                }
            }
            "/api/provider/models" => {
                assert_eq!(
                    *body,
                    serde_json::json!({"provider_id": "openai", "account_id": "work"})
                );
                serde_json::to_value(AccountCatalog {
                    provider_id: "openai".into(),
                    account_id: "work".into(),
                    revision: 1,
                    usage: None,
                    models: vec![CatalogModelView {
                        family: None,
                        id: "exact-model".into(),
                        label: "Model".into(),
                        protocol: ModelProtocol::OpenAiResponses,
                        speed_variants: Vec::new(),
                        supports_forced_tool_choice: true,
                        operations: vec![ProviderOperation::Conversation],
                        capabilities: ModelCapabilities {
                            reasoning: CapabilityStatus::available(ReasoningCapabilities {
                                supported: true,
                                variants: vec![ThinkingVariant::High],
                                wire_format: CapabilityStatus::Unavailable,
                            }),
                            ..Default::default()
                        },
                        selection_notice: None,
                        cached_at: 1,
                    }],
                })
                .unwrap()
            }
            "/api/provider/pools/list" => {
                let request: ListPools = serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request,
                    ListPools {
                        after: None,
                        limit: 100
                    }
                );
                serde_json::to_value(PoolPage {
                    next_after: None,
                    pools: vec![PoolView {
                        id: "pool".into(),
                        revision: 7,
                        retired: false,
                        default_provider: None,
                        configuration: PoolDraft {
                            label: "Team".into(),
                            slug: "team".into(),
                            members: vec![PoolMember {
                                provider_id: "openai".into(),
                                account_id: "work".into(),
                                enabled: true,
                                priority: 0,
                                weight: 1,
                            }],
                            aliases: vec![AliasDraft {
                                id: Some("alias".into()),
                                slug: "model".into(),
                                label: "Shared".into(),
                                declared_identity: "exact-model".into(),
                                requirements: Default::default(),
                                targets: vec![TargetDraft {
                                    id: Some("target".into()),
                                    provider_id: "openai".into(),
                                    account_id: "work".into(),
                                    model_id: "exact-model".into(),
                                    protocol: ModelProtocol::OpenAiResponses,
                                    enabled: true,
                                    priority: None,
                                    weight: None,
                                }],
                            }],
                            ..Default::default()
                        },
                    }],
                })
                .unwrap()
            }
            _ => panic!("unexpected request: {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep chat draft");
    app.open_settings_hub(Section::Agents).unwrap();
    pump(&mut app, |app| !hub(app).config_loading());
    for pooled in [false, true] {
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::Enter);
        pump(&mut app, |app| hub(app).agent_models_loading.is_none());
        assert_eq!(hub(&app).agent_models.len(), 2);
        pump(&mut app, |app| !hub(app).tools_loading());
        if !pooled {
            for (field, text) in [
                (
                    AgentField::Instructions,
                    format!("  Review changes\n{}\n", "Keep exact words. ".repeat(30)),
                ),
                (AgentField::ReminderPath, "guides/review.md".into()),
                (AgentField::ReminderEvery, "23".into()),
            ] {
                open_agent_field(&mut app, field);
                app.handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char('u'),
                    KeyModifiers::CONTROL,
                )))
                .unwrap();
                app.handle_event(Event::Paste(text)).unwrap();
                key(&mut app, KeyCode::Enter);
            }
            open_agent_field(&mut app, AgentField::Tools);
            key(&mut app, KeyCode::End); // Custom must not expand a partial saved group.
            key(&mut app, KeyCode::Enter);
            assert_eq!(
                hub(&app).agent_draft.as_ref().unwrap().profile.tools,
                profile.tools
            );
            open_agent_field(&mut app, AgentField::ToolGroup(1));
            open_agent_field(&mut app, AgentField::Name);
            app.handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )))
            .unwrap();
            type_text(&mut app, "Review");
            key(&mut app, KeyCode::Enter);
            key(&mut app, KeyCode::Down);
            key(&mut app, KeyCode::Char(' '));
            key(&mut app, KeyCode::Down);
            key(&mut app, KeyCode::Down);
            key(&mut app, KeyCode::Enter);
            app.handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )))
            .unwrap();
            type_text(&mut app, "Check changes");
            key(&mut app, KeyCode::Enter);
        }
        let index = hub(&app)
            .rows(AccessScope::FullAccess)
            .iter()
            .position(|row| matches!(row.id, Id::AgentField(_, AgentField::Model)))
            .unwrap();
        app.selected_mut().transcript.settings.hub.set_cursor(index);
        key(&mut app, KeyCode::Enter);
        if pooled {
            key(&mut app, KeyCode::End);
        } else {
            key(&mut app, KeyCode::Home);
        }
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::End);
        key(&mut app, KeyCode::Enter);
        let name = hub(&app)
            .rows(AccessScope::FullAccess)
            .iter()
            .position(|row| matches!(row.id, Id::AgentField(_, AgentField::Name)))
            .unwrap();
        for (width, height) in [(80, 24), (160, 48)] {
            for no_color in [false, true] {
                app.selected_mut().transcript.settings.hub.set_cursor(name);
                app.state.no_color = no_color;
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
                let buffer = terminal.backend().buffer();
                let shown: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
                for label in [
                    "General",
                    "Name",
                    "Use in chats",
                    "Use as a subagent",
                    "When to use it",
                    "Model",
                    "Reasoning",
                    "High",
                ] {
                    assert!(shown.contains(label), "{width}x{height}: {shown}");
                }
                let selected = buffer
                    .content
                    .chunks(width as usize)
                    .find(|row| {
                        row.iter()
                            .map(|cell| cell.symbol())
                            .collect::<String>()
                            .contains("Name")
                    })
                    .unwrap();
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
                if no_color {
                    assert!(selected
                        .iter()
                        .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                    assert!(buffer
                        .content
                        .iter()
                        .all(|cell| cell.fg == ratatui::style::Color::Reset
                            && cell.bg == ratatui::style::Color::Reset));
                }
                println!(
                    "AGENT FRAME {width}x{height} NO_COLOR={no_color}\n{}",
                    screen(&mut app, width, height)
                );
                // Both parts of the longer form remain reachable in terminal cells.
                let index = hub(&app)
                    .rows(AccessScope::FullAccess)
                    .iter()
                    .position(|row| matches!(row.id, Id::AgentField(_, AgentField::Instructions)))
                    .unwrap();
                app.selected_mut().transcript.settings.hub.set_cursor(index);
                crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
                let instructions: String = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect();
                println!("{width}x{height} NO_COLOR={no_color} Instructions\n{instructions}");
                key(&mut app, KeyCode::End);
                crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
                let shown: String = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect();
                println!("{width}x{height} NO_COLOR={no_color} Tools\n{shown}");
                for label in ["Delete", "Duplicate", "Save", "Cancel"] {
                    assert!(shown.contains(label), "{shown}");
                }
                let both = format!("{instructions}{shown}");
                for label in [
                    "Instructions",
                    "Reminder file",
                    "Path",
                    "Re-read every",
                    "23 turns",
                    "Tools",
                    "Custom",
                    "Read files",
                    "Edit files",
                    "Run commands",
                    "Search the web",
                    "Start subagents",
                ] {
                    assert!(both.contains(label), "{label}: {both}");
                }
                key(&mut app, KeyCode::Home);
            }
        }
        key(&mut app, KeyCode::End);
        key(&mut app, KeyCode::Up);
        key(&mut app, KeyCode::Enter);
        assert!(hub(&app).config_writing());
        key(&mut app, KeyCode::Enter);
        pump(&mut app, |app| !hub(app).config_writing());
        assert!(hub(&app).agent_draft.is_none());
        assert_eq!(app.selected().editor.text(), "keep chat draft");
        pump(&mut app, |app| {
            app.editor_preferences.acknowledged(&app.state.connection)
        });
        key(&mut app, KeyCode::Tab);
    }
    assert_eq!(hub(&app).config().unwrap().revision, 4);
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path == kanto_contracts::configuration::operations::SUBMIT)
            .count(),
        2
    );
}

#[test]
fn cancelled_and_stale_agent_input_keeps_disabled_model_intent_and_chat_drafts() {
    let mut app = app();
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Agents).unwrap();
    let mut saved = config(2);
    let profile: StoredAgent = serde_json::from_value(serde_json::json!({
        "id": "review", "name": "Reviewer", "is_main_agent": false, "is_subagent": true,
        "description": "Keep description", "icon": "R", "provider": "old", "model": "keep-exact",
        "default_thinking_variant": "future-effort", "prompt": "Keep instructions",
        "tools": [], "tail": {"path": "tail.md", "every_turns": 17},
        "model_selection": {"kind": "pool_alias", "pool_id": "old-pool", "alias_id": "old-alias", "revision": 9}
    })).unwrap();
    saved.agents.push(profile.clone());
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    let old = hub(&app).agent_draft.as_ref().unwrap().key.clone();
    open_agent_field(&mut app, AgentField::Instructions);
    type_text(&mut app, "cancelled");
    key(&mut app, KeyCode::Esc);
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile, profile);
    open_agent_field(&mut app, AgentField::ReminderPath);
    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    app.handle_event(Event::Paste("../private.md".into()))
        .unwrap();
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { error: Some(error), .. }) if error == "Use a file inside the project.")
    );
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile, profile);
    key(&mut app, KeyCode::Esc);
    open_agent_field(&mut app, AgentField::Subagent);
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Confirm { question, .. }) if question == "Turn off the last subagent?")
    );
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).agent_draft.as_ref().unwrap().profile.is_subagent);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('y'));
    let mut disabled = profile.clone();
    disabled.is_subagent = false;
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile, disabled);
    assert!(!hub(&app)
        .rows(AccessScope::FullAccess)
        .iter()
        .any(|row| matches!(
            row.id,
            Id::AgentField(_, AgentField::Model | AgentField::Description)
        )));
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter); // Cancel the complete draft.
    assert_eq!(hub(&app).config(), Some(&saved));
    key(&mut app, KeyCode::Enter); // Reopen.
    let current = hub(&app).agent_draft.as_ref().unwrap().key.clone();
    assert_ne!(old, current);
    app.selected_mut()
        .transcript
        .settings
        .hub
        .set_modal(Some(Modal::Text {
            id: Id::AgentField(old.clone(), AgentField::Instructions),
            title: "Instructions".into(),
            editor: Editor::default(),
            secret: false,
            error: None,
            error_scroll: 0,
        }));
    type_text(&mut app, "stale");
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile, profile);
    key(&mut app, KeyCode::Esc);
    let request_owner = owner(&mut app, RequestKind::View);
    app.apply_completion(Completion::Hub(Outcome {
        owner: request_owner,
        kind: Kind::LoadAgentModels,
        key: Some(old),
        result: Ok(Data::AgentModels(Vec::new(), false)),
    }))
    .unwrap();
    assert_eq!(hub(&app).agent_models_loading.as_ref(), Some(&current));
    open_agent_field(&mut app, AgentField::Subagent);
    assert!(matches!(hub(&app).modal(), Some(Modal::Confirm { .. })));
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile, disabled);
    open_agent_field(&mut app, AgentField::Save);
    assert_eq!(sent_config(&app).agents, [disabled]);
    acknowledge_write(&mut app);
    assert!(hub(&app).agent_draft.is_none());
    assert_eq!(app.selected().editor.text(), "keep draft");
}

#[test]
fn agent_tool_read_failure_stays_quiet_after_leaving_agents() {
    let mut app = app();
    app.open_settings_hub(Section::Agents).unwrap();
    key(&mut app, KeyCode::Home);
    for attempt in 0..3 {
        complete(
            &mut app,
            Kind::LoadTools,
            RequestKind::View,
            Err(ClientError::Offline),
        );
        assert_eq!(hub(&app).tools_loading(), attempt < 2);
        assert!(hub(&app).status().is_empty());
    }
}

#[test]
fn agent_tool_presets_and_reminder_switch_keep_changes_in_the_draft() {
    let mut app = app();
    let mut saved = config(2);
    saved.agents.push(serde_json::from_value(serde_json::json!({
        "id":"review", "name":"Reviewer", "description":"", "icon":"", "provider":"", "model":"", "default_thinking_variant":"", "prompt":"Keep exact words"
    })).unwrap());
    app.open_settings_hub(Section::Agents).unwrap();
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    let tools = vec![
        "file_read".to_owned(),
        "command_run".to_owned(),
        "other_tool".to_owned(),
    ];
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(ToolPolicyView {
            revision: 1,
            policy: ToolPolicy::default(),
            tools: tools.clone(),
        })),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    open_agent_field(&mut app, AgentField::Tools);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        hub(&app).agent_draft.as_ref().unwrap().profile.tools,
        Some(
            vec!["file_read", "glob", "grep", "web_search", "web_fetch"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        )
    );
    open_agent_field(&mut app, AgentField::Tools);
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile.tools, None);
    open_agent_field(&mut app, AgentField::Tools);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        hub(&app).agent_draft.as_ref().unwrap().profile.tools,
        Some(tools)
    );
    open_agent_field(&mut app, AgentField::Reminder);
    assert_eq!(
        hub(&app).agent_draft.as_ref().unwrap().profile.tail,
        Some(Default::default())
    );
    open_agent_field(&mut app, AgentField::Reminder);
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile.tail, None);
    open_agent_field(&mut app, AgentField::Cancel);
    assert_eq!(hub(&app).config(), Some(&saved));
}

#[test]
fn a_new_agent_saves_the_canonical_default_effort() {
    let mut app = app();
    app.open_settings_hub(Section::Agents).unwrap();
    load_config(&mut app, 2);
    app.hub_activate(Id::AddAgent, false).unwrap();
    let state = &mut app.selected_mut().transcript.settings.hub;
    let draft = state.agent_draft.as_mut().expect("new agent draft");
    draft.profile.name = "Reviewer".into();
    let key = draft.key.clone();
    app.hub_activate(Id::AgentField(key, AgentField::Save), false)
        .unwrap();
    let sent = sent_config(&app);
    let agent = sent
        .agents
        .iter()
        .find(|agent| agent.name == "Reviewer")
        .expect("new agent in saved settings");
    assert_eq!(
        agent.default_thinking_variant,
        ThinkingVariant::Default.label()
    );
}

#[test]
fn agent_duplicate_requires_save_and_delete_requires_confirmation() {
    let mut app = app();
    let mut saved = config(2);
    saved.agents.push(serde_json::from_value(serde_json::json!({
        "id":"review", "name":"Reviewer", "description":"", "icon":"", "provider":"", "model":"", "default_thinking_variant":"", "prompt":"Keep exact words", "tools":["future_tool"], "tail":{"path":"review.md", "every_turns":7}
    })).unwrap());
    app.open_settings_hub(Section::Agents).unwrap();
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    open_agent_field(&mut app, AgentField::Duplicate);
    assert_eq!(hub(&app).config(), Some(&saved));
    let mut copy = saved.agents[0].clone();
    copy.id = hub(&app).agent_draft.as_ref().unwrap().profile.id.clone();
    copy.name.push_str(" copy");
    assert_ne!(copy.id, saved.agents[0].id);
    assert_eq!(hub(&app).agent_draft.as_ref().unwrap().profile, copy);
    open_agent_field(&mut app, AgentField::Save);
    saved.agents.push(copy);
    assert_eq!(sent_config(&app), saved);
    acknowledge_write(&mut app);
    key(&mut app, KeyCode::Enter);
    open_agent_field(&mut app, AgentField::Delete);
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Confirm { question, .. }) if question == "Delete Reviewer?")
    );
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).config_writing());
    open_agent_field(&mut app, AgentField::Delete);
    key(&mut app, KeyCode::Char('y'));
    saved.revision += 1;
    saved.agents.remove(0);
    assert_eq!(sent_config(&app), saved);
    acknowledge_write(&mut app);
    assert!(hub(&app).agent_draft.is_none());
}

fn open_agent_field(app: &mut TuiApp, field: AgentField) {
    let index = hub(app)
        .rows(AccessScope::FullAccess)
        .iter()
        .position(|row| matches!(row.id, Id::AgentField(_, current) if current == field))
        .unwrap();
    app.selected_mut().transcript.settings.hub.set_cursor(index);
    key(app, KeyCode::Enter);
}

fn app() -> TuiApp {
    TuiApp::new(TuiState {
        connection: session(),
        runtime: None,
        no_color: false,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
    })
}

fn config(revision: i64) -> Configuration {
    Configuration {
        revision,
        preferences: AppPreferences::default(),
        default_runtime: Some(DefaultRuntimeSelection {
            model_selection: None,
            agent_id: "coding".into(),
            provider_id: "openai".into(),
            model_id: "gpt-x".into(),
            thinking_variant: ThinkingVariant::Medium,
        }),
        ..Default::default()
    }
}

pub(in crate::tui) fn dump_settings_scenes(dir: &std::path::Path) {
    use crate::tui::test_support::dump_scene;
    let mut app = self::app();
    open(&mut app, "/settings");
    let mut saved = config(2);
    saved.preferences.display_name = "Robin".into();
    saved.machine_name = Some("Studio".into());
    saved.agents.push(
        serde_json::from_value(serde_json::json!({
            "id": "coding", "name": "Sisyphus", "is_main_agent": true, "is_subagent": false,
            "description": "The main chat agent", "icon": "", "provider": "deepseek",
            "model": "deepseek-v4.1-flash", "default_thinking_variant": "", "prompt": ""
        }))
        .unwrap(),
    );
    saved.preferences.model_rules.all.codemode = Some(
        if saved.preferences.model_rules.all.codemode() == Codemode::On {
            Codemode::Off
        } else {
            Codemode::On
        },
    );
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    key(&mut app, KeyCode::Right);
    dump_scene(dir, "settings-general", &mut app);
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    key(&mut app, KeyCode::Right);
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    dump_scene(dir, "settings-choice", &mut app);

    app.open_settings_hub(Section::Tools).unwrap();
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(ToolPolicyView {
            tools: [
                "command_run",
                "file_read",
                "file_write",
                "web_search",
                "browser",
                "subagent_start",
                "todo_write",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            revision: 2,
            policy: ToolPolicy::default(),
        })),
    );
    dump_scene(dir, "settings-tools", &mut app);

    app.open_settings_hub(Section::Pools).unwrap();
    complete(
        &mut app,
        Kind::LoadPools,
        RequestKind::View,
        Ok(Data::Pools(vec![PoolView {
            id: "team".into(),
            revision: 1,
            retired: false,
            default_provider: None,
            configuration: PoolDraft {
                label: "Team".into(),
                slug: "team".into(),
                ..Default::default()
            },
        }])),
    );
    app.selected_mut()
        .transcript
        .settings
        .hub
        .open_confirm(Id::PoolDelete, "Delete this pool?".into());
    dump_scene(dir, "delete-confirmation", &mut app);
    key(&mut app, KeyCode::Esc);

    app.open_settings_hub(Section::Mcp).unwrap();
    super::super::mcp::dump_scene(dir, &mut app);
    app.open_settings_hub(Section::Skills).unwrap();
    super::super::skills::dump_scene(dir, &mut app);
    app.open_settings_hub(Section::Memory).unwrap();
    super::super::memory::dump_scene(dir, &mut app);

    app.open_settings_hub(Section::Context).unwrap();
    crate::tui::settings::context::dump_context_scene(dir, &mut app);

    for (section, name) in [
        (Section::Appearance, "settings-appearance"),
        (Section::Agents, "settings-agents"),
        (Section::Bots, "settings-bots"),
        (Section::Hooks, "settings-hooks"),
        (Section::Editor, "settings-editor-terminal"),
        (Section::Network, "settings-network"),
        (Section::Machines, "settings-machines"),
        (Section::Diagnostics, "settings-diagnostics"),
        (Section::Updates, "settings-updates"),
    ] {
        let mut app = self::app();
        app.open_settings_hub(section).unwrap();
        let hub = &mut app.selected_mut().transcript.settings.hub;
        hub.config_loading = false;
        hub.config = Some(saved.clone());
        match section {
            Section::Bots => hub.connections = Some(vec![serde_json::from_str(PEOPLE_CONNECTION).unwrap()]),
            Section::Hooks => hub.hooks.page = Some(vec![serde_json::from_value(serde_json::json!({
                "id": "fixture-hook", "revision": 1, "enabled": false,
                "draft": {
                    "schema_version": 1, "name": "Check edits", "event": "after_file_edit",
                    "scope": {"kind":"machine"},
                    "filter": {"tool_kinds":[], "file_globs":[], "outcomes":[]},
                    "action": {"kind":"check", "check":{"kind":"file_revision_unchanged"}},
                    "timeout_seconds": 30, "failure_policy": "warn", "order": 0
                }
            })).unwrap()]),
            Section::Network => hub.network = Some(NetworkSettingsView {
                revision: 2,
                configuration: NetworkConfiguration::default(),
                applicability: Vec::new(),
            }),
            Section::Machines => hub.paired_devices = Some(Vec::new()),
            Section::Diagnostics => hub.diagnostics = Some(serde_json::from_value(serde_json::json!({
                "observed_at": 1, "runtime_version": "2.3.4", "checks": [
                    {"name":"Runtime", "state":"ok", "explanation":"Connected"}
                ], "events": [], "exclusions": ["Secrets"], "protected_backup_support":"Not included"
            })).unwrap()),
            Section::Updates => {
                hub.update_request = None;
                hub.installation = Some(InstallationMetadata {
                    runtime_id: "fixture-runtime".into(),
                    revision: 2,
                    daemon: kanto_contracts::update_metadata::InstalledBuild {
                        version: "2.3.4".into(), build_id: "fixture".into(),
                        source_revision: "fixture".into(), target: "linux".into(), installed_at: None,
                    },
                    update_support: UpdateSupport::InstallationOwner { policy: "explicit".into() },
                });
            }
            _ => {}
        }
        key(&mut app, KeyCode::Right);
        dump_scene(dir, name, &mut app);
    }
    final_sign_in_failures(Some(dir));
    claim_account_action(Some(dir));
}

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kanto-{label}-{}", new_operation_id()));
        std::fs::create_dir(&path).expect("create hub fixture directory");
        Self(path)
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn key(app: &mut TuiApp, code: KeyCode) -> bool {
    app.handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        .unwrap()
}

fn type_text(app: &mut TuiApp, text: &str) {
    for character in text.chars() {
        key(app, KeyCode::Char(character));
    }
}

fn hub(app: &TuiApp) -> &Owner {
    &app.selected().transcript.settings.hub
}

/// A request captured now, so a completion can be applied the way the runtime would.
fn owner(app: &mut TuiApp, kind: RequestKind) -> crate::tui::events::RequestOwner {
    app.sessions
        .capture_request(app.selected_id(), kind)
        .unwrap()
}

fn complete(app: &mut TuiApp, kind: Kind, request: RequestKind, result: Result<Data, ClientError>) {
    let key = match kind {
        Kind::StartOAuth | Kind::OAuthStatus | Kind::OAuthRedirect => {
            hub(app).attempt.as_ref().map(|a| a.id.clone())
        }
        Kind::LoadAgentModels => hub(app).agent_models_loading.clone(),
        Kind::LoadPools => hub(app).pools_loading.clone(),
        Kind::LoadCatalog => hub(app).catalog_loading.clone(),
        Kind::SaveConfig | Kind::CheckConfig => hub(app)
            .config_request
            .as_ref()
            .map(|request| request.reference.nonce.clone()),
        Kind::LoadPool => hub(app).pool_read.as_ref().map(|(key, _)| key.clone()),
        Kind::LoadPoolRoutes | Kind::SavePool | Kind::RetirePool => {
            hub(app).pool_editor.as_ref().map(|e| e.key.clone())
        }
        _ => None,
    };
    let owner = owner(app, request);
    app.apply_completion(Completion::Hub(Outcome {
        owner,
        kind,
        key,
        result,
    }))
    .unwrap();
}

fn load_config(app: &mut TuiApp, revision: i64) {
    complete(
        app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(config(revision))),
    );
}

fn accepted_config(
    sent: &SubmitConfigurationOperation,
    configuration: Configuration,
) -> ConfigurationOperationStatus {
    ConfigurationOperationStatus::Accepted(
        kanto_contracts::configuration::operations::ConfigurationOperationReceipt {
            reference: sent.reference.clone(),
            expected_revision: sent.configuration.revision,
            configuration,
        },
    )
}

/// The saved copy of the last write the window sent, with its revision advanced.
fn acknowledge_write(app: &mut TuiApp) {
    let sent = hub(app).config_request.as_ref().expect("a write was sent");
    let mut saved = sent.configuration.clone();
    saved.revision += 1;
    let status = accepted_config(sent, saved);
    complete(
        app,
        Kind::SaveConfig,
        RequestKind::Mutation,
        Ok(Data::ConfigStatus(status)),
    );
}

fn open(app: &mut TuiApp, command: &str) {
    assert!(app.handle_command(command).unwrap());
}

fn sent_config(app: &TuiApp) -> Configuration {
    hub(app)
        .config_request
        .as_ref()
        .expect("a write was sent")
        .configuration
        .clone()
}

fn screen(app: &mut TuiApp, width: u16, height: u16) -> String {
    crate::tui::test_support::screen_rows(app, width, height).join("\n")
}

fn account(provider: &str, id: &str, label: &str) -> ProviderAccountView {
    ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: String::new(),
        revision: Some(3),
        operation_id: None,
        claim_required: false,
        id: id.into(),
        provider_id: provider.into(),
        label: label.into(),
        enabled: true,
        credential_present: true,
        signed_in_as: None,
        plan: None,
    }
}

/// A claude account on a multi-method provider, revised so an update can be sent.
fn claude_account(id: &str, method: &str) -> ProviderAccountView {
    ProviderAccountView {
        region: String::new(),
        method: method.into(),
        ..account("claude", id, "Work")
    }
}

fn key_provider() -> String {
    inventory()
        .into_iter()
        .find(|group| group.sign_in == SignIn::Key)
        .expect("an API-key provider")
        .provider
}

fn device_reply(app: &mut TuiApp, kind: Kind) -> DevicePreferences {
    loop {
        let completion = app
            .receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        if let Completion::Hub(outcome) = completion {
            assert_eq!(outcome.kind, kind);
            let Ok(Data::Device(saved)) = &outcome.result else {
                panic!("device reply")
            };
            let saved = saved.clone();
            app.apply_completion(Completion::Hub(outcome)).unwrap();
            return saved;
        }
    }
}

#[test]
fn transcript_choices_save_and_update_retained_chats() {
    let dir = TempDir::new("chat-prefs");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut app = app();
    let session = app.state.connection.clone();
    let retained = app.selected_id();
    app.sessions
        .open_chat(&session, 42, || {
            (
                crate::tui::ChatView::new(&session, false, &Default::default()),
                crate::tui::WorkbenchOwner::default(),
            )
        })
        .unwrap();
    let path = dir.file("terminal-preferences.json");
    app.selected_mut().transcript.settings.hub.device_path = Some(path.clone());
    app.state.runtime = Some(runtime.handle().clone());
    app.open_settings_hub(Section::Chat).unwrap();
    assert!(hub(&app).device_loading);
    let mut expected = device_reply(&mut app, Kind::LoadDevice);
    assert_eq!(expected, DevicePreferences::default());
    key(&mut app, KeyCode::Right);
    for row in [
        TranscriptRow::Tools,
        TranscriptRow::Thinking,
        TranscriptRow::Codemode,
    ] {
        match row {
            TranscriptRow::Tools => expected.chat.tool_calls = ToolCallView::Compressed,
            TranscriptRow::Thinking => expected.chat.thinking = ThinkingView::Compressed,
            // The default is Script; Right wraps to Tools.
            TranscriptRow::Codemode => expected.chat.codemode_calls = CodemodeCallView::Tools,
        }
        key(&mut app, KeyCode::Right);
        assert_eq!(hub(&app).device_request.as_ref(), Some(&expected));
        assert!(hub(&app).blockers().pending_effect);
        expected.revision += 1;
        assert_eq!(device_reply(&mut app, Kind::SaveDevice), expected);
        assert_eq!(read_terminal_preferences(&path).unwrap(), expected);
        assert!(!hub(&app).blockers().pending_effect);
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(
        app.sessions
            .get(retained)
            .unwrap()
            .transcript
            .transcript
            .tool_calls(),
        ToolCallView::Compressed
    );
    assert_eq!(hub(&app).device.as_ref(), Some(&expected));
    assert_eq!(app.state.codemode, Codemode::Only);
}

#[test]
fn cancelled_transcript_choice_and_stale_read_preserve_the_draft() {
    let mut app = app();
    app.selected_mut().editor.insert("keep this draft");
    let tab = app.selected_id();
    app.open_settings_hub(Section::Chat).unwrap();
    complete(
        &mut app,
        Kind::LoadDevice,
        RequestKind::View,
        Ok(Data::Device(DevicePreferences::default())),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).device_request.is_none());
    let pending = owner(&mut app, RequestKind::View);
    let session = app.state.connection.clone();
    app.sessions
        .fresh_draft(
            &session,
            (
                crate::tui::ChatView::new(&session, false, &Default::default()),
                crate::tui::WorkbenchOwner::default(),
            ),
        )
        .unwrap();
    let mut stale = DevicePreferences::default();
    stale.chat.tool_calls = ToolCallView::Full;
    app.apply_completion(Completion::Hub(Outcome {
        owner: pending,
        kind: Kind::LoadDevice,
        key: None,
        result: Ok(Data::Device(stale)),
    }))
    .unwrap();
    let retained = app.sessions.get(tab).unwrap();
    assert_eq!(retained.editor.text(), "keep this draft");
    assert_eq!(
        retained.transcript.settings.hub.device.as_ref(),
        Some(&DevicePreferences::default())
    );
}

#[test]
fn transcript_rows_fit_terminal_sizes_and_no_color_keeps_selection_readable() {
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.open_settings_hub(Section::Chat).unwrap();
            complete(
                &mut app,
                Kind::LoadDevice,
                RequestKind::View,
                Ok(Data::Device(DevicePreferences::default())),
            );
            key(&mut app, KeyCode::Right);
            key(&mut app, KeyCode::Home);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown = buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            for label in [
                "Chat",
                "Transcript",
                "Tool calls",
                "Minimal",
                "Thinking",
                "Full",
                "Codemode calls",
                "Tools",
            ] {
                assert!(shown.contains(label), "{width}x{height}: {label}");
            }
            assert!(buffer
                .content
                .iter()
                .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
}

#[test]
fn settings_opens_general_with_the_sections_focused() {
    let mut app = app();
    open(&mut app, "/settings");
    assert!(hub(&app).visible);
    assert_eq!(hub(&app).section(), Section::General);
    assert!(!hub(&app).in_rows());
    assert!(app.selected().transcript.settings.visible());
}

#[test]
fn settings_slash_commands_open_their_sections() {
    let cases = [
        ("/settings", Section::General),
        ("/context-settings", Section::Context),
        ("/mcp", Section::Mcp),
        ("/skills", Section::Skills),
        ("/memory", Section::Memory),
        ("/editor-settings", Section::Editor),
        ("/account", Section::Accounts),
    ];
    for (command, section) in cases {
        let mut app = app();
        open(&mut app, command);
        assert_eq!(hub(&app).section(), section, "{command}");
        assert!(hub(&app).visible, "{command}");
    }
}

#[test]
fn display_name_saves_without_changing_other_preferences() {
    let mut app = app();
    open(&mut app, "/settings");
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "  Quinn  ");
    key(&mut app, KeyCode::Enter);
    let mut expected = config(4);
    expected.preferences.display_name = "Quinn".into();
    assert_eq!(sent_config(&app), expected);
    acknowledge_write(&mut app);
    assert!(hub(&app).modal().is_none());
}

fn group_page(app: &mut TuiApp, section: Section) {
    app.handle_event(Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT)))
        .unwrap();
    assert_eq!(hub(app).section(), section);
}

#[test]
fn keys_move_between_sections_and_rows() {
    let mut app = app();
    open(&mut app, "/settings");
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Down);
    assert_eq!(hub(&app).section(), Section::Chat);
    key(&mut app, KeyCode::Right);
    assert!(hub(&app).in_rows());
    key(&mut app, KeyCode::Tab);
    assert!(!hub(&app).in_rows());
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).in_rows(), "Esc goes back to the sections");
    assert!(hub(&app).visible);
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).visible, "Esc on the sections closes the window");
    assert!(!app.selected().transcript.settings.visible());
}

#[test]
fn editor_program_choices_save_through_the_client_and_render() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::configuration::{effective_editor, EditorCommand};
    let saved = std::sync::Mutex::new(config(2));
    let daemon = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        match path {
            "/api/app/configuration/load" => assert_eq!(*body, serde_json::json!({})),
            kanto_contracts::configuration::operations::SUBMIT => {
                let submitted: SubmitConfigurationOperation =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                let request = submitted.configuration.clone();
                let mut expected = saved.clone();
                match saved.revision {
                    2 => {
                        expected.preferences.editor.external_editor = Some(EditorCommand {
                            executable: "code".into(),
                            arguments: vec!["--wait".into()],
                        })
                    }
                    3 => {
                        expected.preferences.editor.external_editor = Some(EditorCommand {
                            executable: "zed".into(),
                            arguments: vec!["--wait".into()],
                        })
                    }
                    4 => expected.preferences.editor.external_editor = None,
                    5 => {
                        expected.preferences.editor.external_editor = Some(EditorCommand {
                            executable: "nvim".into(),
                            arguments: vec!["--clean".into(), "two words".into(), "".into()],
                        })
                    }
                    6 => {
                        expected.preferences.editor.shell = Some(EditorCommand {
                            executable: "/bin/zsh".into(),
                            arguments: vec!["-l".into(), "".into(), "two words".into()],
                        })
                    }
                    _ => panic!("unexpected save"),
                }
                assert_eq!(request, expected);
                *saved = request;
                saved.revision += 1;
                let body = serde_json::to_vec(&accepted_config(&submitted, saved.clone())).unwrap();
                return (200, body);
            }
            _ => panic!("unexpected request: {path}"),
        }
        (200, serde_json::to_vec(&*saved).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.open_settings_hub(Section::Editor).unwrap();
    pump(&mut app, |app| hub(app).config().is_some());
    key(&mut app, KeyCode::Right);
    for choice in [1, 2, 0] {
        key(&mut app, KeyCode::Home);
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Home);
        for _ in 0..choice {
            key(&mut app, KeyCode::Down);
        }
        key(&mut app, KeyCode::Enter);
        pump(&mut app, |app| !hub(app).config_writing());
    }
    for shell in [false, true] {
        if shell {
            let index = hub(&app)
                .rows(AccessScope::FullAccess)
                .iter()
                .position(|row| row.id == Id::Shell)
                .unwrap();
            app.selected_mut().transcript.settings.hub.set_cursor(index);
            key(&mut app, KeyCode::Enter);
        } else {
            key(&mut app, KeyCode::Enter);
            key(&mut app, KeyCode::End);
            key(&mut app, KeyCode::Enter);
        }
        for (width, height) in [(80, 24), (120, 32), (160, 48)] {
            let shown = screen(&mut app, width, height);
            for label in ["Program", "Arguments", "Save", "Cancel"] {
                assert!(shown.contains(label), "{shown}");
            }
            println!("PROGRAM FRAME {width}x{height} SHELL={shell}\n{shown}");
        }
        let (program, arguments) = if shell {
            ("/bin/zsh", r#"["-l","","two words"]"#)
        } else {
            ("nvim", r#"["--clean","two words",""]"#)
        };
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, program);
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        app.handle_event(Event::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )))
        .unwrap();
        app.handle_event(Event::Paste(arguments.into())).unwrap();
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter); // Reopen and submit the unchanged argument list.
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert!(hub(&app).blockers().pending_effect);
        pump(&mut app, |app| !hub(app).config_writing());
        assert!(hub(&app).program_draft.is_none());
    }
    assert_eq!(hub(&app).config().unwrap().revision, 7);
    assert_eq!(
        effective_editor(&hub(&app).config().unwrap().preferences.editor, None)
            .unwrap()
            .unwrap()
            .executable,
        "nvim"
    );
    for no_color in [false, true] {
        app.state.no_color = no_color;
        for (width, height) in [(80, 24), (120, 32), (160, 48)] {
            let shown = screen(&mut app, width, height);
            for label in [
                "Editor & terminal",
                "Custom…",
                "Command",
                "nvim --clean",
                "Vim keys",
                "Code tools",
                "Format after edits",
                "Shell",
                "/bin/zsh",
                "Language servers",
            ] {
                assert!(shown.contains(label), "{label}: {shown}");
            }
            println!("EDITOR FRAME {width}x{height} NO_COLOR={no_color}\n{shown}");
            if no_color {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
                assert!(terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
}

#[test]
fn cancelled_or_stale_program_input_keeps_the_draft_and_chat() {
    let mut app = app();
    app.selected_mut().editor.insert("keep chat draft");
    open(&mut app, "/editor-settings");
    load_config(&mut app, 2);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "nvim");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, r#"["--discard"]"#);
    key(&mut app, KeyCode::Esc);
    app.hub_submit(
        Id::ProgramField(ProgramField::Arguments),
        r#"["--late"]"#.into(),
    )
    .unwrap();
    let draft = &hub(&app).program_draft.as_ref().unwrap().command;
    assert_eq!(draft.executable, "nvim");
    assert!(draft.arguments.is_empty());
    load_config(&mut app, 3);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter); // Stale draft cannot overwrite newer settings.
    assert!(!hub(&app).config_writing());
    assert!(hub(&app).program_draft.is_some());
    assert!(hub(&app).blockers().dirty);
    assert_eq!(app.selected().editor.text(), "keep chat draft");
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).program_draft.is_none());
    assert!(hub(&app)
        .config()
        .unwrap()
        .preferences
        .editor
        .external_editor
        .is_none());
}

#[test]
fn mismatched_program_reply_keeps_edits_and_hides_raw_errors() {
    let mut app = app();
    open(&mut app, "/editor-settings");
    load_config(&mut app, 2);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "nvim");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let status = accepted_config(hub(&app).config_request.as_ref().unwrap(), config(3));
    complete(
        &mut app,
        Kind::SaveConfig,
        RequestKind::Mutation,
        Ok(Data::ConfigStatus(status)),
    );
    assert_eq!(
        hub(&app).program_draft.as_ref().unwrap().command.executable,
        "nvim"
    );
    assert_eq!(
        hub(&app).error_of(&Id::ProgramField(ProgramField::Save)),
        Some("Save not confirmed. Press F5 to check.".into())
    );
    assert!(hub(&app)
        .config()
        .unwrap()
        .preferences
        .editor
        .external_editor
        .is_none());
}

#[test]
fn toggle_row_space_saves_and_success_updates_the_snapshot() {
    let mut app = app();
    open(&mut app, "/editor-settings");
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down); // Editor choice comes before Vim keys.
    key(&mut app, KeyCode::Char(' '));
    let sent = sent_config(&app);
    assert_eq!(sent.revision, 4);
    assert!(
        sent.preferences.editor.vim_mode,
        "the first editor switch turns Vim keys on"
    );
    assert!(hub(&app).blockers().pending_effect);
    acknowledge_write(&mut app);
    assert!(!hub(&app).blockers().pending_effect);
    assert!(hub(&app).config().unwrap().preferences.editor.vim_mode);
    assert_eq!(hub(&app).config().unwrap().revision, 5);
}

#[test]
fn conflicting_save_reloads_and_shows_one_plain_recovery_line() {
    let mut app = app();
    app.state.no_color = true;
    open(&mut app, "/editor-settings");
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down); // Editor choice comes before Vim keys.
    key(&mut app, KeyCode::Char(' '));
    complete(
        &mut app,
        Kind::SaveConfig,
        RequestKind::Mutation,
        Err(ClientError::Conflict),
    );
    let config = hub(&app).config().unwrap();
    assert!(!config.preferences.editor.vim_mode, "the old value stays");
    assert!(hub(&app).config_loading(), "conflicts automatically reload");
    load_config(&mut app, 5);
    assert_eq!(
        hub(&app).error_of(&Id::Editor(EditorFlag::Vim)).as_deref(),
        Some("Couldn't save.")
    );
    assert!(hub(&app).status().is_empty());
    for (width, height) in [(80, 24), (120, 40)] {
        let shown = screen(&mut app, width, height);
        assert_eq!(shown.matches("Couldn't save.").count(), 1);
        println!("REJECTED FRAME {width}x{height}\n{shown}");
    }
}

#[test]
fn a_second_change_while_saving_is_refused_on_its_row() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Right);
    assert_eq!(
        sent_config(&app).preferences.model_rules.all.codemode(),
        Codemode::Off
    );
    key(&mut app, KeyCode::Right);
    let error = hub(&app).error_of(&Id::Codemode).unwrap();
    assert!(error.contains("Still saving"), "{error}");
}

#[test]
fn choice_row_opens_a_picker_then_saves_the_pick() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Choice {
            id: Id::Codemode,
            ..
        })
    ));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).modal().is_none());
    assert_eq!(
        sent_config(&app).preferences.model_rules.all.codemode(),
        Codemode::Only
    );
    acknowledge_write(&mut app);
    assert_eq!(
        hub(&app)
            .config()
            .unwrap()
            .preferences
            .model_rules
            .all
            .codemode(),
        Codemode::Only
    );
}

#[test]
fn escape_cancels_a_picker_without_saving() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).modal().is_none());
    assert!(!hub(&app).blockers().pending_effect);
}

#[test]
fn left_and_right_cycle_a_static_choice() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Left);
    assert_eq!(
        sent_config(&app).preferences.model_rules.all.codemode(),
        Codemode::On
    );
}

#[test]
fn effort_is_disabled_until_a_model_is_chosen() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    let mut snapshot = config(4);
    snapshot.default_runtime = None;
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(snapshot)),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).modal().is_none());
    assert!(
        !hub(&app)
            .rows(AccessScope::default())
            .iter()
            .find(|row| row.id == Id::Effort)
            .unwrap()
            .enabled
    );
    assert!(hub(&app).status().is_empty());
}

#[test]
fn default_model_uses_its_name_without_a_catalog_match() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    let value = |app: &TuiApp| {
        hub(app)
            .rows(AccessScope::default())
            .into_iter()
            .find(|row| row.id == Id::Model)
            .unwrap()
            .value
    };
    assert_eq!(value(&app), "gpt-x");
    for (model, expected) in [("another-model", "gpt-x"), ("gpt-x", "GPT X · OpenAI")] {
        complete(
            &mut app,
            Kind::LoadCatalog,
            RequestKind::View,
            Ok(Data::Catalog(
                vec![ModelChoice {
                    provider: "openai".into(),
                    provider_label: "OpenAI".into(),
                    account: "work".into(),
                    account_label: "Work".into(),
                    protocol: ModelProtocol::OpenAiResponses,
                    model: model.into(),
                    label: "GPT X".into(),
                }],
                false,
            )),
        );
        assert_eq!(value(&app), expected);
    }
}

#[test]
fn model_row_loads_models_then_saves_the_chosen_default() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).catalog_loading() || hub(&app).catalog().is_some());
    complete(
        &mut app,
        Kind::LoadCatalog,
        RequestKind::View,
        Ok(Data::Catalog(
            vec![ModelChoice {
                provider: "openai".into(),
                provider_label: "OpenAI".into(),
                account: "work".into(),
                account_label: "Work".into(),
                protocol: ModelProtocol::OpenAiResponses,
                model: "gpt-y".into(),
                label: "GPT Y".into(),
            }],
            false,
        )),
    );
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Choice { id: Id::Model, .. })
    ));
    key(&mut app, KeyCode::Enter);
    let default = sent_config(&app).default_runtime.unwrap();
    assert_eq!(default.model_id, "gpt-y");
    assert_eq!(
        default.model_selection,
        Some(ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: "work".into(),
            model_id: "gpt-y".into(),
            protocol: ModelProtocol::OpenAiResponses,
        })
    );
    assert_eq!(default.agent_id, "coding", "the agent is kept");
}

#[test]
fn combine_model_requires_both_fields_and_saves_the_exact_pair() {
    let mut app = app();
    app.open_settings_hub(Section::Search).unwrap();
    load_config(&mut app, 4);
    assert_eq!(hub(&app).section(), Section::Search);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::SearchCombine { .. })
    ));
    key(&mut app, KeyCode::Tab);
    type_text(&mut app, "gpt-4");
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(hub(&app).modal(), Some(Modal::SearchCombine { error: Some(error), .. })
            if error.contains("Enter both IDs")),
        "a model without a provider is refused"
    );
    assert!(hub(&app).config_request.is_none());
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).modal().is_none());
    assert!(hub(&app).config_request.is_none());

    key(&mut app, KeyCode::Enter);
    let provider_id = format!("team/{}", "x".repeat(507));
    app.handle_event(Event::Paste(provider_id.clone())).unwrap();
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(hub(&app).modal(), Some(Modal::SearchCombine { error: Some(error), .. })
            if error.contains("Enter both IDs")),
        "a provider without a model is refused"
    );
    assert!(hub(&app).config_request.is_none());
    key(&mut app, KeyCode::Tab);
    type_text(&mut app, "gpt-4");
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).modal().is_none());
    assert_eq!(
        sent_config(&app).preferences.search.combine_model,
        Some(SearchModel {
            provider_id,
            model_id: "gpt-4".into(),
        })
    );
    acknowledge_write(&mut app);
    assert_eq!(
        hub(&app)
            .config()
            .unwrap()
            .preferences
            .search
            .combine_model
            .as_ref()
            .map(|model| model.model_id.as_str()),
        Some("gpt-4")
    );
}

#[test]
fn list_row_adds_reorders_and_removes() {
    let mut app = app();
    open(&mut app, "/settings");
    load_config(&mut app, 4);
    for _ in 0..Section::Search.index() {
        key(&mut app, KeyCode::Down);
    }
    group_page(&mut app, Section::Search);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(hub(&app).modal(), Some(Modal::List { .. })));
    key(&mut app, KeyCode::Char('a'));
    type_text(&mut app, "alpha");
    key(&mut app, KeyCode::Enter);
    assert_eq!(sent_config(&app).preferences.search.providers, ["alpha"]);
    match hub(&app).modal() {
        Some(Modal::List { items, adding, .. }) => {
            assert!(items.is_empty(), "only acknowledged items are shown");
            assert_eq!(adding.as_ref().unwrap().text(), "alpha");
        }
        _ => panic!("the list stays open during the write"),
    }
    key(&mut app, KeyCode::Enter);
    let mut saved = sent_config(&app);
    assert_eq!(saved.preferences.search.providers, ["alpha"]);
    saved.revision += 1;
    complete(
        &mut app,
        Kind::SaveConfig,
        RequestKind::Mutation,
        Err(ClientError::Offline),
    );
    // A plain read cannot prove custody of the original operation.
    let status = accepted_config(hub(&app).config_request.as_ref().unwrap(), saved.clone());
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved.clone())),
    );
    assert!(hub(&app).blockers().pending_effect);
    complete(
        &mut app,
        Kind::CheckConfig,
        RequestKind::Mutation,
        Ok(Data::ConfigStatus(status)),
    );
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::List { items, adding: None, error: None, .. }) if items == &[ListItem::Text("alpha".into())]
    ));
    assert!(
        hub(&app).config_loading(),
        "a confirmed lost write is followed by a fresh read"
    );
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved)),
    );
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::List { items, adding: None, error: None, .. }) if items == &[ListItem::Text("alpha".into())]
    ));
    key(&mut app, KeyCode::Char('a'));
    type_text(&mut app, "beta");
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        sent_config(&app).preferences.search.providers,
        ["alpha", "beta"]
    );
    acknowledge_write(&mut app);
    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Up,
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    assert_eq!(
        sent_config(&app).preferences.search.providers,
        ["beta", "alpha"]
    );
    acknowledge_write(&mut app);
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(sent_config(&app).preferences.search.providers, ["alpha"]);
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).modal().is_none());
    acknowledge_write(&mut app);
    assert_eq!(
        hub(&app).config().unwrap().preferences.search.providers,
        ["alpha"]
    );
    assert!(hub(&app).modal().is_none());
}

#[test]
fn a_list_refuses_a_bad_entry_and_keeps_the_modal_open() {
    let mut app = app();
    open(&mut app, "/settings");
    load_config(&mut app, 4);
    for _ in 0..Section::Search.index() {
        key(&mut app, KeyCode::Down);
    }
    group_page(&mut app, Section::Search);
    for _ in 0..3 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(hub(&app).section(), Section::Search);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(hub(&app).modal(), Some(Modal::List { .. })));
    key(&mut app, KeyCode::Char('a'));
    type_text(&mut app, "model-only");
    key(&mut app, KeyCode::Enter);
    match hub(&app).modal() {
        Some(Modal::List { error, .. }) => assert!(error.is_some(), "the refusal shows"),
        _ => panic!("the list stays open"),
    }
    assert!(
        hub(&app).config_request.is_none(),
        "a refused entry writes nothing"
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).modal().is_none());
}

#[test]
fn account_remove_asks_first_and_then_deletes() {
    let mut app = app();
    let provider = key_provider();
    open(&mut app, "/account");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            provider.clone(),
            Ok(vec![account(&provider, "acc-1", "Work")]),
        )])),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(hub(&app).modal(), Some(Modal::Choice { .. })));
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    match hub(&app).modal() {
        Some(Modal::Confirm { question, .. }) => assert!(question.contains("Work")),
        _ => panic!("removal asks first"),
    }
    key(&mut app, KeyCode::Char('n'));
    assert!(hub(&app).modal().is_none());
    assert!(!hub(&app).blockers().pending_effect);

    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('y'));
    assert!(
        hub(&app).blockers().pending_effect,
        "the removal is in flight"
    );
}

#[test]
fn connect_with_row_only_appears_when_the_account_reports_methods() {
    let mut app = app();
    let provider = key_provider();
    open(&mut app, "/account");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            provider.clone(),
            Ok(vec![account(&provider, "acc-1", "Work")]),
        )])),
    );
    let labels: Vec<String> = hub(&app)
        .rows(AccessScope::default())
        .into_iter()
        .map(|row| row.label)
        .collect();
    assert!(!labels.iter().any(|label| label == "Connect with"));
    assert!(labels.iter().any(|label| label == "Work"));
}

#[test]
fn connect_with_switches_an_account_between_its_methods() {
    let mut app = app();
    open(&mut app, "/account");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            "claude".into(),
            Ok(vec![claude_account("acc-1", "claude_code")]),
        )])),
    );
    let rows = hub(&app).rows(AccessScope::default());
    let connect = rows
        .iter()
        .find(|row| row.label == "Connect with")
        .expect("an account with several methods offers Connect with");
    assert_eq!(connect.value, "Claude Code (default)");
    // Add account, then Work, then Connect with.
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    match hub(&app).modal() {
        Some(Modal::Choice { options, .. }) => {
            let labels: Vec<&str> = options.iter().map(|option| option.label.as_str()).collect();
            assert!(
                labels
                    .iter()
                    .any(|label| label.contains("Claude Agent SDK")),
                "{labels:?}"
            );
            assert!(options.iter().any(|option| option
                .hint
                .as_ref()
                .is_some_and(|hint| hint.contains("Uses your Claude sign-in"))));
        }
        _ => panic!("Connect with opens its methods"),
    }
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        hub(&app).writing_row,
        Some(Id::Connect {
            provider: "claude".into(),
            id: "acc-1".into(),
        })
    );
    assert!(hub(&app).blockers().pending_effect);
}

/// Loads one account for `provider` and opens its "Connect with" picker.
fn open_connect_with(app: &mut TuiApp, view: ProviderAccountView) {
    let provider = view.provider_id.clone();
    open(app, "/account");
    complete(
        app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(provider, Ok(vec![view]))])),
    );
    // Add account, then the account, then Connect with.
    key(app, KeyCode::Right);
    key(app, KeyCode::Down);
    key(app, KeyCode::Down);
    key(app, KeyCode::Enter);
}

#[test]
fn connect_with_offers_each_region_and_saves_the_chosen_one() {
    let mut app = app();
    let view = ProviderAccountView {
        method: "api_key".into(),
        region: "global".into(),
        ..account("minimax", "acc-1", "Work")
    };
    open_connect_with(&mut app, view);
    match hub(&app).modal() {
        Some(Modal::Choice { options, .. }) => {
            let labels: Vec<&str> = options.iter().map(|option| option.label.as_str()).collect();
            assert_eq!(labels.len(), 2, "{labels:?}");
            assert!(labels[0].starts_with("API key · Global"), "{labels:?}");
            assert!(labels[1].starts_with("API key · China"), "{labels:?}");
        }
        _ => panic!("Connect with opens its choices"),
    }
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).blockers().pending_effect);
    let update = mount::connection_update(
        &ProviderAccountView {
            method: "api_key".into(),
            region: "global".into(),
            ..account("minimax", "acc-1", "Work")
        },
        "api_key",
        "cn",
    )
    .unwrap()
    .expect("a new region is saved");
    assert_eq!(
        (update.method.as_str(), update.region.as_str()),
        ("api_key", "cn")
    );
}

#[test]
fn an_unofficial_method_needs_one_confirm_before_it_is_saved() {
    let mut app = app();
    open_connect_with(&mut app, claude_account("acc-1", "claude_code"));
    let row = Id::Connect {
        provider: "claude".into(),
        id: "acc-1".into(),
    };
    // Claude Code, Agent SDK, then Direct, which Anthropic has not approved.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).writing_row, None);
    assert!(!hub(&app).blockers().pending_effect);
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Confirm { id: Id::ConfirmConnection { method, .. }, .. }) if method == "direct"
    ));
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).blockers().pending_effect);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(!hub(&app).blockers().pending_effect);
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(hub(&app).writing_row, Some(row));
    assert!(hub(&app).blockers().pending_effect);
}

#[test]
fn method_update_saves_only_a_different_method_and_keeps_the_account() {
    let view = claude_account("acc-1", "claude_code");
    let update = mount::connection_update(&view, "agent_sdk", "")
        .unwrap()
        .expect("a different method is saved");
    assert_eq!(update.method, "agent_sdk");
    assert_eq!(update.expected_revision, 3);
    assert_eq!(
        (update.id.as_str(), update.label.as_str()),
        ("acc-1", "Work")
    );
    assert!(update.enabled);
    assert_eq!(
        mount::connection_update(&view, "claude_code", &view.region).unwrap(),
        None
    );
    let unclaimed = ProviderAccountView {
        region: String::new(),
        revision: None,
        ..view
    };
    assert_eq!(
        mount::connection_update(&unclaimed, "direct", "").unwrap_err(),
        "Claim account"
    );
}

#[test]
fn refresh_keeps_saved_settings_and_retries_quietly() {
    let mut app = app();
    let ticket = owner(&mut app, RequestKind::View);
    let mut state = Owner::default();
    state.config = Some(config(4));
    state.tools = Some(ToolPolicyView {
        revision: 4,
        policy: ToolPolicy::default(),
        tools: Vec::new(),
    });
    state.catalog = Some(Vec::new());
    for kind in [Kind::LoadConfig, Kind::LoadTools, Kind::LoadCatalog] {
        for attempt in 0..3 {
            let next = state.accept(Outcome {
                owner: ticket.clone(),
                kind,
                key: None,
                result: Err(ClientError::InvalidResponse),
            });
            assert_eq!(next.is_some(), attempt < 2);
            assert!(state.status().is_empty() && state.errors.is_empty());
        }
    }
    assert_eq!(state.config.as_ref().unwrap().revision, 4);
    assert_eq!(state.tools.as_ref().unwrap().revision, 4);
    assert!(state.catalog.is_some());
    state.accept(Outcome {
        owner: ticket,
        kind: Kind::LoadConfig,
        key: None,
        result: Ok(Data::Config(config(5))),
    });
    assert_eq!(state.config.as_ref().unwrap().revision, 5);
    assert_eq!(state.config_retries, 0);
}

#[test]
fn partial_account_refresh_keeps_known_groups_and_marks_failed_refreshes() {
    let mut app = app();
    app.state.no_color = true;
    open(&mut app, "/account");
    let ticket = owner(&mut app, RequestKind::View);
    let state = &mut app.selected_mut().transcript.settings.hub;
    state.accounts_loading = false;
    state.groups = Some(inventory());
    let known = account("openai", "work", "Work");
    state
        .groups
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|g| g.provider == "openai")
        .unwrap()
        .accounts = Ok(vec![known.clone()]);
    let next = state.accept(Outcome {
        owner: ticket.clone(),
        kind: Kind::LoadAccounts,
        key: None,
        result: Ok(Data::Accounts(vec![
            ("openai".into(), Err(ClientError::InvalidResponse)),
            ("custom".into(), Ok(Vec::new())),
        ])),
    });
    assert!(
        matches!(next, Some(Operation::LoadAccounts(ref providers)) if providers == &["openai"])
    );
    assert_eq!(
        state
            .groups
            .as_ref()
            .unwrap()
            .iter()
            .find(|g| g.provider == "openai")
            .unwrap()
            .accounts
            .as_ref()
            .unwrap(),
        &[known]
    );
    assert!(state.status().is_empty());
    assert!(state
        .rows(AccessScope::default())
        .iter()
        .any(|row| row.label == "OpenAI" && row.value == "Couldn't refresh accounts"));
    for (width, height) in [(80, 24), (120, 40)] {
        let shown = screen(&mut app, width, height);
        assert!(shown.contains("Work") && !shown.contains("No accounts yet"));
    }
    let state = &mut app.selected_mut().transcript.settings.hub;
    state.accept(Outcome {
        owner: ticket,
        kind: Kind::LoadAccounts,
        key: None,
        result: Ok(Data::Accounts(vec![("openai".into(), Ok(Vec::new()))])),
    });
    assert!(state
        .groups
        .as_ref()
        .unwrap()
        .iter()
        .find(|g| g.provider == "openai")
        .unwrap()
        .accounts
        .as_ref()
        .unwrap()
        .is_empty());
    assert_eq!(state.accounts_retries, 0);
}

#[test]
fn uncertain_save_waits_for_confirmation_without_repeating_the_write() {
    let mut app = app();
    app.state.no_color = true;
    let ticket = owner(&mut app, RequestKind::Mutation);
    let mut state = Owner::default();
    state.show(Section::ModelDefaults);
    state.config = Some(config(4));
    let configuration = config(4);
    let reference =
        configuration_reference("a".repeat(32), "b".repeat(64), &configuration).unwrap();
    let submitted = SubmitConfigurationOperation {
        reference: reference.clone(),
        configuration,
    };
    state.begin(
        &Operation::SaveConfig(submitted.clone()),
        Some(Id::Codemode),
        0,
    );
    assert!(matches!(
        state.accept(Outcome {
            owner: ticket.clone(),
            kind: Kind::SaveConfig,
            key: Some(reference.nonce.clone()),
            result: Err(ClientError::InvalidResponse)
        }),
        Some(Operation::CheckConfig(actual)) if actual == reference
    ));
    assert!(
        state.config_request.is_some()
            && state.can_write().is_err()
            && state.blockers().pending_effect
    );
    assert_eq!(
        state.error_for(&Id::Codemode).as_deref(),
        Some("Save not confirmed. Press F5 to check.")
    );
    app.selected_mut().transcript.settings.hub = state;
    for (width, height) in [(80, 24), (120, 40)] {
        let shown = screen(&mut app, width, height);
        assert_eq!(
            shown
                .matches("Save not confirmed. Press F5 to check.")
                .count(),
            1
        );
        println!("UNCERTAIN FRAME {width}x{height}\n{shown}");
    }
    let mut state = std::mem::take(&mut app.selected_mut().transcript.settings.hub);
    state.accept(Outcome {
        owner: ticket.clone(),
        kind: Kind::LoadConfig,
        key: None,
        result: Err(ClientError::InvalidResponse),
    });
    assert!(state.config_request.is_some() && state.status().is_empty());
    state.accept(Outcome {
        owner: ticket.clone(),
        kind: Kind::LoadConfig,
        key: None,
        result: Ok(Data::Config(config(4))),
    });
    assert!(state.config_request.is_some() && state.can_write().is_err());
    state.accept(Outcome {
        owner: ticket.clone(),
        kind: Kind::LoadConfig,
        key: None,
        result: Ok(Data::Config(config(5))),
    });
    assert!(state.config_request.as_ref() == Some(&submitted) && state.can_write().is_err());
    state.accept(Outcome {
        owner: ticket.clone(),
        kind: Kind::CheckConfig,
        key: Some(reference.nonce.clone()),
        result: Ok(Data::ConfigStatus(
            ConfigurationOperationStatus::NotObserved {
                reference: reference.clone(),
            },
        )),
    });
    assert!(state.config_retry_available);
    assert!(state.config_request.as_ref() == Some(&submitted));
    state.accept(Outcome {
        owner: ticket,
        kind: Kind::CheckConfig,
        key: Some(reference.nonce.clone()),
        result: Ok(Data::ConfigStatus(accepted_config(&submitted, config(5)))),
    });
    assert!(state.config_request.is_none() && state.can_write().is_ok() && state.errors.is_empty());
}

#[test]
fn search_rows_show_the_saved_settings_and_wait_until_they_load() {
    let mut app = app();
    open(&mut app, "/settings");
    for _ in 0..Section::Search.index() {
        key(&mut app, KeyCode::Down);
    }
    group_page(&mut app, Section::Search);
    let shown = |app: &TuiApp| {
        hub(app)
            .rows(AccessScope::default())
            .into_iter()
            .map(|row| (row.label, row.value))
            .collect::<Vec<_>>()
    };
    assert!(
        shown(&app)
            .iter()
            .all(|(label, value)| label.is_empty() && value.is_empty()),
        "unresolved reads stay quiet"
    );
    assert!(hub(&app).config_ready().is_err());
    let mut loaded = config(4);
    let combine = SearchModel {
        provider_id: format!("team/{}", "x".repeat(500)),
        model_id: "vendor/model".into(),
    };
    loaded.preferences.search = SearchSettings {
        mode: SearchMode::Combined,
        providers: vec!["zen".into(), "alpha".into()],
        combine_model: Some(combine.clone()),
        model_overrides: [("custom=model".to_owned(), "claude".to_owned())].into(),
    };
    let mut dispatched = app
        .receiver
        .try_iter()
        .find_map(|completion| match completion {
            Completion::Hub(outcome) if outcome.kind == Kind::LoadConfig => Some(outcome),
            _ => None,
        })
        .expect("opening Search dispatches a configuration read");
    dispatched.result = Ok(Data::Config(loaded));
    app.apply_completion(Completion::Hub(dispatched)).unwrap();
    let rows = shown(&app);
    let value = |label: &str| {
        rows.iter()
            .find(|(row, _)| row == label)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    assert_eq!(value("Mode"), "Combined");
    assert_eq!(value("Providers"), "zen › alpha");
    assert_eq!(
        value("Combine model"),
        format!("{}/{}", combine.provider_id, combine.model_id)
    );
    assert_eq!(value("Overrides"), "1");
    assert!(!rows.iter().any(|(_, value)| value.contains("Not saved")));

    app.hub_activate(Id::Search(SearchRow::Combine), false)
        .unwrap();
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        sent_config(&app).preferences.search.combine_model,
        Some(combine)
    );
    acknowledge_write(&mut app);

    app.hub_activate(Id::Search(SearchRow::Overrides), false)
        .unwrap();
    key(&mut app, KeyCode::Char('a'));
    type_text(&mut app, r#"["another=model", "alpha"]"#);
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        sent_config(&app).preferences.search.model_overrides,
        std::collections::BTreeMap::from([
            ("another=model".to_owned(), "alpha".to_owned()),
            ("custom=model".to_owned(), "claude".to_owned()),
        ])
    );
}

#[test]
fn key_sign_in_asks_for_the_key_and_connects_a_new_account() {
    let mut app = app();
    let provider = key_provider();
    open(&mut app, "/account");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(provider.clone(), Ok(Vec::new()))])),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Choice {
            id: Id::AddAccount,
            ..
        })
    ));
    let index = hub(&app)
        .choice_options(&Id::AddAccount)
        .iter()
        .position(|option| option.value == provider)
        .expect("the key provider is offered");
    for _ in 0..index {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    match hub(&app).modal() {
        Some(Modal::Text { secret, .. }) => assert!(secret, "keys are never echoed"),
        _ => panic!("a key is asked for"),
    }
    type_text(&mut app, "sk-test");
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).modal().is_none());
    assert!(hub(&app).blockers().pending_effect);
}

#[test]
fn tool_rows_toggle_with_space_and_pick_approval_with_enter() {
    let mut app = app();
    open(&mut app, "/settings");
    for _ in 0..Section::Tools.index() {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(hub(&app).section(), Section::Tools);
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(ToolPolicyView {
            tools: vec!["file_read".into(), "web_fetch".into()],
            revision: 2,
            policy: ToolPolicy::default(),
        })),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down); // File read is in Tool rules, after Web search.
    key(&mut app, KeyCode::Char(' '));
    assert!(hub(&app).blockers().pending_effect, "Space starts a save");
    complete(
        &mut app,
        Kind::SaveTools,
        RequestKind::Mutation,
        Ok(Data::Tools(ToolPolicyView {
            tools: vec!["file_read".into(), "web_fetch".into()],
            revision: 3,
            policy: ToolPolicy {
                internet: true,
                rules: vec![kanto_contracts::tools::policy::ToolRule {
                    tool: "file_read".into(),
                    approval: ToolApproval::Off,
                    previous_approval: None,
                    projects: None,
                    paths: None,
                    programs: None,
                    hosts: None,
                }],
            },
        })),
    );
    assert!(!hub(&app).tools().unwrap().policy.rules[0].approval.is_on());

    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Choice {
            id: Id::Tool(_),
            ..
        })
    ));
    key(&mut app, KeyCode::Esc);
}

#[test]
fn tool_groups_order_supported_members_and_save_only_the_selected_group() {
    let groups: [(&str, &[&str]); 6] = [
        (
            "Run commands",
            &[
                "command_run",
                "command_list",
                "command_output",
                "command_stop",
            ],
        ),
        ("Edit files", &["file_patch", "file_write"]),
        ("Web search", &["web_search", "web_fetch"]),
        ("Browser", &["browser"]),
        (
            "Subagents",
            &[
                "subagent_start",
                "subagent_list",
                "subagent_message",
                "subagent_stop",
            ],
        ),
        ("Todo list", &["todo_list", "todo_write"]),
    ];
    let mut app = app();
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Tools).unwrap();
    let mut view = ToolPolicyView {
        tools: groups
            .iter()
            .rev()
            .flat_map(|(_, tools)| tools.iter().map(|tool| (*tool).into()))
            .chain(["exec".into(), "file_read".into()])
            .collect(),
        revision: 2,
        policy: ToolPolicy::default(),
    };
    view.policy.rules = view
        .tools
        .iter()
        .map(|tool| Owner::tool_rule(&view, tool))
        .collect();
    view.policy.rules[0].paths = Some(vec!["src".into()]);
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(view.clone())),
    );
    let rows = hub(&app).rows(AccessScope::FullAccess);
    let mut labels = vec!["Built-in"];
    labels.extend(groups.iter().map(|(label, _)| *label));
    labels.extend(["Tool rules", "Exec", "File read"]);
    assert_eq!(
        rows.iter()
            .take(labels.len())
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        labels
    );
    key(&mut app, KeyCode::Right);
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let lines: Vec<String> = buffer
                .content
                .chunks(width as usize)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect())
                .collect();
            let shown = lines.join("\n");
            println!("{width}x{height} NO_COLOR={no_color}\n{shown}");
            assert!(
                !shown.contains("Tools & permissions ─") && !shown.contains("Use default"),
                "{shown}"
            );
            for label in [
                "Built-in",
                "Run commands",
                "Edit files",
                "Web search",
                "Browser",
                "Subagents",
                "Todo list",
                "Tool rules",
            ] {
                assert!(shown.contains(label), "{label}: {shown}");
            }
            let selected = lines
                .iter()
                .position(|line| line.contains("Run commands"))
                .unwrap();
            let cells = &buffer.content[selected * width as usize..(selected + 1) * width as usize];
            assert!(cells
                .iter()
                .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
            if no_color {
                assert!(cells
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
    key(&mut app, KeyCode::End);
    let tail = screen(&mut app, 80, 24);
    assert!(tail.contains("Exec") && tail.contains("File read"));
    key(&mut app, KeyCode::Home);
    for (_, members) in groups {
        key(&mut app, KeyCode::Char(' '));
        let mut expected = view.policy.clone();
        for rule in &mut expected.rules {
            if members.contains(&rule.tool.as_str()) {
                rule.set_on(false);
            }
        }
        let request = SaveToolPolicy {
            expected_revision: view.revision,
            policy: expected,
        };
        assert_eq!(hub(&app).tools_request.as_ref(), Some(&request));
        key(&mut app, KeyCode::Char(' ')); // A pending save cannot be replaced.
        assert_eq!(hub(&app).tools_request.as_ref(), Some(&request));
        view.policy = request.policy;
        view.revision += 1;
        complete(
            &mut app,
            Kind::SaveTools,
            RequestKind::Mutation,
            Ok(Data::Tools(view.clone())),
        );
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Home);
        key(&mut app, KeyCode::Down); // Always allow, through the same choice dispatch.
        key(&mut app, KeyCode::Enter);
        for rule in &mut view.policy.rules {
            if members.contains(&rule.tool.as_str()) {
                rule.approval = ToolApproval::AlwaysAllow;
            }
        }
        assert_eq!(
            hub(&app).tools_request.as_ref(),
            Some(&SaveToolPolicy {
                expected_revision: view.revision,
                policy: view.policy.clone()
            })
        );
        view.revision += 1;
        complete(
            &mut app,
            Kind::SaveTools,
            RequestKind::Mutation,
            Ok(Data::Tools(view.clone())),
        );
        key(&mut app, KeyCode::Down);
    }
    view.tools.retain(|tool| tool != "browser");
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(view)),
    );
    assert!(!hub(&app)
        .rows(AccessScope::FullAccess)
        .iter()
        .any(|row| row.id == Id::ToolGroup(3)));
    assert_eq!(app.selected().editor.text(), "keep draft");
}

#[test]
fn filter_narrows_rows_by_name() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "codemode");
    let labels: Vec<String> = hub(&app)
        .visible_rows(AccessScope::default())
        .into_iter()
        .map(|row| row.label)
        .collect();
    assert_eq!(labels, ["Codemode"]);
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).visible_rows(AccessScope::default()).len() > 1);
}

#[test]
fn embedded_screen_gets_keys_and_escape_returns_to_the_sections() {
    let mut app = app();
    open(&mut app, "/mcp");
    assert!(app.selected().transcript.settings.mcp.visible);
    assert!(hub(&app).in_rows(), "the command lands in its screen");
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).in_rows());
    assert!(hub(&app).visible, "the window stays open");
    assert!(
        app.selected().transcript.settings.mcp.visible,
        "the section still shows"
    );
}

#[test]
fn a_lost_account_write_blocks_account_changes_until_the_list_is_read_again() {
    let mut app = app();
    open(&mut app, "/account");
    let provider = key_provider();
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            provider.clone(),
            Ok(vec![account(&provider, "acc-1", "Work")]),
        )])),
    );
    app.selected_mut().transcript.settings.hub.begin(
        &Operation::Claim(provider.clone(), "acc-1".into()),
        Some(Id::AddAccount),
        0,
    );
    complete(
        &mut app,
        Kind::AccountWrite,
        RequestKind::Mutation,
        Err(ClientError::Offline),
    );
    assert!(hub(&app).can_write_account().is_err());
    assert!(hub(&app).accounts_unknown.is_some());
    assert_eq!(
        hub(&app).error_for(&Id::AddAccount).as_deref(),
        Some("Not sure that saved. Reopen to check.")
    );
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            provider.clone(),
            Ok(vec![account(&provider, "acc-1", "Work")]),
        )])),
    );
    assert!(hub(&app).can_write_account().is_ok());
}

#[test]
fn unconfirmed_account_writes_check_the_original_receipt_without_replaying() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use std::sync::atomic::{AtomicBool, Ordering};

    let credential_checked = AtomicBool::new(false);
    let daemon = Loopback::new(move |path, body| {
        let value = match path {
            "/api/provider/accounts/list" => serde_json::json!([]),
            "/api/provider/accounts/operation" => {
                let id = body["id"].as_str().unwrap();
                let (kind, status) = match id {
                    "credential-edit:add" => (
                        AccountOperationKind::CredentialReplacement,
                        if credential_checked.swap(true, Ordering::Relaxed) {
                            "connected"
                        } else {
                            "authorizing"
                        },
                    ),
                    "account-metadata:rename" => {
                        (AccountOperationKind::MetadataUpdate, "connected")
                    }
                    "observation-refresh:refresh" => return (404, b"{}".to_vec()),
                    _ => panic!("wrong receipt ID: {id}"),
                };
                serde_json::to_value(AccountOperationView {
                    kind,
                    id: id.into(),
                    provider_id: "custom".into(),
                    account_id: Some("acc-1".into()),
                    status: status.into(),
                    error: None,
                })
                .unwrap()
            }
            _ => panic!("unexpected request {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let operations = [
        Operation::Connect(ConnectProviderAccountRequest {
            method: String::new(),
            region: String::new(),
            operation_id: "add".into(),
            expected_revision: None,
            id: String::new(),
            provider_id: "custom".into(),
            label: "Work".into(),
            credential: "fixture-only".into(),
        }),
        Operation::Update(UpdateProviderAccountRequest {
            method: String::new(),
            region: String::new(),
            operation_id: "rename".into(),
            expected_revision: 3,
            id: "acc-1".into(),
            provider_id: "custom".into(),
            label: "Work".into(),
            enabled: true,
        }),
        Operation::RefreshUsage(RefreshProviderAccountRequest {
            operation_id: "refresh".into(),
            expected_revision: 3,
            provider_id: "custom".into(),
            account_id: "acc-1".into(),
        }),
    ];

    for operation in operations {
        let mut app = daemon.app(&runtime);
        app.open_settings_hub(Section::Shortcuts).unwrap();
        let kind = operation.kind();
        let new_account = matches!(&operation, Operation::Connect(_));
        let owner = owner(&mut app, RequestKind::Mutation);
        app.selected_mut().transcript.settings.hub.begin(
            &operation,
            None,
            owner.selection_generation,
        );
        let lost_reply = Job { owner, operation }.offline();
        app.apply_completion(Completion::Hub(lost_reply)).unwrap();
        assert!(hub(&app).blockers().pending_effect);

        key(&mut app, KeyCode::F(5));
        assert!(hub(&app).account_checking);
        pump(&mut app, |app| !hub(app).account_checking);
        if new_account {
            assert!(!hub(&app).can_abandon_account_write());
            assert!(hub(&app).blockers().pending_effect);
            key(&mut app, KeyCode::F(5));
            assert!(hub(&app).account_checking);
            pump(&mut app, |app| !hub(app).account_checking);
        }
        if kind == Kind::RefreshUsage {
            assert!(hub(&app).can_abandon_account_write());
            assert!(hub(&app).blockers().pending_effect);
            app.hub_activate(Id::AbandonAccountWrite, false).unwrap();
            assert_eq!(hub(&app).status(), "Account change not confirmed.");
        }
        assert!(hub(&app).can_write_account().is_ok());
        assert!(!hub(&app).blockers().pending_effect);
        pump(&mut app, |app| !hub(app).accounts_loading());
    }
}

#[test]
fn a_click_behind_an_open_modal_changes_nothing() {
    let mut app = app();
    app.open_settings_hub(Section::ModelDefaults).unwrap();
    load_config(&mut app, 4);
    key(&mut app, KeyCode::Right);
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    assert!(matches!(hub(&app).modal(), Some(Modal::Choice { .. })));
    app.viewport = Rect::new(0, 0, 80, 24);
    app.handle_event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 3,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
    assert_eq!(hub(&app).section(), Section::ModelDefaults);
    assert!(matches!(hub(&app).modal(), Some(Modal::Choice { .. })));
}

fn browser_attempt(status: &str) -> OAuthAttemptView {
    OAuthAttemptView {
        id: "attempt-1".into(),
        provider_id: "openai".into(),
        status: status.into(),
        verification_uri: Some("https://example.test/signin".into()),
        user_code: Some("ABCD".into()),
        account_id: None,
        error: None,
    }
}

#[test]
fn sign_in_status_retries_keep_the_attempt_and_recover_quietly() {
    let mut app = app();
    open(&mut app, "/account");
    let ticket = owner(&mut app, RequestKind::View);
    let state = &mut app.selected_mut().transcript.settings.hub;
    let view = browser_attempt("browser_authorization_required");
    state.start_attempt(
        view.provider_id.clone(),
        view.id.clone(),
        OAuthFlow::Browser,
    );
    state.attempt.as_mut().unwrap().view = Some(view.clone());
    for retry in 0..3 {
        let next = state.accept(Outcome {
            owner: ticket.clone(),
            kind: Kind::OAuthStatus,
            key: Some(view.id.clone()),
            result: Err(ClientError::Refused {
                status: 503,
                message: "RAW_MARKER".into(),
            }),
        });
        assert_eq!(
            matches!(next, Some(Operation::OAuthStatus(ref id)) if id == &view.id),
            retry < 2
        );
        let attempt = state.attempt().unwrap();
        assert_eq!(attempt.id, view.id);
        assert!(attempt.view.as_ref() == Some(&view));
        assert!(state.errors.is_empty() && state.status().is_empty());
    }
    state.accept(Outcome {
        owner: ticket,
        kind: Kind::OAuthStatus,
        key: Some(view.id.clone()),
        result: Ok(Data::Attempt(view)),
    });
    assert_eq!(state.oauth_retries, 0);
    assert!(!screen(&mut app, 80, 24).contains("RAW_MARKER"));
}

#[test]
fn redirect_reply_releases_matching_write_even_if_attempt_is_gone() {
    let mut app = app();
    let ticket = owner(&mut app, RequestKind::Mutation);
    let mut state = Owner::default();
    let view = browser_attempt("connected");
    state.start_attempt(
        view.provider_id.clone(),
        view.id.clone(),
        OAuthFlow::Browser,
    );
    state.begin(
        &Operation::OAuthRedirect(view.id.clone(), "redirect".into()),
        Some(Id::Attempt(AttemptRow::Paste)),
        0,
    );
    assert!(state
        .accept(Outcome {
            owner: ticket.clone(),
            kind: Kind::OAuthStatus,
            key: Some(view.id.clone()),
            result: Ok(Data::Attempt(view.clone())),
        })
        .is_none());
    assert!(state.attempt.is_some() && state.accounts_writing());
    state.attempt = None;
    state.accept(Outcome {
        owner: ticket,
        kind: Kind::OAuthRedirect,
        key: Some(view.id),
        result: Ok(Data::Redirected),
    });
    assert!(!state.accounts_writing() && !state.blockers().pending_effect);
}

#[test]
fn final_sign_in_failures_stay_short_and_at_the_sign_in_action() {
    final_sign_in_failures(None);
}

fn final_sign_in_failures(dir: Option<&std::path::Path>) {
    let mut app = app();
    open(&mut app, "/account");
    let shown = screen(&mut app, 80, 24);
    assert!(!shown.contains("Couldn't sign in.") && !shown.contains("Sign in again."));
    if let Some(dir) = dir {
        crate::tui::test_support::dump_scene(dir, "signin-start", &mut app);
    }
    let ticket = owner(&mut app, RequestKind::Mutation);
    let _ = app.sessions.finish_request(&ticket);
    let view = browser_attempt("browser_authorization_required");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            view.provider_id.clone(),
            Ok(vec![account(&view.provider_id, "work", "Work")]),
        )])),
    );
    let account_row = Id::Account {
        provider: view.provider_id.clone(),
        id: "work".into(),
    };
    for (kind, message) in [
        (Kind::StartOAuth, "Couldn't sign in."),
        (Kind::OAuthRedirect, "Couldn't sign in."),
        (Kind::OAuthStatus, "Sign in again."),
    ] {
        let state = &mut app.selected_mut().transcript.settings.hub;
        state.start_attempt(
            view.provider_id.clone(),
            view.id.clone(),
            OAuthFlow::Browser,
        );
        let start = Operation::StartOAuth(OAuthStartIntent {
            provider_id: view.provider_id.clone(),
            method: String::new(),
            attempt_id: view.id.clone(),
            flow: OAuthFlow::Browser,
            target: None,
        });
        let start_row = if kind == Kind::OAuthStatus {
            account_row.clone()
        } else {
            Id::AddAccount
        };
        state.begin(&start, Some(start_row.clone()), 0);
        let result = Err(ClientError::Refused {
            status: 400,
            message: "RAW_MARKER".into(),
        });
        let (row, result) = if kind == Kind::StartOAuth {
            (Id::AddAccount, result)
        } else {
            state.accept(Outcome {
                owner: ticket.clone(),
                kind: Kind::StartOAuth,
                key: Some(view.id.clone()),
                result: Ok(Data::Attempt(view.clone())),
            });
            if kind == Kind::OAuthRedirect {
                let row = Id::Attempt(AttemptRow::Paste);
                state.begin(
                    &Operation::OAuthRedirect(view.id.clone(), "redirect".into()),
                    Some(row.clone()),
                    0,
                );
                (row, result)
            } else {
                let mut expired = browser_attempt("expired");
                expired.error = Some("RAW_MARKER".into());
                (start_row, Ok(Data::Attempt(expired)))
            }
        };
        assert!(state
            .accept(Outcome {
                owner: ticket.clone(),
                kind,
                key: Some(view.id.clone()),
                result,
            })
            .is_none());
        assert_eq!(state.attempt().is_some(), kind == Kind::OAuthRedirect);
        assert_eq!(state.errors, vec![(row, message.into())]);
        let shown = screen(&mut app, 80, 24);
        assert_eq!(shown.matches(message).count(), 1);
        assert!(!shown.contains("RAW_MARKER"));
        if let Some(dir) = dir {
            let name = match kind {
                Kind::StartOAuth => "signin-start-failed",
                Kind::OAuthRedirect => "signin-redirect",
                _ => "signin-expired",
            };
            crate::tui::test_support::dump_scene(dir, name, &mut app);
        }
    }
}

#[test]
fn claim_account_keeps_the_required_state_and_claim_action() {
    claim_account_action(None);
}

fn claim_account_action(dir: Option<&std::path::Path>) {
    let mut app = app();
    open(&mut app, "/account");
    let provider = key_provider();
    let view = ProviderAccountView {
        claim_required: true,
        revision: None,
        ..account(&provider, "work", "Work")
    };
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(provider.clone(), Ok(vec![view]))])),
    );
    assert!(screen(&mut app, 80, 24).contains("Claim required"));
    let row = Id::Account {
        provider: provider.clone(),
        id: "work".into(),
    };
    app.selected_mut()
        .transcript
        .settings
        .hub
        .open_choice(row.clone(), "Work", None);
    assert!(screen(&mut app, 80, 24).contains("Claim account"));
    if let Some(dir) = dir {
        crate::tui::test_support::dump_scene(dir, "claim-account", &mut app);
    }
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).writing_row, Some(row));
    assert_eq!(
        hub(&app)
            .account_change
            .as_ref()
            .map(|change| change.provider.as_str()),
        Some(provider.as_str())
    );
    assert!(hub(&app).accounts_writing());
}

#[test]
fn the_full_sign_in_link_opens_in_a_panel_so_all_of_it_can_be_read() {
    let mut app = app();
    let provider = key_provider();
    let uri = "https://auth.example.test/oauth/authorize?client_id=kanto&state=abc123&code_challenge=xyz789&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback";
    open(&mut app, "/account");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(provider.clone(), Ok(Vec::new()))])),
    );
    let hub = &mut app.selected_mut().transcript.settings.hub;
    hub.start_attempt(provider.clone(), "attempt-1".into(), OAuthFlow::Browser);
    hub.begin(
        &Operation::StartOAuth(OAuthStartIntent {
            provider_id: provider.clone(),
            method: String::new(),
            attempt_id: "attempt-1".into(),
            flow: OAuthFlow::Browser,
            target: None,
        }),
        Some(Id::AddAccount),
        0,
    );
    complete(
        &mut app,
        Kind::StartOAuth,
        RequestKind::Mutation,
        Ok(Data::Attempt(OAuthAttemptView {
            id: "attempt-1".into(),
            provider_id: provider.clone(),
            status: "browser_authorization_required".into(),
            verification_uri: Some(uri.into()),
            user_code: None,
            account_id: None,
            error: None,
        })),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    match app.selected().transcript.settings.hub.modal() {
        Some(Modal::Info { lines, .. }) => assert!(lines.iter().any(|line| line == uri)),
        _ => panic!("the link opens in a panel"),
    }
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("Open this link in a browser:"));
    assert!(text.contains("Enter close"));
}

#[test]
fn control_q_quits_from_anywhere_in_the_window() {
    let mut app = app();
    open(&mut app, "/settings");
    let quit = app
        .handle_event(Event::Key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::CONTROL,
        )))
        .unwrap();
    assert!(quit);
}

#[test]
fn click_selects_a_section() {
    let mut app = app();
    open(&mut app, "/settings");
    app.viewport = Rect::new(0, 0, 80, 24);
    // The App heading precedes General and Chat.
    app.handle_event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 6,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
    assert_eq!(hub(&app).section(), Section::Chat);
}

#[test]
fn click_switches_to_a_grouped_page() {
    let mut app = app();
    app.open_settings_hub(Section::Pools).unwrap();
    app.viewport = Rect::new(0, 0, 80, 24);
    let geometry = super::render::geometry(app.viewport).unwrap();
    app.handle_event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: geometry.pane.x + 10, // "[Pools] · " before Defaults
        row: geometry.pane.y,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
    assert_eq!(hub(&app).section(), Section::ModelDefaults);
    assert!(hub(&app).in_rows());
}

#[test]
fn wide_and_narrow_screens_show_the_sections_and_rows() {
    let mut app = app();
    open(&mut app, "/settings");
    load_config(&mut app, 4);
    let wide = screen(&mut app, 120, 40);
    for label in [
        "Settings",
        "General",
        "Providers",
        "Tools",
        "Extensions & MCP",
        "Editor",
        "Data & updates",
    ] {
        assert!(wide.contains(label), "{label} is listed on 120x40");
    }
    assert!(wide.contains("Your name") && wide.contains("This device"));
    assert!(!wide.contains("Default model") && !wide.contains("Codemode"));
    let small = screen(&mut app, 80, 24);
    assert!(small.contains("Your name"), "the rows fit 80x24");
    let narrow = screen(&mut app, 40, 20);
    assert!(narrow.contains("Your name"));
    assert!(!narrow.contains("Providers"), "narrow hides the rail");
    app.open_settings_hub(Section::Pools).unwrap();
    group_page(&mut app, Section::ModelDefaults);
    load_config(&mut app, 4);
    assert!(screen(&mut app, 120, 40).contains("Default model"));
}

#[test]
fn custom_address_variants_build_the_same_credential() {
    for address in [
        "https://example.com/v1",
        "https://example.com/v1/",
        "https://example.com/v1/chat/completions",
        "https://example.com/v1/chat/completions/",
    ] {
        let value: serde_json::Value =
            serde_json::from_str(&custom_credential(address, "test-key")).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"api_key":"test-key", "models_url":"https://example.com/v1/models", "inference_url":"https://example.com/v1/chat/completions"})
        );
    }
}

#[test]
fn custom_form_tabs_between_three_fields_and_masks_the_key() {
    let mut app = app();
    open(&mut app, "/account");
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    let index = hub(&app)
        .choice_options(&Id::AddAccount)
        .iter()
        .position(|option| option.value == "custom")
        .unwrap();
    for _ in 0..index {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Tab);
    app.handle_paste("https://example.com/v1".into()).unwrap();
    key(&mut app, KeyCode::Tab);
    app.handle_paste("test-secret".into()).unwrap();
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::BackTab);
    match hub(&app).modal() {
        Some(Modal::Custom { fields, cursor, .. }) => {
            assert_eq!(*cursor, 2);
            assert_eq!(fields[0].text(), "Custom");
            assert_eq!(fields[1].text(), "https://example.com/v1");
            assert_eq!(fields[2].text(), "test-secret");
        }
        _ => panic!("custom form expected"),
    }
    for (width, height) in [(80, 24), (120, 40)] {
        let shown = screen(&mut app, width, height);
        for label in ["Name", "Address", "Key", "Custom", "•••••••••••"] {
            assert!(shown.contains(label), "{shown}");
        }
        assert!(!shown.contains("test-secret"));
    }
}

#[test]
fn custom_connect_drops_the_key_and_reloads_without_renaming() {
    let mut hub = Owner::default();
    hub.open_custom(
        Id::Credential {
            provider: "custom".into(),
            account: String::new(),
        },
        "OpenDesign",
    );
    let mut app = app();
    let owner = owner(&mut app, RequestKind::Mutation);
    let operation = hub
        .accept(Outcome {
            owner,
            kind: Kind::AccountWrite,
            key: None,
            result: Ok(Data::Done("custom".into())),
        })
        .unwrap();
    assert!(matches!(
        operation,
        Operation::LoadAccounts(providers) if providers == vec!["custom".to_owned()]
    ));
    assert!(hub.modal().is_none());
    assert_eq!(custom_name("  "), "Custom");
}

#[test]
fn rename_sends_the_new_label_without_changing_the_connection() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let daemon = Loopback::new(|path, body| {
        let value = if path.ends_with("/update") {
            let mut view = account(
                "custom",
                "acc-1",
                body["request"]["label"].as_str().unwrap(),
            );
            view.revision = Some(4);
            view.operation_id = body["request"]["operation_id"].as_str().map(str::to_owned);
            serde_json::to_value(view).unwrap()
        } else {
            serde_json::json!([])
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut()
        .transcript
        .settings
        .hub
        .show(Section::Accounts);
    app.selected_mut().transcript.settings.hub.needs_load = false;
    app.selected_mut().transcript.settings.hub.groups = Some(vec![AccountGroup {
        provider: "custom".into(),
        label: "Custom Provider".into(),
        sign_in: SignIn::Key,
        requires_credential: true,
        accounts: Ok(vec![account("custom", "acc-1", "Work")]),
        load_failed: false,
    }]);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let index = match hub(&app).modal() {
        Some(Modal::Choice { options, .. }) => options
            .iter()
            .position(|option| option.value == "rename")
            .unwrap(),
        _ => panic!("account actions expected"),
    };
    for _ in 0..index {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, .. }) if editor.text() == "Work")
    );
    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    type_text(&mut app, "OpenDesign");
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| {
        !hub(app).accounts_writing() && !hub(app).accounts_loading()
    });
    let records = daemon.requests.lock().unwrap();
    let (_, body) = records
        .iter()
        .find(|(path, _)| path == "/api/provider/accounts/update")
        .unwrap();
    assert_eq!(body["request"]["label"], "OpenDesign");
    assert_eq!(body["request"]["expected_revision"], 3);
    assert_eq!(body["request"]["method"], "");
    assert_eq!(body["request"]["enabled"], true);
}

#[test]
fn account_errors_wrap_inside_the_box_and_can_scroll_to_the_end() {
    let mut app = app();
    app.state.no_color = true;
    open(&mut app, "/account");
    app.selected_mut().transcript.settings.hub.open_custom(
        Id::Credential {
            provider: "custom".into(),
            account: String::new(),
        },
        "Custom",
    );
    app.selected_mut().transcript.settings.hub.groups = Some(inventory());
    let message = format!("{}END", "long provider explanation ".repeat(5));
    complete(
        &mut app,
        Kind::AccountWrite,
        RequestKind::Mutation,
        Err(ClientError::Refused {
            status: 422,
            message: message.clone(),
        }),
    );
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Custom { error: Some(error), .. }) if error == "Couldn't save.")
    );
    for (width, height) in [(80, 24), (120, 40)] {
        let shown = screen(&mut app, width, height);
        assert_eq!(shown.matches("Couldn't save.").count(), 1);
        assert!(!shown.contains("provider explanation") && !shown.contains("END"));
        println!("SAFE FRAME {width}x{height}\n{shown}");
    }
}

#[test]
fn error_scroll_stops_at_the_end_and_page_up_moves_immediately() {
    for custom in [false, true] {
        for (width, height) in [(80, 24), (120, 40)] {
            let mut app = app();
            open(&mut app, "/account");
            let state = &mut app.selected_mut().transcript.settings.hub;
            if custom {
                state.open_custom(Id::AddAccount, "Custom");
            } else {
                state.open_text(Id::AddAccount, "Key", "", true);
            }
            state.text_error(&format!(
                "Not saved: {}END",
                "long explanation ".repeat(200)
            ));
            screen(&mut app, width, height);
            for _ in 0..100 {
                key(&mut app, KeyCode::PageDown);
            }
            let bottom = screen(&mut app, width, height);
            let offset = match hub(&app).modal().unwrap() {
                Modal::Text { error_scroll, .. } | Modal::Custom { error_scroll, .. } => {
                    *error_scroll
                }
                _ => unreachable!(),
            };
            assert!(offset > 0 && offset < 100);
            assert!(bottom.contains("END"));
            key(&mut app, KeyCode::PageUp);
            assert!(
                matches!(hub(&app).modal(), Some(Modal::Text { error_scroll, .. } | Modal::Custom { error_scroll, .. }) if *error_scroll == offset - 1)
            );
            assert_ne!(screen(&mut app, width, height), bottom);
        }
    }
}

#[test]
fn mcp_heading_has_no_machine_identifier() {
    let mut app = app();
    open(&mut app, "/mcp");
    let mut named = config(4);
    named.machine_name = Some("studio-pc".into());
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(named)),
    );
    let rendered = screen(&mut app, 80, 24);
    assert!(rendered.contains("MCP servers"));
    assert!(!rendered.contains(&app.state.connection.context().runtime_id));
}

#[test]
fn rejected_key_reason_stays_in_the_account_form() {
    let mut app = app();
    open(&mut app, "/account");
    app.selected_mut().transcript.settings.hub.open_custom(
        Id::Credential {
            provider: "custom".into(),
            account: String::new(),
        },
        "Custom",
    );
    complete(
        &mut app,
        Kind::AccountWrite,
        RequestKind::Mutation,
        Err(ClientError::Refused {
            status: 422,
            message: "The provider rejected the key: api key revoked".into(),
        }),
    );
    let shown = screen(&mut app, 120, 40);
    assert!(
        shown.contains("Couldn't save.") && !shown.contains("api key revoked"),
        "{shown}"
    );
    assert!(matches!(hub(&app).modal(), Some(Modal::Custom { .. })));
}

#[test]
fn account_add_keeps_typed_backend_refusal_but_shows_safe_wording() {
    use crate::tui::settings::root_tests::Loopback;
    const REASON: &str = "The provider didn't answer in 30 s";
    let daemon = Loopback::new(|path, _| {
        assert_eq!(path, "/api/provider/accounts/connect");
        (
            422,
            serde_json::to_vec(&serde_json::json!({
                "data": {"ServerError": {"message": REASON, "code": 422}}
            }))
            .unwrap(),
        )
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut()
        .transcript
        .settings
        .hub
        .show(Section::Accounts);
    app.selected_mut().transcript.settings.hub.needs_load = false;
    app.selected_mut().transcript.settings.hub.open_custom(
        Id::Credential {
            provider: "custom".into(),
            account: String::new(),
        },
        "Custom",
    );
    let outcome = runtime.block_on(
        Job {
            owner: owner(&mut app, RequestKind::Mutation),
            operation: Operation::Connect(ConnectProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "refused-add".into(),
                expected_revision: None,
                id: String::new(),
                provider_id: "custom".into(),
                label: "Custom".into(),
                credential: "fixture-only".into(),
            }),
        }
        .execute(),
    );
    assert!(matches!(
        &outcome.result,
        Err(ClientError::Refused { status: 422, message }) if message == REASON
    ));
    app.apply_completion(Completion::Hub(outcome)).unwrap();
    let shown = screen(&mut app, 120, 40);
    assert!(
        shown.contains("Couldn't save.") && !shown.contains(REASON),
        "{shown}"
    );
    assert_eq!(daemon.requests.lock().unwrap().len(), 1);
}

#[test]
fn account_info_reads_and_explicitly_refreshes_real_usage() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let refreshed = std::sync::atomic::AtomicBool::new(false);
    let daemon = Loopback::new(move |path, body| {
        let usage = serde_json::json!({
            "provider_id":"custom", "account_id":"acc-1", "cached_at":1700000000,
            "subscription_quota":{"status":"available","data":{"plan":"Pro","windows":[{
                "id":"weekly", "label":"Weekly limit", "kind":"tokens", "period":{"kind":"weekly"},
                "used":32, "limit":100, "reset_at":"2027-01-01T00:00:00Z"
            }]}},
            "payg":{"status":"available","data":{"balances":[{
                "id":"balance","label":"Balance","currency":"USD","available":24
            }]}}
        });
        let value = match path {
            "/api/provider/usage" => usage,
            "/api/provider/accounts/refresh" => {
                refreshed.store(true, std::sync::atomic::Ordering::SeqCst);
                serde_json::json!({
                    "operation_id":body["request"]["operation_id"], "revision":4,
                    "usage": {"provider_id":"custom", "account_id":"acc-1", "cached_at":1700000001,
                        "subscription_quota":{"status":"unavailable"}, "payg":{"status":"unavailable"}}
                })
            }
            "/api/provider/accounts/list" if body["provider_id"] == "custom" => {
                let mut view = account("custom", "acc-1", "Work");
                view.revision = Some(if refreshed.load(std::sync::atomic::Ordering::SeqCst) {
                    4
                } else {
                    3
                });
                serde_json::json!([view])
            }
            _ => serde_json::json!([]),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.handle_paste("keep draft".into()).unwrap();
    open(&mut app, "/account");
    pump(&mut app, |app| !hub(app).accounts_loading());
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let index = match hub(&app).modal() {
        Some(Modal::Choice { options, .. }) => {
            for action in ["rename", "signin", "pause", "remove"] {
                assert!(options.iter().any(|option| option.value == action));
            }
            options
                .iter()
                .position(|option| option.value == "info")
                .unwrap()
        }
        _ => panic!("account actions expected"),
    };
    for _ in 0..index {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| hub(app).usage_load.is_none());
    assert_eq!(hub(&app).usage.as_ref().unwrap().account_id, "acc-1");
    key(&mut app, KeyCode::Down); // Refresh; read-only usage rows are skipped.
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let shown = screen(&mut app, width, height);
            for text in [
                "Account info",
                "Updated",
                "Pro plan",
                "Weekly limit",
                "32/100 tokens",
                "24 USD",
                "Refresh",
            ] {
                assert!(shown.contains(text), "{text}: {shown}");
            }
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let selected = buffer
                .content
                .chunks(width as usize)
                .find(|row| {
                    row.iter()
                        .map(|cell| cell.symbol())
                        .collect::<String>()
                        .contains("Refresh")
                })
                .unwrap();
            assert!(selected
                .iter()
                .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
            }
        }
    }
    key(&mut app, KeyCode::Enter);
    let request = hub(&app).refresh_request.clone().unwrap();
    assert_eq!(
        (
            &*request.provider_id,
            &*request.account_id,
            request.expected_revision
        ),
        ("custom", "acc-1", 3)
    );
    assert!(hub(&app).blockers().pending_effect);
    key(&mut app, KeyCode::Enter); // A second press must not send another refresh.
    pump(&mut app, |app| {
        !hub(app).accounts_writing() && !hub(app).accounts_loading()
    });
    assert_eq!(hub(&app).usage.as_ref().unwrap().cached_at, 1700000001);
    let shown = screen(&mut app, 80, 24);
    for absent in [
        "Pro plan",
        "Weekly limit",
        "Balance",
        "0 tokens",
        "0%",
        "Unavailable",
    ] {
        assert!(!shown.contains(absent), "{shown}");
    }
    let records = daemon.requests.lock().unwrap();
    let (_, read) = records
        .iter()
        .find(|(path, _)| path == "/api/provider/usage")
        .unwrap();
    assert_eq!(
        read,
        &serde_json::json!({"provider_id":"custom","account_id":"acc-1"})
    );
    let refreshes: Vec<_> = records
        .iter()
        .filter(|(path, _)| path == "/api/provider/accounts/refresh")
        .collect();
    assert_eq!(refreshes.len(), 1);
    let sent: RefreshProviderAccountRequest =
        serde_json::from_value(refreshes[0].1["request"].clone()).unwrap();
    assert_eq!(sent, request);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.selected().editor.text(), "keep draft");
}

#[test]
fn cancelled_account_info_rejects_late_usage_and_preserves_input() {
    let mut app = app();
    app.handle_paste("keep draft".into()).unwrap();
    open(&mut app, "/account");
    complete(
        &mut app,
        Kind::LoadAccounts,
        RequestKind::View,
        Ok(Data::Accounts(vec![(
            "custom".into(),
            Ok(vec![account("custom", "acc-1", "Work")]),
        )])),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let index = match hub(&app).modal() {
        Some(Modal::Choice { options, .. }) => options
            .iter()
            .position(|option| option.value == "info")
            .unwrap(),
        _ => panic!("account actions expected"),
    };
    for _ in 0..index {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    let pending = hub(&app).usage_load.clone().unwrap();
    let owner = owner(&mut app, RequestKind::View);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    open(&mut app, "/account");
    app.selected_mut().transcript.settings.hub.open_text(
        Id::Rename {
            provider: "custom".into(),
            account: "acc-1".into(),
        },
        "Rename",
        "unsaved",
        false,
    );
    app.apply_completion(Completion::Hub(Outcome {
        owner,
        kind: Kind::LoadUsage,
        key: Some(pending),
        result: Ok(Data::Usage(ProviderUsageView {
            provider_id: "custom".into(),
            account_id: "acc-1".into(),
            cached_at: 1,
            usage: kanto_contracts::providers::usage::ProviderUsage {
                subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
                payg: kanto_contracts::providers::payg::Status::Unavailable,
            },
        })),
    }))
    .unwrap();
    assert!(hub(&app).usage.is_none());
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, .. }) if editor.text() == "unsaved")
    );
    assert_eq!(app.selected().editor.text(), "keep draft");
}

#[test]
fn tool_rule_form_saves_targets_through_the_client_and_renders_in_both_sizes() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::tools::policy::{ToolApproval, ToolRule};
    let expected = ToolRule {
        tool: "command_run".into(),
        approval: ToolApproval::Default,
        previous_approval: None,
        projects: Some(vec!["project".into()]),
        paths: Some(vec!["src".into()]),
        programs: Some(vec!["/usr/bin/git".into()]),
        hosts: Some(vec!["github.com".into()]),
    };
    let saved_rule = expected.clone();
    let daemon = Loopback::new(move |path, body| {
        let view = match path {
            "/api/settings/permissions/load" => ToolPolicyView {
                tools: vec!["command_run".into()],
                revision: 2,
                policy: ToolPolicy::default(),
            },
            "/api/settings/permissions/save" => {
                let request: SaveToolPolicy =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request,
                    SaveToolPolicy {
                        expected_revision: 2,
                        policy: ToolPolicy {
                            rules: vec![saved_rule.clone()],
                            ..ToolPolicy::default()
                        }
                    }
                );
                ToolPolicyView {
                    tools: vec!["command_run".into()],
                    revision: 3,
                    policy: request.policy,
                }
            }
            _ => panic!("unexpected request: {path}"),
        };
        (200, serde_json::to_vec(&view).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep chat draft");
    app.open_settings_hub(Section::Tools).unwrap();
    pump(&mut app, |app| !hub(app).tools_loading());
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down); // Add rule, after tool permissions.
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(
            shown.contains("Tool rules") && shown.contains("Add rule"),
            "{shown}"
        );
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter); // Choose the loaded tool, not a made-up identity.
    for value in ["project", "src", "/usr/bin/git", "github.com"] {
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Down); // Any -> Only these.
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char('a'));
        type_text(&mut app, value);
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Esc);
    }
    assert_eq!(hub(&app).rule_draft.as_ref().unwrap().rule, expected);
    key(&mut app, KeyCode::Down); // Save.
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let shown = screen(&mut app, width, height);
            for text in [
                "Rule",
                "Default",
                "Applies to",
                "project",
                "Folders",
                "src",
                "Programs",
                "/usr/bin/git",
                "Websites",
                "github.com",
                "Save",
            ] {
                assert!(shown.contains(text), "{text}: {shown}");
            }
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let selected = buffer
                .content
                .chunks(width as usize)
                .find(|row| {
                    row.iter()
                        .map(|cell| cell.symbol())
                        .collect::<String>()
                        .contains("Save")
                })
                .unwrap();
            assert!(selected
                .iter()
                .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
            }
        }
        // The added read-only status row pushes Cancel just below Save on
        // compact screens. Both actions must still be reachable.
        key(&mut app, KeyCode::End);
        assert!(screen(&mut app, width, height).contains("Cancel"));
        key(&mut app, KeyCode::Up);
    }
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).tools_writing());
    key(&mut app, KeyCode::Enter); // Cannot send twice while pending.
    pump(&mut app, |app| !hub(app).tools_writing());
    assert!(hub(&app).rule_draft.is_none());
    assert_eq!(hub(&app).tools().unwrap().revision, 3);
    assert_eq!(hub(&app).tools().unwrap().policy.rules, [expected]);
    assert_eq!(app.selected().editor.text(), "keep chat draft");
    assert_eq!(daemon.requests.lock().unwrap().len(), 2);
}

#[test]
fn cancelled_rule_input_and_stale_reply_keep_the_rule_and_chat_drafts() {
    let mut app = app();
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Tools).unwrap();
    let view = ToolPolicyView {
        tools: vec!["file_read".into()],
        revision: 2,
        policy: ToolPolicy::default(),
    };
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(view.clone())),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    let draft = hub(&app).rule_draft.as_ref().unwrap().rule.clone();
    key(&mut app, KeyCode::Down); // Applies to.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Esc); // Cancel the choice before changing the restriction.
    assert_eq!(hub(&app).rule_draft.as_ref().unwrap().rule, draft);
    let tab = app.selected_id();
    let pending = owner(&mut app, RequestKind::View);
    let session = app.state.connection.clone();
    app.sessions
        .fresh_draft(
            &session,
            (
                crate::tui::ChatView::new(&session, false, &Default::default()),
                crate::tui::WorkbenchOwner::default(),
            ),
        )
        .unwrap();
    let mut stale = view.clone();
    stale.revision = 100;
    app.apply_completion(Completion::Hub(Outcome {
        owner: pending,
        kind: Kind::LoadTools,
        key: None,
        result: Ok(Data::Tools(stale)),
    }))
    .unwrap();
    let retained = app.sessions.get(tab).unwrap();
    assert_eq!(
        retained
            .transcript
            .settings
            .hub
            .rule_draft
            .as_ref()
            .unwrap()
            .rule,
        draft
    );
    assert_eq!(retained.transcript.settings.hub.tools(), Some(&view));
    assert_eq!(retained.editor.text(), "keep draft");
    assert!(retained.transcript.settings.hub.blockers().dirty);
}

#[test]
fn saved_rule_edits_keep_empty_and_unrestricted_targets_and_can_be_removed() {
    use kanto_contracts::tools::policy::ToolApproval;
    let mut app = app();
    app.open_settings_hub(Section::Tools).unwrap();
    let mut view = ToolPolicyView {
        tools: vec!["file_read".into()],
        revision: 4,
        policy: ToolPolicy::default(),
    };
    let mut rule = Owner::tool_rule(&view, "file_read");
    rule.paths = Some(vec![]);
    rule.projects = Some(vec!["project".into()]);
    view.policy.rules.push(rule.clone());
    complete(
        &mut app,
        Kind::LoadTools,
        RequestKind::View,
        Ok(Data::Tools(view)),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down); // Saved rule after permissions and heading.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::End); // Default -> Off.
    key(&mut app, KeyCode::Enter);
    for _ in 0..5 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter); // Save edits.
    rule.approval = ToolApproval::Off;
    let request = hub(&app).tools_request.clone().unwrap();
    assert_eq!(
        request,
        SaveToolPolicy {
            expected_revision: 4,
            policy: ToolPolicy {
                rules: vec![rule.clone()],
                ..ToolPolicy::default()
            }
        }
    );
    complete(
        &mut app,
        Kind::SaveTools,
        RequestKind::Mutation,
        Ok(Data::Tools(ToolPolicyView {
            tools: vec!["file_read".into()],
            revision: 5,
            policy: request.policy,
        })),
    );
    assert_eq!(hub(&app).tools().unwrap().policy.rules, [rule]);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter); // Reopen saved rule.
    for _ in 0..7 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter); // Remove.
    assert_eq!(
        hub(&app).tools_request,
        Some(SaveToolPolicy {
            expected_revision: 5,
            policy: ToolPolicy::default()
        })
    );
    complete(
        &mut app,
        Kind::SaveTools,
        RequestKind::Mutation,
        Ok(Data::Tools(ToolPolicyView {
            tools: vec!["file_read".into()],
            revision: 6,
            policy: ToolPolicy::default(),
        })),
    );
    assert!(hub(&app).rule_draft.is_none());
    assert!(hub(&app).tools().unwrap().policy.rules.is_empty());
}

#[test]
fn language_choices_read_and_save_through_client_and_fit_terminal_sizes() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::configuration::LanguageServerChoice;
    let expected = LanguageServerChoice {
        language: "rust".into(),
        server_id: Some("rust-analyzer".into()),
        formatting: false,
        diagnostics: false,
    };
    let choice = expected.clone();
    let saved = std::sync::Mutex::new(config(2));
    let daemon = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        match path {
            "/api/app/configuration/load" => assert_eq!(*body, serde_json::json!({})),
            kanto_contracts::configuration::operations::SUBMIT => {
                let submitted: SubmitConfigurationOperation =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                let request = submitted.configuration.clone();
                let mut wanted = config(2);
                wanted
                    .preferences
                    .editor
                    .language_servers
                    .push(choice.clone());
                assert_eq!(request, wanted);
                *saved = request;
                saved.revision += 1;
                let body = serde_json::to_vec(&accepted_config(&submitted, saved.clone())).unwrap();
                return (200, body);
            }
            _ => panic!("unexpected request: {path}"),
        }
        (200, serde_json::to_vec(&*saved).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep chat draft");
    app.open_settings_hub(Section::Editor).unwrap();
    pump(&mut app, |app| !hub(app).config_loading());
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::End);
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        for label in [
            "Vim keys",
            "Code tools",
            "Format after edits",
            "Language servers",
            "Add language",
            "No overrides",
        ] {
            assert!(shown.contains(label), "{shown}");
        }
    }
    key(&mut app, KeyCode::Enter); // Add language.
    key(&mut app, KeyCode::Enter); // Language.
    type_text(&mut app, "Rust");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter); // Server.
    type_text(&mut app, "rust-analyzer");
    key(&mut app, KeyCode::Enter);
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
    }
    key(&mut app, KeyCode::Down); // Save.
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            for label in [
                "Language",
                "rust",
                "Server",
                "rust-analyzer",
                "Formatting",
                "Diagnostics",
                "Off",
                "Save",
                "Cancel",
            ] {
                assert!(shown.contains(label), "{width}x{height}: {shown}");
            }
            let selected = buffer
                .content
                .chunks(width as usize)
                .find(|row| {
                    row.iter()
                        .map(|cell| cell.symbol())
                        .collect::<String>()
                        .contains("Save")
                })
                .unwrap();
            assert!(selected
                .iter()
                .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
            if no_color {
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).config_writing());
    key(&mut app, KeyCode::Enter); // No duplicate save while pending.
    pump(&mut app, |app| !hub(app).config_writing());
    assert!(hub(&app).language_draft.is_none());
    assert_eq!(
        hub(&app)
            .config()
            .unwrap()
            .preferences
            .editor
            .language_servers,
        [expected]
    );
    assert_eq!(hub(&app).config().unwrap().revision, 3);
    pump(&mut app, |app| {
        app.editor_preferences.acknowledged(&app.state.connection)
    });
    assert_eq!(app.editor_preferences.observed, hub(&app).config().cloned());
    assert_eq!(app.selected().editor.text(), "keep chat draft");
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path == kanto_contracts::configuration::operations::SUBMIT)
            .count(),
        1
    );
}

#[test]
fn cancelled_language_input_and_stale_settings_preserve_drafts() {
    let mut app = app();
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Editor).unwrap();
    load_config(&mut app, 2);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "rust");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "discard this server");
    key(&mut app, KeyCode::Esc);
    let draft = hub(&app).language_draft.as_ref().unwrap().choice.clone();
    assert!(draft.server_id.is_none());
    let tab = app.selected_id();
    let pending = owner(&mut app, RequestKind::View);
    let session = app.state.connection.clone();
    app.sessions
        .fresh_draft(
            &session,
            (
                crate::tui::ChatView::new(&session, false, &Default::default()),
                crate::tui::WorkbenchOwner::default(),
            ),
        )
        .unwrap();
    app.apply_completion(Completion::Hub(Outcome {
        owner: pending,
        kind: Kind::LoadConfig,
        key: None,
        result: Ok(Data::Config(config(100))),
    }))
    .unwrap();
    let retained = app.sessions.get(tab).unwrap();
    let hub = &retained.transcript.settings.hub;
    assert_eq!(hub.language_draft.as_ref().unwrap().choice, draft);
    assert_eq!(hub.config().unwrap().revision, 2);
    assert!(hub.blockers().dirty);
    assert_eq!(retained.editor.text(), "keep draft");
}

#[test]
fn saved_language_can_be_turned_off_and_removed() {
    use kanto_contracts::configuration::LanguageServerChoice;
    let mut app = app();
    app.open_settings_hub(Section::Editor).unwrap();
    let mut saved = config(2);
    saved
        .preferences
        .editor
        .language_servers
        .push(LanguageServerChoice {
            language: "rust".into(),
            server_id: Some("rust-analyzer".into()),
            formatting: true,
            diagnostics: true,
        });
    complete(
        &mut app,
        Kind::LoadConfig,
        RequestKind::View,
        Ok(Data::Config(saved)),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down); // Server.
    key(&mut app, KeyCode::Enter);
    for _ in 0..13 {
        key(&mut app, KeyCode::Backspace);
    }
    key(&mut app, KeyCode::Enter);
    for _ in 0..3 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter); // Save Off, not an empty server id.
    assert_eq!(
        sent_config(&app).preferences.editor.language_servers[0].server_id,
        None
    );
    acknowledge_write(&mut app);
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(shown.contains("rust") && shown.contains("Off"), "{shown}");
    }
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::End); // Remove.
    key(&mut app, KeyCode::Enter);
    assert!(sent_config(&app)
        .preferences
        .editor
        .language_servers
        .is_empty());
    acknowledge_write(&mut app);
    assert!(hub(&app).language_draft.is_none());
    assert!(hub(&app)
        .config()
        .unwrap()
        .preferences
        .editor
        .language_servers
        .is_empty());
}

#[test]
fn network_services_use_supported_targets_and_save_only_the_chosen_route() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::mcp_settings::*;
    let saved = std::sync::Mutex::new(NetworkSettingsView {
        revision: 2,
        configuration: NetworkConfiguration {
            proxies: vec![ProxyEndpoint {
                id: "work".into(),
                label: "Work".into(),
                url: "https://proxy.example".into(),
                username: None,
                password: None,
                bypass_hosts: vec![],
            }],
            overrides: vec![NetworkOverride {
                scope: NetworkScope::Connector("keep".into()),
                binding: EgressBinding::Direct,
            }],
            ..Default::default()
        },
        applicability: vec![],
    });
    let daemon = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        match path {
            "/api/settings/network/load" => assert_eq!(*body, serde_json::json!({})),
            "/api/provider/accounts/list" => {
                let accounts = if body["provider_id"] == "openai" {
                    vec![account("openai", "account", "Personal")]
                } else if body["provider_id"] == "claude" {
                    vec![claude_account("sdk", "agent_sdk")]
                } else {
                    vec![]
                };
                return (200, serde_json::to_vec(&accounts).unwrap());
            }
            "/api/settings/mcp/list" => {
                assert_eq!(*body, serde_json::json!({"after":null}));
                let page: McpPage = serde_json::from_value(serde_json::json!({
                    "items":[
                        {"reference":{"id":"local","revision":1},
                         "definition":{"id":"local","label":"Local","transport":{
                             "kind":"stdio","executable":"tool","arguments":[],"project_id":"project","environment":[]}},
                         "enabled":true,"policy_revision":0,"allowed_tools":[],"tools":[],"discovery":"never"},
                        {"reference":{"id":"remote","revision":1},
                         "definition":{"id":"remote","label":"Research","transport":{
                             "kind":"streamable_http","endpoint":"https://private.example/mcp","bearer":null}},
                         "enabled":true,"policy_revision":0,"allowed_tools":[],"tools":[],"discovery":"never"}
                    ],"next_after":null
                })).unwrap();
                return (200, serde_json::to_vec(&page).unwrap());
            }
            "/api/settings/secrets/list" => {
                return (200, br#"{"items":[],"next_after":null}"#.to_vec())
            }
            "/api/settings/network/save" => {
                let request: SaveNetworkSettingsRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let mut expected = saved.configuration.clone();
                let scope = NetworkScope::Mcp("remote".into());
                match saved.revision {
                    2 => expected.overrides.push(NetworkOverride {
                        scope,
                        binding: EgressBinding::Inherit,
                    }),
                    3 => expected.overrides[1].binding = EgressBinding::Proxy("work".into()),
                    4 => expected.overrides[1].binding = EgressBinding::Inherit,
                    5 => {
                        expected.overrides.remove(1);
                    }
                    _ => panic!("duplicate save"),
                }
                assert_eq!(
                    request,
                    SaveNetworkSettingsRequest {
                        expected_revision: saved.revision,
                        configuration: expected
                    }
                );
                saved.configuration = request.configuration;
                saved.revision += 1;
            }
            _ => panic!("unexpected request: {path}"),
        }
        (200, serde_json::to_vec(&*saved).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep chat draft");
    app.open_settings_hub(Section::Network).unwrap();
    pump(&mut app, |app| {
        !hub(app).network_loading && hub(app).network_targets_read.is_none()
    });
    key(&mut app, KeyCode::Right);
    let activate = |app: &mut TuiApp, id: Id| {
        let index = hub(app)
            .visible_rows(AccessScope::WorkspaceWrite)
            .iter()
            .position(|row| row.id == id)
            .unwrap();
        app.selected_mut().transcript.settings.hub.set_cursor(index);
        key(app, KeyCode::Enter);
    };
    activate(&mut app, Id::AddService);
    let Some(Modal::Choice { options, .. }) = hub(&app).modal() else {
        panic!("service list")
    };
    assert!(options
        .iter()
        .any(|o| serde_json::from_str::<NetworkScope>(&o.value).unwrap()
            == NetworkScope::Account("account".into())));
    assert!(options
        .iter()
        .any(|o| serde_json::from_str::<NetworkScope>(&o.value).unwrap()
            == NetworkScope::Provider("openai".into())));
    assert_eq!(options.len(), 3); // No SDK or local process targets.
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).network_writing);
    key(&mut app, KeyCode::Enter); // Pending saves cannot be repeated.
    pump(&mut app, |app| !hub(app).network_writing);
    let route = Id::ServiceRoute(NetworkScope::Mcp("remote".into()));
    activate(&mut app, route.clone());
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter); // Work.
    pump(&mut app, |app| !hub(app).network_writing);
    let selected = hub(&app)
        .visible_rows(AccessScope::WorkspaceWrite)
        .iter()
        .position(|r| r.id == route)
        .unwrap();
    app.selected_mut()
        .transcript
        .settings
        .hub
        .set_cursor(selected);
    for (width, height) in [(80, 24), (120, 40), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown = buffer
                .content
                .chunks(width as usize)
                .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            for label in ["Per-service proxies", "Add service", "MCP Research", "Work"] {
                assert!(shown.contains(label), "{shown}");
            }
            assert!(!shown.contains("private.example"));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|c| c.fg == ratatui::style::Color::Reset
                        && c.bg == ratatui::style::Color::Reset));
                assert!(buffer
                    .content
                    .iter()
                    .any(|c| c.modifier.contains(ratatui::style::Modifier::REVERSED)));
            }
            println!("NETWORK SERVICES {width}x{height} NO_COLOR={no_color}\n{shown}");
        }
    }
    activate(&mut app, Id::ProxyEndpoint(0));
    pump(&mut app, |app| !hub(app).proxy_secrets_loading);
    assert!(
        !hub(&app)
            .visible_rows(AccessScope::WorkspaceWrite)
            .iter()
            .find(|r| r.id == Id::ProxyField(ProxyField::Remove))
            .unwrap()
            .enabled
    );
    activate(&mut app, Id::ProxyField(ProxyField::Cancel));
    activate(&mut app, route.clone());
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Enter); // System default.
    pump(&mut app, |app| !hub(app).network_writing);
    activate(&mut app, route);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter); // Remove route, not the proxy.
    pump(&mut app, |app| !hub(app).network_writing);
    let saved = hub(&app).network.as_ref().unwrap();
    assert_eq!(saved.revision, 6);
    assert_eq!(saved.configuration.proxies.len(), 1);
    assert_eq!(saved.configuration.overrides.len(), 1);
    assert_eq!(app.selected().editor.text(), "keep chat draft");
}

#[test]
fn cancelled_or_stale_service_choice_keeps_the_saved_routes_and_chat_draft() {
    let mut app = app();
    app.selected_mut().editor.insert("keep chat draft");
    app.open_settings_hub(Section::Network).unwrap();
    let original = NetworkSettingsView {
        revision: 2,
        configuration: NetworkConfiguration {
            overrides: vec![NetworkOverride {
                scope: NetworkScope::Account("account".into()),
                binding: EgressBinding::Direct,
            }],
            ..Default::default()
        },
        applicability: vec![],
    };
    complete(
        &mut app,
        Kind::LoadNetwork,
        RequestKind::View,
        Ok(Data::Network(original.clone())),
    );
    key(&mut app, KeyCode::Right);
    let id = Id::ServiceRoute(NetworkScope::Account("account".into()));
    let index = hub(&app)
        .visible_rows(AccessScope::WorkspaceWrite)
        .iter()
        .position(|r| r.id == id)
        .unwrap();
    app.selected_mut().transcript.settings.hub.set_cursor(index);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Esc);
    assert!(hub(&app).network_request.is_none());
    assert!(hub(&app).network_choice.is_none());
    key(&mut app, KeyCode::Enter);
    let mut newer = original.clone();
    newer.revision = 3;
    complete(
        &mut app,
        Kind::LoadNetwork,
        RequestKind::View,
        Ok(Data::Network(newer.clone())),
    );
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).network_request.is_none());
    assert_eq!(hub(&app).network.as_ref(), Some(&newer));
    assert_eq!(app.selected().editor.text(), "keep chat draft");
}

#[test]
fn network_add_choose_and_check_use_typed_client_requests_and_fit_terminal_sizes() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let saved = std::sync::Mutex::new(NetworkSettingsView {
        revision: 2,
        configuration: NetworkConfiguration::default(),
        applicability: vec![],
    });
    let daemon = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        match path {
            "/api/provider/accounts/list" => return (200, b"[]".to_vec()),
            "/api/settings/mcp/list" => {
                return (200, br#"{"items":[],"next_after":null}"#.to_vec())
            }
            "/api/settings/network/load" => assert_eq!(*body, serde_json::json!({})),
            "/api/settings/secrets/list" => {
                return (
                    200,
                    serde_json::to_vec(&kanto_contracts::secrets::SecretList {
                        items: vec![],
                        next_after: None,
                    })
                    .unwrap(),
                )
            }
            "/api/settings/network/save" => {
                let request: SaveNetworkSettingsRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(request.expected_revision, saved.revision);
                let mut expected = saved.configuration.clone();
                if saved.revision == 2 {
                    let id = request.configuration.proxies[0].id.clone();
                    assert!(!id.is_empty());
                    expected.proxies.push(ProxyEndpoint {
                        id,
                        label: "Work".into(),
                        url: "https://proxy.example:8080".into(),
                        username: None,
                        password: None,
                        bypass_hosts: vec!["local.example".into()],
                    });
                } else {
                    assert_eq!(saved.revision, 3);
                    expected.default_egress = EgressBinding::Proxy(expected.proxies[0].id.clone());
                }
                assert_eq!(request.configuration, expected);
                saved.configuration = request.configuration;
                saved.revision += 1;
            }
            "/api/settings/network/check" => {
                assert_eq!(*body, serde_json::json!({"expected_revision":4}));
                return (
                    200,
                    serde_json::to_vec(&NetworkCheck {
                        revision: 4,
                        valid: true,
                        explanation: "Local check".into(),
                    })
                    .unwrap(),
                );
            }
            _ => panic!("unexpected request: {path}"),
        }
        (200, serde_json::to_vec(&*saved).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep chat draft");
    app.open_settings_hub(Section::Network).unwrap();
    pump(&mut app, |app| {
        !hub(app).network_loading && hub(app).network_targets_read.is_none()
    });
    key(&mut app, KeyCode::Right);
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        for label in [
            "Network",
            "Proxy",
            "System default",
            "Proxies",
            "Add proxy",
            "No proxies",
            "Per-service proxies",
            "Add service",
            "No services",
            "Check",
        ] {
            assert!(shown.contains(label), "{shown}");
        }
    }
    key(&mut app, KeyCode::Down); // Add proxy, skipping the heading.
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| !hub(app).proxy_secrets_loading);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "Work");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "https://proxy.example:8080");
    key(&mut app, KeyCode::Enter);
    for _ in 0..3 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter); // Skip for.
    key(&mut app, KeyCode::Char('a'));
    type_text(&mut app, "local.example");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Down); // Add.
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            for label in [
                "Name", "Work", "Address", "Username", "Password", "None", "Skip for", "Add",
                "Cancel",
            ] {
                assert!(shown.contains(label), "{width}x{height}: {shown}");
            }
            let selected = buffer
                .content
                .chunks(width as usize)
                .find(|row| {
                    row.iter().any(|cell| cell.symbol() == "▌")
                        && row
                            .iter()
                            .map(|cell| cell.symbol())
                            .collect::<String>()
                            .contains("Add")
                })
                .unwrap();
            if no_color {
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).blockers().pending_effect);
    key(&mut app, KeyCode::Enter); // No duplicate save while pending.
    pump(&mut app, |app| !hub(app).network_writing);
    assert!(hub(&app).proxy_draft.is_none());
    assert_eq!(hub(&app).network.as_ref().unwrap().revision, 3);
    assert_eq!(
        hub(&app)
            .network
            .as_ref()
            .unwrap()
            .configuration
            .default_egress,
        EgressBinding::Inherit
    );
    key(&mut app, KeyCode::Enter); // Proxy.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| !hub(app).network_writing);
    let saved = hub(&app).network.as_ref().unwrap();
    assert_eq!(
        saved.configuration.default_egress,
        EgressBinding::Proxy(saved.configuration.proxies[0].id.clone())
    );
    assert_eq!(saved.revision, 4);
    assert!(hub(&app).network_check.is_none());
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| !hub(app).network_checking);
    assert_eq!(
        hub(&app).network_check,
        Some(NetworkCheck {
            revision: 4,
            valid: true,
            explanation: "Local check".into()
        })
    );
    assert_eq!(app.selected().editor.text(), "keep chat draft");
    let requests = daemon.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|(path, _)| path.ends_with("/save"))
            .count(),
        2
    );
    assert_eq!(
        requests
            .iter()
            .filter(|(path, _)| path.ends_with("/check"))
            .count(),
        1
    );
}

#[test]
fn cancelled_proxy_address_and_stale_reply_preserve_drafts_without_echoing_credentials() {
    let mut app = app();
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Network).unwrap();
    complete(
        &mut app,
        Kind::LoadNetwork,
        RequestKind::View,
        Ok(Data::Network(NetworkSettingsView {
            revision: 2,
            configuration: NetworkConfiguration::default(),
            applicability: vec![],
        })),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "Work");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "https://user:private-password@proxy.example");
    key(&mut app, KeyCode::Enter);
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(
            !shown.contains("private-password") && !shown.contains("user:"),
            "{shown}"
        );
    }
    key(&mut app, KeyCode::Esc);
    let draft = hub(&app).proxy_draft.as_ref().unwrap().endpoint.clone();
    assert_eq!(draft.label, "Work");
    assert!(draft.url.is_empty());
    assert!(hub(&app).network_request.is_none());
    let tab = app.selected_id();
    let pending = owner(&mut app, RequestKind::View);
    let session = app.state.connection.clone();
    app.sessions
        .fresh_draft(
            &session,
            (
                crate::tui::ChatView::new(&session, false, &Default::default()),
                crate::tui::WorkbenchOwner::default(),
            ),
        )
        .unwrap();
    app.apply_completion(Completion::Hub(Outcome {
        owner: pending,
        kind: Kind::LoadNetwork,
        key: None,
        result: Ok(Data::Network(NetworkSettingsView {
            revision: 100,
            configuration: NetworkConfiguration::default(),
            applicability: vec![],
        })),
    }))
    .unwrap();
    let retained = app.sessions.get(tab).unwrap();
    assert_eq!(
        retained
            .transcript
            .settings
            .hub
            .proxy_draft
            .as_ref()
            .unwrap()
            .endpoint,
        draft
    );
    assert_eq!(
        retained
            .transcript
            .settings
            .hub
            .network
            .as_ref()
            .unwrap()
            .revision,
        2
    );
    assert!(retained.transcript.settings.hub.blockers().dirty);
    assert_eq!(retained.editor.text(), "keep draft");
}

#[test]
fn proxy_authentication_uses_only_an_eligible_secret_reference() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::secrets::*;
    let endpoint = ProxyEndpoint {
        id: "work".into(),
        label: "Work".into(),
        url: "https://proxy.example".into(),
        username: None,
        password: None,
        bypass_hosts: vec![],
    };
    let reference = SecretRef {
        id: "password".into(),
        revision: 3,
    };
    let wanted = reference.clone();
    let saved = std::sync::Mutex::new(NetworkSettingsView {
        revision: 2,
        configuration: NetworkConfiguration {
            proxies: vec![endpoint],
            ..Default::default()
        },
        applicability: vec![],
    });
    let daemon = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        match path {
            "/api/provider/accounts/list" => return (200, b"[]".to_vec()),
            "/api/settings/mcp/list" => {
                return (200, br#"{"items":[],"next_after":null}"#.to_vec())
            }
            "/api/settings/network/load" => {}
            "/api/settings/secrets/list" => {
                assert_eq!(*body, serde_json::json!({"project_id":null,"after":null}));
                let eligible = SecretView {
                    reference: wanted.clone(),
                    definition: SecretDefinition {
                        metadata: None,
                        name: "Work password".into(),
                        owner: SecretOwner::You,
                        consumers: vec![SecretConsumer {
                            kind: SecretConsumerKind::ProxyPassword,
                            id: "work".into(),
                            slot: "password".into(),
                        }],
                        expires_at: None,
                    },
                    state: SecretState::Configured,
                    updated_at: 1,
                };
                let mut other = eligible.clone();
                other.reference.id = "other".into();
                other.definition.name = "Other password".into();
                other.definition.consumers[0].id = "another-proxy".into();
                return (
                    200,
                    serde_json::to_vec(&SecretList {
                        items: vec![other, eligible],
                        next_after: None,
                    })
                    .unwrap(),
                );
            }
            "/api/settings/network/save" => {
                let request: SaveNetworkSettingsRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let mut expected = saved.configuration.clone();
                expected.proxies[0].username = Some("person".into());
                expected.proxies[0].password = Some(wanted.clone());
                assert_eq!(
                    request,
                    SaveNetworkSettingsRequest {
                        expected_revision: 2,
                        configuration: expected
                    }
                );
                saved.configuration = request.configuration;
                saved.revision = 3;
            }
            _ => panic!("unexpected request: {path}"),
        }
        (200, serde_json::to_vec(&*saved).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.open_settings_hub(Section::Network).unwrap();
    pump(&mut app, |app| {
        !hub(app).network_loading && hub(app).network_targets_read.is_none()
    });
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down); // Add proxy.
    key(&mut app, KeyCode::Down); // Work.
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| !hub(app).proxy_secrets_loading);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down); // Username.
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "person");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter); // Password.
    let shown = screen(&mut app, 80, 24);
    assert!(
        shown.contains("Work password") && !shown.contains("Other password"),
        "{shown}"
    );
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down); // Save.
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| !hub(app).network_writing);
    let saved = hub(&app).network.as_ref().unwrap();
    assert_eq!(saved.revision, 3);
    assert_eq!(
        saved.configuration.proxies[0].username.as_deref(),
        Some("person")
    );
    assert_eq!(saved.configuration.proxies[0].password, Some(reference));
}

#[test]
fn updates_read_and_explicit_checks_use_typed_replies_and_fit_terminal_sizes() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::update_metadata::InstalledBuild;
    let installed = InstallationMetadata {
        runtime_id: "1234567890abcdef1234567890abcdef".into(),
        revision: 7,
        daemon: InstalledBuild {
            version: "2.3.4".into(),
            build_id: "installed-build".into(),
            source_revision: "installed-source".into(),
            target: "x86_64-unknown-linux-gnu".into(),
            installed_at: None,
        },
        update_support: UpdateSupport::InstallationOwner {
            policy: "explicit".into(),
        },
    };
    let expected = installed.clone();
    let mut candidate = installed.daemon.clone();
    candidate.version = "2.4.0".into();
    let checks = [
        UpdateCheck::Available {
            checked_at: "2026-10-06T00:00:00Z".into(),
            candidate,
            candidate_id: "candidate-build".into(),
        },
        UpdateCheck::Current {
            checked_at: "2026-10-06T00:00:00Z".into(),
        },
        UpdateCheck::Unavailable {
            reason: "No matching package".into(),
        },
    ];
    let replies = checks.clone();
    let count = std::sync::atomic::AtomicUsize::new(0);
    let daemon = Loopback::new(move |path, body| {
        let bytes = match path {
            "/api/settings/updates/metadata" => {
                assert_eq!(*body, serde_json::json!({}));
                let mut metadata = installed.clone();
                if count.load(std::sync::atomic::Ordering::SeqCst) == 3 {
                    metadata.update_support = UpdateSupport::Manual {
                        reason: "Managed by whoever installed Kanto".into(),
                    };
                }
                serde_json::to_vec(&metadata).unwrap()
            }
            "/api/settings/updates/check" => {
                assert_eq!(*body, serde_json::json!({"expected_revision":7}));
                serde_json::to_vec(
                    &replies[count.fetch_add(1, std::sync::atomic::Ordering::SeqCst)],
                )
                .unwrap()
            }
            _ => panic!("unexpected request: {path}"),
        };
        (200, bytes)
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Updates).unwrap();
    pump(&mut app, |app| hub(app).update_request.is_none());
    assert_eq!(hub(&app).installation, Some(expected));
    assert!(hub(&app).update_check.is_none());
    key(&mut app, KeyCode::Right);
    for (index, check) in checks.into_iter().enumerate() {
        for (width, height) in [(80, 24), (160, 48)] {
            for no_color in [false, true] {
                app.state.no_color = no_color;
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
                let buffer = terminal.backend().buffer();
                let shown: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
                for label in ["Version", "Kanto server", "Check for updates", "2.3.4"] {
                    assert!(shown.contains(label), "{width}x{height}: {shown}");
                }
                let selected = buffer
                    .content
                    .chunks(width as usize)
                    .find(|row| {
                        row.iter()
                            .map(|cell| cell.symbol())
                            .collect::<String>()
                            .contains("Check for updates")
                    })
                    .unwrap();
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
                if no_color {
                    assert!(selected
                        .iter()
                        .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                    assert!(buffer
                        .content
                        .iter()
                        .all(|cell| cell.fg == ratatui::style::Color::Reset
                            && cell.bg == ratatui::style::Color::Reset));
                }
                if index == 0 {
                    assert!(!shown.contains("You're up to date"));
                }
            }
        }
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter); // Pending checks cannot be duplicated.
        pump(&mut app, |app| hub(app).update_request.is_none());
        assert_eq!(hub(&app).update_check, Some(check));
        let shown = screen(&mut app, 160, 48);
        let outcome = [
            "2.3.4 → 2.4.0",
            "You're up to date",
            "No update for this install",
        ][index];
        assert!(shown.contains(outcome), "{shown}");
    }
    key(&mut app, KeyCode::F(5));
    pump(&mut app, |app| hub(app).update_request.is_none());
    assert!(hub(&app).update_check.is_none());
    assert!(!hub(&app)
        .rows(AccessScope::FullAccess)
        .iter()
        .any(|row| row.id == Id::CheckUpdate));
    assert!(screen(&mut app, 160, 48).contains("Managed by whoever installed Kanto"));
    assert_eq!(app.selected().editor.text(), "keep draft");
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.ends_with("/check"))
            .count(),
        3
    );
}

#[test]
fn cancelled_update_check_rejects_late_reply_and_preserves_draft() {
    let mut app = app();
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Updates).unwrap();
    let request = owner(&mut app, RequestKind::View);
    app.apply_completion(Completion::Hub(Outcome {
        owner: request,
        kind: Kind::LoadInstallation,
        key: hub(&app).update_request.clone(),
        result: Ok(Data::Installation(InstallationMetadata {
            runtime_id: "runtime".into(),
            revision: 7,
            daemon: kanto_contracts::update_metadata::InstalledBuild {
                version: "2.3.4".into(),
                build_id: "build".into(),
                source_revision: "source".into(),
                target: "linux".into(),
                installed_at: None,
            },
            update_support: UpdateSupport::InstallationOwner {
                policy: "explicit".into(),
            },
        })),
    }))
    .unwrap();
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    let pending = hub(&app).update_request.clone();
    let request = owner(&mut app, RequestKind::View);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).visible);
    app.open_settings_hub(Section::Updates).unwrap();
    let current = hub(&app).update_request.clone();
    app.apply_completion(Completion::Hub(Outcome {
        owner: request,
        kind: Kind::CheckUpdate,
        key: pending,
        result: Ok(Data::UpdateChecked(UpdateCheck::Current {
            checked_at: "old-check".into(),
        })),
    }))
    .unwrap();
    assert_eq!(hub(&app).update_request, current);
    assert!(hub(&app).update_check.is_none());
    assert_eq!(app.selected().editor.text(), "keep draft");
}

#[test]
fn diagnostics_preview_reads_once_without_exporting_and_rejects_late_reads() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let daemon = Loopback::new(|path, body| {
        assert_eq!(path, "/api/data-maintenance/diagnostics");
        assert_eq!(*body, serde_json::json!({}));
        (
            200,
            serde_json::to_vec(&serde_json::json!({
                "observed_at": 42, "runtime_version": "test-runtime",
                "checks": [
                    {"name": "Healthy check", "state": "ok", "explanation": "Connected"},
                    {"name": "Test check", "state": "failed", "explanation": "Test result"}
                ],
                "events": [{"at": 41, "operation": "cleanup", "outcome": "cancelled"}],
                "exclusions": ["No secrets"], "protected_backup_support": "Not included"
            }))
            .unwrap(),
        )
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("keep draft");
    app.open_settings_hub(Section::Diagnostics).unwrap();
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter); // The opening read is already pending.
    pump(&mut app, |app| hub(app).diagnostics_request.is_none());
    key(&mut app, KeyCode::Down); // Export, without activating it.
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown = buffer
                .content
                .chunks(width as usize)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            println!("{width}x{height} NO_COLOR={no_color}\n{shown}");
            for fact in [
                "Diagnostics",
                "test-runtime",
                "42",
                "Test check",
                "failed",
                "cleanup",
                "cancelled",
                "Export",
            ] {
                assert!(shown.contains(fact), "{width}x{height}: {shown}");
            }
            assert!(!shown.contains("Healthy check") && !shown.contains("No secrets"));
            assert!(!shown.contains("Space toggle"));
            let selected = buffer
                .content
                .chunks(width as usize)
                .find(|row| {
                    row.iter()
                        .map(|cell| cell.symbol())
                        .collect::<String>()
                        .contains("Export")
                })
                .unwrap();
            assert!(selected
                .iter()
                .any(|cell| cell.modifier.contains(ratatui::style::Modifier::BOLD)));
            if no_color {
                assert!(selected
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
    key(&mut app, KeyCode::Enter); // Only a destination dialog, never another request.
    type_text(&mut app, "/tmp/not-written.json");
    assert!(hub(&app).blockers().dirty);
    key(&mut app, KeyCode::Esc);
    let pending = owner(&mut app, RequestKind::View);
    let view = hub(&app).diagnostics.clone().unwrap();
    let request = Operation::LoadDiagnostics("late".into());
    app.selected_mut()
        .transcript
        .settings
        .hub
        .begin(&request, None, pending.selection_generation);
    app.selected_mut()
        .transcript
        .settings
        .hub
        .select_section(Section::General);
    app.apply_completion(Completion::Hub(Outcome {
        owner: pending,
        kind: Kind::LoadDiagnostics,
        key: Some("late".into()),
        result: Ok(Data::Diagnostics(DiagnosticsView {
            observed_at: 99,
            ..view.clone()
        })),
    }))
    .unwrap();
    assert_eq!(hub(&app).diagnostics, Some(view));
    assert_eq!(app.selected().editor.text(), "keep draft");
    assert_eq!(daemon.requests.lock().unwrap().len(), 1);
}

#[test]
fn diagnostics_export_writes_only_the_returned_redacted_view_to_an_explicit_new_file() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let dir = TempDir::new("diagnostics");
    let daemon = Loopback::new(|path, _| {
        assert_eq!(path, "/api/data-maintenance/diagnostics");
        (
            200,
            serde_json::to_vec(&serde_json::json!({
                "observed_at": 7, "runtime_version": "test",
                "checks": [], "events": [], "exclusions": ["No secrets"],
                "protected_backup_support": "Not included", "token": "must-not-export"
            }))
            .unwrap(),
        )
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    let path = dir.file("report.json");
    app.open_settings_hub(Section::Diagnostics).unwrap();
    pump(&mut app, |app| hub(app).diagnostics_request.is_none());
    assert!(!path.exists());
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter); // Empty destination cannot write anywhere.
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Text { error: Some(_), .. })
    ));
    type_text(&mut app, path.to_str().unwrap());
    key(&mut app, KeyCode::Enter);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        bytes,
        serde_json::to_vec_pretty(hub(&app).diagnostics.as_ref().unwrap()).unwrap()
    );
    assert!(!String::from_utf8(bytes.clone())
        .unwrap()
        .contains("must-not-export"));
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, path.to_str().unwrap());
    key(&mut app, KeyCode::Enter); // Existing destinations are never overwritten.
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Text { error: Some(_), .. })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(daemon.requests.lock().unwrap().len(), 1);
}

#[test]
fn pool_editor_opens_saved_routes_and_saves_only_edited_fields() {
    let mut app = app();
    app.open_settings_hub(Section::Pools).unwrap();
    let saved = PoolView {
        id: "pool".into(),
        revision: 7,
        retired: false,
        default_provider: None,
        configuration: PoolDraft {
            label: "Team".into(),
            slug: "team".into(),
            description: "Keep this".into(),
            strategy: RoutingStrategy::Weighted,
            ..Default::default()
        },
    };
    complete(
        &mut app,
        Kind::LoadPools,
        RequestKind::View,
        Ok(Data::Pools(vec![saved.clone()])),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).pool_read.as_ref().unwrap().1, saved.id);
    complete(
        &mut app,
        Kind::LoadPool,
        RequestKind::View,
        Ok(Data::Pool(saved.clone())),
    );
    complete(
        &mut app,
        Kind::LoadPoolRoutes,
        RequestKind::View,
        Ok(Data::PoolRoutes(vec![PoolRouteChoice {
            provider: "openai".into(),
            account: "work".into(),
            label: "OpenAI · Work · exact-2026".into(),
            model: "exact-2026".into(),
            protocol: ModelProtocol::OpenAiResponses,
        }])),
    );
    key(&mut app, KeyCode::Enter);
    app.handle_event(Event::Paste(" pool".into())).unwrap();
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    let draft = &hub(&app).pool_editor.as_ref().unwrap().request.draft;
    assert_eq!(draft.aliases[0].targets[0].model_id, "exact-2026");
    assert_eq!(
        draft.aliases[0].targets[0].protocol,
        ModelProtocol::OpenAiResponses
    );
    let mut expected = hub(&app).pool_editor.as_ref().unwrap().request.clone();
    for (field, value) in [
        (PoolRouting::Strategy, "In order"),
        (PoolRouting::Alternates, "One account"),
        (PoolRouting::Concurrency, "256"),
        (PoolRouting::Reset, "When the pool's quota runs out"),
    ] {
        let index = hub(&app)
            .rows(AccessScope::FullAccess)
            .iter()
            .position(|row| {
                row.id
                    == Id::PoolRouting(hub(&app).pool_editor.as_ref().unwrap().key.clone(), field)
            })
            .unwrap();
        app.selected_mut().transcript.settings.hub.set_cursor(index);
        key(&mut app, KeyCode::Enter);
        match hub(&app).modal() {
            Some(Modal::Choice { options, .. }) => {
                let index = options.iter().position(|o| o.value == value).unwrap();
                key(&mut app, KeyCode::Home);
                for _ in 0..index {
                    key(&mut app, KeyCode::Down);
                }
            }
            Some(Modal::Text { .. }) => {
                app.handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char('u'),
                    KeyModifiers::CONTROL,
                )))
                .unwrap();
                type_text(&mut app, value);
            }
            _ => panic!("routing input"),
        }
        key(&mut app, KeyCode::Enter);
    }
    expected.draft.strategy = RoutingStrategy::Ordered;
    expected.draft.max_alternates = 1;
    expected.draft.limits.concurrent_operations = 256;
    expected.draft.reset_policy =
        kanto_contracts::providers::usage::reporting::ResetPolicy::OnPoolExhaustion;
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    let request = hub(&app).pool_save.clone().unwrap();
    assert_eq!(request, expected);
    assert_eq!(
        (request.pool_id.as_deref(), request.expected_revision),
        (Some("pool"), 7)
    );
    assert_eq!(request.draft.description, saved.configuration.description);
    assert_eq!(request.draft.strategy, RoutingStrategy::Ordered);
    assert!(hub(&app).blockers().pending_effect);
    key(&mut app, KeyCode::Esc);
    assert_eq!(hub(&app).pool_save.as_ref(), Some(&request));
    let mut reply = saved;
    reply.revision = 8;
    reply.configuration = request.draft;
    reply.configuration.aliases[0].id = Some("alias".into());
    reply.configuration.aliases[0].targets[0].id = Some("target".into());
    complete(
        &mut app,
        Kind::SavePool,
        RequestKind::Mutation,
        Ok(Data::Pool(reply)),
    );
    assert!(hub(&app).pool_editor.is_none());
    assert!(!hub(&app).blockers().pending_effect);
}

#[test]
fn pool_cancelled_and_stale_input_and_conflicts_keep_the_draft() {
    let mut app = app();
    app.open_settings_hub(Section::Pools).unwrap();
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    let old_key = hub(&app).pool_editor.as_ref().unwrap().key.clone();
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "Discarded");
    key(&mut app, KeyCode::Esc);
    assert_eq!(
        hub(&app).pool_editor.as_ref().unwrap().request.draft.label,
        ""
    );
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).pool_editor.is_none());
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Enter);
    let current = hub(&app).pool_editor.as_ref().unwrap().key.clone();
    assert_ne!(old_key, current);
    let request_owner = owner(&mut app, RequestKind::View);
    app.apply_completion(Completion::Hub(Outcome {
        owner: request_owner,
        kind: Kind::LoadPoolRoutes,
        key: Some(old_key.clone()),
        result: Ok(Data::PoolRoutes(Vec::new())),
    }))
    .unwrap();
    assert_eq!(hub(&app).pool_routes_loading.as_ref(), Some(&current));
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "Kept");
    key(&mut app, KeyCode::Enter);
    let before = hub(&app).pool_editor.as_ref().unwrap().request.clone();
    for (field, bad) in [
        (PoolRouting::Concurrency, "0"),
        (PoolRouting::Concurrency, "257"),
    ] {
        let id = Id::PoolRouting(current.clone(), field);
        let index = hub(&app)
            .rows(AccessScope::FullAccess)
            .iter()
            .position(|row| row.id == id)
            .unwrap();
        app.selected_mut().transcript.settings.hub.set_cursor(index);
        key(&mut app, KeyCode::Enter);
        app.handle_event(Event::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )))
        .unwrap();
        type_text(&mut app, bad);
        key(&mut app, KeyCode::Enter);
        assert!(matches!(
            hub(&app).modal(),
            Some(Modal::Text { error: Some(_), .. })
        ));
        assert_eq!(hub(&app).pool_editor.as_ref().unwrap().request, before);
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "2");
        key(&mut app, KeyCode::Esc);
        assert_eq!(hub(&app).pool_editor.as_ref().unwrap().request, before);
    }
    // Late input from the discarded editor still goes through normal dispatch.
    app.selected_mut().transcript.settings.hub.open_text(
        Id::PoolRouting(old_key.clone(), PoolRouting::Concurrency),
        "Requests at once",
        "12",
        false,
    );
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).pool_editor.as_ref().unwrap().request, before);
    key(&mut app, KeyCode::Esc);
    app.selected_mut()
        .transcript
        .settings
        .hub
        .set_modal(Some(Modal::Choice {
            id: Id::PoolRouting(old_key, PoolRouting::Strategy),
            title: "Pick accounts by".into(),
            options: vec![Opt {
                hint: None,
                value: "In order".into(),
                label: "In order".into(),
            }],
            cursor: 0,
        }));
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).pool_editor.as_ref().unwrap().request, before);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    assert_eq!(hub(&app).pool_save.as_ref(), Some(&before));
    complete(
        &mut app,
        Kind::SavePool,
        RequestKind::Mutation,
        Err(ClientError::Conflict),
    );
    assert_eq!(hub(&app).pool_editor.as_ref().unwrap().request, before);
    assert!(hub(&app).blockers().dirty);
}

#[test]
fn pool_route_keys_keep_pins_reorder_remove_and_render_with_no_color() {
    let mut app = app();
    app.open_settings_hub(Section::Pools).unwrap();
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    type_text(&mut app, "Team");
    key(&mut app, KeyCode::Enter);
    complete(
        &mut app,
        Kind::LoadPoolRoutes,
        RequestKind::View,
        Ok(Data::PoolRoutes(vec![
            PoolRouteChoice {
                provider: "openai".into(),
                account: "a".into(),
                label: "OpenAI · A · exact".into(),
                model: "exact".into(),
                protocol: ModelProtocol::OpenAiResponses,
            },
            PoolRouteChoice {
                provider: "openai".into(),
                account: "b".into(),
                label: "OpenAI · B · exact".into(),
                model: "exact".into(),
                protocol: ModelProtocol::OpenAiResponses,
            },
            PoolRouteChoice {
                provider: "openai".into(),
                account: "c".into(),
                label: "OpenAI · C · different".into(),
                model: "different".into(),
                protocol: ModelProtocol::OpenAiResponses,
            },
        ])),
    );
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    if let Some(Modal::Choice { options, .. }) = hub(&app).modal() {
        assert_eq!(
            options.iter().map(|o| o.value.as_str()).collect::<Vec<_>>(),
            ["1"]
        );
    } else {
        panic!("route picker");
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    app.handle_event(Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT)))
        .unwrap();
    let draft = &hub(&app).pool_editor.as_ref().unwrap().request.draft;
    assert_eq!(draft.aliases[0].targets[0].account_id, "b");
    assert_eq!(draft.aliases[0].targets[1].priority, Some(1));
    key(&mut app, KeyCode::Char(' '));
    assert!(
        !hub(&app)
            .pool_editor
            .as_ref()
            .unwrap()
            .request
            .draft
            .aliases[0]
            .targets[1]
            .enabled
    );
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown = buffer
                .content
                .chunks(width as usize)
                .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            println!("{width}x{height} NO_COLOR={no_color}\n{shown}");
            for label in [
                "Name",
                "Accounts",
                "Add account",
                "Account 1",
                "Account 2",
                "Cancel",
                "Save",
            ] {
                assert!(shown.contains(label), "{shown}");
            }
            assert!(shown.contains("exact"));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|c| c.fg == ratatui::style::Color::Reset
                        && c.bg == ratatui::style::Color::Reset));
            }
        }
    }
    key(&mut app, KeyCode::Delete);
    let draft = &hub(&app).pool_editor.as_ref().unwrap().request.draft;
    assert_eq!(draft.aliases[0].targets.len(), 1);
    assert_eq!(draft.members.len(), 1);
    assert_eq!(draft.aliases[0].targets[0].account_id, "b");
}

#[test]
fn pool_routing_rows_render_at_terminal_sizes_with_no_color() {
    let mut app = app();
    app.open_settings_hub(Section::Pools).unwrap();
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            let buffer = terminal.backend().buffer();
            let shown = buffer
                .content
                .chunks(width as usize)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            println!("routing {width}x{height} NO_COLOR={no_color}\n{shown}");
            for label in [
                "Accounts",
                "Routing",
                "Pick accounts by",
                "Try other accounts",
                "Requests at once",
                "Use a saved reset",
            ] {
                assert!(shown.contains(label), "{shown}");
            }
            for value in ["Most quota left", "Two accounts", "Manual only"] {
                assert!(shown.contains(value), "{shown}");
            }
            assert!(
                !shown.contains("Max queue wait") && !shown.contains("60 seconds"),
                "{shown}"
            );
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
}

#[test]
fn pool_delete_uses_the_loaded_revision_and_waits_for_its_reply() {
    let mut app = app();
    app.open_settings_hub(Section::Pools).unwrap();
    let mut saved = PoolView {
        id: "pool".into(),
        revision: 9,
        retired: false,
        default_provider: Some("openai".into()),
        configuration: PoolDraft {
            slug: "team".into(),
            label: "Team".into(),
            ..Default::default()
        },
    };
    complete(
        &mut app,
        Kind::LoadPools,
        RequestKind::View,
        Ok(Data::Pools(vec![saved.clone()])),
    );
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    complete(
        &mut app,
        Kind::LoadPool,
        RequestKind::View,
        Ok(Data::Pool(saved.clone())),
    );
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        hub(&app).modal(),
        Some(Modal::Confirm {
            id: Id::PoolDelete,
            ..
        })
    ));
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(
        hub(&app).pool_retire,
        Some(PoolRevision {
            pool_id: "pool".into(),
            expected_revision: 9
        })
    );
    assert!(hub(&app).blockers().pending_effect);
    saved.revision += 1;
    saved.retired = true;
    complete(
        &mut app,
        Kind::RetirePool,
        RequestKind::Mutation,
        Ok(Data::Pool(saved)),
    );
    assert!(hub(&app).pool_editor.is_none());
}

const PEOPLE_CONNECTION: &str = r#"{
    "definition":{"id":"connection","revision":4,"draft":{"service":"telegram","label":"Research channel","bot_id":"bot","access":{
        "destinations":[{"source_id":"123","conversation_id":"123","thread_id":null,"direct":false}],
        "sender_ids":["Alice"],"actions":["receive_text","send_text"],"response_mode":"mention_or_direct"}}},
    "status":"connected","binding":{"bot_id":"bot","revision":2,"connection_id":"connection"},
    "credential_configured":true,"platform_identity":null,"last_activity_at":null,"explanation":""
}"#;
const PEOPLE_RESTRICTIONS: &str = r#"{
    "destination":{"source_id":"123","conversation_id":"123","thread_id":null,"direct":false},
    "sender_id":"Alice","project_directory_id":null,
    "inference":{"provider_id":"openai","account_id":"work","model_id":"exact-model"},
    "tools":[],"limits":{"model_attempts":5,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}
}"#;

#[test]
fn people_open_add_edit_revoke_use_captured_connection_and_render_terminal_frames() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::providers::catalog::*;
    let view: ConnectorView = serde_json::from_str(PEOPLE_CONNECTION).unwrap();
    let restrictions: ConnectorRestrictions = serde_json::from_str(PEOPLE_RESTRICTIONS).unwrap();
    let saved = std::sync::Mutex::new(None::<SenderGrantView>);
    let grant_id = format!("grant_{}", "a".repeat(64));
    let expected_id = grant_id.clone();
    let daemon = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        let value = match path {
            "/api/connectors/list" => serde_json::to_value(vec![view.clone()]).unwrap(),
            "/api/bots/list" => serde_json::json!({"bots":[],"next":null}),
            "/api/workspaces/list" => serde_json::json!([]),
            "/api/connectors/grants/list" => {
                let request: SenderGrantRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request,
                    SenderGrantRequest {
                        connection_id: "connection".into(),
                        after: None,
                        limit: 50
                    }
                );
                serde_json::to_value(SenderGrantPage {
                    items: saved.iter().cloned().collect(),
                    next_after: saved.as_ref().map(|g| g.id.clone()),
                    has_more: false,
                })
                .unwrap()
            }
            "/api/provider/accounts/list" => {
                if body["provider_id"] == "openai" {
                    serde_json::to_value(vec![account("openai", "work", "Work")]).unwrap()
                } else {
                    serde_json::json!([])
                }
            }
            "/api/provider/models" => serde_json::to_value(AccountCatalog {
                provider_id: "openai".into(),
                account_id: "work".into(),
                revision: 1,
                usage: None,
                models: vec![CatalogModelView {
                    family: None,
                    id: "exact-model".into(),
                    label: "Model".into(),
                    protocol: ModelProtocol::OpenAiResponses,
                    speed_variants: Vec::new(),
                    supports_forced_tool_choice: true,
                    operations: vec![ProviderOperation::Conversation],
                    capabilities: Default::default(),
                    selection_notice: None,
                    cached_at: 1,
                }],
            })
            .unwrap(),
            "/api/connectors/grants/save" => {
                let request: SaveSenderGrant =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let mut expected = restrictions.clone();
                if saved.is_some() {
                    expected.limits.model_attempts = 7;
                }
                assert_eq!(
                    request,
                    SaveSenderGrant {
                        connection: connector_revision(&view),
                        expected_revision: saved.as_ref().map(|g| g.revision),
                        restrictions: expected,
                        confirmed: true
                    }
                );
                let revision = request.expected_revision.unwrap_or(0) + 1;
                *saved = Some(SenderGrantView {
                    id: expected_id.clone(),
                    revision,
                    enabled: true,
                    restrictions: request.restrictions,
                    requires_reconfirmation: false,
                    explanation: String::new(),
                });
                serde_json::to_value(SenderGrantReceipt {
                    id: expected_id.clone(),
                    revision,
                })
                .unwrap()
            }
            "/api/connectors/grants/revoke" => {
                let request: RevokeSenderGrant =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request,
                    RevokeSenderGrant {
                        id: expected_id.clone(),
                        expected_revision: 2,
                        confirmed: true
                    }
                );
                let grant = saved.as_mut().unwrap();
                grant.enabled = false;
                grant.revision += 1;
                serde_json::Value::Null
            }
            _ => panic!("unexpected request: {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("Keep chat draft");
    app.open_settings_hub(Section::Bots).unwrap();
    pump(&mut app, |app| hub(app).connections.is_some());
    app.selected_mut().transcript.settings.hub.focus_rows();
    key(&mut app, KeyCode::Enter);
    pump(&mut app, |app| {
        hub(app)
            .people
            .as_ref()
            .is_some_and(|p| p.grants.is_some() && p.options_loaded)
    });
    for no_color in [false, true] {
        app.state.no_color = no_color;
        for (width, height) in [(80, 24), (160, 48)] {
            let shown = screen(&mut app, width, height);
            for label in [
                "People & chats",
                "People",
                "Chats",
                "Who can start work",
                "Add person",
                "Alice",
                "123",
                "Receive text",
                "Send text",
            ] {
                assert!(shown.contains(label), "{label}: {shown}");
            }
            println!("PEOPLE FRAME {width}x{height} NO_COLOR={no_color}\n{shown}");
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            if no_color {
                let cells = &terminal.backend().buffer().content;
                assert!(cells
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(cells
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
    app.hub_activate(Id::AddPerson, false).unwrap();
    let key_id = hub(&app)
        .people
        .as_ref()
        .unwrap()
        .draft
        .as_ref()
        .unwrap()
        .key
        .clone();
    for (field, text) in [
        (PersonField::Sender, "Alice"),
        (PersonField::ModelCalls, "5"),
        (PersonField::ToolCalls, "0"),
        (PersonField::Seconds, "60"),
    ] {
        app.hub_activate(Id::PersonField(key_id.clone(), field), false)
            .unwrap();
        app.hub_submit(Id::PersonField(key_id.clone(), field), text.into())
            .unwrap();
    }
    app.hub_activate(Id::PersonField(key_id.clone(), PersonField::Model), false)
        .unwrap();
    key(&mut app, KeyCode::Enter);
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(
            shown.contains("User ID") && shown.contains("Time limit") && shown.contains("Save"),
            "{shown}"
        );
        println!("PERSON FRAME {width}x{height} NO_COLOR=true\n{shown}");
    }
    app.hub_activate(Id::PersonField(key_id, PersonField::Save), false)
        .unwrap();
    key(&mut app, KeyCode::Char('y'));
    pump(&mut app, |app| {
        hub(app)
            .people
            .as_ref()
            .is_some_and(|p| p.draft.is_none() && !p.loading)
    });
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(
            shown.contains("Alice") && shown.contains("123 · exact-model"),
            "{shown}"
        );
        println!("SAVED PEOPLE FRAME {width}x{height} NO_COLOR=true\n{shown}");
    }
    app.hub_activate(Id::Person(grant_id.clone()), false)
        .unwrap();
    let key_id = hub(&app)
        .people
        .as_ref()
        .unwrap()
        .draft
        .as_ref()
        .unwrap()
        .key
        .clone();
    app.hub_activate(
        Id::PersonField(key_id.clone(), PersonField::ModelCalls),
        false,
    )
    .unwrap();
    app.hub_submit(
        Id::PersonField(key_id.clone(), PersonField::ModelCalls),
        "7".into(),
    )
    .unwrap();
    app.hub_activate(Id::PersonField(key_id, PersonField::Save), false)
        .unwrap();
    key(&mut app, KeyCode::Char('y'));
    pump(&mut app, |app| {
        hub(app)
            .people
            .as_ref()
            .is_some_and(|p| p.draft.is_none() && !p.loading)
    });
    app.hub_activate(Id::Person(grant_id), false).unwrap();
    let key_id = hub(&app)
        .people
        .as_ref()
        .unwrap()
        .draft
        .as_ref()
        .unwrap()
        .key
        .clone();
    app.hub_activate(Id::PersonField(key_id, PersonField::Revoke), false)
        .unwrap();
    key(&mut app, KeyCode::Char('y'));
    pump(&mut app, |app| {
        hub(app)
            .people
            .as_ref()
            .is_some_and(|p| p.draft.is_none() && !p.loading)
    });
    assert!(
        !hub(&app)
            .people
            .as_ref()
            .unwrap()
            .grants
            .as_ref()
            .unwrap()
            .items[0]
            .enabled
    );
    assert_eq!(app.selected().editor.text(), "Keep chat draft");
}

#[test]
fn people_cancel_stale_input_and_mismatched_reply_keep_the_draft() {
    let mut app = app();
    app.open_settings_hub(Section::Bots).unwrap();
    let view: ConnectorView = serde_json::from_str(PEOPLE_CONNECTION).unwrap();
    app.selected_mut().transcript.settings.hub.connections = Some(vec![view.clone()]);
    app.hub_activate(Id::Connection("connection".into()), false)
        .unwrap();
    let page = SenderGrantPage {
        items: Vec::new(),
        next_after: None,
        has_more: false,
    };
    let key_id = hub(&app).people.as_ref().unwrap().key.clone();
    let ticket = owner(&mut app, RequestKind::View);
    app.apply_completion(Completion::Hub(Outcome {
        owner: ticket,
        kind: Kind::LoadPeople,
        key: Some(key_id),
        result: Ok(Data::People(view, page, false)),
    }))
    .unwrap();
    app.hub_activate(Id::AddPerson, false).unwrap();
    let key_id = hub(&app)
        .people
        .as_ref()
        .unwrap()
        .draft
        .as_ref()
        .unwrap()
        .key
        .clone();
    let row = Id::PersonField(key_id.clone(), PersonField::Sender);
    app.hub_activate(row.clone(), false).unwrap();
    type_text(&mut app, "cancelled");
    key(&mut app, KeyCode::Esc);
    app.hub_submit(row.clone(), "late".into()).unwrap();
    assert_eq!(
        hub(&app)
            .people
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .request
            .restrictions
            .sender_id,
        ""
    );
    let request = SaveSenderGrant {
        connection: connector_revision(&hub(&app).people.as_ref().unwrap().connection),
        expected_revision: None,
        restrictions: serde_json::from_str(PEOPLE_RESTRICTIONS).unwrap(),
        confirmed: true,
    };
    app.selected_mut()
        .transcript
        .settings
        .hub
        .people
        .as_mut()
        .unwrap()
        .draft
        .as_mut()
        .unwrap()
        .request = request.clone();
    app.hub_activate(Id::PersonField(key_id.clone(), PersonField::Save), false)
        .unwrap();
    app.selected_mut()
        .transcript
        .settings
        .hub
        .people
        .as_mut()
        .unwrap()
        .draft
        .as_mut()
        .unwrap()
        .request
        .restrictions
        .limits
        .model_attempts = 9;
    key(&mut app, KeyCode::Char('y'));
    assert!(hub(&app).people_write.is_none());
    app.hub_submit(
        Id::PersonField("old-draft".into(), PersonField::Sender),
        "late".into(),
    )
    .unwrap();
    app.selected_mut().transcript.settings.hub.people_write = Some(key_id.clone());
    let ticket = owner(&mut app, RequestKind::Mutation);
    app.apply_completion(Completion::Hub(Outcome {
        owner: ticket,
        kind: Kind::SavePerson,
        key: Some(key_id),
        result: Ok(Data::PersonSaved(
            request,
            SenderGrantReceipt {
                id: format!("grant_{}", "a".repeat(64)),
                revision: 1,
            },
        )),
    }))
    .unwrap();
    let draft = hub(&app).people.as_ref().unwrap().draft.as_ref().unwrap();
    assert_eq!(draft.request.restrictions.limits.model_attempts, 9);
    assert!(hub(&app).blockers().dirty);
}

#[test]
fn connector_inspection_checks_sends_once_and_pages_real_activity() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let view: ConnectorView = serde_json::from_str(PEOPLE_CONNECTION).unwrap();
    let sent = std::sync::Mutex::new(None::<TestConnectorMessage>);
    let delivery_reads = std::sync::Mutex::new(0);
    let daemon = Loopback::new(move |path, body| {
        let value = match path {
            "/api/connectors/list" => serde_json::to_value(vec![view.clone()]).unwrap(),
            "/api/bots/list" => serde_json::json!({"bots":[],"next":null}),
            "/api/workspaces/list" | "/api/provider/accounts/list" => {
                serde_json::json!([])
            }
            "/api/connectors/grants/list" => {
                serde_json::json!({"items":[],"next_after":null,"has_more":false})
            }
            "/api/connectors/check" => {
                let request: ConnectorRevision =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(request, connector_revision(&view));
                serde_json::to_value(CredentialCheck {
                    connection_id: request.id,
                    revision: request.expected_revision,
                    identity: "Research bot".into(),
                    checked_at: 1,
                    scopes: vec![],
                    explanation: String::new(),
                })
                .unwrap()
            }
            "/api/connectors/test" => {
                let request: TestConnectorMessage =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert!(!request.operation_id.is_empty());
                assert_eq!(request.connection, connector_revision(&view));
                assert_eq!(request.expected_binding_revision, 2);
                assert_eq!(
                    request.destination,
                    view.definition.draft.access.destinations[0]
                );
                assert_eq!(request.text, "Hello from Kanto");
                let mut sent = sent.lock().unwrap();
                assert!(sent.is_none(), "a test must not send twice");
                *sent = Some(request);
                serde_json::to_value(DeliveryView {
                    id: format!("send_{}", "a".repeat(64)),
                    state: DeliveryState::Pending,
                    explanation: "do not display raw details".into(),
                })
                .unwrap()
            }
            "/api/connectors/delivery" => {
                let request: ConnectorDeliveryRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request.operation_id,
                    sent.lock().unwrap().as_ref().unwrap().operation_id
                );
                let mut reads = delivery_reads.lock().unwrap();
                *reads += 1;
                serde_json::to_value(Some(DeliveryView {
                    id: format!("send_{}", "a".repeat(64)),
                    state: if *reads == 1 {
                        DeliveryState::Pending
                    } else {
                        DeliveryState::Sent
                    },
                    explanation: String::new(),
                }))
                .unwrap()
            }
            "/api/connectors/activity" => {
                let request: ConnectorActivityRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(request.id, "connection");
                assert_eq!(request.limit, 10);
                assert!([0, 1].contains(&request.after));
                serde_json::to_value(ConnectorActivityPage {
                    items: vec![ConnectorActivity {
                        sequence: request.after + 1,
                        connection_id: request.id,
                        kind: if request.after == 0 {
                            "credentials_checked"
                        } else {
                            "send_pending"
                        }
                        .into(),
                        at: 1,
                        explanation: "raw internal details".into(),
                        work_id: None,
                    }],
                    next: request.after + 1,
                    has_more: request.after == 0,
                })
                .unwrap()
            }
            _ => panic!("unexpected request: {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.selected_mut().editor.insert("Keep chat draft");
    app.open_settings_hub(Section::Bots).unwrap();
    pump(&mut app, |app| hub(app).connections.is_some());
    app.hub_activate(Id::Connection("connection".into()), false)
        .unwrap();
    pump(&mut app, |app| {
        hub(app).people.as_ref().is_some_and(|p| p.grants.is_some())
    });
    app.selected_mut().transcript.settings.hub.focus_rows();
    let key_id = hub(&app).people.as_ref().unwrap().key.clone();
    let field = |f| Id::ConnectionField(key_id.clone(), f);
    app.hub_activate(field(ConnectionField::Tab), false)
        .unwrap();
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Enter);
    app.hub_activate(field(ConnectionField::Check), false)
        .unwrap();
    pump(&mut app, |app| {
        hub(app).connector_write.is_none()
            && hub(app)
                .people
                .as_ref()
                .unwrap()
                .inspection
                .activity
                .is_some()
    });
    assert_eq!(
        hub(&app)
            .people
            .as_ref()
            .unwrap()
            .inspection
            .check
            .as_ref()
            .unwrap()
            .identity,
        "Research bot"
    );
    for (width, height) in [(80, 24), (120, 32), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(shown.contains("Check connection") && shown.contains("Connection works."));
        println!("CONNECTOR GENERAL {width}x{height}\n{shown}");
    }
    app.hub_activate(field(ConnectionField::Tab), false)
        .unwrap();
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    app.hub_activate(field(ConnectionField::Destination), false)
        .unwrap();
    key(&mut app, KeyCode::Enter);
    app.hub_activate(field(ConnectionField::Message), false)
        .unwrap();
    type_text(&mut app, "Hello from Kanto");
    key(&mut app, KeyCode::Enter);
    for no_color in [false, true] {
        app.state.no_color = no_color;
        for (width, height) in [(80, 24), (120, 32), (160, 48)] {
            let shown = screen(&mut app, width, height);
            for label in [
                "Cancel",
                "Research channel",
                "Test",
                "Send to",
                "123",
                "Message",
                "Hello from Kanto",
                "Send",
            ] {
                assert!(shown.contains(label), "{label}: {shown}");
            }
            println!("CONNECTOR TEST {width}x{height} NO_COLOR={no_color}\n{shown}");
        }
    }
    app.hub_activate(field(ConnectionField::Send), false)
        .unwrap();
    assert!(matches!(hub(&app).modal, Some(Modal::Confirm { .. })));
    assert!(!daemon
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|(p, _)| p == "/api/connectors/test"));
    key(&mut app, KeyCode::Char('y'));
    assert!(hub(&app).blockers().pending_effect);
    pump(&mut app, |app| {
        hub(app).connector_write.is_none() && !hub(app).people.as_ref().unwrap().inspection.reading
    });
    assert_eq!(
        hub(&app)
            .people
            .as_ref()
            .unwrap()
            .inspection
            .delivery
            .as_ref()
            .unwrap()
            .state,
        DeliveryState::Pending
    );
    assert!(!screen(&mut app, 80, 24).contains("Sent. Check the chat."));
    app.hub_activate(field(ConnectionField::Send), false)
        .unwrap();
    app.hub_activate(field(ConnectionField::Tab), false)
        .unwrap();
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    app.hub_activate(field(ConnectionField::More), false)
        .unwrap();
    pump(&mut app, |app| {
        hub(app)
            .people
            .as_ref()
            .unwrap()
            .inspection
            .activity
            .as_ref()
            .unwrap()
            .items
            .len()
            == 2
    });
    key(&mut app, KeyCode::F(5));
    pump(&mut app, |app| {
        !hub(app).people.as_ref().unwrap().inspection.reading
            && !hub(app).people.as_ref().unwrap().loading
    });
    app.hub_activate(field(ConnectionField::More), false)
        .unwrap();
    pump(&mut app, |app| {
        hub(app)
            .people
            .as_ref()
            .unwrap()
            .inspection
            .activity
            .as_ref()
            .unwrap()
            .items
            .len()
            == 2
    });
    for no_color in [false, true] {
        app.state.no_color = no_color;
        for (width, height) in [(80, 24), (120, 32), (160, 48)] {
            let shown = screen(&mut app, width, height);
            for label in ["Activity", "Connection checked", "Message waiting"] {
                assert!(shown.contains(label), "{label}: {shown}");
            }
            assert!(!shown.contains("raw internal"));
            println!("CONNECTOR ACTIVITY {width}x{height} NO_COLOR={no_color}\n{shown}");
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            if no_color {
                assert!(terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
                assert!(terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
        }
    }
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == "/api/connectors/test")
            .count(),
        1
    );
    assert_eq!(
        hub(&app)
            .people
            .as_ref()
            .unwrap()
            .inspection
            .delivery
            .as_ref()
            .unwrap()
            .state,
        DeliveryState::Sent
    );
    app.hub_activate(field(ConnectionField::Tab), false)
        .unwrap();
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app, 80, 24).contains("Sent. Check the chat."));
    let inspection = &hub(&app).people.as_ref().unwrap().inspection;
    assert!(inspection.submitted.is_none(), "the delivery is settled");
    app.hub_activate(field(ConnectionField::NewTest), false)
        .unwrap();
    let inspection = &hub(&app).people.as_ref().unwrap().inspection;
    assert!(!inspection.test_locked());
    assert!(inspection.text.is_empty() && inspection.destination.is_none());
    assert_eq!(app.selected().editor.text(), "Keep chat draft");
}

#[test]
fn connector_inspection_cancel_and_stale_input_keep_the_message() {
    let mut app = app();
    app.open_settings_hub(Section::Bots).unwrap();
    app.selected_mut().transcript.settings.hub.connections =
        Some(vec![serde_json::from_str(PEOPLE_CONNECTION).unwrap()]);
    app.hub_activate(Id::Connection("connection".into()), false)
        .unwrap();
    let state = &mut app.selected_mut().transcript.settings.hub;
    let people = state.people.as_mut().unwrap();
    people.loading = false;
    people.inspection.tab = ConnectionTab::Test;
    people.inspection.destination =
        Some(people.connection.definition.draft.access.destinations[0].clone());
    people.inspection.text = "Keep my message".into();
    let key_id = people.key.clone();
    let message = Id::ConnectionField(key_id.clone(), ConnectionField::Message);
    app.hub_activate(message.clone(), false).unwrap();
    type_text(&mut app, "cancelled");
    key(&mut app, KeyCode::Esc);
    app.hub_submit(message, "late reply".into()).unwrap();
    app.hub_submit(
        Id::ConnectionField("old".into(), ConnectionField::Message),
        "wrong connection".into(),
    )
    .unwrap();
    let send = Id::ConnectionField(key_id, ConnectionField::Send);
    app.hub_activate(send.clone(), false).unwrap();
    key(&mut app, KeyCode::Esc);
    app.hub_activate(send, false).unwrap();
    app.selected_mut()
        .transcript
        .settings
        .hub
        .people
        .as_mut()
        .unwrap()
        .inspection
        .text = "Newer draft".into();
    key(&mut app, KeyCode::Enter);
    let inspection = &hub(&app).people.as_ref().unwrap().inspection;
    assert_eq!(inspection.text, "Newer draft");
    assert!(inspection.submitted.is_none());
    assert!(hub(&app).connector_write.is_none());
    assert!(hub(&app).blockers().dirty);
    let key_id = hub(&app).people.as_ref().unwrap().key.clone();
    app.hub_activate(Id::ConnectionField(key_id, ConnectionField::Cancel), false)
        .unwrap();
    assert!(!hub(&app).blockers().dirty);
    app.hub_activate(Id::PeopleBack, false).unwrap();
    assert!(hub(&app).people.is_none());
}

#[test]
fn extension_file_preview_install_versions_restore_and_uninstall_use_typed_calls() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let dir = TempDir::new("extension");
    let saved = std::sync::Mutex::new(None::<ExtensionView>);
    let server = Loopback::new(move |path, body| {
        let mut saved = saved.lock().unwrap();
        let reply = match path {
            "/api/settings/extensions/list" => {
                assert_eq!(*body, serde_json::json!({"after": null}));
                serde_json::to_value(ExtensionPage {
                    items: saved.iter().cloned().collect(),
                    next_after: None,
                })
                .unwrap()
            }
            "/api/settings/extensions/install" => {
                let request: InstallExtension =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let revision = saved.as_ref().map_or(1, |v| v.reference.revision + 1);
                assert_eq!(
                    request,
                    InstallExtension {
                        expected_revision: saved.as_ref().map(|v| v.reference.revision),
                        bundle: ExtensionBundle::Instructions {
                            id: "rules".into(),
                            name: "Rules".into(),
                            version: revision.to_string(),
                            text: "Keep exact\r\n".into()
                        },
                    }
                );
                let view = ExtensionView {
                    reference: ExtensionRef {
                        id: "rules".into(),
                        revision,
                    },
                    name: "Rules".into(),
                    version: revision.to_string(),
                    kind: ExtensionKind::Instructions,
                    enabled: false,
                    instructions_granted: false,
                    policy_revision: 0,
                    allowed_tools: vec![],
                    available_tools: vec![],
                    digest: if revision == 1 {
                        "6d73ed6c42f624bb4a70d097e7642fe4e0b3c683782c514ee61e6d0902ab66d7"
                    } else {
                        "23c0ac52925df0339ec99ddbe42f87fc33ca92575c5a32ea1aa163fcc8fdead7"
                    }
                    .into(),
                    versions: (1..=revision).rev().collect(),
                };
                *saved = Some(view.clone());
                serde_json::to_value(view).unwrap()
            }
            "/api/settings/extensions/versions" => {
                let reference: ExtensionRef =
                    serde_json::from_value(body["reference"].clone()).unwrap();
                let view = saved.as_ref().unwrap();
                assert_eq!(reference, view.reference);
                assert!(body["before"].is_null());
                serde_json::to_value(ExtensionVersionPage {
                    reference,
                    revisions: view.versions.clone(),
                    next_before: None,
                })
                .unwrap()
            }
            "/api/settings/extensions/rollback" => {
                let request: RollbackExtension =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request,
                    RollbackExtension {
                        reference: saved.as_ref().unwrap().reference.clone(),
                        version_revision: 1
                    }
                );
                let view = saved.as_mut().unwrap();
                view.reference.revision += 1;
                view.version = "1".into();
                view.versions.insert(0, view.reference.revision);
                serde_json::to_value(view).unwrap()
            }
            "/api/settings/extensions/configure" => {
                let request: ConfigureExtension =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let view = saved.as_mut().unwrap();
                assert_eq!(request.reference, view.reference);
                let (enabled, instructions_granted) = match view.reference.revision {
                    3 => (false, true),
                    4 => (true, true),
                    revision => panic!("unexpected configure revision {revision}"),
                };
                assert_eq!(
                    (request.enabled, request.instructions_granted),
                    (enabled, instructions_granted)
                );
                assert!(request.allowed_tools.is_empty());
                view.reference.revision += 1;
                view.enabled = enabled;
                view.instructions_granted = instructions_granted;
                serde_json::to_value(view).unwrap()
            }
            "/api/settings/extensions/uninstall" => {
                let reference: ExtensionRef =
                    serde_json::from_value(body["reference"].clone()).unwrap();
                assert_eq!(reference, saved.as_ref().unwrap().reference);
                *saved = None;
                serde_json::Value::Null
            }
            _ => panic!("unexpected {path}"),
        };
        (200, serde_json::to_vec(&reply).unwrap())
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = server.app(&runtime);
    app.handle_paste("Keep my chat draft".into()).unwrap();
    app.open_settings_hub(Section::Extensions).unwrap();
    pump(&mut app, |app| hub(app).extensions.page.is_some());
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        assert!(shown.contains("No extensions") && shown.contains("Add"));
        println!("EXTENSION LIST {width}x{height}\n{shown}");
    }
    let path = dir.file("rules.json");
    for version in [1, 2] {
        std::fs::write(
            &path,
            serde_json::to_vec(&ExtensionBundle::Instructions {
                id: "rules".into(),
                name: "Rules".into(),
                version: version.to_string(),
                text: "Keep exact\r\n".into(),
            })
            .unwrap(),
        )
        .unwrap();
        app.hub_activate(
            if version == 1 {
                Id::ExtensionFile
            } else {
                Id::ExtensionUpdate
            },
            false,
        )
        .unwrap();
        app.selected_mut().transcript.settings.hub.open_text(
            Id::ExtensionFile,
            "Extension from file",
            path.to_str().unwrap(),
            false,
        );
        key(&mut app, KeyCode::Enter);
        pump(&mut app, |app| hub(app).extensions.preview.is_some());
        assert!(!server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(p, _)| p.ends_with("/configure")));
        assert_eq!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/install"))
                .count(),
            version - 1
        );
        if version == 1 {
            app.selected_mut().transcript.settings.hub.focus_rows();
            key(&mut app, KeyCode::Home);
            for (width, height) in [(80, 24), (120, 32), (160, 48)] {
                for no_color in [false, true] {
                    app.state.no_color = no_color;
                    let shown = screen(&mut app, width, height);
                    for text in [
                        "Extensions",
                        "Name",
                        "Rules",
                        "Version",
                        "File",
                        "Instructions",
                        "Off",
                        "Add",
                        "Cancel",
                    ] {
                        assert!(shown.contains(text), "{text}: {shown}");
                    }
                    println!("EXTENSION PREVIEW {width}x{height} NO_COLOR={no_color}\n{shown}");
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
                    let cells = &terminal.backend().buffer().content;
                    if no_color {
                        assert!(cells.iter().all(|c| c.fg == ratatui::style::Color::Reset
                            && c.bg == ratatui::style::Color::Reset));
                        assert!(cells
                            .iter()
                            .any(|c| c.modifier.contains(ratatui::style::Modifier::REVERSED)));
                    }
                }
            }
        }
        app.hub_activate(Id::ExtensionAdd, false).unwrap();
        key(&mut app, KeyCode::Char('n'));
        assert!(hub(&app).extensions.preview.is_some());
        assert!(hub(&app).extensions.write.is_none());
        app.hub_activate(Id::ExtensionAdd, false).unwrap();
        key(&mut app, KeyCode::Char('y'));
        pump(&mut app, |app| {
            hub(app)
                .extensions
                .selected
                .as_ref()
                .is_some_and(|v| v.reference.revision == version as i64)
        });
        let installed = hub(&app).extensions.selected.as_ref().unwrap();
        assert!(
            !installed.enabled
                && !installed.instructions_granted
                && installed.allowed_tools.is_empty()
        );
    }
    app.hub_activate(Id::ExtensionVersions, false).unwrap();
    pump(&mut app, |app| hub(app).extensions.versions.is_some());
    assert_eq!(
        hub(&app).extensions.versions.as_ref().unwrap().revisions,
        [2, 1]
    );
    for (width, height) in [(80, 24), (160, 48)] {
        let shown = screen(&mut app, width, height);
        for label in [
            "Rules",
            "Update",
            "Versions",
            "Install 1",
            "Restore",
            "Uninstall",
        ] {
            assert!(shown.contains(label), "{label}: {shown}");
        }
        println!("EXTENSION VERSIONS {width}x{height}\n{shown}");
    }
    app.hub_activate(Id::ExtensionRestore(1), false).unwrap();
    key(&mut app, KeyCode::Char('y'));
    pump(&mut app, |app| {
        hub(app)
            .extensions
            .selected
            .as_ref()
            .is_some_and(|v| v.reference.revision == 3)
    });
    assert_eq!(hub(&app).extensions.selected.as_ref().unwrap().version, "1");
    for (id, revision, enabled) in [
        (Id::ExtensionInstructions, 4, false),
        (Id::ExtensionEnabled, 5, true),
    ] {
        app.hub_activate(id, false).unwrap();
        pump(&mut app, |app| hub(app).extensions.write.is_none());
        let installed = hub(&app).extensions.selected.as_ref().unwrap();
        assert_eq!(installed.reference.revision, revision);
        assert_eq!(installed.enabled, enabled);
        assert!(installed.instructions_granted);
    }
    app.hub_activate(Id::ExtensionVersions, false).unwrap();
    pump(&mut app, |app| hub(app).extensions.versions.is_some());
    let rows = hub(&app).rows(AccessScope::FullAccess);
    assert!(rows
        .iter()
        .any(|row| row.label == "Install 3" && row.value == "Current"));
    assert!(!rows.iter().any(|row| row.id == Id::ExtensionRestore(3)));
    assert!(rows.iter().any(|row| row.id == Id::ExtensionRestore(2)));

    app.hub_activate(Id::ExtensionUninstall, false).unwrap();
    key(&mut app, KeyCode::Char('y'));
    pump(&mut app, |app| hub(app).extensions.selected.is_none());
    assert!(hub(&app).extensions.page.as_ref().unwrap().items.is_empty());
    assert_eq!(app.selected().editor.text(), "Keep my chat draft");
}

#[test]
fn extension_cancel_keeps_file_input_and_chat_draft_without_installing() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let server = Loopback::new(|path, body| {
        assert_eq!(path, "/api/settings/extensions/list");
        assert_eq!(*body, serde_json::json!({"after": null}));
        (
            200,
            serde_json::to_vec(&ExtensionPage {
                items: vec![],
                next_after: None,
            })
            .unwrap(),
        )
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = server.app(&runtime);
    app.handle_paste("Keep this draft".into()).unwrap();
    app.open_settings_hub(Section::Extensions).unwrap();
    pump(&mut app, |app| hub(app).extensions.page.is_some());
    app.hub_activate(Id::ExtensionFile, false).unwrap();
    app.handle_event(Event::Paste("my-extension.json".into()))
        .unwrap();
    key(&mut app, KeyCode::Esc);
    app.hub_activate(Id::ExtensionFile, false).unwrap();
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, .. }) if editor.text() == "my-extension.json")
    );
    assert!(hub(&app).blockers().dirty);
    assert_eq!(app.selected().editor.text(), "Keep this draft");
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[test]
fn hooks_preview_and_explicit_import_use_typed_calls_and_keep_imports_off() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let draft: HookDraft = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "name": "Check edits", "event": "after_file_edit",
        "scope": {"kind": "machine"},
        "filter": {"tool_kinds": [], "file_globs": [], "outcomes": []},
        "action": {"kind": "check", "check": {"kind": "file_revision_unchanged"}},
        "timeout_seconds": 30, "failure_policy": "warn", "order": 0
    }))
    .unwrap();
    let input = serde_json::to_string_pretty(&vec![draft.clone()]).unwrap();
    let identities = std::sync::atomic::AtomicUsize::new(0);
    let imports = std::sync::atomic::AtomicUsize::new(0);
    let expected = draft.clone();
    let server = Loopback::new(move |path, body| {
        let value = match path {
            "/api/hooks/list" => {
                assert_eq!(*body, serde_json::json!({"after":null}));
                serde_json::json!([])
            }
            "/api/hooks/identity" => {
                assert_eq!(*body, serde_json::json!({}));
                serde_json::json!(format!(
                    "hook-{}",
                    identities.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                ))
            }
            "/api/hooks/import" => {
                let request: HookImportRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let attempt = imports.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                assert_eq!(
                    request,
                    HookImportRequest {
                        definitions: vec![HookSaveRequest {
                            id: "hook-0".into(),
                            mutation_id: "hook-1".into(),
                            expected_revision: 0,
                            draft: expected.clone(),
                        }]
                    }
                );
                if attempt == 0 {
                    return (200, b"{}".to_vec());
                }
                serde_json::to_value(vec![HookDefinition {
                    id: request.definitions[0].id.clone(),
                    revision: 1,
                    enabled: false,
                    draft: expected.clone(),
                }])
                .unwrap()
            }
            _ => panic!("unexpected request {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = server.app(&runtime);
    app.open_settings_hub(Section::Hooks).unwrap();
    pump(&mut app, |app| hub(app).hooks.page.is_some());
    app.hub_activate(Id::HooksImport, false).unwrap();
    app.handle_event(Event::Paste(input.clone())).unwrap();
    key(&mut app, KeyCode::Enter);
    app.hub_activate(Id::HooksPreview, false).unwrap();
    assert_eq!(
        hub(&app).hooks.preview.as_ref().unwrap(),
        &vec![draft.clone()]
    );
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    key(&mut app, KeyCode::Home);
    for (width, height) in [(80, 24), (120, 32), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let shown = screen(&mut app, width, height);
            for text in [
                "Hooks",
                "Import hooks",
                "Hooks as JSON",
                "Check edits",
                "Cancel",
                "Import 1",
            ] {
                assert!(shown.contains(text), "{text}: {shown}");
            }
            println!("HOOKS PREVIEW {width}x{height} NO_COLOR={no_color}\n{shown}");
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            if no_color {
                assert!(terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .all(|c| c.fg == ratatui::style::Color::Reset
                        && c.bg == ratatui::style::Color::Reset));
                assert!(terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .any(|c| c.modifier.contains(ratatui::style::Modifier::REVERSED)));
            }
        }
    }
    app.hub_activate(Id::HooksCommit, false).unwrap();
    assert!(hub(&app).blockers().pending_effect);
    app.hub_activate(Id::HooksCommit, false).unwrap();
    pump(&mut app, |app| hub(app).hooks.write.is_none());
    assert_eq!(hub(&app).hooks.source, input);
    assert!(hub(&app).hooks.preview.is_some());
    app.hub_activate(Id::HooksCancel, false).unwrap();
    app.hub_activate(Id::HooksImport, false).unwrap();
    app.hub_activate(Id::HooksJson, false).unwrap();
    assert!(hub(&app).modal().is_none());
    assert_eq!(hub(&app).hooks.source, input);
    app.hub_activate(Id::HooksCommit, false).unwrap();
    pump(&mut app, |app| !hub(app).hooks.importing);
    assert_eq!(
        hub(&app).hooks.page.as_ref().unwrap(),
        &vec![HookDefinition {
            id: "hook-0".into(),
            revision: 1,
            enabled: false,
            draft,
        }]
    );
    assert!(hub(&app).hooks.source.is_empty());
    assert!(!hub(&app).blockers().dirty);
}

#[test]
fn hooks_cancel_discards_json_but_preserves_chat_draft() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let server = Loopback::new(|path, body| {
        assert_eq!(path, "/api/hooks/list");
        assert_eq!(*body, serde_json::json!({"after":null}));
        (200, b"[]".to_vec())
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = server.app(&runtime);
    app.handle_paste("Keep this draft".into()).unwrap();
    app.open_settings_hub(Section::Hooks).unwrap();
    pump(&mut app, |app| hub(app).hooks.page.is_some());
    app.hub_activate(Id::HooksImport, false).unwrap();
    app.handle_event(Event::Paste("unfinished JSON".into()))
        .unwrap();
    app.hub_submit(Id::HooksJson, "stale text".into()).unwrap();
    assert!(hub(&app).modal().is_some());
    key(&mut app, KeyCode::Esc);
    assert_eq!(hub(&app).hooks.source, "unfinished JSON");
    assert!(hub(&app).blockers().dirty);
    app.hub_activate(Id::HooksPreview, false).unwrap();
    assert!(hub(&app).error_of(&Id::HooksPreview).is_some());
    app.hub_activate(Id::HooksCancel, false).unwrap();
    assert!(hub(&app).hooks.preview.is_none());
    assert!(hub(&app).hooks.source.is_empty());
    assert!(hub(&app).error_of(&Id::HooksPreview).is_none());
    assert!(!hub(&app).blockers().dirty);
    app.hub_activate(Id::HooksImport, false).unwrap();
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, .. }) if editor.text().is_empty())
    );
    assert_eq!(app.selected().editor.text(), "Keep this draft");
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[test]
fn machines_open_rename_and_confirm_revoke_use_selected_connection_and_render_rows() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    use kanto_contracts::machines::PairedDevice;
    let mut original = config(2);
    original.machine_name = Some("Work computer".into());
    let saved = std::sync::Mutex::new(original.clone());
    let paired = std::sync::Mutex::new(vec![PairedDevice {
        id: "phone".into(),
        name: "Kanto app".into(),
        endpoint_id: "private".into(),
        enabled: true,
        last_seen_at: 1,
        paired_at: 1,
    }]);
    let server = Loopback::new(move |path, body| {
        let value = match path {
            "/api/app/configuration/load" => {
                assert_eq!(*body, serde_json::json!({}));
                serde_json::to_value(&*saved.lock().unwrap()).unwrap()
            }
            kanto_contracts::configuration::operations::SUBMIT => {
                let submitted: SubmitConfigurationOperation =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                let request = submitted.configuration.clone();
                let mut expected = original.clone();
                expected.machine_name = Some("Study".into());
                assert_eq!(request, expected);
                let mut next = request;
                next.revision += 1;
                *saved.lock().unwrap() = next.clone();
                serde_json::to_value(accepted_config(&submitted, next)).unwrap()
            }
            "/api/machines/devices" => {
                assert_eq!(*body, serde_json::json!({}));
                serde_json::to_value(&*paired.lock().unwrap()).unwrap()
            }
            "/api/machines/devices/revoke" => {
                assert_eq!(*body, serde_json::json!({"device_id": "phone"}));
                paired.lock().unwrap()[0].enabled = false;
                serde_json::json!(true)
            }
            _ => panic!("unexpected request {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = server.app(&runtime);
    app.handle_paste("Keep this chat".into()).unwrap();
    app.open_settings_hub(Section::Machines).unwrap();
    pump(&mut app, |app| {
        hub(app).config.is_some() && hub(app).paired_devices.is_some()
    });
    key(&mut app, KeyCode::Right);
    for (width, height) in [(80, 24), (120, 32), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let shown = screen(&mut app, width, height);
            for text in [
                "Machines",
                "Name",
                "Work computer",
                "Paired devices",
                "Refresh",
                "Kanto app",
                "Revoke",
            ] {
                assert!(shown.contains(text), "{text}: {shown}");
            }
            assert!(shown.find("Name").unwrap() < shown.find("Paired devices").unwrap());
            assert!(!shown.contains("private"));
            println!("MACHINES FRAME {width}x{height} NO_COLOR={no_color}\n{shown}");
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
            if no_color {
                let cells = &terminal.backend().buffer().content;
                assert!(cells.iter().all(|c| c.fg == ratatui::style::Color::Reset
                    && c.bg == ratatui::style::Color::Reset));
                assert!(cells
                    .iter()
                    .any(|c| c.modifier.contains(ratatui::style::Modifier::REVERSED)));
            }
        }
    }
    app.hub_activate(Id::MachineName, false).unwrap();
    key(&mut app, KeyCode::Home);
    for _ in 0.."Work computer".len() {
        key(&mut app, KeyCode::Delete);
    }
    type_text(&mut app, "Study");
    key(&mut app, KeyCode::Enter);
    assert!(hub(&app).blockers().pending_effect);
    pump(&mut app, |app| !hub(app).config_writing);
    assert_eq!(
        hub(&app).config.as_ref().unwrap().machine_name.as_deref(),
        Some("Study")
    );
    assert!(hub(&app).modal.is_none());
    let row = Id::RevokeDevice("phone".into());
    app.hub_activate(row.clone(), false).unwrap();
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Confirm { question, .. }) if question == "Revoke Kanto app?")
    );
    key(&mut app, KeyCode::Char('n'));
    assert!(hub(&app).paired_devices.as_ref().unwrap()[0].enabled);
    app.hub_activate(row.clone(), false).unwrap();
    key(&mut app, KeyCode::Char('y'));
    assert!(hub(&app).blockers().pending_effect);
    app.hub_activate(row, false).unwrap();
    pump(&mut app, |app| {
        hub(app).device_revoke.is_none() && hub(app).paired_read.is_none()
    });
    assert!(!hub(&app).paired_devices.as_ref().unwrap()[0].enabled);
    assert!(screen(&mut app, 80, 24).contains("Revoked"));
    assert_eq!(app.selected().editor.text(), "Keep this chat");
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.ends_with("/revoke"))
            .count(),
        1
    );
}

#[test]
fn machines_cancelled_name_input_discards_name_but_preserves_chat_draft() {
    use crate::tui::settings::root_tests::{pump, Loopback};
    let server = Loopback::new(|path, body| {
        assert_eq!(*body, serde_json::json!({}));
        let value = match path {
            "/api/app/configuration/load" => serde_json::to_value(config(2)).unwrap(),
            "/api/machines/devices" => serde_json::json!([]),
            _ => panic!("unexpected request {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = server.app(&runtime);
    app.handle_paste("Unsent chat".into()).unwrap();
    app.open_settings_hub(Section::Machines).unwrap();
    pump(&mut app, |app| {
        hub(app).config.is_some() && hub(app).paired_devices.is_some()
    });
    assert!(screen(&mut app, 80, 24).contains("No paired devices"));
    app.hub_activate(Id::MachineName, false).unwrap();
    type_text(&mut app, "Unfinished name");
    app.hub_submit(Id::MachineName, "late reply".into())
        .unwrap();
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, .. }) if editor.text() == "Unfinished name")
    );
    assert!(hub(&app).blockers().dirty);
    key(&mut app, KeyCode::Esc);
    assert!(!hub(&app).blockers().dirty);
    app.hub_submit(Id::MachineName, "Unfinished name".into())
        .unwrap();
    app.hub_activate(Id::MachineName, false).unwrap();
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, .. }) if editor.text().is_empty())
    );
    assert_eq!(app.selected().editor.text(), "Unsent chat");
    type_text(&mut app, "Restored name");
    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    assert!(!hub(&app).blockers().dirty);
    assert_eq!(server.requests.lock().unwrap().len(), 2);
}

#[test]
fn machines_failed_name_save_keeps_input_until_matching_reply() {
    let mut app = TuiApp::new(TuiState {
        connection: session(),
        runtime: None,
        no_color: false,
        access: None,
        codemode: Codemode::Only,
    });
    app.open_settings_hub(Section::Machines).unwrap();
    load_config(&mut app, 2);
    app.hub_activate(Id::MachineName, false).unwrap();
    type_text(&mut app, "Study");
    key(&mut app, KeyCode::Enter);
    let mut expected = config(2);
    expected.machine_name = Some("Study".into());
    assert_eq!(sent_config(&app), expected);
    complete(
        &mut app,
        Kind::SaveConfig,
        RequestKind::Mutation,
        Err(ClientError::Conflict),
    );
    assert!(
        matches!(hub(&app).modal(), Some(Modal::Text { editor, error: Some(error), .. }) if editor.text() == "Study" && error == "Couldn't save.")
    );
    load_config(&mut app, 3);
    key(&mut app, KeyCode::Enter);
    expected.revision = 3;
    assert_eq!(sent_config(&app), expected);
    acknowledge_write(&mut app);
    assert!(hub(&app).modal().is_none());
    assert!(!hub(&app).blockers().dirty);
}

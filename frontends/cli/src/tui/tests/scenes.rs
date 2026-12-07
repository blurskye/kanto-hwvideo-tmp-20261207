use super::*;
use crate::tui::{
    palette::{scene_models, PickerData},
    test_support::{dump_frame, dump_scene},
};
use std::path::Path;

#[test]
fn dump_scenes() {
    let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") else {
        return;
    };
    let dir = Path::new(&dir);
    dump_scene(dir, "home", &mut app());
    let mut wide_chat = chat();
    seed_scene_sidebar(&mut wide_chat, false);
    dump_frame(dir, "chat", &mut wide_chat, 120, 40);
    dump_frame(dir, "chat", &mut chat(), 120, 44);
    dump_frame(dir, "chat", &mut chat(), 80, 36);
    let mut short_chat = chat();
    short_chat.selected_mut().transcript.scroll_rows = -100;
    dump_frame(dir, "chat", &mut short_chat, 80, 24);
    dump_frame(dir, "chat", &mut short_chat, 60, 20);
    short_chat.state.no_color = true;
    dump_scene(dir, "chat-no-color", &mut short_chat);

    let mut shell = running_chat(false);
    dump_scene(dir, "shell-running", &mut shell);
    dump_scene(dir, "chat-streaming", &mut shell);
    dump_scene(dir, "chat-tool-running", &mut running_chat(true));
    let mut minimal = chat();
    minimal
        .selected_mut()
        .transcript
        .transcript
        .open_all_activity();
    dump_scene(dir, "chat-minimal-tools", &mut minimal);
    shell.sidebar.focused = true;
    dump_scene(dir, "shell-running-sidebar", &mut shell);

    let mut picker = chat();
    load_scene_models(&mut picker);
    key(&mut picker, KeyCode::Right, KeyModifiers::NONE);
    key(&mut picker, KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert!(screen(&mut picker, 80, 24).contains("★ DeepSeek V4.1 Flash"));
    dump_scene(dir, "model-picker", &mut picker);

    let mut commands = chat();
    commands.handle_command("/commands").unwrap();
    dump_scene(dir, "command-palette", &mut commands);
    let mut slash = composer_chat();
    key(&mut slash, KeyCode::Char('/'), KeyModifiers::NONE);
    dump_scene(dir, "slash-commands", &mut slash);
    key(&mut slash, KeyCode::Down, KeyModifiers::NONE);
    dump_scene(dir, "slash-plan", &mut slash);

    let mut shortcuts = composer_chat();
    key(&mut shortcuts, KeyCode::Char('?'), KeyModifiers::NONE);
    dump_scene(dir, "shortcuts", &mut shortcuts);

    let mut recalled = composer_chat();
    key(&mut recalled, KeyCode::Up, KeyModifiers::NONE);
    dump_scene(dir, "prompt-history", &mut recalled);

    let mut confirm = chat();
    confirm.close_confirmation = Some(confirm.selected_id());
    dump_scene(dir, "close-confirmation", &mut confirm);

    let mut toasts = chat();
    let tab = toasts.selected_id();
    toasts.toasts.extend([
        terminal::ActionToast {
            tab,
            message: "Couldn't copy.",
            tone: theme::RED,
            expires: std::time::Instant::now() + std::time::Duration::from_secs(4),
        },
        terminal::ActionToast {
            tab,
            message: "Copy request sent",
            tone: theme::ACCENT,
            expires: std::time::Instant::now() + std::time::Duration::from_secs(4),
        },
    ]);
    dump_scene(dir, "action-toasts", &mut toasts);
    super::flow::check_send_failure(Some(dir));
    let mut editor_setting = chat();
    editor_setting.handle_command("/editor-vim on").unwrap();
    dump_scene(dir, "editor-setting-rejected", &mut editor_setting);
    super::tools::dump_copy_refusal(dir);
    super::flow::check_failed_project_choice(Some(dir));
    let mut projects = chat();
    projects.handle_command("/project").unwrap();
    pump(&mut projects, |app| {
        app.selected().transcript.palette.status() == "Couldn't load the projects."
    });
    dump_scene(dir, "project-load-failure", &mut projects);
    let mut models = chat();
    check_model_load_failure(&mut models);
    dump_scene(dir, "model-load-failure", &mut models);
    settings::hub::dump_settings_scenes(dir);
    approved_design::dump_workbench_scenes(dir);
    approved_design::dump_subagent_scenes(dir);

    let daemon = sidebar::daemon();
    let runtime = runtime();
    let mut rail = daemon.app(&runtime);
    rail.handle_command("/chats").unwrap();
    sidebar::await_text(&mut rail, "Review greeting");
    dump_scene(dir, "sidebar-chats", &mut rail);
    let mut bots = sidebar::fixture(&daemon, &runtime);
    bots.selected_mut().editor.insert("Keep this draft.");
    bots.open_bot_chat("missing".into()).unwrap();
    pump(&mut bots, |app| {
        app.sidebar.status() == super::super::sidebar::BOT_OPEN_FAILURE
    });
    dump_scene(dir, "sidebar-bot-open-failure", &mut bots);

    let mut working = running_chat(false);
    working
        .selected_mut()
        .editor
        .insert("Check the headings.\nKeep the original wording.");
    let shown = screen(&mut working, 120, 40);
    assert!(shown.contains("Working") && !shown.contains("Couldn't finish."));
    dump_scene(dir, "shell-working", &mut working);
}

fn composer_chat() -> TuiApp {
    let mut app = app();
    let chat = app.selected_mut();
    chat.set_title("Review the chat screen".into());
    chat.context.agent = Some("Sisyphus".into());
    chat.context.model = Some("deepseek-v4.1-flash".into());
    chat.context.thinking = Some(ThinkingVariant::Medium);
    chat.transcript
        .transcript
        .upsert_entry(entry(
            1,
            "user",
            "List the files and tell me what README says.",
        ))
        .unwrap();
    app
}

const SCENE_MODEL: &str = "opencode-zen/deepseek-v4.1-flash";

fn load_scene_models(app: &mut TuiApp) {
    app.handle_command("/models").unwrap();
    let context = app.picker_context(false);
    let id = app.selected_id();
    let owner = app.selected().transcript.picker_owner.clone().unwrap();
    let state = &mut app.selected_mut().transcript.palette;
    let request = state
        .open(PickerKind::Models.into(), owner.clone(), context)
        .unwrap();
    assert!(state.apply(
        PickerReply {
            ticket: request.ticket,
            result: Ok(PickerData::Models(scene_models())),
        },
        id,
        &owner.session,
        owner.selection_generation,
        owner.source_chat,
    ));
}

#[test]
fn model_picker_shows_a_retry_line_when_the_list_still_cannot_load() {
    check_model_load_failure(&mut app());
}

fn check_model_load_failure(app: &mut TuiApp) {
    app.handle_command("/models").unwrap();
    let message = "Couldn't load the models.";
    pump(app, |app| {
        app.selected().transcript.palette.status() == message
    });
    let text = screen_rows(app, 80, 24).join("\n");
    assert_eq!(text.matches(message).count(), 1);
}

#[test]
fn composer_uses_the_catalog_name_after_closing_the_picker() {
    let mut app = app();
    app.selected_mut().context.model = Some(SCENE_MODEL.into());
    assert!(screen(&mut app, 80, 24).contains(SCENE_MODEL));
    load_scene_models(&mut app);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(screen(&mut app, 80, 24).contains("DeepSeek V4.1 Flash"));
}

fn running_chat(running_tool: bool) -> TuiApp {
    use kanto_contracts::projects::{ProjectDirectory, ProjectSelection};
    let mut app = app();
    app.machine_label = "master-vps-01".into();
    app.selected_mut()
        .select_model("opencode-zen".into(), SCENE_MODEL.into(), None);
    load_scene_models(&mut app);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);

    let tab = app.selected_id();
    let run = app
        .sessions
        .begin_submission(
            tab,
            "List the files in this project and tell me what README says.".into(),
        )
        .unwrap();
    started(&mut app, &run, 7);
    observed(
        &mut app,
        &run,
        1,
        AgentEvent::ContextUsage {
            provider_id: "opencode-zen".into(),
            model_id: SCENE_MODEL.into(),
            input_tokens: 18_200,
            output_tokens: 0,
            cache_read_tokens: None,
            cache_write_tokens: None,
            context_window: Some(200_000),
            input_cost: None,
            output_cost: None,
            cache_read_cost: None,
            cache_write_cost: None,
        },
    );
    observed(
        &mut app,
        &run,
        2,
        AgentEvent::AssistantDelta {
            text: "The project has three folders — src/, tests/ and docs/.".into(),
        },
    );
    if running_tool {
        observed(
            &mut app,
            &run,
            3,
            AgentEvent::ToolStarted {
                call_id: "fixture-read".into(),
                name: "file_read".into(),
                target: Some("README.md".into()),
                presentation_json: Some(
                    serde_json::json!({
                        "version": kanto_contracts::tools::ToolPresentation::default().version,
                        "kind": "read", "title": "Read", "target": "README.md",
                        "arguments": {"path": "README.md"}
                    })
                    .to_string(),
                ),
            },
        );
    }
    fixture_author(&mut app);
    let chat = app.selected_mut();
    chat.set_title("Review the chat screen".into());
    chat.context.agent = Some("sisyphus".into());
    chat.context.thinking = Some(ThinkingVariant::Medium);
    chat.chat_project = Some(ProjectSelection {
        record: None,
        directory: Some(ProjectDirectory {
            id: "kanto".into(),
            label: "kanto".into(),
            path: "/work/kanto".into(),
            record_id: None,
        }),
    });
    chat.transcript.running_since =
        std::time::Instant::now().checked_sub(std::time::Duration::from_secs(14));

    seed_scene_sidebar(&mut app, true);
    let session = app.state.connection.clone();
    for (id, title) in [
        (8, "Fix the login test"),
        (9, "Draft the release notes"),
        (10, "Compare the source material"),
    ] {
        app.sessions
            .open_chat(&session, id, || {
                (
                    ChatView::new(&session, false, &Default::default()),
                    WorkbenchOwner::default(),
                )
            })
            .unwrap();
        app.selected_mut().set_title(title.into());
    }
    app.sessions.activate(tab, &session).unwrap();
    app
}

fn seed_scene_sidebar(app: &mut TuiApp, running: bool) {
    use kanto_contracts::{
        conversations::{browse::ChatPage, sessions::StoredChatSummary},
        runs::RunLifecycleState,
    };
    app.open_sidebar(Some(PickerKind::Chats.into())).unwrap();
    let sidebar = app.sidebar.owner.clone().unwrap();
    let context = app.picker_context(true);
    let request = app
        .sidebar
        .palette
        .open(app.sidebar.scope, sidebar, context)
        .unwrap();
    let now = kanto_platform::clock::unix_timestamp();
    app.apply_completion(Completion::Sidebar(
        PickerReply {
            ticket: request.ticket,
            result: Ok(PickerData::Chats(ChatPage {
                project_count: None,
                solo_threads: Vec::new(),
                chats: [
                    (7, "Review the chat screen", now),
                    (8, "Fix the login test", now.saturating_sub(120)),
                    (9, "Draft the release notes", now.saturating_sub(240)),
                    (10, "Compare the source material", now.saturating_sub(300)),
                    (11, "Review yesterday's notes", now.saturating_sub(86_400)),
                ]
                .into_iter()
                .map(|(id, title, timestamp)| StoredChatSummary {
                    started_by: None,
                    running_since: None,
                    queued: false,
                    unread: 0,
                    order: None,
                    id,
                    title: title.into(),
                    updated_at: timestamp.to_string(),
                    project_id: None,
                    bot_ids: Vec::new(),
                    limited: id == 9,
                    resets_at: None,
                    stop: None,
                    last_message_id: (id == 8).then_some(2),
                    seen_through: (id == 8).then_some(1),
                })
                .collect(),
                next: None,
                revision: 1,
            })),
        },
        Some(serde_json::from_value(serde_json::json!({
            "count":1,"rows":[{"event_id":"run-failed:compare",
                "kind":{"kind":"failed_run","run_id":"compare","title":"Compare the source material",
                    "message":"Try again","settled_at":now},
                "chat_id":10,"since":now,"seen":false}]
        })).unwrap()),
    ))
    .unwrap();
    if running {
        app.sidebar.chats.get_mut(&7).unwrap().state = Some(RunLifecycleState::Running);
    }
    app.sidebar.focused = false;
    app.selected_mut().transcript.focus = FocusTarget::Composer;
}

fn fixture_author(app: &mut TuiApp) {
    app.agents.push(
        serde_json::from_value(serde_json::json!({
            "id":"sisyphus","name":"Sisyphus","is_main_agent":true,
            "description":"","icon":"","provider":"deepseek","model":"deepseek-v4.1-flash",
            "default_thinking_variant":"default","prompt":""
        }))
        .unwrap(),
    );
}

fn chat() -> TuiApp {
    let mut app = app();
    fixture_author(&mut app);
    app.selected_mut()
        .set_title("Review the chat screen".into());
    app.clipboard_copy = true;
    app.selected_mut().saved_runtime = Some(
        kanto_contracts::conversations::sessions::ChatRuntimeSelection {
            chat_id: 7,
            agent_id: "sisyphus".into(),
            provider_id: "deepseek".into(),
            model_id: "deepseek-v4.1-flash".into(),
            thinking_variant: Default::default(),
            access_scope: None,
            model_selection: None,
            worktree: None,
        },
    );
    let transcript = &mut app.selected_mut().transcript.transcript;
    transcript.set_tool_calls(ToolCallView::Minimal);
    transcript.set_thinking(kanto_contracts::device_preferences::ThinkingView::Compressed);
    transcript.sent_message(
        7,
        Some(1),
        "List the files and tell me what README says.".into(),
    );
    transcript
        .upsert_entry(entry(2, "thinking", "Read the tree first, then README."))
        .unwrap();
    for (id, name, kind, title, target, output, extra) in [
        (
            3,
            "file_read",
            "read",
            "Read",
            "README.md",
            "A chat app for coding agents.",
            serde_json::json!({"after":"A chat app for coding agents."}),
        ),
        (
            4,
            "command_run",
            "command",
            "Ran",
            "ls -la",
            "src/ tests/ docs/",
            serde_json::json!({"arguments":{"command":"ls -la"}}),
        ),
        (
            5,
            "grep",
            "search",
            "Search",
            "src/",
            r#"{"matches":[{"path":"src/main.rs","line":1,"text":"crisp"}]}"#,
            serde_json::json!({"arguments":{"query":"crisp"}}),
        ),
    ] {
        let mut entry = tool_entry(id, name, kind, title, target, output);
        let mut presentation: serde_json::Value =
            serde_json::from_str(entry.message.tool_presentation_json.as_deref().unwrap()).unwrap();
        presentation["duration_ms"] = 200.into();
        presentation
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry.message.tool_presentation_json = Some(presentation.to_string());
        transcript.upsert_entry(entry).unwrap();
    }
    transcript
        .upsert_entry(entry(
            6,
            "assistant",
            "The project has three folders. See [the entry point](src/main.rs).\n\n```rust\nfn main() {\n    let app = Kanto::open(\"README.md\");\n    app.serve(8080); // start the app\n}\n```\n\n```tsx\nconst Label = () => text(\"Hello, Kanto!\");\n```",
        ))
        .unwrap();
    let mut failed = tool_entry(
        7,
        "command_run",
        "command",
        "Ran",
        "cargo test",
        "test greeting ... FAILED\n1 failed",
    );
    failed.message.tool_success = Some(false);
    let mut presentation: kanto_contracts::tools::ToolPresentation =
        serde_json::from_str(failed.message.tool_presentation_json.as_deref().unwrap()).unwrap();
    presentation.arguments = serde_json::json!({"command": "cargo test"});
    presentation.duration_ms = Some(12000);
    presentation.project_details = Some(
        kanto_contracts::tools::project::ProjectToolDetails::Command(
            kanto_contracts::tools::project::CommandOutcome {
                scope: String::new(),
                status: kanto_contracts::tools::project::CommandStatus::Exited,
                exit_code: Some(1),
                signal: None,
                stdout_bytes: 0,
                stderr_bytes: 0,
                output_lossy: false,
                output_truncated: false,
                cleanup_confirmed: true,
            },
        ),
    );
    failed.message.tool_presentation_json = Some(serde_json::to_string(&presentation).unwrap());
    transcript.upsert_entry(failed).unwrap();
    transcript
        .upsert_entry(entry(8, "error", "private provider diagnostic"))
        .unwrap();
    app
}

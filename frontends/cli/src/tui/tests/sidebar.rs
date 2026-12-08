//! Scoped navigation over an explicitly owned loopback runtime. All facts are
//! synthetic; no installed chats, real provider or filesystem effect is used.
use super::*;

pub(super) fn daemon() -> Loopback {
    Loopback::new(|route, body| match route {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/bots/list" => json(serde_json::json!({"bots":[
            {"id":"review-bot","name":"Code reviewer","icon":"R","instructions":"Review selected changes.",
             "agent_id":"review","provider":"fixture","model":"Example model","thinking_variant":"low","created_at":0},
            {"id":"research-bot","name":"Research assistant","icon":"S","instructions":"Inspect selected references.",
             "agent_id":"research","provider":"fixture","model":"Example model","thinking_variant":"low","created_at":0}
        ],"next":null})),
        "/api/bots/thread" => match body["id"].as_str() {
            Some("review-bot") => json(serde_json::json!(8)),
            Some("research-bot") => json(serde_json::json!(9)),
            _ => (404, b"null".to_vec(), false),
        },
        "/api/app/projects" => json(serde_json::json!([
            {"id":42,"title":"Greeting project","location":"/projects/hello-kanto"},
            {"id":43,"title":"Documentation","location":"/projects/docs"}
        ])),
        "/api/conversations/page" => {
            let request = &body["request"];
            let limit = request["limit"].as_u64().unwrap();
            assert!(matches!(limit, 2 | 10 | 100));
            assert!(request["after"].is_null());
            let group = &request["group"];
            let query = request["query"].as_str().unwrap().to_lowercase();
            if group == "BotThreads" {
                assert!(query.is_empty());
                return json(serde_json::json!({
                    "chats":[{"id":10,"title":"Documentation outline","updated_at":"1794646800",
                        "project_id":43,"bot_ids":["review-bot","research-bot"],"order":{"bucket":1,"position":0}}],
                    "solo_threads":[
                        {"id":8,"title":"Unicode test review","updated_at":"1794657560",
                            "project_id":42,"bot_ids":["review-bot"]},
                        {"id":9,"title":"Research notes","updated_at":"1794656880",
                            "bot_ids":["research-bot"]}
                    ],
                    "next":null,"revision":1
                }));
            }
            let rows = [
                (7, "Review greeting function", Some(42)),
                (8, "Unicode test review", Some(42)),
                (9, "Research notes", None),
                (10, "Documentation outline", Some(43)),
            ]
            .into_iter()
            .filter(|(_, title, project)| {
                let in_group = group == "All"
                    || (group == "Unassigned" && project.is_none())
                    || project.is_some_and(|id| group == &serde_json::json!({"Project":id}));
                in_group && title.to_lowercase().contains(&query)
            })
            .take(limit as usize)
            .enumerate()
            .map(|(position, (id, title, project))| {
                let bot_ids = if limit == 100 {
                    match id {
                        7 | 8 => vec!["review-bot"],
                        9 => vec!["research-bot"],
                        _ => vec!["review-bot", "research-bot"],
                    }
                } else { Vec::new() };
                let updated = 1_794_657_600 - match id { 8 => 40, 9 => 720, 10 => 10_800, _ => 86_400 };
                serde_json::json!({
                    "id":id,"title":title,"updated_at":updated.to_string(),"project_id":project,"bot_ids":bot_ids,
                    "order":{"bucket":1,"position":position}
                })
            })
            .collect::<Vec<_>>();
            json(serde_json::json!({"chats":rows,"next":null,"revision":1}))
        }
        "/api/app/chat/runtime/load" => json(serde_json::json!({
            "chat_id":body["chat_id"],"agent_id":"Build","provider_id":"fixture",
            "model_id":"Example model","thinking_variant":"Low","access_scope":"read_only"
        })),
        "/api/agent/run/active" | "/api/app/runtime/default/load" => json(serde_json::Value::Null),
        "/api/conversations/transcript" => {
            let request = &body["request"];
            let chat = request["chat_id"].as_i64().unwrap();
            let (question, answer) = match chat {
                7 => ("Review the greeting function.",
                      "The function keeps its input unchanged and returns a greeting. A focused test should check the exact text.\n\n```rust\nassert_eq!(greeting(), \"Hello, Kanto!\");\n```"),
                8 => ("Review the Unicode test.", "The test keeps café and 世界 intact. No source files have been changed by this review."),
                9 => ("Keep these research notes.", "These notes belong to the research thread, not the greeting project's conversation."),
                _ => ("Outline the documentation.", "Describe the public greeting interface and its examples."),
            };
            let entries = if request["through"].as_i64() == Some(0) {
                Vec::new()
            } else {
                [question, answer].into_iter().enumerate().map(|(index, text)| {
                    serde_json::json!({"content_chars":text.chars().count(),"presentation_deferred":false,"tool_call_id":null,
                        "message":{"id":index+1,"chat_id":chat,"role":if index==0 {"user"} else {"assistant"},"content":text}})
                }).collect::<Vec<_>>()
            };
            let project = if chat == 9 {
                serde_json::Value::Null
            } else {
                let (record, label, path) = if chat == 10 {
                    (43, "Documentation", "/projects/docs")
                } else {
                    (42, "Greeting project", "/projects/hello-kanto")
                };
                serde_json::json!({"record":{"id":record,"title":label,"location":path},
                    "directory":{"id":"fixture-project","label":label,"path":path,"record_id":record}})
            };
            json(serde_json::json!({"entries":entries,"next_before":null,"project":project}))
        }
        "/api/projects/files/list" => json(serde_json::json!({"outcome":"page","page":{
            "target":body["request"]["target"],"revision":"11".repeat(32),
            "entries":[{"name":"greeting.rs","kind":"file"}],"next_cursor":null,"scan_truncated":false,
            "skipped_non_utf8":0,"skipped_unsafe_names":0
        }})),
        "/api/projects/editor/open" => json(
            serde_json::json!({"target":body["target"],"revision":"ab".repeat(32),
            "content":"pub fn greeting() -> &'static str {\n    \"Hello, Kanto!\"\n}\n"}),
        ),
        _ => (404, b"null".to_vec(), false),
    })
}

pub(super) fn await_text(app: &mut TuiApp, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        app.drain_runtime_events().unwrap();
        if screen(app, 186, 46).contains(text) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "navigation did not show {text}; status {}",
            app.selected().transcript.status
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

pub(super) fn fixture(daemon: &Loopback, runtime: &tokio::runtime::Runtime) -> TuiApp {
    let mut app = daemon.app(runtime);
    app.dispatch_intent(UiIntent::OpenChat(7)).unwrap();
    pump(&mut app, |app| app.selected().snapshot_loaded());
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    // Navigation opens on Chats; the next section is Bots.
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    await_text(&mut app, "Code reviewer");
    app
}

#[test]
fn navigation_toggle_preserves_the_real_composer_and_top_modal_precedence() {
    let mut app = app();
    paste(&mut app, "unsent café · 世界");
    app.selected_mut()
        .context
        .attachments
        .push("retained-input".into());
    app.selected_mut().context.project = ContextPin::Pinned("original-project".into());
    let id = app.selected_id();
    let address = &app.selected().editor as *const _;
    let revision = app.selected().editor.revision();
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let visible = screen(&mut app, 186, 46);
    assert!(visible.contains("Bots") && visible.contains("Projects") && visible.contains("Chats"));
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.revision(), revision);
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert_eq!(app.selected_id(), id);
    assert_eq!(app.selected().editor.text(), "unsent café · 世界");
    assert_eq!(app.selected().context.attachments, ["retained-input"]);
    assert_eq!(
        app.selected().context.project,
        ContextPin::Pinned("original-project".into())
    );
    key(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(
        app.selected().transcript.palette.is_open(),
        "sidebar shortcut cannot dismiss the top command picker"
    );
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(
        app.selected().editor.is_empty(),
        "Undo remains on the same actual composer"
    );
    assert!(!app.selected().transcript.cancel_requested);
}

#[test]
fn navigation_project_filters_real_chat_reads_without_retargeting_a_dirty_draft() {
    let daemon = daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    paste(&mut app, "keep this draft 👩‍💻");
    app.selected_mut().context.project = ContextPin::Pinned("original-project".into());
    let original = app.selected_id();
    let address = &app.selected().editor as *const _;
    let revision = app.selected().editor.revision();
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.sidebar
            .palette
            .rows()
            .iter()
            .any(|row| row.label == "Greeting project")
    });
    key(&mut app, KeyCode::Home, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    await_text(&mut app, "Unicode test review");
    assert_eq!(
        app.selected_id(),
        original,
        "browsing a project cannot materialize/retarget a chat"
    );
    assert_eq!(
        app.selected().context.project,
        ContextPin::Pinned("original-project".into())
    );
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.revision(), revision);
    let visible = screen(&mut app, 186, 46);
    assert!(visible.contains("Projects / Greeting project"));
    assert!(visible.contains("‹ Back"));
    assert_eq!(
        app.sidebar.group,
        kanto_contracts::conversations::browse::ChatGroup::Project(42)
    );
    assert!(
        !visible.contains("Project 42"),
        "display the captured project name, not its internal ID"
    );
    assert!(
        !visible.contains("history loaded"),
        "routine read success must not add footer noise"
    );
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected().chat_id() == 8 && app.selected().snapshot_loaded()
    });
    assert_eq!(
        app.selected().title(),
        "Unicode test review",
        "title comes from the exact scoped choice, not an ID label"
    );
    assert_eq!(
        app.sessions.get(original).unwrap().editor.text(),
        "keep this draft 👩‍💻"
    );
    assert_eq!(
        &app.sessions.get(original).unwrap().editor as *const _,
        address
    );
    key(&mut app, KeyCode::Backspace, KeyModifiers::CONTROL);
    pump(&mut app, |app| {
        app.sidebar
            .palette
            .rows()
            .iter()
            .any(|row| row.label == "Greeting project")
    });
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.sidebar
            .palette
            .rows()
            .iter()
            .any(|row| row.label == "Unicode test review")
    });
    assert_eq!(
        app.sidebar.group,
        kanto_contracts::conversations::browse::ChatGroup::Project(42)
    );
    let requests = daemon.requests.lock().unwrap();
    assert!(requests
        .iter()
        .any(|(route, body)| route == "/api/conversations/page"
            && body["request"]["group"] == serde_json::json!({"Project":42})));
    assert!(!requests.iter().any(|(route, _)| route.contains("/start")
        || route.contains("/save")
        || route.contains("/create")
        || route == "/api/projects/open"));
}

#[test]
fn rail_order_and_scoped_empty_bodies_at_terminal_sizes() {
    use crate::tui::palette::{PickerData, PickerReply};
    use kanto_contracts::conversations::browse::{ChatGroup, ChatPage};
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            for (scope, group, data, empty) in [
                (
                    PickerScope::Bots,
                    ChatGroup::All,
                    PickerData::Bots(vec![]),
                    "No bots yet.",
                ),
                (
                    PickerKind::Chats.into(),
                    ChatGroup::All,
                    PickerData::Chats(ChatPage::default()),
                    "No chats yet.",
                ),
                (
                    PickerKind::Chats.into(),
                    ChatGroup::Project(42),
                    PickerData::Chats(ChatPage::default()),
                    "No chats in this project yet.",
                ),
            ] {
                let mut app = app();
                app.state.no_color = no_color;
                app.open_sidebar(Some(scope)).unwrap();
                app.sidebar.group = group.clone();
                let mut context = app.picker_context(true);
                context.chat_group = group;
                let request = app
                    .sidebar
                    .palette
                    .open(scope, app.sidebar.owner.clone().unwrap(), context)
                    .unwrap();
                app.sidebar_completion(
                    PickerReply {
                        ticket: request.ticket,
                        result: Ok(data),
                    },
                    None,
                );
                let text = screen(&mut app, width, height);
                assert_eq!(text.matches(&app.machine_label).count(), 1);
                let order = ["New chat", "Search", "Bots", "Projects", "Chats"];
                let mut rest = text.as_str();
                for label in order {
                    rest = &rest[rest
                        .find(label)
                        .unwrap_or_else(|| panic!("missing {label}: {text}"))
                        + label.len()..];
                }
                assert!(!text.contains("Nothing here yet") && !text.contains("Search…"));
                assert!(!text.contains("Settings"));
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal::draw(&mut terminal, &mut app).unwrap();
                let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
                let g = crate::tui::sidebar::RailGeometry::calculate(rail);
                let buffer = terminal.backend().buffer();
                let body: String = (g.rows.y..g.rows.y + 3)
                    .flat_map(|y| {
                        (g.status.x..g.status.right()).map(move |x| buffer[(x, y)].symbol())
                    })
                    .collect::<String>()
                    .split_whitespace()
                    .collect();
                assert_eq!(body, empty.split_whitespace().collect::<String>());
                if no_color {
                    assert!(terminal
                        .backend()
                        .buffer()
                        .content
                        .iter()
                        .all(|cell| cell.fg == ratatui::style::Color::Reset
                            && cell.bg == ratatui::style::Color::Reset));
                }
                println!(
                    "rail {width}x{height} NO_COLOR={no_color} {empty}:\n{:?}",
                    terminal.backend().buffer()
                );
            }
        }
    }
}

#[test]
fn rail_actions_keep_the_retained_draft_and_ignore_the_old_settings_target() {
    use crate::tui::sidebar::RailGeometry;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    for (width, height) in [(80, 24), (160, 48)] {
        let mut app = app();
        app.open_chat(7).unwrap();
        paste(&mut app, "keep this draft");
        let original = app.selected_id();
        app.open_sidebar(None).unwrap();
        screen(&mut app, width, height);
        for _ in 0..3 {
            key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
        }
        assert_eq!(app.sidebar.action_focused, Some(1));
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.selected().transcript.palette.is_open());
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        screen(&mut app, width, height);
        let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
        let g = RailGeometry::calculate(rail);
        let click = |app: &mut TuiApp, column, row| {
            terminal::dispatch(
                app,
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                }),
            )
            .unwrap();
        };
        click(&mut app, g.help.right() - 1, g.help.y);
        assert!(!app.selected().transcript.settings.visible());
        click(&mut app, g.new_chat.x, g.new_chat.y);
        assert_ne!(app.selected_id(), original);
        assert_eq!(
            app.sessions.get(original).unwrap().editor.text(),
            "keep this draft"
        );
    }
}

#[test]
fn bot_sidebar_projects_latest_activity_and_opens_the_exact_group() {
    use crate::tui::sidebar::RailGeometry;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let daemon = daemon();
    let runtime = runtime();
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = fixture(&daemon, &runtime);
            app.state.no_color = no_color;
            assert_eq!(
                app.sidebar
                    .palette
                    .rows()
                    .iter()
                    .map(|row| row.label)
                    .collect::<Vec<_>>(),
                [
                    "Code reviewer",
                    "Research assistant",
                    "Documentation outline"
                ]
            );
            assert_eq!(app.sidebar.palette.rows()[0].detail, "Unicode test review");
            let reads = daemon.count("/api/conversations/transcript");
            screen(&mut app, width, height);
            let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
            let g = RailGeometry::calculate(rail);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    crate::tui::views::sidebar::draw_at(
                        frame,
                        rail,
                        &app.sidebar,
                        no_color,
                        true,
                        1_794_657_600,
                        &jiff::tz::TimeZone::UTC,
                    )
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
            println!("BOT SIDEBAR {width}x{height} NO_COLOR={no_color}\n{buffer:?}\nEND FRAME");
            assert_eq!(
                daemon.count("/api/conversations/transcript"),
                reads,
                "drawing never reads history"
            );
            terminal::dispatch(
                &mut app,
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: g.rows.x + 2,
                    row: g.rows.y + 5,
                    modifiers: KeyModifiers::NONE,
                }),
            )
            .unwrap();
            assert_eq!(
                app.selected().chat_id(),
                10,
                "the group's preview opens that exact chat"
            );
            pump(&mut app, |app| app.selected().snapshot_loaded());
        }
    }
}

#[test]
fn opening_an_unread_chat_marks_the_loaded_message_seen() {
    use kanto_frontend_shared::presentation::row_status::RowStatus;
    let mut seen = 1;
    let daemon = Loopback::new(move |route, body| match route {
        "/api/conversations/page" => {
            let chats = serde_json::json!([{"id":7,"title":"Reading list","updated_at":"100",
                "seen_through":seen,"last_message_id":2,"order":{"bucket":0,"position":0}}]);
            json(serde_json::json!({"chats":chats,"next":null,"revision":1}))
        }
        "/api/chats/7/read" => {
            seen = body["through"].as_i64().unwrap();
            json(serde_json::Value::Null)
        }
        "/api/conversations/transcript" if body["request"]["through"] != 0 => json(
            serde_json::json!({"entries":[entry(2,"assistant","The list is ready.")],"next_before":null}),
        ),
        "/api/conversations/transcript" => {
            json(serde_json::json!({"entries":[],"next_before":null}))
        }
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/agent/run/active" | "/api/app/chat/runtime/load" => json(serde_json::Value::Null),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_sidebar(None).unwrap();
    pump(&mut app, |app| !app.sidebar.palette.rows().is_empty());
    screen(&mut app, 120, 40);
    assert_eq!(app.sidebar.status_for(7), RowStatus::Done);
    app.open_chat(7).unwrap();
    pump(&mut app, |app| app.selected().snapshot_loaded());
    screen(&mut app, 120, 40);
    pump(&mut app, |_| daemon.count("/api/chats/7/read") == 1);
    app.refresh_sidebar().unwrap();
    pump(&mut app, |app| !app.sidebar.palette.rows().is_empty());
    screen(&mut app, 120, 40);
    assert_eq!(app.sidebar.status_for(7), RowStatus::Idle);
}

#[test]
fn bot_sidebar_uses_titles_and_run_status_without_reading_history() {
    use kanto_frontend_shared::presentation::row_status::RowStatus;
    use std::sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    };

    let stage = Arc::new(AtomicU8::new(0));
    let daemon_stage = Arc::clone(&stage);
    let daemon = Loopback::new(move |route, body| match route {
        "/api/bots/list" => json(serde_json::json!({"bots":[
            {"id":"empty","name":"Research assistant","icon":"S","instructions":"Read","agent_id":"research","provider":"fixture","model":"Example","thinking_variant":"low","created_at":0},
            {"id":"busy","name":"Code reviewer","icon":"R","instructions":"Review","agent_id":"review","provider":"fixture","model":"Example","thinking_variant":"low","created_at":0}
        ],"next":null})),
        "/api/attention/list" if daemon_stage.load(Ordering::Relaxed) == 1 => {
            json(serde_json::json!({"count":1,"rows":[{
                "event_id":"bot-ask:review","kind":{"kind":"bot_ask","ask_id":"review","run_id":"active",
                    "bot_name":"Code reviewer","action":"Review","scope":"commands"},
                "bot_id":"busy","chat_id":8,"since":0,"seen":false
            }]}))
        }
        "/api/attention/list" => json(serde_json::json!({"count":0,"rows":[]})),
        "/api/conversations/page" => {
            assert_eq!(body["request"]["group"], "BotThreads");
            json(serde_json::json!({
                "chats":[],
                "solo_threads":[{"id":8,"title":"Review thread","updated_at":"100","bot_ids":["busy"]}],
                "next":null,"revision":1
            }))
        }
        "/api/agent/run/active"
            if body["chat_id"] == 8 && daemon_stage.load(Ordering::Relaxed) < 2 =>
        {
            json(
                serde_json::json!({"run_id":"active","chat_id":8,"status":"running","mode":"build","snapshot_sequence":0,"transcript_message_id":0}),
            )
        }
        "/api/bots/thread" => json(match body["id"].as_str() {
            Some("busy") => serde_json::json!(8),
            _ => serde_json::Value::Null,
        }),
        "/api/runs/list" if daemon_stage.load(Ordering::Relaxed) < 2 => json(serde_json::json!({
            "runs":[{
                "run_id":"active","chat_id":8,"kind":"bot","title":"Review thread",
                "origin":{"type":"session"},"created_at":1,"status":"running","worker_count":0
            }],"next_before":null
        })),
        "/api/agent/run/active" | "/api/app/runtime/default/load" => json(serde_json::Value::Null),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_sidebar(Some(PickerScope::Bots)).unwrap();
    await_text(&mut app, "Working");
    assert_eq!(app.sidebar.status_for(8), RowStatus::Working);
    for (width, height) in [(80, 24), (160, 48)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal::draw(&mut terminal, &mut app).unwrap();
        let rail = app.sidebar.painted.as_ref().unwrap().geometry.rail.unwrap();
        let rows = crate::tui::sidebar::RailGeometry::calculate(rail).rows;
        let buffer = terminal.backend().buffer();
        assert!((rows.y..rows.bottom()).any(|y| {
            let line = (rows.x..rows.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>();
            line.trim() == "Working"
        }));
        println!(
            "BOT ACTIVE {width}x{height}\n{}\nEND FRAME",
            screen_rows(&mut app, width, height).join("\n")
        );
    }

    stage.store(1, Ordering::Relaxed);
    app.refresh_sidebar().unwrap();
    await_text(&mut app, "Needs your OK");
    assert_eq!(app.sidebar.status_for(8), RowStatus::Ask);
    assert_eq!(
        app.sidebar
            .palette
            .rows()
            .iter()
            .map(|row| row.detail)
            .collect::<Vec<_>>(),
        ["Review thread · Needs your OK", ""]
    );

    stage.store(2, Ordering::Relaxed);
    app.refresh_sidebar().unwrap();
    await_text(&mut app, "Review thread");
    assert_eq!(app.sidebar.status_for(8), RowStatus::Idle);
    let rows = app.sidebar.palette.rows();
    let reviewer = rows
        .iter()
        .find(|row| row.label == "Code reviewer")
        .unwrap();
    let empty = rows
        .iter()
        .find(|row| row.label == "Research assistant")
        .unwrap();
    assert_eq!(reviewer.detail, "Review thread");
    assert_eq!(empty.detail, "");
    assert_eq!(daemon.count("/api/conversations/transcript"), 0);
}

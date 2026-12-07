use super::*;
use kanto_contracts::bots::{BotAsk, BotAskAnswer, BotScope, ToolWaiting};

fn waiting_chat(app: &mut TuiApp) -> (RequestOwner, BotAsk) {
    let owner = app
        .sessions
        .begin_submission(
            app.selected_id(),
            "Refresh research/sources.json with this week’s papers, commit it and push.".into(),
        )
        .unwrap();
    started(app, &owner, 7);
    app.selected_mut()
        .set_title("Weekly sources refresh".into());
    let ask = BotAsk {
        id: "push".into(),
        bot_id: "research-companion".into(),
        run_id: app.selected().run().unwrap().ticket.run_id.clone(),
        chat_id: 7,
        call_id: Some("push-call".into()),
        scope: BotScope::Commands,
        action: "push to Research lab".into(),
        command: Some("git push origin sources-refresh".into()),
        command_truncated: Some(false),
        created_at: 2,
        answer: None,
    };
    (owner, ask)
}

fn update(app: &mut TuiApp, owner: &RequestOwner, sequence: i64, ask: &BotAsk) {
    observed(
        app,
        owner,
        sequence,
        AgentEvent::BotAskUpdated {
            ask: ask.clone(),
            waiting: ask.answer.is_none().then(|| ToolWaiting::BotAsk {
                ask_id: ask.id.clone(),
            }),
            outcome: ask.answer,
        },
    );
}

#[test]
fn dump_scenes_bot_ask_waits_on_one_row_and_uses_the_answer_from_the_run() {
    let daemon = Loopback::new(|path, _| match path {
        "/api/conversations/page" => json(serde_json::json!({
            "chats": [{"id": 7, "title": "Weekly sources refresh", "updated_at": "0",
                       "bot_ids": ["research-companion"], "order":{"bucket":0,"position":0}}],
            "next": null, "revision": 1
        })),
        "/api/attention/list" => json(serde_json::json!({
            "rows": [{"event_id": "bot-ask:push", "kind": {"kind": "bot_ask", "ask_id": "push",
                     "run_id": "run", "bot_name": "Research companion", "action": "push",
                     "command": "git push origin sources-refresh", "scope": "commands"},
                     "chat_id": 7, "since": 2, "seen": false}],
            "count": 1
        })),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let (owner, mut ask) = waiting_chat(&mut app);
    update(&mut app, &owner, 1, &ask);
    app.handle_command("/chats").unwrap();
    pump(&mut app, |app| !app.sidebar.palette.rows().is_empty());
    let wide = screen_rows(&mut app, 120, 40);
    assert!(wide
        .iter()
        .any(|row| row.contains("Weekly sources refresh") && row.trim_end().contains('!')));
    assert!(
        wide.iter()
            .any(|row| row.contains("Waiting for your OK")
                && row.contains("Alt+A Allow · Alt+D Deny"))
    );
    if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
        super::super::test_support::dump_frame(
            std::path::Path::new(&dir),
            "bot-ask-waiting",
            &mut app,
            120,
            40,
        );
    }
    app.close_sidebar();
    if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
        super::super::test_support::dump_frame(
            std::path::Path::new(&dir),
            "bot-ask-waiting",
            &mut app,
            80,
            24,
        );
    }
    ask.answer = Some(BotAskAnswer::Allowed);
    update(&mut app, &owner, 2, &ask);
    let allowed = screen(&mut app, 80, 24);
    assert!(allowed.contains("You allowed") && !allowed.contains("Alt+A Allow"));
    let mut other = BotAsk {
        id: "publish".into(),
        call_id: Some("publish-call".into()),
        answer: None,
        ..ask
    };
    update(&mut app, &owner, 3, &other);
    other.answer = Some(BotAskAnswer::DeniedByYou);
    update(&mut app, &owner, 4, &other);
    let denied = screen(&mut app, 80, 24);
    assert!(
        denied.contains("You denied")
            && denied.contains("Denied by you")
            && !denied.contains("Alt+A Allow")
    );
}

#[test]
fn dump_scenes_long_bot_ask_ellipsizes_before_the_full_hints() {
    let mut app = app();
    let (owner, mut ask) = waiting_chat(&mut app);
    let command = "git push origin refs/heads/research/weekly-source-refresh-v2";
    ask.command = Some(command.into());
    update(&mut app, &owner, 1, &ask);

    if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
        for (width, height) in [(120, 40), (80, 24)] {
            super::super::test_support::dump_frame(
                std::path::Path::new(&dir),
                "bot-ask-waiting-long",
                &mut app,
                width,
                height,
            );
        }
    }

    let narrow = screen_rows(&mut app, 80, 24);
    let detail = narrow
        .iter()
        .find_map(|row| {
            row.split_once("Alt+A Allow · Alt+D Deny")
                .filter(|(detail, _)| detail.contains("Waiting for your OK"))
                .map(|(detail, _)| detail)
        })
        .unwrap_or_else(|| panic!("Bot request row not found:\n{}", narrow.join("\n")));
    assert!(detail.contains("git push origin") && detail.trim_end().ends_with('…'));
    assert_eq!(narrow.join("\n").matches("Waiting for your OK").count(), 1);
    assert!(detail.len() - detail.trim_end().len() >= 2);

    assert!(screen_rows(&mut app, 120, 40)
        .iter()
        .any(|row| row.contains(command) && row.contains("Alt+A Allow · Alt+D Deny")));
}

#[test]
fn alt_keys_answer_the_oldest_wait_and_a_refused_send_replaces_the_hints_once() {
    let mut attempts = 0;
    let daemon = Loopback::new(move |path, _| match path {
        "/api/bots/asks/older" => {
            attempts += 1;
            if attempts == 1 {
                (403, b"null".to_vec(), false)
            } else {
                json(serde_json::Value::Null)
            }
        }
        "/api/bots/asks/push" => json(serde_json::Value::Null),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let (owner, mut ask) = waiting_chat(&mut app);
    let mut older = BotAsk {
        id: "older".into(),
        call_id: None,
        created_at: 1,
        ..ask.clone()
    };
    update(&mut app, &owner, 1, &ask);
    older.command = Some("older command".into());
    update(&mut app, &owner, 2, &older);
    let actionable = screen_rows(&mut app, 120, 40)
        .into_iter()
        .filter(|row| row.contains("Alt+A Allow · Alt+D Deny"))
        .collect::<Vec<_>>();
    assert_eq!(actionable.len(), 1);
    assert!(actionable[0].contains("older command"));

    key(&mut app, KeyCode::Char('a'), KeyModifiers::ALT);
    sidebar::await_text(&mut app, "Couldn't answer the request.");
    assert!(screen(&mut app, 80, 24).contains("Alt+A Allow · Alt+D Deny"));
    key(&mut app, KeyCode::Char('a'), KeyModifiers::ALT);
    pump(&mut app, |_| daemon.count("/api/bots/asks/older") == 2);
    assert!(screen(&mut app, 80, 24).contains("Waiting for your OK"));
    older.answer = Some(BotAskAnswer::Allowed);
    update(&mut app, &owner, 3, &older);

    key(&mut app, KeyCode::Char('d'), KeyModifiers::ALT);
    pump(&mut app, |_| daemon.count("/api/bots/asks/push") == 1);
    ask.answer = Some(BotAskAnswer::DeniedByYou);
    update(&mut app, &owner, 4, &ask);
    key(&mut app, KeyCode::Char('a'), KeyModifiers::ALT);
    key(&mut app, KeyCode::Char('d'), KeyModifiers::ALT);
    assert_eq!(app.selected().transcript.transcript.pending_bot_ask(), None);
    let requests = daemon.requests.lock().unwrap();
    let answers: Vec<_> = requests
        .iter()
        .filter_map(|(path, body)| {
            Some((
                path.strip_prefix("/api/bots/asks/")?,
                body["allow"].as_bool().unwrap(),
            ))
        })
        .collect();
    assert_eq!(answers, [("older", true), ("older", true), ("push", false)]);
}

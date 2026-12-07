use super::*;
use ratatui::{backend::TestBackend, Terminal};
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[tokio::test]
async fn stop_is_deliberate_bound_and_does_not_retarget_after_identity_change() {
    let fixture = fixture();
    let (_, mut pane) = loaded(fixture.clone()).await;
    pane.selected = pane
        .rows()
        .iter()
        .position(|(id, _, _)| id == "child")
        .unwrap();
    assert!(pane.handle_key(key(KeyCode::Char('s'))).is_none());
    assert!(pane.stop_confirmation.is_some());
    assert!(fixture.stops.borrow().is_empty());
    let mut repeat = key(KeyCode::Char('y'));
    repeat.kind = KeyEventKind::Repeat;
    assert!(pane.handle_key(repeat).is_none());
    assert!(pane.stop_confirmation.is_some());
    pane.nodes
        .get_mut("child")
        .unwrap()
        .worker
        .as_mut()
        .unwrap()
        .chat_id = 99;
    assert!(pane.handle_key(key(KeyCode::Char('y'))).is_none());
    assert!(pane.error.as_deref().unwrap().contains("worker changed"));
    assert!(fixture.stops.borrow().is_empty());
    pane.handle_key(key(KeyCode::Char('s')));
    assert!(
        matches!(pane.handle_key(key(KeyCode::Char('y'))), Some(SubagentIntent::Stop(id)) if id == "child")
    );
    assert!(pane.stop_confirmation.is_none());
    pane.handle_key(key(KeyCode::Char('s')));
    pane.handle_key(key(KeyCode::Esc));
    assert!(pane.stop_confirmation.is_none());
}

#[tokio::test]
async fn public_output_is_feed_scoped_exact_duplicate_safe_and_not_invented_from_snapshot() {
    let fixture = fixture();
    let (session, mut pane) = loaded(fixture.clone()).await;
    assert!(pane.nodes["child"].projection.messages.is_empty());
    let completion = execute(pane.begin_updates("child").unwrap()).await;
    let mut feed = pane.accept(&session, completion).unwrap().unwrap();
    let text = "  answer 界\n\tend\u{1b}[2J";
    push(
        &fixture,
        1,
        AgentEvent::AssistantDelta { text: text.into() },
    );
    push(
        &fixture,
        1,
        AgentEvent::AssistantDelta {
            text: "duplicate".into(),
        },
    );
    push(
        &fixture,
        2,
        AgentEvent::ThinkingDelta {
            text: "received reasoning\n".into(),
        },
    );
    assert!(pane.accept_update(&session, feed.next().await).unwrap());
    // This in-memory event source bypasses wire validation. The projection
    // still must not apply the duplicate or advance its cursor.
    assert!(!pane.accept_update(&session, feed.next().await).unwrap());
    assert_eq!(pane.nodes["child"].cursor, 1);
    assert_eq!(
        pane.nodes["child"].projection.messages[0].role,
        MessageRole::Assistant
    );
    assert_eq!(pane.nodes["child"].projection.messages[0].content, text);
    assert!(pane.accept_update(&session, feed.next().await).unwrap());
    assert_eq!(pane.nodes["child"].projection.messages[0].content, text);
    assert_eq!(
        pane.nodes["child"].projection.messages[1].role,
        MessageRole::Thinking
    );
    assert_eq!(
        pane.nodes["child"].projection.messages[1].content,
        "received reasoning\n"
    );
    assert!(pane.nodes["root"].projection.messages.is_empty());
    assert!(pane.detail_source("child").unwrap().contains(text));
    assert!(pane.visible_source("child").contains("received reasoning"));
    assert!(pane.nodes["child"].ending.is_none());
}

#[tokio::test]
async fn refresh_and_new_child_events_keep_selection_on_the_same_worker() {
    let fixture = fixture();
    let (session, mut pane) = loaded(fixture.clone()).await;
    pane.selected = 1;
    assert_eq!(pane.rows()[pane.selected].0, "child");
    fixture
        .tree
        .borrow_mut()
        .workers
        .push(worker("aaa", Some("root"), 10));
    let completion = execute(pane.begin_refresh()).await;
    pane.accept(&session, completion).unwrap();
    assert_eq!(pane.rows()[pane.selected].0, "child");
    let completion = execute(pane.begin_updates("root").unwrap()).await;
    let mut feed = pane.accept(&session, completion).unwrap().unwrap();
    push(
        &fixture,
        1,
        AgentEvent::ChildRunStarted {
            run_id: "aab".into(),
            agent_id: "agent".into(),
            agent_name: "Vega".into(),
            task: "Check the sources".into(),
            depth: 1,
        },
    );
    pane.accept_update(&session, feed.next().await).unwrap();
    assert_eq!(pane.rows()[pane.selected].0, "child");
}

#[tokio::test]
async fn wide_tree_has_separate_details_and_tiny_views_keep_stop_uncertainty_quiet() {
    let (_, mut pane) = loaded(fixture()).await;
    pane.selected = 1;
    let mut terminal = Terminal::new(TestBackend::new(120, 15)).unwrap();
    terminal
        .draw(|frame| render(frame, frame.area(), &pane, true, true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(38, 5)].symbol(), "│");
    assert!(buffer
        .content()
        .iter()
        .any(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)));
    let text = buffer
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(text.contains("real assignment"));
    assert!(!text.contains("cursor="));
    pane.nodes.get_mut("child").unwrap().stop = Some(StopState::Unknown("lost reply".into()));
    for (width, height) in [(1, 1), (8, 2), (31, 8)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render(frame, frame.area(), &pane, true, true))
            .unwrap();
        let buffer = terminal.backend().buffer();
        if width == 31 {
            let text = crate::tui::test_support::visible_cells(buffer);
            assert!(text.contains("作者"));
            assert!(text.contains("The worker may not have stoppe…"));
        }
        for cell in buffer.content() {
            assert_eq!(cell.fg, ratatui::style::Color::Reset);
            assert_eq!(cell.bg, ratatui::style::Color::Reset);
        }
    }
    pane.handle_key(key(KeyCode::Char('v')));
    assert!(pane.diagnostics);
    assert_eq!(pane.detail_run.as_deref(), Some("child"));
    assert!(!pane.visible_source("child").contains("lost reply"));
    assert!(pane.visible_source("child").contains("real assignment"));
    pane.handle_key(key(KeyCode::End));
    assert!(pane.detail_top > 0);
}

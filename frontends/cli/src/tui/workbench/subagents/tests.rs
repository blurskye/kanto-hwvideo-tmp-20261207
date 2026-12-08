use super::view::{cells, safe};
use super::*;
mod approved;
use kanto_client::connection::{GoalConnection, ResourceContext};
use kanto_contracts::{
    conversations::ChatGoal,
    runs::{RunLifecycleState, RunPhase},
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
#[derive(Clone)]
struct Fixture {
    tree: Rc<RefCell<WorkerTree>>,
    tree_error: Rc<RefCell<Option<ClientError>>>,
    inspections: Rc<RefCell<BTreeMap<String, AgentRunInspection>>>,
    events: Rc<RefCell<VecDeque<Result<Option<SequencedAgentEvent>, ClientError>>>>,
    stops: Rc<RefCell<Vec<String>>>,
    stop_result: Result<(), ClientError>,
    subscriptions: Rc<RefCell<Vec<(String, i64)>>>,
}
struct Events(Rc<RefCell<VecDeque<Result<Option<SequencedAgentEvent>, ClientError>>>>);
impl RunEvents for Events {
    async fn next(&mut self) -> Result<Option<SequencedAgentEvent>, ClientError> {
        self.0.borrow_mut().pop_front().unwrap_or(Ok(None))
    }
}
impl GoalConnection for Fixture {
    async fn goal(&self, _: i64) -> Result<ChatGoal, ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn create_goal(&self, _: String) -> Result<ChatGoal, ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn save_goal(&self, _: i64, _: u64, _: Option<String>) -> Result<ChatGoal, ClientError> {
        Err(ClientError::Incompatible)
    }
}
impl RuntimeConnection for Fixture {
    type Events = Events;
    async fn workers(&self, _: i64) -> Result<WorkerTree, ClientError> {
        if let Some(error) = self.tree_error.borrow().clone() {
            return Err(error);
        }
        Ok(self.tree.borrow().clone())
    }
    async fn inspect_run(&self, id: &str) -> Result<Option<AgentRunInspection>, ClientError> {
        Ok(self.inspections.borrow().get(id).cloned())
    }
    async fn cancel_run(&self, id: &str) -> Result<(), ClientError> {
        self.stops.borrow_mut().push(id.into());
        self.stop_result.clone()
    }
    async fn subscribe_run(&self, id: &str, after: i64) -> Result<Events, ClientError> {
        self.subscriptions.borrow_mut().push((id.into(), after));
        Ok(Events(self.events.clone()))
    }
}
fn worker(id: &str, parent: Option<&str>, chat: i64) -> Worker {
    Worker {
        run_id: id.into(),
        root_run_id: parent.unwrap_or(id).into(),
        chat_id: chat,
        parent_run_id: parent.map(str::to_owned),
        depth: if parent.is_some() { 1 } else { 0 },
        agent_id: Some("agent".into()),
        name: "作者".into(),
        bot_id: None,
        provider_id: None,
        model_id: None,
        status: RunLifecycleState::Running,
        phase: RunPhase::Provider,
        created_at: None,
        started_at: None,
        ended_at: None,
        assignment: "real assignment".into(),
        assignment_truncated: false,
        error: None,
    }
}
fn inspection(id: &str, parent: Option<&str>, chat: i64) -> AgentRunInspection {
    AgentRunInspection {
        run_id: id.into(),
        chat_id: chat,
        status: RunLifecycleState::Running,
        phase: RunPhase::Provider,
        parent_run_id: parent.map(str::to_owned),
        root_run_id: "root".into(),
        depth: if parent.is_some() { 1 } else { 0 },
        attempt: 1,
        last_sequence: 0,
        settled_through: None,
        elapsed_ms: None,
        latest_continuation_run_id: None,
        usage_limit: None,
        bot_id: None,
    }
}
fn fixture() -> Fixture {
    Fixture {
        tree_error: Rc::default(),
        tree: Rc::new(RefCell::new(WorkerTree {
            root_run_id: Some("root".into()),
            root_chat_id: Some(7),
            workers: vec![worker("root", None, 7), worker("child", Some("root"), 8)],
            more: false,
        })),
        inspections: Rc::new(RefCell::new(BTreeMap::from([
            ("root".into(), inspection("root", None, 7)),
            ("child".into(), inspection("child", Some("root"), 8)),
        ]))),
        events: Rc::new(RefCell::new(VecDeque::new())),
        stops: Rc::new(RefCell::new(Vec::new())),
        stop_result: Ok(()),
        subscriptions: Rc::new(RefCell::new(Vec::new())),
    }
}
fn session(fixture: Fixture) -> ClientSession<Fixture> {
    ClientSession::new(
        fixture,
        ResourceContext {
            runtime_id: "runtime".into(),
            principal_id: "principal".into(),
            project_directory_id: Some("project".into()),
        },
    )
}
async fn loaded(fixture: Fixture) -> (ClientSession<Fixture>, SubagentsPane<Fixture>) {
    let session = session(fixture);
    let mut pane = SubagentsPane::new(session.clone(), 7, Some("root".into())).unwrap();
    let completion = execute(pane.begin_refresh()).await;
    pane.accept(&session, completion).unwrap();
    (session, pane)
}
#[tokio::test]
async fn task_and_done_lead_rows_at_terminal_sizes_without_color() {
    use ratatui::{backend::TestBackend, Terminal};
    let fixture = fixture();
    fixture.tree.borrow_mut().workers[1].status = RunLifecycleState::Completed;
    let (_, mut pane) = loaded(fixture.clone()).await;
    pane.selected = 1;
    for (width, height, no_color) in [
        (80, 24, false),
        (160, 48, false),
        (80, 24, true),
        (160, 48, true),
    ] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render(frame, frame.area(), &pane, true, no_color))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        assert!(rows[1].contains("✓ 作") && rows[1].contains("者"));
        assert!(!rows[1].contains("0:00"));
        if no_color {
            assert!(buffer
                .content()
                .iter()
                .all(|cell| cell.fg == ratatui::style::Color::Reset
                    && cell.bg == ratatui::style::Color::Reset));
            assert!(buffer[(0, 1)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED));
        }
        println!(
            "TestBackend {width}x{height} NO_COLOR={no_color}\n{}",
            rows.join("\n")
        );
    }
}

#[tokio::test]
async fn roster_uses_start_and_end_times_and_keeps_completed_elapsed_after_reload() {
    let fixture = fixture();
    {
        let mut tree = fixture.tree.borrow_mut();
        let child = &mut tree.workers[1];
        child.created_at = Some(80);
        child.started_at = Some(100);
    }
    let (session, mut pane) = loaded(fixture.clone()).await;
    assert_eq!(
        view::elapsed(&pane.nodes["child"], 165).as_deref(),
        Some("1:05")
    );
    assert_eq!(view::elapsed(&pane.nodes["root"], 165), None);

    let completion = execute(pane.begin_updates("child").unwrap()).await;
    let mut feed = pane.accept(&session, completion).unwrap().unwrap();
    push(&fixture, 1, AgentEvent::RunCompleted);
    pane.accept_update(&session, feed.next().await).unwrap();

    {
        let mut tree = fixture.tree.borrow_mut();
        let child = &mut tree.workers[1];
        child.ended_at = Some(3765);
        child.status = RunLifecycleState::Completed;
    }
    let completion = execute(pane.begin_refresh()).await;
    pane.accept(&session, completion).unwrap();
    assert_eq!(
        view::elapsed(&pane.nodes["child"], 4000).as_deref(),
        Some("1:01:05")
    );
    let (_, reloaded) = loaded(fixture.clone()).await;
    assert_eq!(
        view::elapsed(&reloaded.nodes["child"], 9000),
        view::elapsed(&pane.nodes["child"], 4000)
    );
    assert_eq!(view::status(&reloaded.nodes["child"]), "Done");
    for (width, height) in [(80, 24), (160, 48)] {
        for current in [&pane, &reloaded] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| render(frame, frame.area(), current, true, true))
                .unwrap();
            let row = (0..width)
                .map(|x| terminal.backend().buffer()[(x, 1)].symbol())
                .collect::<String>();
            assert!(row.contains("✓") && row.contains("1:01:05"));
            println!("Completed TestBackend {width}x{height} NO_COLOR=true\n{row}");
        }
    }
    fixture.tree.borrow_mut().workers[1].ended_at = None;
    let (_, missing_end) = loaded(fixture.clone()).await;
    assert_eq!(view::elapsed(&missing_end.nodes["child"], 9000), None);
}

#[tokio::test]
async fn chat_scoped_pane_advances_roots_and_rejects_old_reads() {
    let fixture = fixture();
    let session = session(fixture.clone());
    let mut pane = SubagentsPane::new(session.clone(), 7, None).unwrap();
    let reply = execute(pane.begin_refresh()).await;
    pane.accept(&session, reply).unwrap();
    let old_read = execute(pane.begin_inspect("child").unwrap().unwrap()).await;
    *fixture.tree.borrow_mut() = WorkerTree {
        root_run_id: Some("next".into()),
        root_chat_id: Some(7),
        workers: vec![
            worker("next", None, 7),
            worker("next-child", Some("next"), 9),
        ],
        more: false,
    };
    let reply = execute(pane.begin_refresh()).await;
    pane.accept(&session, reply).unwrap();
    assert_eq!(pane.root_run_id.as_deref(), Some("next"));
    assert!(pane.nodes.contains_key("next-child"));
    assert!(!pane.nodes.contains_key("child"));
    assert!(pane.accept(&session, old_read).is_err());
    assert!(pane.begin_inspect("next-child").is_ok());
}

fn push(fixture: &Fixture, sequence: i64, event: AgentEvent) {
    fixture
        .events
        .borrow_mut()
        .push_back(Ok(Some(SequencedAgentEvent { sequence, event })));
}
#[tokio::test]
async fn a_chat_pane_follows_its_next_root_and_keeps_old_stop_replies() {
    let fixture = fixture();
    let session = session(fixture.clone());
    let mut pane = SubagentsPane::new(session.clone(), 7, None).unwrap();
    let reply = execute(pane.begin_refresh()).await;
    pane.accept(&session, reply).unwrap();
    let old_inspection = execute(pane.begin_inspect("child").unwrap().unwrap()).await;
    let old_stop = execute(pane.begin_stop("child").unwrap()).await;
    *fixture.tree.borrow_mut() = WorkerTree {
        root_run_id: Some("next".into()),
        root_chat_id: Some(7),
        workers: vec![
            worker("next", None, 7),
            worker("next-child", Some("next"), 9),
        ],
        more: false,
    };
    let reply = execute(pane.begin_refresh()).await;
    pane.accept(&session, reply).unwrap();
    assert_eq!(pane.root_run_id.as_deref(), Some("next"));
    assert!(pane.nodes.contains_key("next-child"));
    assert!(matches!(
        pane.accept(&session, old_inspection),
        Err(ClientError::StaleContext)
    ));
    pane.accept(&session, old_stop).unwrap();
    assert_eq!(pane.nodes["child"].stop, Some(StopState::Received));
    let mut next_inspection = inspection("next-child", Some("next"), 9);
    next_inspection.root_run_id = "next".into();
    fixture
        .inspections
        .borrow_mut()
        .insert("next-child".into(), next_inspection);
    let stop = execute(pane.begin_stop("next-child").unwrap()).await;
    pane.accept(&session, stop).unwrap();
    assert_eq!(*fixture.stops.borrow(), vec!["child", "next-child"]);
}

#[tokio::test]
async fn previous_turn_worker_can_be_opened_followed_and_stopped() {
    let fixture = fixture();
    {
        let mut tree = fixture.tree.borrow_mut();
        tree.root_run_id = Some("next".into());
        tree.workers = vec![worker("next", None, 7), worker("child", Some("root"), 8)];
    }
    let session = session(fixture.clone());
    let mut pane = SubagentsPane::new(session.clone(), 7, None).unwrap();
    let completion = execute(pane.begin_refresh()).await;
    pane.accept(&session, completion).unwrap();

    let open = pane.begin_inspect("child").unwrap().unwrap();
    assert_eq!(pane.detail_run.as_deref(), Some("child"));
    let mut feed = pane.accept(&session, execute(open).await).unwrap().unwrap();
    push(
        &fixture,
        1,
        AgentEvent::AssistantDelta {
            text: "Older answer".into(),
        },
    );
    assert!(pane.accept_update(&session, feed.next().await).unwrap());
    assert!(pane
        .detail_source("child")
        .unwrap()
        .contains("Older answer"));

    let stop = pane.begin_stop("child").unwrap();
    pane.accept(&session, execute(stop).await).unwrap();
    assert_eq!(*fixture.stops.borrow(), ["child"]);
}

#[tokio::test]
async fn a_b_a_and_same_labels_new_owner_reject_snapshot_stop_and_events() {
    let fixture = fixture();
    let (a, mut pane) = loaded(fixture.clone()).await;
    let completion = execute(pane.begin_refresh()).await;
    let returned_a = session(fixture.clone());
    assert!(matches!(
        pane.accept(&returned_a, completion),
        Err(ClientError::StaleContext)
    ));
    let completion = execute(pane.begin_stop("child").unwrap()).await;
    assert!(matches!(
        pane.accept(&returned_a, completion),
        Err(ClientError::StaleContext)
    ));
    assert!(matches!(
        pane.nodes["child"].stop,
        Some(StopState::Pending(_))
    ));
    let completion = execute(pane.begin_updates("root").unwrap()).await;
    let mut feed = pane.accept(&a, completion).unwrap().unwrap();
    push(&fixture, 1, AgentEvent::RunCompleted);
    assert_eq!(
        pane.accept_update(&returned_a, feed.next().await),
        Err(ClientError::StaleContext)
    );
    assert_eq!(pane.nodes["root"].cursor, 0);
    let mut other_owner = SubagentsPane::new(a.clone(), 7, Some("root".into())).unwrap();
    other_owner.nodes = pane.nodes.clone();
    other_owner.feeds = pane.feeds.clone();
    push(&fixture, 1, AgentEvent::Done);
    assert_eq!(
        other_owner.accept_update(&a, feed.next().await),
        Err(ClientError::StaleContext)
    );
}
#[tokio::test]
async fn done_and_child_report_are_not_child_or_root_success_and_unknown_children_survive() {
    let fixture = fixture();
    let (session, mut pane) = loaded(fixture.clone()).await;
    let completion = execute(pane.begin_updates("root").unwrap()).await;
    let mut feed = pane.accept(&session, completion).unwrap().unwrap();
    push(
        &fixture,
        1,
        AgentEvent::ChildRunStarted {
            run_id: "unknown".into(),
            agent_id: "worker".into(),
            agent_name: "Vega".into(),
            task: "Check the sources".into(),
            depth: 1,
        },
    );
    push(
        &fixture,
        2,
        AgentEvent::ChildRunCompleted {
            run_id: "unknown".into(),
            agent_id: "worker".into(),
            ok: true,
            summary: "actual report 界".into(),
        },
    );
    push(&fixture, 3, AgentEvent::Done);
    for _ in 0..3 {
        assert!(pane.accept_update(&session, feed.next().await).unwrap());
    }
    assert_eq!(pane.nodes["unknown"].parent_run_id.as_deref(), Some("root"));
    assert!(pane.nodes["unknown"].worker.is_none());
    assert_eq!(
        view::row_label(&pane.nodes["unknown"]),
        "Vega · Check the sources"
    );
    assert_eq!(
        view::row_label(&pane.nodes["child"]),
        "作者 · real assignment",
    );
    assert!(pane.nodes["unknown"].ending.is_none());
    assert!(pane.nodes["root"].ending.is_none());
    assert!(pane
        .detail_source("root")
        .unwrap()
        .contains("actual report 界"));
    fixture.tree.borrow_mut().workers = vec![worker("root", None, 7)];
    fixture.tree.borrow_mut().more = true;
    let completion = execute(pane.begin_refresh()).await;
    pane.accept(&session, completion).unwrap();
    assert!(pane.nodes.contains_key("unknown"));
    assert!(pane.nodes.contains_key("child"));
    assert!(pane.more);
    assert!(matches!(
        pane.begin_stop("unknown"),
        Err(ClientError::StaleContext)
    ));
}
#[tokio::test]
async fn selected_child_chat_and_unknown_child_inspection_keep_the_actual_root_and_chat_ids() {
    let fixture = fixture();
    let session = session(fixture.clone());
    let mut pane = SubagentsPane::new(session.clone(), 8, Some("root".into())).unwrap();
    let completion = execute(pane.begin_refresh()).await;
    pane.accept(&session, completion).unwrap();
    assert_eq!(pane.nodes["root"].worker.as_ref().unwrap().chat_id, 7);
    assert_eq!(pane.nodes["child"].worker.as_ref().unwrap().chat_id, 8);
    pane.nodes.insert(
        "unknown".into(),
        node("unknown".into(), Some("root".into()), "root".into()),
    );
    fixture
        .inspections
        .borrow_mut()
        .insert("unknown".into(), inspection("unknown", Some("root"), 9));
    let completion = execute(pane.begin_inspect("unknown").unwrap().unwrap()).await;
    pane.accept(&session, completion).unwrap();
    assert_eq!(
        pane.nodes["unknown"].inspection.as_ref().unwrap().chat_id,
        9
    );
    assert_eq!(pane.nodes["unknown"].parent_run_id.as_deref(), Some("root"));
}
#[tokio::test]
async fn actual_parent_identity_is_checked_before_updates_or_stop_effect() {
    let fixture = fixture();
    let (session, mut pane) = loaded(fixture.clone()).await;
    fixture
        .inspections
        .borrow_mut()
        .get_mut("child")
        .unwrap()
        .parent_run_id = Some("wrong".into());
    let completion = execute(pane.begin_stop("child").unwrap()).await;
    pane.accept(&session, completion).unwrap();
    assert!(matches!(
        pane.nodes["child"].stop,
        Some(StopState::Failed(_))
    ));
    assert!(pane.begin_stop("child").is_ok());
    assert!(fixture.stops.borrow().is_empty());
    let completion = execute(pane.begin_updates("child").unwrap()).await;
    assert!(matches!(
        pane.accept(&session, completion),
        Err(ClientError::InvalidResponse)
    ));
    assert!(fixture.subscriptions.borrow().is_empty());
}
#[tokio::test]
async fn refused_or_unknown_stop_is_local_and_does_not_claim_an_ending() {
    for (result, notice) in [
        (
            Err(ClientError::Refused {
                status: 422,
                message: "PRIVATE STOP REJECTION".into(),
            }),
            Some("Couldn't stop the worker."),
        ),
        (
            Err(ClientError::Offline),
            Some("The worker may not have stopped."),
        ),
        (Ok(()), None),
    ] {
        let mut fixture = fixture();
        fixture.stop_result = result.clone();
        let (session, mut pane) = loaded(fixture.clone()).await;
        let completion = execute(pane.begin_stop("child").unwrap()).await;
        pane.accept(&session, completion).unwrap();
        assert_eq!(
            pane.nodes["child"].worker.as_ref().unwrap().status,
            RunLifecycleState::Running
        );
        assert!(pane.nodes["child"].ending.is_none());
        match result {
            Err(ClientError::Refused { .. }) => assert!(matches!(
                pane.nodes["child"].stop,
                Some(StopState::Failed(_))
            )),
            Err(_) => {
                assert!(matches!(
                    pane.nodes["child"].stop,
                    Some(StopState::Unknown(_))
                ));
            }
            Ok(()) => {
                assert_eq!(pane.nodes["child"].stop, Some(StopState::Received));
                assert!(matches!(
                    pane.begin_stop("child"),
                    Err(ClientError::Conflict)
                ));
            }
        }
        pane.detail_run = Some("child".into());
        pane.diagnostics = true;
        let screen = rendered(&pane);
        if let Some(notice) = notice {
            assert_eq!(screen.matches(notice).count(), 1);
        }
        if matches!(result, Err(ClientError::Refused { .. })) {
            use ratatui::{backend::TestBackend, Terminal};
            let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
            terminal
                .draw(|frame| render(frame, frame.area(), &pane, true, true))
                .unwrap();
            let shown = crate::tui::test_support::visible_cells(terminal.backend().buffer());
            assert!(shown.contains("Couldn't stop the worker."));
        }
        assert!(!screen.contains("PRIVATE STOP REJECTION"));
        assert!(!screen.contains("Can't reach Kanto"));
        assert!(pane
            .detail_source("child")
            .unwrap()
            .contains("real assignment"));
        assert_eq!(*fixture.stops.borrow(), ["child"]);
        let lost_reply = matches!(result, Err(ClientError::Offline));
        if lost_reply {
            assert!(pane
                .handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE))
                .is_none());
            assert!(matches!(
                pane.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
                Some(SubagentIntent::Stop(id)) if id == "child"
            ));
            let retry = execute(pane.begin_stop("child").unwrap()).await;
            pane.accept(&session, retry).unwrap();
            assert_eq!(*fixture.stops.borrow(), ["child", "child"]);
        }
        let mut terminal = inspection("child", Some("root"), 8);
        terminal.status = RunLifecycleState::Completed;
        fixture
            .inspections
            .borrow_mut()
            .insert("child".into(), terminal);
        let completion = if lost_reply {
            execute(pane.begin_stop("child").unwrap()).await
        } else {
            execute(pane.begin_inspect("child").unwrap().unwrap()).await
        };
        pane.accept(&session, completion).unwrap();
        assert!(pane.nodes["child"].stop.is_none());
        assert_eq!(fixture.stops.borrow().len(), if lost_reply { 2 } else { 1 });
        if let Some(notice) = notice {
            assert!(!rendered(&pane).contains(notice));
        }
        pane.nodes.remove("root");
        assert!(pane.can_retire());
    }
}
fn rendered(pane: &SubagentsPane<Fixture>) -> String {
    let mut screen = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    screen
        .draw(|frame| render(frame, frame.area(), pane, true, false))
        .unwrap();
    crate::tui::test_support::visible_cells(screen.backend().buffer())
}

#[tokio::test]
async fn snapshot_then_sequenced_updates_gap_reconnect_and_eof_keep_terminal_truth() {
    let fixture = fixture();
    let (session, mut pane) = loaded(fixture.clone()).await;
    let completion = execute(pane.begin_updates("root").unwrap()).await;
    let mut feed = pane.accept(&session, completion).unwrap().unwrap();
    push(
        &fixture,
        1,
        AgentEvent::ChildRunCompleted {
            run_id: "child".into(),
            agent_id: "worker".into(),
            ok: true,
            summary: "Kept report".into(),
        },
    );
    pane.accept_update(&session, feed.next().await).unwrap();
    *fixture.tree_error.borrow_mut() = Some(ClientError::Refused {
        status: 403,
        message: "PRIVATE TREE REJECTION".into(),
    });
    let completion = execute(pane.begin_refresh()).await;
    assert!(pane.accept(&session, completion).is_err());
    assert!(pane.nodes["child"].worker.is_some());
    assert!(pane.detail_source("root").unwrap().contains("Kept report"));
    assert!(!rendered(&pane).contains("PRIVATE TREE REJECTION"));
    fixture
        .events
        .borrow_mut()
        .push_back(Err(ClientError::Offline));
    assert_eq!(
        pane.accept_update(&session, feed.next().await),
        Err(ClientError::Offline)
    );
    assert!(!rendered(&pane).contains("Can't reach Kanto"));
    push(&fixture, 3, AgentEvent::Done);
    assert_eq!(
        pane.accept_update(&session, feed.next().await),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(pane.nodes["root"].cursor, 1);
    let root = fixture
        .inspections
        .borrow_mut()
        .get_mut("root")
        .unwrap()
        .clone();
    fixture.inspections.borrow_mut().insert(
        "root".into(),
        AgentRunInspection {
            last_sequence: 1,
            ..root
        },
    );
    let completion = execute(pane.begin_updates("root").unwrap()).await;
    let mut reconnected = pane.accept(&session, completion).unwrap().unwrap();
    assert_eq!(
        fixture.subscriptions.borrow().last().unwrap(),
        &("root".into(), 1)
    );
    push(&fixture, 2, AgentEvent::RunCompleted);
    assert_eq!(
        pane.accept_update(&session, feed.next().await),
        Err(ClientError::StaleContext)
    );
    // The cancelled old reader must leave the queued frame for the new reader.
    pane.accept_update(&session, reconnected.next().await)
        .unwrap();
    pane.accept_update(&session, reconnected.next().await)
        .unwrap(); // EOF
    assert_eq!(pane.nodes["root"].ending, Some(RunEnding::Completed));
    assert_eq!(pane.nodes["root"].cursor, 2);
    assert!(pane.detail_source("root").unwrap().contains("Kept report"));
}
#[test]
fn hierarchy_keeps_orphans_and_full_report_source_is_navigable() {
    let mut pane = SubagentsPane::new(session(fixture()), 7, Some("root".into())).unwrap();
    pane.install_tree(WorkerTree {
        root_run_id: Some("root".into()),
        root_chat_id: Some(7),
        workers: vec![
            worker("root", None, 7),
            worker("orphan", Some("outside-page"), 9),
        ],
        more: true,
    })
    .unwrap();
    assert!(pane
        .rows()
        .iter()
        .any(|(id, _, outside)| id == "orphan" && *outside));
    let report = (0..70000)
        .map(|n| format!("line {n} 界\n"))
        .collect::<String>();
    pane.nodes
        .get_mut("root")
        .unwrap()
        .reports
        .insert(1, report.clone());
    pane.detail_run = Some("root".into());
    pane.handle_key(KeyEvent::new(
        KeyCode::End,
        crossterm::event::KeyModifiers::NONE,
    ));
    assert!(pane.detail_top > u16::MAX as usize);
    assert!(pane.detail_source("root").unwrap().contains(&report));
    let Some(SubagentIntent::Copy(source)) = pane.handle_key(KeyEvent::new(
        KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    )) else {
        panic!("copy intent");
    };
    assert!(source.contains("line 69999 界"));
}

#[test]
fn terminal_cells_clip_on_grapheme_boundaries_and_escape_controls() {
    assert_eq!(cells("界界x", 0, 3), "界");
    assert_eq!(cells("e\u{301}界x", 1, 2), "界");
    assert_eq!(
        cells("\u{1f469}\u{200d}\u{1f4bb}x", 0, 2),
        "\u{1f469}\u{200d}\u{1f4bb}"
    );
    assert!(!safe("\u{1b}[2J\u{7}\r").chars().any(char::is_control));
}

#[tokio::test]
async fn public_messages_keep_shared_boundaries_order_and_promotion() {
    let fixture = fixture();
    let (session, mut pane) = loaded(fixture.clone()).await;
    let request = pane.begin_updates("child").unwrap();
    let mut feed = pane
        .accept(&session, execute(request).await)
        .unwrap()
        .unwrap();
    let events = vec![
        AgentEvent::AssistantDelta {
            text: "first".into(),
        },
        AgentEvent::AssistantMessageCompleted,
        AgentEvent::ToolResult {
            call_id: "call".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
            output: "tool output".into(),
            ok: true,
            outcome: None,
            duration_ms: None,
        },
        AgentEvent::AssistantDelta {
            text: "second".into(),
        },
        AgentEvent::AssistantMessageCompleted,
        AgentEvent::ThinkingDelta {
            text: "promoted".into(),
        },
        AgentEvent::ThinkingPromotedToAnswer,
        AgentEvent::AssistantMessageCompleted,
    ];
    let mut expected = RunProjection::new(8);
    for (index, event) in events.into_iter().enumerate() {
        expected.apply(&event);
        push(&fixture, index as i64 + 1, event);
        pane.accept_update(&session, feed.next().await).unwrap();
    }
    assert_eq!(pane.nodes["child"].projection.messages, expected.messages);
    let source = pane.detail_source("child").unwrap();
    assert!(source.find("first").unwrap() < source.find("tool output").unwrap());
    assert!(source.find("tool output").unwrap() < source.find("second").unwrap());
    assert!(source.contains("Answer\npromoted"));
    assert!(!source.contains("Thinking"));
}

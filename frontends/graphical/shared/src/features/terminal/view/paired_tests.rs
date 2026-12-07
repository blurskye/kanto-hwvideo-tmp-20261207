//! Actual registered root, mounted terminal plane and the SAME typed dispatch.
use super::*;
use crate::features::{
    session::{fixtures, verify_paired_owner},
    terminal::transport::{dispatch, Work},
    workspace::paired_fixtures,
};
use kanto_client::{
    connection::ClientError,
    in_process::{InProcessBody, InProcessConnection},
    terminal::TerminalCallError,
};
use kanto_frontend_shared::terminal::{TerminalFailure, TerminalReply};
use std::cell::{Cell, RefCell};

fn snapshot(
    scope: &kanto_contracts::projects::terminal::TerminalScope,
    closed: bool,
    sequence: u64,
) -> TerminalSnapshot {
    TerminalSnapshot {
        scope: scope.clone(),
        session_id: "retained-pty".into(),
        revision: sequence,
        next_sequence: sequence,
        status: TerminalStatus {
            phase: if closed {
                TerminalPhase::Closed
            } else {
                TerminalPhase::Running
            },
            exit_code: None,
            signal: None,
            cleanup_confirmed: closed,
            output_bytes: 5,
            detail: None,
        },
        screen: None,
    }
}

#[tokio::test]
async fn terminal_unavailable_shows_mock_alert_and_retries_read() {
    let runtime = "a".repeat(32);
    let endpoint = fixtures::endpoint(
        Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice"))),
        Default::default(),
    );
    let owner = verify_paired_owner(fixtures::session(endpoint, &runtime, "alice"))
        .await
        .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe {
        terminal_view: true,
        ..Default::default()
    }));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    paired_fixtures::settle(&mut dom).await;
    let mut store = probe.borrow().terminal.unwrap();
    let scope = store.peek().binding.clone().unwrap();
    let mut state = store.write();
    let model = state.model_mut(&scope);
    let request = model
        .session
        .start("test", TerminalSize::default())
        .unwrap();
    model.finish(TerminalReply {
        request,
        result: Ok(snapshot(&scope.target, false, 1)),
    });
    let request = model.session.input("pwd\r".into(), false).unwrap().unwrap();
    assert!(model
        .session
        .input("unsent".into(), false)
        .unwrap()
        .is_none());
    model.finish(TerminalReply {
        request,
        result: Err(TerminalFailure {
            message: "The terminal is gone.".into(),
            definite: false,
            missing: true,
            not_running: false,
        }),
    });
    drop(state);
    paired_fixtures::settle(&mut dom).await;
    let html = dioxus::ssr::render(&dom);
    let alert = html.split("class=\"kanto-terminal-error\"").nth(1).unwrap();
    let alert = alert.split("</div>").next().unwrap();
    assert!(alert.contains("role=\"alert\""));
    assert!(
        alert.contains("The terminal is gone. Queued input wasn&#39;t sent."),
        "{alert}"
    );
    assert!(alert.contains(">Retry</button>"));
    assert!(!html.contains("Session lost."));
    assert!(!html.contains("Process cleanup is unknown"));
    let start = html.split("class=\"kanto-terminal-start\"").nth(1).unwrap();
    let start = start.split("</button>").next().unwrap();
    assert!(
        start.ends_with(">Start again") && !start.contains(" disabled"),
        "{start}"
    );
    store.write().retry(&scope);
    let state = store.peek();
    let model = state.model(&scope).unwrap();
    assert!(model.session.pending().is_none());
    assert_eq!(model.session.queued_items(), 0);
    assert!(matches!(
        store
            .peek()
            .model(&scope)
            .unwrap()
            .outgoing
            .as_ref()
            .unwrap()
            .call,
        kanto_frontend_shared::terminal::Call::Read(_)
    ));
}

async fn render_until(dom: &mut VirtualDom, done: impl Fn(&str) -> bool) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            dom.render_immediate_to_vec();
            if done(&dioxus::ssr::render(dom)) {
                return;
            }
            dom.wait_for_work().await;
        }
    })
    .await
    .expect("mounted terminal did not reach the expected state");
}

#[tokio::test]
async fn paired_terminal_retries_only_on_request_and_keeps_custody_until_close() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let auth = status.clone();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let commands = Rc::new(RefCell::new(Vec::<TerminalCommand>::new()));
    let sent = commands.clone();
    let acknowledged = Cell::new((false, 1));
    let endpoint = InProcessConnection::from_dispatch(move |path, body, _| {
        seen.borrow_mut().push(path.to_owned());
        let result = if path == "/api/auth/status" {
            Ok(serde_json::to_vec(&*auth.borrow()).unwrap())
        } else if path == "/api/projects/terminal/start" {
            let request: StartTerminal = serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(
                request.acknowledgement,
                Some(HostAccessAcknowledgement::FullHostAccess)
            );
            Ok(
                serde_json::to_vec(&TerminalResult::Ok(snapshot(&request.scope, false, 1)))
                    .unwrap(),
            )
        } else if path == "/api/projects/terminal/command" {
            let request: TerminalCommand = serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.session_id, "retained-pty");
            let mut sent = sent.borrow_mut();
            sent.push(request.clone());
            let closed = matches!(request.action, TerminalAction::Close);
            if sent.len() == 1 {
                assert!(matches!(&request.action, TerminalAction::Input { text, .. }
                    if text == "雪🙂\r\n\rliteral ▎|\n"));
                Err(ClientError::Offline)
            } else {
                if !closed {
                    assert_eq!(
                        request, sent[0],
                        "retry must send the exact original command"
                    );
                }
                let next = request.sequence + 1;
                acknowledged.set((closed, next));
                Ok(
                    serde_json::to_vec(&TerminalResult::Ok(snapshot(&request.scope, closed, next)))
                        .unwrap(),
                )
            }
        } else if path == "/api/projects/terminal/read" {
            let request: ReadTerminal = serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.session_id, "retained-pty");
            let (closed, next) = acknowledged.get();
            Ok(
                serde_json::to_vec(&TerminalResult::Ok(snapshot(&request.scope, closed, next)))
                    .unwrap(),
            )
        } else {
            Err(ClientError::Incompatible)
        };
        Box::pin(async move { result.map(InProcessBody::from_bytes) })
    });
    let session = fixtures::session(endpoint, &runtime, "alice");
    let owner = verify_paired_owner(session.clone()).await.unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe {
        terminal_view: true,
        ..Default::default()
    }));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    paired_fixtures::settle(&mut dom).await;
    let mut store = probe.borrow().terminal.unwrap();
    let scope = store.peek().binding.clone().unwrap();
    let source = probe.borrow().source.clone().unwrap();
    assert!(scope.matches_app(&source.app.peek()));
    assert!(source.app.peek().auth.binding.is_none());
    // The shown pane starts its shell by itself, once.
    render_until(&mut dom, |html| html.contains(">Stop</button>")).await;
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|path| path.as_str() == "/api/projects/terminal/start")
            .count(),
        1
    );
    assert!(
        probe
            .borrow()
            .relay
            .as_ref()
            .unwrap()
            .retire(&probe.borrow().relay.as_ref().unwrap().capture())
            .is_err(),
        "actual running PTY custody blocks retirement"
    );
    let text = "雪🙂\r\n\rliteral ▎|\n";
    assert!(store.write().input(&scope, text.into(), false));
    render_until(&mut dom, |html| html.contains("Retry same operation")).await;
    {
        let mut retained = store.write();
        let model = retained.model_mut(&scope);
        model.capture_text = text.into();
        model.capture_base = text.into();
        model.composing = true;
        model.paste_next = true;
    }
    let mut active = probe.borrow().active.unwrap();
    for shown in [false, true] {
        active.set(shown);
        paired_fixtures::settle(&mut dom).await;
    }
    assert_eq!(commands.borrow().len(), 1, "remount never replays input");
    {
        let retained = store.peek();
        let model = retained.model(&scope).unwrap();
        assert!(model.capture_text.is_empty());
        assert!(model.capture_base.is_empty());
        assert!(!model.composing);
        assert!(!model.paste_next);
        assert!(model.session.uncertain());
    }
    render_until(&mut dom, |html| html.contains("Retry same operation")).await;
    store.write().retry(&scope);
    render_until(&mut dom, |_| {
        store
            .peek()
            .model(&scope)
            .unwrap()
            .session
            .pending()
            .is_none()
    })
    .await;
    assert_eq!(commands.borrow().len(), 2);
    assert!(store.peek().busy(&scope));
    store.write().stop(&scope);
    render_until(&mut dom, |html| html.contains(">Stopped</div>")).await;
    {
        let sent = commands.borrow();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2].sequence, 2);
        assert!(matches!(sent[2].action, TerminalAction::Close));
    }
    assert!(!store.peek().busy(&scope));
    let relay = probe.borrow().relay.clone().unwrap();
    relay.retire(&relay.capture()).unwrap();
    let before = calls.borrow().len();
    let forbidden = TerminalCommand {
        scope: scope.target.clone(),
        session_id: "retained-pty".into(),
        sequence: 3,
        action: TerminalAction::Input {
            text: "no grant".into(),
            paste: false,
        },
    };
    assert_eq!(
        dispatch(&source, &scope, Work::Command(forbidden)).await,
        Err(TerminalCallError::Transport(ClientError::StaleContext))
    );
    assert_eq!(calls.borrow().len(), before);
    let read = ReadTerminal {
        scope: scope.target.clone(),
        session_id: "retained-pty".into(),
        after_revision: None,
        scrollback: 0,
    };
    assert!(
        dispatch(&source, &scope, Work::Read(read))
            .await
            .unwrap()
            .status
            .cleanup_confirmed
    );
    assert!(
        !source.current(),
        "retained receipt read never rearms projection or Start"
    );
}

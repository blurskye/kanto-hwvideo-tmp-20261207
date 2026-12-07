use super::*;
use futures_channel::oneshot;
use kanto_client::connection::ClientError;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};

#[derive(Default)]
struct Control {
    active: Option<Signal<bool>>,
    app: Option<Signal<AppState>>,
    replies: VecDeque<Result<Vec<FileAgent>, ClientError>>,
    calls: Vec<Option<String>>,
    hold: Option<(usize, oneshot::Receiver<()>)>,
}
fn root(control: Rc<RefCell<Control>>) -> Element {
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.projects.selected_id = Some("original-project".into());
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        state
    });
    let active = use_signal(|| true);
    use_hook(|| {
        control.borrow_mut().active = Some(active);
        control.borrow_mut().app = Some(app);
    });
    use_context_provider(|| {
        let wire = control.clone();
        session::Connection {
            endpoint: Ok(
                kanto_client::in_process::InProcessConnection::from_dispatch(
                    move |path, body, _| {
                        assert_eq!(path, "/api/settings/agents/files");
                        let project = serde_json::from_value(body["project_directory_id"].clone())
                            .expect("project directory ID");
                        let mut wire = wire.borrow_mut();
                        wire.calls.push(project);
                        let reply = wire.replies.pop_front().expect("queued response");
                        let call = wire.calls.len();
                        let hold = if wire.hold.as_ref().is_some_and(|(at, _)| *at == call) {
                            wire.hold.take().map(|(_, hold)| hold)
                        } else {
                            None
                        };
                        Box::pin(async move {
                            if let Some(hold) = hold {
                                hold.await.expect("release held file agents reply");
                            }
                            reply.map(|value| {
                                kanto_client::in_process::InProcessBody::from_bytes(
                                    serde_json::to_vec(&value).unwrap(),
                                )
                            })
                        })
                    },
                ),
            ),
            owner: dioxus::core::current_scope_id(),
            run_observer: Default::default(),
        }
    });
    crate::features::authority_retirement::provide_test_root(app);
    rsx! { FileAgentsSection { app, active: active() } }
}
fn pump(dom: &mut VirtualDom) {
    for _ in 0..5 {
        dom.render_immediate_to_vec();
    }
}
fn reload(dom: &mut VirtualDom, control: &Rc<RefCell<Control>>) {
    let mut active = control.borrow().active.unwrap();
    active.set(false);
    pump(dom);
    active.set(true);
    pump(dom);
}
fn agent(id: &str, name: &str) -> FileAgent {
    FileAgent {
        id: id.into(),
        name: name.into(),
        description: "Review work".into(),
        tools: None,
        model: None,
        prompt: "Review".into(),
        path: format!("/project/.claude/agents/{id}.md"),
        scope: SkillScope::Project,
    }
}

async fn wait_for_html(dom: &mut VirtualDom, text: &str) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let html = dioxus::ssr::render(dom);
            if html.contains(text) {
                break html;
            }
            dom.wait_for_work().await;
            dom.render_immediate_to_vec();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{text} never rendered"))
}

#[tokio::test]
async fn load_recovers_quietly_and_terminal_refresh_failure_keeps_rows() {
    let control = Rc::new(RefCell::new(Control::default()));
    control.borrow_mut().replies.extend([
        Err(ClientError::Offline),
        Ok(vec![agent("recovered", "Recovered file agent")]),
        Err(ClientError::Offline),
        Err(ClientError::Offline),
    ]);
    let (release, hold) = oneshot::channel();
    control.borrow_mut().hold = Some((2, hold));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    pump(&mut dom);
    assert_eq!(
        control.borrow().calls.first().and_then(Option::as_deref),
        Some("original-project")
    );
    let first_failure = dioxus::ssr::render(&dom);
    assert!(!first_failure.contains("role=\"alert\""));
    assert!(!first_failure.contains("Recovered file agent"));
    release.send(()).expect("release recovery response");

    let html = wait_for_html(&mut dom, "Recovered file agent").await;
    assert!(!html.contains("role=\"alert\""));
    assert_eq!(
        control.borrow().calls,
        [
            Some("original-project".to_owned()),
            Some("original-project".to_owned()),
        ]
    );

    reload(&mut dom, &control);
    let html = wait_for_html(&mut dom, "Try again").await;
    assert!(html.contains("Recovered file agent"));
    assert!(html.contains("role=\"alert\""));
    assert_eq!(
        &control.borrow().calls[2..],
        &[
            Some("original-project".to_owned()),
            Some("original-project".to_owned()),
        ]
    );
}

#[test]
fn project_switch_clears_previous_agents_and_ignores_their_held_refresh() {
    let control = Rc::new(RefCell::new(Control::default()));
    control.borrow_mut().replies.extend([
        Ok(vec![agent("reviewer", "File reviewer")]),
        Ok(vec![agent("old-refresh", "Old project refresh")]),
        Ok(vec![agent("new-project", "New project agent")]),
    ]);
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    pump(&mut dom);
    assert!(dioxus::ssr::render(&dom).contains("File reviewer"));

    let (release, hold) = oneshot::channel();
    control.borrow_mut().hold = Some((2, hold));
    reload(&mut dom, &control);
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("File reviewer"));
    assert!(!html.contains("role=\"alert\""));
    assert_eq!(
        control.borrow().calls,
        [
            Some("original-project".to_owned()),
            Some("original-project".to_owned()),
        ]
    );

    let mut app = control.borrow().app.unwrap();
    app.write().projects.selected_id = Some("another-project".into());
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("New project agent"));
    assert!(!html.contains("File reviewer"));
    assert!(!html.contains("role=\"alert\""));

    let _ = release.send(());
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("New project agent"));
    assert!(!html.contains("Old project refresh"));
    assert!(!html.contains("role=\"alert\""));
    assert_eq!(
        control.borrow().calls,
        [
            Some("original-project".to_owned()),
            Some("original-project".to_owned()),
            Some("another-project".to_owned()),
        ]
    );
}

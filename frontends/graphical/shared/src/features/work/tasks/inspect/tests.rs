//! Paired clients connect without a cookie; task details follow the verified owner.
use super::*;
use crate::{
    features::{
        authority_retirement,
        chat_sessions::state,
        session::{fixtures, verify_paired_owner, VerifiedPairedOwner},
    },
    models::AppState,
};
use kanto_client::{
    connection::ClientError,
    in_process::{InProcessBody, InProcessConnection},
};
use kanto_contracts::{
    identity::AuthStatus,
    tasks::{TaskExecutionStatus, TaskHandle, TaskLimits, TaskView},
};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    selected: Option<Signal<Option<i64>>>,
}

fn root((owner, probe): (VerifiedPairedOwner, Rc<RefCell<Probe>>)) -> Element {
    let relay = authority_retirement::provide();
    authority_retirement::provide_root_authority(&relay.capture());
    use_context_provider(|| owner.clone());
    let app = use_signal(move || {
        let mut app = AppState::default();
        app.auth.set_paired_owner(owner);
        state::synchronize(&mut app);
        app
    });
    let selected = use_signal(|| Some(7i64));
    use_hook(|| {
        let mut probe = probe.borrow_mut();
        probe.app = Some(app);
        probe.selected = Some(selected);
    });
    let refresh = use_signal(|| 0u64);
    let open = use_signal(|| true);
    let on_load_chat = use_hook(|| EventHandler::new(|_: usize| {}));
    rsx! {
        Inspect { app, selected, refresh, on_load_chat, open }
    }
}

fn task_view(task_id: i64) -> TaskView {
    TaskView {
        handle: TaskHandle {
            task_id,
            chat_id: 3,
            run_id: format!("run-{task_id}"),
        },
        objective: "Ship the fix".into(),
        acceptance_criteria: vec!["Tests pass".into()],
        caller_chat_id: Some(3),
        bot_id: None,
        execution_status: TaskExecutionStatus::Running,
        error: None,
        limits: TaskLimits {
            model_attempts: 4,
            tool_calls: 8,
            parallel_workers: 1,
            elapsed_seconds: 600,
        },
        model_attempts_used: 1,
        tool_calls_used: 2,
        deadline: 0,
        can_steer: true,
        limit_reason: None,
    }
}

/// Cookie-less paired transport that answers only the reads the detail view makes.
fn endpoint(status: AuthStatus, view: TaskView) -> InProcessConnection {
    InProcessConnection::from_dispatch(move |path, body, streaming| {
        assert!(!streaming);
        let result = match path {
            "/api/auth/status" => Ok(serde_json::to_vec(&status).unwrap()),
            "/api/tasks/inspect" => {
                assert_eq!(body, serde_json::json!({"task_id": 7}));
                Ok(serde_json::to_vec(&view).unwrap())
            }
            "/api/tasks/steering" => {
                assert_eq!(body, serde_json::json!({"task_id": 7, "after": 0}));
                Ok(
                    serde_json::to_vec(&[kanto_contracts::tasks::controls::SteeringReceipt {
                        task_id: 7,
                        sequence: 1,
                        operation_id: "earlier-message".into(),
                        message: "Only change the documentation".into(),
                        received_at: 1,
                        applied_message_id: None,
                    }])
                    .unwrap(),
                )
            }
            "/api/tasks/result" => {
                assert_eq!(body, serde_json::json!({"task_id": 7}));
                Ok(b"null".to_vec())
            }
            "/api/tasks/cancel" => {
                panic!("a queued Stop after selection changed must not dispatch")
            }
            _ => Err(ClientError::Incompatible),
        };
        Box::pin(async move { result.map(InProcessBody::from_bytes) })
    })
}

#[tokio::test]
async fn paired_identity_without_cookie_sees_task_details() {
    let runtime = "a".repeat(32);
    let session = fixtures::session(
        endpoint(fixtures::paired_status(&runtime, "alice"), task_view(7)),
        &runtime,
        "alice",
    );
    let owner = verify_paired_owner(session).await.unwrap();
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (owner, probe.clone()));
    dom.rebuild_to_vec();
    let app = probe.borrow().app.unwrap();
    assert!(app.peek().auth.binding.is_none());
    let mut clicks = Vec::new();
    let html = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            clicks.extend(
                dom.render_immediate_to_vec()
                    .edits
                    .into_iter()
                    .filter_map(|edit| match edit {
                        dioxus::core::Mutation::NewEventListener { name, id }
                            if name == "click" =>
                        {
                            Some(id)
                        }
                        _ => None,
                    }),
            );
            let html = dioxus::ssr::render(&dom);
            if html.contains("Ship the fix") {
                break html;
            }
            dom.wait_for_work().await;
        }
    })
    .await
    .expect("paired task details must render");
    assert!(html.contains("Task details"));
    assert!(html.contains("Stop task subtree"));
    assert!(html.contains("Only change the documentation"));
    assert_eq!(
        dom.in_scope(ScopeId::APP, || key(app, 7)),
        Some((runtime, "alice".to_owned(), 7))
    );

    // Click listeners are emitted in button order: Open conversation, Stop, Send steering.
    assert_eq!(clicks.len(), 3);
    let mut selected = probe.borrow().selected.unwrap();
    selected.set(None);
    dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));
    let click: Rc<dyn std::any::Any> = Rc::new(dioxus::html::PlatformEventData::new(Box::new(
        dioxus::html::SerializedMouseData::default(),
    )));
    // Deliver the queued click while the old button still exists in the DOM.
    dom.runtime()
        .handle_event("click", Event::new(click, true), clicks[1]);
    dom.render_immediate_to_vec();
}

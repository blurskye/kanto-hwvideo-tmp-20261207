//! Actual graphical reader and Stop calls over the existing typed transport.
use super::*;
use crate::features::{
    conversations::{
        run,
        state::{ChatMessage, MessageRole},
    },
    session::{fixtures, verify_paired_owner, VerifiedPairedOwner},
};
use kanto_client::in_process::{InProcessBody, InProcessConnection};
use kanto_contracts::{
    conversations::transcript::{CONTENT_CHARS, PAGE_SIZE},
    daemon::observation,
    runs::{AgentEvent, SequencedAgentEvent},
};
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    successor: bool,
    completed: bool,
    external_message: bool,
    polls: usize,
    transcript_refreshes: usize,
    subscriptions: Vec<String>,
    stops: Vec<String>,
    sender: Option<futures_channel::mpsc::Sender<Result<Vec<u8>, ClientError>>>,
}

fn frame(sequence: i64, event: AgentEvent) -> Vec<u8> {
    let bytes = serde_json::to_vec(&SequencedAgentEvent { sequence, event }).unwrap();
    let mut frame = vec![0x82];
    if bytes.len() <= 125 {
        frame.push(bytes.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    }
    frame.extend(bytes);
    frame
}

fn endpoint(probe: Rc<RefCell<Probe>>) -> InProcessConnection {
    InProcessConnection::from_dispatch(move |path, body, streaming| {
        let mut probe = probe.borrow_mut();
        let response = match path {
            observation::RUN_EVENTS => {
                assert!(streaming);
                let id = body["run_id"].as_str().unwrap();
                probe.subscriptions.push(id.into());
                if id == "original" {
                    InProcessBody::from_bytes(frame(1, AgentEvent::RunCompleted))
                } else {
                    assert_eq!(id, "successor");
                    let (sender, stream) = InProcessBody::channel(8);
                    probe.sender = Some(sender);
                    stream
                }
            }
            _ => {
                assert!(!streaming);
                let value = match path {
                    "/api/auth/status" => {
                        serde_json::to_value(fixtures::paired_status(&"a".repeat(32), "owner"))
                            .unwrap()
                    }
                    "/api/agent/run/inspect" => match body["run_id"].as_str().unwrap() {
                        "original" => {
                            json!({"run_id":"original","chat_id":7,"status":"completed","phase":"terminal",
                                "parent_run_id":null,"root_run_id":"original","depth":0,"attempt":1,"last_sequence":1,
                                "latest_continuation_run_id":probe.successor.then_some("successor")})
                        }
                        "successor" if probe.successor => json!({"run_id":"successor","chat_id":7,
                                "status":if probe.completed {"completed"} else {"running"},
                                "phase":if probe.completed {"terminal"} else {"provider"},
                                "parent_run_id":null,"root_run_id":"successor","depth":0,"attempt":1,
                                "last_sequence":if probe.completed {3} else {0},"elapsed_ms":50}),
                        id => panic!("unexpected run inspection: {id}"),
                    },
                    observation::RUN_SNAPSHOT => {
                        probe.polls += 1;
                        let original = body["run_id"] == "original";
                        json!({"run_id":body["run_id"],"chat_id":7,
                            "status":if original || probe.completed {"completed"} else {"running"},
                            "mode":"build", "snapshot_sequence":if original {1} else if probe.completed {3} else {0},
                            "transcript_message_id":if probe.external_message {30} else if probe.completed {20} else {10},"replay_after":0})
                    }
                    "/api/agent/run/active" => {
                        probe.polls += 1;
                        if probe.successor && !probe.completed {
                            json!({"run_id":"successor","chat_id":7,"status":"running",
                                "mode":"build", "snapshot_sequence":0,"transcript_message_id":10,"replay_after":0})
                        } else {
                            Value::Null
                        }
                    }
                    "/api/conversations/transcript" => {
                        let entry = |id, content: &str| {
                            json!({"message":{"id":id,"chat_id":7,"role":"assistant",
                            "content":content,"attachments":[],"tool_name":null,"tool_title":null,
                            "tool_target":null,"tool_success":null,"tool_presentation_json":null},
                            "content_chars":content.chars().count(),"tool_call_id":null,"presentation_deferred":false})
                        };
                        let mut entries = vec![entry(10, "Root finished")];
                        if probe.completed {
                            entries.push(entry(20, "Worker follow-up 雪"));
                        }
                        if probe.external_message {
                            entries.push(entry(30, "Finished between polls"));
                        }
                        let limit = body["request"]["limit"].as_u64().unwrap() as usize;
                        if limit == usize::from(PAGE_SIZE) {
                            probe.transcript_refreshes += 1;
                        }
                        let through = body["request"]["through"].as_i64().unwrap();
                        entries.retain(|entry| entry["message"]["id"].as_i64().unwrap() <= through);
                        let start = entries.len().saturating_sub(limit);
                        entries.drain(..start);
                        json!({"project":null,"entries":entries,"next_before":null})
                    }
                    "/api/app/chat/context-usage" => Value::Null,
                    "/api/runs/list" => json!({"runs": [], "next_before": null}),
                    "/api/agent/run/cancel" => {
                        probe.stops.push(body["run_id"].as_str().unwrap().into());
                        Value::Null
                    }
                    _ => panic!("unexpected call: {path}"),
                };
                InProcessBody::from_bytes(serde_json::to_vec(&value).unwrap())
            }
        };
        Box::pin(async move { Ok(response) })
    })
}

fn root((owner, probe): (VerifiedPairedOwner, Rc<RefCell<Probe>>)) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    use_context_provider(|| owner.clone());
    let app = use_signal(|| {
        let mut app = AppState::default();
        app.auth.set_paired_owner(owner);
        app.chat.selected_chat = 7;
        app.chat.input = "Keep my newer draft".into();
        crate::features::chat_sessions::state::synchronize(&mut app);
        app
    });
    use_hook(|| {
        probe.borrow_mut().app = Some(app);
        run::resume_chat_run(app, 7);
    });
    rsx! {}
}

async fn drive(dom: &mut VirtualDom, ready: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            dom.render_immediate_to_vec();
            if ready() {
                break;
            }
            tokio::select! {
                _ = dom.wait_for_work() => {},
                _ = tokio::time::sleep(Duration::from_millis(10)) => {},
            }
        }
    })
    .await
    .expect("graphical run reader did not advance");
}

async fn retain_paged_history_through_idle_polls(dom: &mut VirtualDom, probe: &Rc<RefCell<Probe>>) {
    let mut app = probe.borrow().app.unwrap();
    app.with_mut(|state| {
        let message = state.chat.messages.last_mut().unwrap();
        message.content = "Later text chunk 雪".into();
        state
            .chat
            .history
            .content_offsets
            .insert(message.id, CONTENT_CHARS);
        state
            .chat
            .history
            .entries
            .insert(message.id, (u64::from(CONTENT_CHARS) * 2, false));
        state.chat.messages.insert(
            0,
            ChatMessage {
                plan_request: false,
                attachments: Vec::new(),
                id: 1,
                role: MessageRole::Assistant,
                content: "Loaded older row".into(),
                tool: None,
                persisted: true,
                reminder_names: Vec::new(),
            },
        );
        state.chat.history.entries.insert(1, (16, false));
        state.chat.history.before = Some(1);
    });
    let rows = || {
        app.peek()
            .chat
            .messages
            .iter()
            .map(|message| (message.id, message.content.clone()))
            .collect::<Vec<_>>()
    };
    let saved_rows = rows();
    let history = app.peek().chat.history.clone();
    let polls = probe.borrow().polls;
    let refreshes = probe.borrow().transcript_refreshes;
    drive(dom, || probe.borrow().polls >= polls + 2).await;
    assert_eq!(
        rows(),
        saved_rows,
        "idle polls must keep older rows and displayed content chunks"
    );
    assert!(
        app.peek().chat.history == history,
        "idle polls must keep paging metadata and content offsets"
    );
    assert_eq!(
        probe.borrow().transcript_refreshes,
        refreshes,
        "unchanged idle history must not be refreshed"
    );
}

#[tokio::test]
async fn open_and_reloaded_chats_follow_the_successor_and_stop_its_actual_id() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let session = fixtures::session(endpoint(probe.clone()), &"a".repeat(32), "owner");
    let owner = verify_paired_owner(session).await.unwrap();
    let mut dom = VirtualDom::new_with_props(root, (owner.clone(), probe.clone()));
    dom.rebuild_in_place();
    probe.borrow_mut().successor = true;
    drive(&mut dom, || probe.borrow().subscriptions == ["successor"]).await;
    let app = probe.borrow().app.unwrap();
    probe
        .borrow_mut()
        .sender
        .as_mut()
        .unwrap()
        .try_send(Ok(frame(
            1,
            AgentEvent::ThinkingDelta {
                text: "Live reasoning 雪".into(),
            },
        )))
        .unwrap();
    drive(&mut dom, || {
        app.peek().chat.run_activity.as_deref() == Some("Thinking")
            && app
                .peek()
                .chat
                .messages
                .iter()
                .any(|m| m.content.contains("Live reasoning 雪"))
    })
    .await;
    assert_eq!(app.peek().chat.pending_run_chat_id, Some(7));
    assert_eq!(app.peek().chat.input, "Keep my newer draft");
    drop(dom);

    // Reload restores the original receipt, but discovery still subscribes to
    // the already linked successor rather than replaying the completed root.
    let mut dom = VirtualDom::new_with_props(root, (owner, probe.clone()));
    dom.rebuild_in_place();
    drive(&mut dom, || {
        probe
            .borrow()
            .subscriptions
            .iter()
            .filter(|id| *id == "successor")
            .count()
            == 2
    })
    .await;
    let app = probe.borrow().app.unwrap();
    dom.in_scope(ScopeId::APP, || run::cancel_current_run(app));
    drive(&mut dom, || !probe.borrow().stops.is_empty()).await;
    assert_eq!(probe.borrow().stops, ["successor"]);
    probe
        .borrow_mut()
        .sender
        .as_mut()
        .unwrap()
        .try_send(Ok(frame(
            1,
            AgentEvent::AssistantDelta {
                text: "Worker follow-up 雪".into(),
            },
        )))
        .unwrap();
    drive(&mut dom, || {
        app.peek()
            .chat
            .messages
            .iter()
            .any(|m| m.content == "Worker follow-up 雪")
    })
    .await;
    probe.borrow_mut().completed = true;
    probe
        .borrow_mut()
        .sender
        .as_mut()
        .unwrap()
        .try_send(Ok(frame(2, AgentEvent::AssistantMessageCompleted)))
        .unwrap();
    probe
        .borrow_mut()
        .sender
        .as_mut()
        .unwrap()
        .try_send(Ok(frame(3, AgentEvent::RunCompleted)))
        .unwrap();
    drive(&mut dom, || {
        app.peek().chat.pending_run_chat_id.is_none()
            && app
                .peek()
                .chat
                .messages
                .iter()
                .any(|m| m.id == 20 && m.content == "Worker follow-up 雪")
    })
    .await;
    assert_eq!(app.peek().chat.input, "Keep my newer draft");
    retain_paged_history_through_idle_polls(&mut dom, &probe).await;
}

#[tokio::test]
async fn idle_chat_keeps_paging_and_refreshes_for_new_runs_or_transcript_rows() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let session = fixtures::session(endpoint(probe.clone()), &"a".repeat(32), "owner");
    let owner = verify_paired_owner(session).await.unwrap();
    let mut dom = VirtualDom::new_with_props(root, (owner, probe.clone()));
    dom.rebuild_in_place();
    drive(&mut dom, || probe.borrow().transcript_refreshes == 1).await;
    retain_paged_history_through_idle_polls(&mut dom, &probe).await;

    probe.borrow_mut().successor = true;
    drive(&mut dom, || probe.borrow().subscriptions == ["successor"]).await;
    let app = probe.borrow().app.unwrap();
    assert_eq!(app.peek().chat.pending_run_chat_id, Some(7));
    probe.borrow_mut().completed = true;
    probe
        .borrow_mut()
        .sender
        .as_mut()
        .unwrap()
        .try_send(Ok(frame(1, AgentEvent::RunCompleted)))
        .unwrap();
    drive(&mut dom, || {
        app.peek().chat.pending_run_chat_id.is_none()
            && app
                .peek()
                .chat
                .messages
                .iter()
                .any(|m| m.id == 20 && m.content == "Worker follow-up 雪")
    })
    .await;
    retain_paged_history_through_idle_polls(&mut dom, &probe).await;

    // No active run is visible when a short run finishes between discovery polls.
    let refreshes = probe.borrow().transcript_refreshes;
    probe.borrow_mut().external_message = true;
    drive(&mut dom, || {
        app.peek()
            .chat
            .messages
            .iter()
            .any(|m| m.id == 30 && m.content == "Finished between polls")
    })
    .await;
    assert_eq!(probe.borrow().transcript_refreshes, refreshes + 1);
    assert_eq!(probe.borrow().subscriptions, ["successor"]);
    assert_eq!(app.peek().chat.input, "Keep my newer draft");
}

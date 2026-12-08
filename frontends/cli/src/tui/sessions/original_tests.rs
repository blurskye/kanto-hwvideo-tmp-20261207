use super::*;
use kanto_client::{connection::ResourceContext, http::HttpConnection};
use kanto_contracts::runs::{submissions::*, AgentChatIntent, AgentRunMode, StartedAgentRun};

fn fixture() -> (RetainedSessions<(), ()>, Session, TabId) {
    let session = Session::new(
        HttpConnection::new("http://127.0.0.1:1", "fixture-only")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "original-owner".into(),
            project_directory_id: None,
        },
    );
    let mut registry = RetainedSessions::default();
    let tab = registry.new_draft(&session, || ((), ())).unwrap();
    (registry, session, tab)
}
fn intent(chat: i64, prompt: &str) -> AgentChatIntent {
    AgentChatIntent {
        codemode: None,
        model_selection: None,
        project_directory_id: None,
        chat_id: chat,
        bot_id: None,
        mode: AgentRunMode::Build,
        access_scope: AccessScope::ReadOnly,
        prompt: prompt.into(),
        agent_id: None,
        preferred_provider_id: None,
        preferred_account_id: None,
        preferred_model_id: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: vec![],
        worktree: None,
    }
}
fn captured(registry: &mut RetainedSessions<(), ()>, tab: TabId, text: &str) -> RequestOwner {
    registry.get_mut(tab).unwrap().editor.insert(text);
    let owner = registry.begin_submission(tab, text.into()).unwrap();
    registry
        .capture_preparation(&owner)
        .unwrap()
        .freeze_intent(intent(0, text))
        .unwrap();
    owner
}
fn accepted(registry: &RetainedSessions<(), ()>, tab: TabId) -> ComposerSubmissionReceipt {
    ComposerSubmissionReceipt {
        reference: registry
            .get(tab)
            .unwrap()
            .pending()
            .unwrap()
            .original_reference
            .clone(),
        run: StartedAgentRun {
            run_id: "original-run".into(),
            chat_id: 7,
            title: "original".into(),
        },
        user_message_id: 1,
        accepted_at: 1,
        draft: ComposerDraftDisposition::NotSubmitted,
    }
}
#[test]
fn exact_original_request_is_retained_before_dispatch_and_new_requests_get_new_nonces() {
    let (mut registry, session, tab) = fixture();
    let text = "原文 e\u{301} 👩‍💻\r\n\r末尾\n";
    let owner = captured(&mut registry, tab, text);
    let first = registry.get(tab).unwrap().pending().unwrap();
    assert_eq!(
        first.submitted().unwrap().intent.prompt.as_bytes(),
        text.as_bytes()
    );
    assert!(first.original_reference.is_valid());
    assert_eq!(
        first.original_reference.runtime_id,
        session.context().runtime_id
    );
    let nonce = first.original_reference.nonce.clone();
    registry
        .submission_failed(&owner, false, "lost ACK".into())
        .unwrap();
    assert!(
        registry.capture_preparation(&owner).is_err(),
        "access/defaults cannot prepare twice"
    );
    assert!(registry.begin_submission(tab, text.into()).is_err());
    let second = registry.fresh_draft(&session, ((), ())).unwrap();
    captured(&mut registry, second, "deliberately new");
    assert_ne!(
        nonce,
        registry
            .get(second)
            .unwrap()
            .pending()
            .unwrap()
            .original_reference
            .nonce
    );
}
#[test]
fn not_observed_read_error_and_close_never_release_or_replay_original_custody() {
    let (mut registry, session, tab) = fixture();
    let owner = captured(&mut registry, tab, "original");
    registry
        .submission_failed(&owner, false, "unknown".into())
        .unwrap();
    registry
        .close(tab, CloseResolution::Retain, ResourceBlockers::default())
        .unwrap();
    let newer = registry.fresh_draft(&session, ((), ())).unwrap();
    for _ in 0..3 {
        let (read_owner, submitted) = registry.begin_original_read(tab).unwrap();
        assert_eq!(read_owner.tab, owner.tab);
        assert_eq!(read_owner.request_generation, owner.request_generation);
        assert_eq!(submitted.reference, accepted(&registry, tab).reference);
        assert!(
            registry.begin_original_read(tab).is_err(),
            "bounded reader cannot overlap"
        );
        registry.finish_original_read(&read_owner).unwrap();
        assert!(registry.get(tab).unwrap().pending().unwrap().uncertain);
        assert!(registry.begin_submission(tab, "retry".into()).is_err());
    }
    let receipt = accepted(&registry, tab);
    registry.admit_original(&owner, &receipt).unwrap();
    assert!(registry.get(tab).unwrap().is_closed());
    assert_eq!(registry.selected(&session).unwrap().id(), newer);
    assert!(registry.get(newer).unwrap().run().is_none());
}
#[test]
fn original_ack_cannot_consume_newer_equal_text_undo_or_new_attachment_custody() {
    let original = "original 👩‍💻\r\n";
    for edit in [true, false] {
        let (mut registry, _, tab) = fixture();
        let owner = captured(&mut registry, tab, original);
        let receipt = accepted(&registry, tab);
        let state = registry.get_mut(tab).unwrap();
        let revision = state.editor.revision();
        if edit {
            state.editor.insert("newer");
            state.editor.undo();
            assert_ne!(state.editor.revision(), revision);
        } else {
            state.context.attachments.push("new-upload".into());
            assert_eq!(state.editor.revision(), revision);
        }
        assert_eq!(state.editor.text(), original);
        let admission = registry.admit_original(&owner, &receipt).unwrap();
        assert!(!admission.cleared_unchanged_draft);
        let state = registry.get_mut(tab).unwrap();
        assert_eq!(state.editor.text(), original);
        if edit {
            state.editor.redo();
            assert_eq!(state.editor.text(), "original 👩‍💻\r\nnewer");
            assert!(state.context.attachments.is_empty());
        } else {
            assert_eq!(state.context.attachments, ["new-upload"]);
        }
        assert!(registry.admit_original(&owner, &receipt).is_err());
    }
}
#[test]
fn receipt_identity_chat_draft_current_epoch_and_ticket_are_exact() {
    let (mut registry, session, tab) = fixture();
    let owner = captured(&mut registry, tab, "original");
    let receipt = accepted(&registry, tab);
    let mut wrong = receipt.clone();
    wrong.reference.nonce.push('x');
    assert!(registry.admit_original(&owner, &wrong).is_err());
    wrong = receipt.clone();
    wrong.draft = ComposerDraftDisposition::Retained {
        chat_id: 0,
        submitted_revision: 1,
    };
    assert!(registry.admit_original(&owner, &wrong).is_err());
    let mut stale = owner.clone();
    stale.session = Session::new(session.connection().clone(), session.context().clone());
    assert!(
        registry.admit_original(&stale, &receipt).is_err(),
        "same labels are not same epoch"
    );
    stale = owner.clone();
    stale.request_generation += 1;
    assert!(registry.admit_original(&stale, &receipt).is_err());
    registry.admit_original(&owner, &receipt).unwrap();
}
#[test]
fn lost_send_is_inspected_without_resending_and_keeps_newer_undo() {
    use super::super::{
        settings::root_tests::{pump, Loopback},
        UiIntent,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    let original = Arc::new(Mutex::new(None::<ComposerSubmissionReference>));
    let recorded = original.clone();
    let reads = Arc::new(AtomicUsize::new(0));
    let observed = reads.clone();
    let daemon = Loopback::new(move |path, body| match path {
        "/api/app/runtime/default/load" => (200, b"null".to_vec()),
        "/api/v3/agent/composer/submit" => {
            let submitted: SubmitComposerRun =
                serde_json::from_value(body["submitted"].clone()).unwrap();
            assert_eq!(submitted.intent.prompt, "original e\u{301} 👩‍💻\r\n");
            assert_eq!(submitted.intent.chat_id, 0);
            assert!(submitted.reference.is_valid());
            *recorded.lock().unwrap() = Some(submitted.reference);
            (0, vec![])
        }
        "/api/v3/agent/composer/submission/status" => {
            let reference: ComposerSubmissionReference =
                serde_json::from_value(body["reference"].clone()).unwrap();
            assert_eq!(Some(&reference), recorded.lock().unwrap().as_ref());
            let count = observed.fetch_add(1, Ordering::SeqCst);
            let status = if count < 3 {
                ComposerSubmissionStatus::NotObserved
            } else {
                ComposerSubmissionStatus::Accepted(ComposerSubmissionReceipt {
                    reference,
                    run: StartedAgentRun {
                        run_id: "original-run".into(),
                        chat_id: 7,
                        title: "fixture".into(),
                    },
                    user_message_id: 1,
                    accepted_at: 1,
                    draft: ComposerDraftDisposition::NotSubmitted,
                })
            };
            (200, serde_json::to_vec(&status).unwrap())
        }
        "/api/conversations/todos" => (200, b"[]".to_vec()),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            assert_eq!(body["run_id"], "original-run");
            (200, serde_json::to_vec(&serde_json::json!({
                "run_id":"original-run", "chat_id":7, "status":"completed", "mode":"build", "snapshot_sequence":1,
                "transcript_message_id":1, "replay_after":0
            })).unwrap())
        }
        "/api/conversations/transcript" => {
            let request: kanto_contracts::conversations::transcript::TranscriptRequest =
                serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.chat_id, 7);
            assert!(request.through == 0 || request.through == 1);
            let content = "original e\u{301} 👩‍💻\r\n";
            let row = kanto_contracts::conversations::transcript::TranscriptEntry {
                signed_out: None,
                message: kanto_contracts::conversations::transcript::TranscriptMessage {
                    created_at: None,
                    reminder_prompt_names: Vec::new(),
                    sender: None,
                    steered: false,
                    bot_id: None,
                    id: 1,
                    chat_id: 7,
                    role: "user".into(),
                    content: content.into(),
                    attachments: vec![],
                    tool_name: None,
                    tool_title: None,
                    tool_target: None,
                    tool_success: None,
                    tool_presentation_json: None,
                },
                content_chars: content.chars().count() as u64,
                tool_call_id: None,
                presentation_deferred: false,
                usage_limit: None,
                failed_run: None,
            };
            (
                200,
                serde_json::to_vec(
                    &kanto_contracts::conversations::transcript::TranscriptPage {
                        started_by: None,
                        bot_ids: Vec::new(),
                        running_since: None,
                        project: None,
                        seen_through: None,
                        entries: if request.through == 1 {
                            vec![row]
                        } else {
                            vec![]
                        },
                        next_before: None,
                    },
                )
                .unwrap(),
            )
        }
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            assert_eq!(body["run_id"], "original-run");
            assert_eq!(body["after_sequence"], 0);
            let json = serde_json::to_vec(
                &serde_json::json!({"sequence":1,"event":{"type":"run_completed"}}),
            )
            .unwrap();
            assert!(json.len() < 126);
            let mut frame = vec![0x82, json.len() as u8];
            frame.extend(json);
            (200, frame)
        }
        _ => (404, b"null".to_vec()), // no relaxed or fallback effect endpoint
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&rt);
    app.handle_paste("original e\u{301} 👩‍💻\r\n".into()).unwrap();
    let tab = app.selected_id();
    let pointer = &app.selected().editor as *const Editor;
    app.send_message().unwrap();
    app.handle_paste("newer edit".into()).unwrap();
    pump(&mut app, |app| {
        app.sessions
            .get(tab)
            .unwrap()
            .pending()
            .is_some_and(|pending| pending.uncertain)
    });
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| { path == kanto_contracts::daemon::admission::SUBMIT_COMPOSER })
            .count(),
        1
    );
    app.inspect_original(tab).unwrap();
    pump(&mut app, |app| {
        app.sessions
            .get(tab)
            .unwrap()
            .run()
            .is_some_and(|run| run.ending == Some(RunEnding::Completed))
    });
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    app.dispatch_intent(UiIntent::CloseTab(tab)).unwrap();
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('r'),
        crossterm::event::KeyModifiers::NONE,
    ))
    .unwrap();
    let other = app.selected_id();
    assert_ne!(other, tab);
    app.handle_paste("independent draft".into()).unwrap();
    app.dispatch_intent(UiIntent::ReopenTab).unwrap();
    pump(&mut app, |app| {
        let chat = app.sessions.get(tab).unwrap();
        chat.run()
            .is_some_and(|run| run.ending == Some(RunEnding::Completed))
            && chat
                .requests
                .values()
                .all(|request| request.kind != RequestKind::View)
    });
    assert_eq!(
        &app.sessions.get(tab).unwrap().editor as *const Editor,
        pointer
    );
    assert_eq!(
        app.sessions.get(other).unwrap().editor.text(),
        "independent draft"
    );
    let state = app.sessions.get_mut(tab).unwrap();
    state.editor.undo();
    assert_eq!(state.editor.text(), "original e\u{301} 👩‍💻\r\n");
    state.editor.redo();
    assert_eq!(state.editor.text(), "original e\u{301} 👩‍💻\r\nnewer edit");
    let records = daemon.requests.lock().unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
            .count(),
        1,
        "inspection must never resend the original request"
    );
    assert!(!records
        .iter()
        .any(|(path, _)| path == "/api/v2/agent/run/start"
            || path == "/api/agent/run/active"
            || path == "/api/agent/run/inspect"
            || path == "/api/conversations/access"));
    assert_eq!(
        crate::tui::tests::user_messages(&app.sessions.get(tab).unwrap().transcript),
        ["original e\u{301} 👩‍💻\r\n"]
    );
}

#[test]
fn accepted_boundary_failed_is_factual_run_and_not_a_rejected_send() {
    use super::super::{Completion, TuiApp, TuiState};
    let (_, session, _) = fixture();
    let mut app = TuiApp::new(TuiState {
        connection: session,
        runtime: None,
        no_color: true,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
    });
    let tab = app.selected_id();
    app.selected_mut().editor.insert("original");
    let owner = app
        .sessions
        .begin_submission(tab, "original".into())
        .unwrap();
    app.sessions
        .capture_preparation(&owner)
        .unwrap()
        .freeze_intent(intent(0, "original"))
        .unwrap();
    let reference = app
        .sessions
        .get(tab)
        .unwrap()
        .pending()
        .unwrap()
        .original_reference
        .clone();
    let receipt = ComposerSubmissionReceipt {
        reference,
        run: StartedAgentRun {
            run_id: "original-run".into(),
            chat_id: 7,
            title: "original".into(),
        },
        user_message_id: 1,
        accepted_at: 1,
        draft: ComposerDraftDisposition::NotSubmitted,
    };
    app.selected_mut().editor.insert(" later");
    app.apply_completion(Completion::Runtime(RuntimeEnvelope {
        owner,
        payload: RuntimeEvent::OriginalAccepted {
            generation: 1,
            receipt,
            startup: ComposerStartup::BoundaryFailed,
        },
    }))
    .unwrap();
    assert!(app.sessions.get(tab).unwrap().pending().is_none());
    assert_eq!(
        app.sessions.get(tab).unwrap().run().unwrap().ticket.run_id,
        "original-run"
    );
    assert_eq!(
        app.sessions.get(tab).unwrap().transcript.status,
        "Check the chat before sending again."
    );
    assert_eq!(
        app.sessions.get(tab).unwrap().editor.text(),
        "original later"
    );
}

#[test]
fn initial_refusal_releases_the_submission_but_keeps_the_draft() {
    use super::super::settings::root_tests::{pump, Loopback};
    let daemon = Loopback::new(|path, _| match path {
        "/api/app/runtime/default/load" => (200, b"null".to_vec()),
        "/api/v3/agent/composer/submit" => (400, b"null".to_vec()),
        "/api/v3/agent/composer/submission/status" => (
            200,
            serde_json::to_vec(&ComposerSubmissionStatus::NotObserved).unwrap(),
        ),
        _ => (404, b"null".to_vec()),
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&rt);
    app.handle_paste("original".into()).unwrap();
    assert!(app.send_message().unwrap());
    pump(&mut app, |app| app.selected().pending().is_none());
    assert_eq!(app.selected().editor.text(), "original");
    assert!(app.selected().run().is_none());
}

#[test]
fn refused_status_read_keeps_the_original_reference_and_draft() {
    use super::super::settings::root_tests::{pump, Loopback};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let posts = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let sent = posts.clone();
    let observed = reads.clone();
    let daemon = Loopback::new(move |path, _| match path {
        "/api/app/runtime/default/load" => (200, b"null".to_vec()),
        "/api/v3/agent/composer/submit" => {
            if sent.fetch_add(1, Ordering::SeqCst) == 0 {
                (0, vec![])
            } else {
                (403, b"null".to_vec())
            }
        }
        "/api/v3/agent/composer/submission/status" => {
            if observed.fetch_add(1, Ordering::SeqCst) < 3 {
                (
                    200,
                    serde_json::to_vec(&ComposerSubmissionStatus::NotObserved).unwrap(),
                )
            } else {
                (401, b"null".to_vec())
            }
        }
        _ => (404, b"null".to_vec()),
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&rt);
    app.handle_paste("original".into()).unwrap();
    let tab = app.selected_id();
    app.send_message().unwrap();
    let reference = app.selected().pending().unwrap().original_reference.clone();
    pump(&mut app, |app| {
        app.selected()
            .pending()
            .is_some_and(|pending| pending.uncertain)
    });
    app.inspect_original(tab).unwrap();
    pump(&mut app, |app| {
        reads.load(Ordering::SeqCst) == 4
            && app
                .sessions
                .get(tab)
                .and_then(|chat| chat.pending())
                .is_some_and(|pending| !pending.original_reading)
    });
    // A lost acknowledgement is never retransmitted; it stays uncertain.
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert_eq!(
        app.selected().pending().unwrap().original_reference,
        reference
    );
    assert_eq!(app.selected().editor.text(), "original");
    assert!(app
        .sessions
        .begin_submission(tab, "new identity".into())
        .is_err());
}

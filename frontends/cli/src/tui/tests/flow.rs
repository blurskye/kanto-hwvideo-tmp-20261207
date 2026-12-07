//! Interleaved normal prose and public tool facts through the production root.
//! These are rendering fixtures, never actual files/processes/provider effects.
use super::*;
use kanto_contracts::tools::project::{CommandOutcome, CommandStatus, ProjectToolDetails};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind as K};

#[test]
fn status_and_retained_workspace_display_names_not_internal_ids() {
    let mut app = super::app();
    let session = app.state.connection.clone();
    let tab = app.selected_id();
    app.machine_label = "Studio".into();
    app.selected_mut()
        .workbench
        .mount(&session, 7, "fixture-project", tab)
        .unwrap();
    app.selected_mut()
        .workbench
        .pane
        .as_mut()
        .unwrap()
        .open(WorkbenchSection::Subagents);
    app.selected_mut().transcript.focus = FocusTarget::Workbench;
    app.selected_mut().chat_project = Some(ProjectSelection {
        directory: Some(kanto_contracts::projects::ProjectDirectory {
            id: "fixture-project".into(),
            label: "Garden".into(),
            path: "/work/garden".into(),
            record_id: None,
        }),
        record: None,
    });
    app.selected_mut().context.project = ContextPin::Pinned("different-opaque-id".into());
    app.handle_command("/status").unwrap();
    let shown = screen(&mut app, 120, 40);
    assert!(shown.contains("Garden"));
    assert!(!shown.contains("fixture-project"));
    assert_eq!(app.selected().transcript.status, "Studio");
    assert_eq!(
        app.selected().effective_project().as_deref(),
        Some("different-opaque-id")
    );
    assert_eq!(
        app.selected().workbench.pane.as_ref().unwrap().project_id(),
        "fixture-project"
    );
}

#[test]
fn disconnected_inspect_only_reports_in_the_worker_pane() {
    let mut app = super::app();
    let session = app.state.connection.clone();
    app.selected_mut().editor.insert("kept draft");
    app.selected_mut().transcript.status.clear();
    app.selected_mut()
        .workbench
        .mount_subagents(&session, 7)
        .unwrap();
    app.dispatch_subagent(SubagentIntent::Refresh).unwrap();
    assert_eq!(
        app.selected()
            .workbench
            .subagents
            .as_ref()
            .unwrap()
            .error
            .as_deref(),
        Some("Couldn't load workers. Press r to retry.")
    );
    app.dispatch_subagent(SubagentIntent::Inspect("worker".into()))
        .unwrap();
    let chat = app.selected();
    let pane = chat.workbench.subagents.as_ref().unwrap();
    assert_eq!(pane.error.as_deref(), Some("Couldn't open the worker."));
    assert!(pane.nodes.is_empty());
    assert!(chat.transcript.status.is_empty());
    assert_eq!(chat.editor.text(), "kept draft");
}

#[test]
fn send_failure_keeps_draft_and_undo_with_one_action_line() {
    check_send_failure(None);
}

pub(super) fn check_send_failure(dir: Option<&std::path::Path>) {
    let mut app = super::app();
    if dir.is_some() {
        let chat = app.selected_mut();
        chat.context.agent = Some("Sisyphus".into());
        chat.context.model = Some("deepseek-v4.1-flash".into());
    }
    paste(&mut app, "kept draft");
    assert!(!app.send_message().unwrap());
    assert_eq!(
        app.selected().transcript.status,
        "Couldn't send the message."
    );
    assert!(app.selected().pending().is_none());
    assert_eq!(app.selected().editor.text(), "kept draft");
    for width in [80, 120] {
        let text = screen_rows(&mut app, width, 24).join("\n");
        assert_eq!(text.matches("Couldn't send the message.").count(), 1);
        println!("SEND REJECTED {width}\n{text}\nEND FRAME");
    }
    if let Some(dir) = dir {
        crate::tui::test_support::dump_scene(dir, "chat-send-failure", &mut app);
    }
    paste(&mut app, " newer");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "kept draft");
}

#[test]
fn uncertain_send_checks_quietly_and_accepts_late_without_resubmitting() {
    use kanto_contracts::runs::submissions::*;
    let mut receipt = None;
    let mut reads = 0;
    let daemon = Loopback::new(move |route, body| match route {
        "/api/app/runtime/default/load" => json(serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => {
            let (_, bytes, _) = original_admission(body, "late-run", 7);
            receipt = Some(
                serde_json::from_slice::<ComposerAdmission>(&bytes)
                    .unwrap()
                    .receipt,
            );
            (403, b"null".to_vec(), false)
        }
        "/api/v3/agent/composer/submission/status" => {
            reads += 1;
            assert_eq!(
                body["reference"],
                serde_json::to_value(&receipt.as_ref().unwrap().reference).unwrap()
            );
            match reads {
                1..=3 => json(serde_json::to_value(ComposerSubmissionStatus::NotObserved).unwrap()),
                4..=6 => (503, b"null".to_vec(), false),
                _ => json(
                    serde_json::to_value(ComposerSubmissionStatus::Accepted(
                        receipt.clone().unwrap(),
                    ))
                    .unwrap(),
                ),
            }
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "original");
    assert!(app.send_message().unwrap());
    pump(&mut app, |app| {
        app.selected()
            .pending()
            .is_some_and(|pending| pending.uncertain)
    });
    let original = app
        .selected()
        .pending()
        .unwrap()
        .submitted()
        .unwrap()
        .clone();
    let message = "Check the chat before sending again.";
    assert_eq!(app.selected().transcript.status, message);
    assert!(!app.send_message().unwrap());
    assert_eq!(app.selected().editor.text(), "original");
    for width in [80, 120] {
        let text = screen_rows(&mut app, width, 24).join("\n");
        assert_eq!(text.matches(message).count(), 1);
        println!("SEND UNCERTAIN {width}\n{text}\nEND FRAME");
    }
    // Read failures and absent observations must not put a dismissed notice back.
    app.selected_mut().transcript.status.clear();
    app.reconnect_run().unwrap();
    pump(&mut app, |app| app.pipes.is_empty());
    assert!(app.selected().transcript.status.is_empty());
    let owner = app.selected().pending().unwrap().owner.clone();
    let (_, bytes, _) =
        original_admission(&serde_json::json!({"submitted":original}), "late-run", 7);
    let mut wrong: ComposerAdmission = serde_json::from_slice(&bytes).unwrap();
    wrong.receipt.reference.nonce.push_str("-wrong");
    for status in [
        Ok(ComposerSubmissionStatus::NotObserved),
        Ok(ComposerSubmissionStatus::Accepted(wrong.receipt)),
    ] {
        app.apply_runtime_envelope(RuntimeEnvelope {
            owner: owner.clone(),
            payload: RuntimeEvent::OriginalObserved {
                generation: owner.request_generation,
                status,
            },
        })
        .unwrap();
        assert!(app.selected().transcript.status.is_empty());
    }
    assert!(app.selected().pending().unwrap().submitted().unwrap() == &original);
    paste(&mut app, " newer");
    app.reconnect_run().unwrap();
    pump(&mut app, |app| app.selected().chat_id() == 7);
    assert!(app.selected().pending().is_none());
    assert_eq!(app.selected().editor.text(), "original newer");
    assert_eq!(user_messages(&app.selected().transcript), ["original"]);
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "original");
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
}

#[test]
fn accepted_send_that_has_not_started_keeps_newer_draft_and_blocks_repeat() {
    let daemon = Loopback::new(|route, body| match route {
        "/api/app/runtime/default/load" => json(serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => {
            std::thread::sleep(std::time::Duration::from_millis(25));
            let (_, bytes, _) = original_admission(body, "accepted-run", 7);
            let mut admission: kanto_contracts::runs::submissions::ComposerAdmission =
                serde_json::from_slice(&bytes).unwrap();
            admission.startup = kanto_contracts::runs::submissions::ComposerStartup::BoundaryFailed;
            json(serde_json::to_value(admission).unwrap())
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "original");
    assert!(app.send_message().unwrap());
    paste(&mut app, " newer");
    pump(&mut app, |app| app.selected().chat_id() == 7);
    assert_eq!(
        app.selected().transcript.status,
        "Check the chat before sending again."
    );
    assert!(!app.send_message().unwrap());
    assert_eq!(app.selected().editor.text(), "original newer");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "original");
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
}

#[test]
fn blank_enter_during_a_run_keeps_attachments_without_sending() {
    let daemon = Loopback::new(|_, _| json(serde_json::Value::Null));
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let owner = app
        .sessions
        .begin_submission(app.selected_id(), "Review greeting".into())
        .unwrap();
    started(&mut app, &owner, 7);
    assert!(app.selected().transcript.running);
    let status = app.selected().transcript.status.clone();

    for draft in ["", " \n\t"] {
        app.selected_mut().editor.set(draft);
        app.selected_mut().context.attachments = vec!["kept-attachment".into()];
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.selected().pending().is_none());
        assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);
        assert_eq!(app.selected().context.attachments, ["kept-attachment"]);
        assert_eq!(app.selected().editor.text(), draft);
        assert_eq!(app.selected().transcript.status, status);
    }
}

#[test]
fn saved_history_send_wait_is_quiet_and_does_not_send_after_loading() {
    let daemon = Loopback::new(|route, _| match route {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/app/chat/runtime/load" | "/api/agent/run/active" => json(serde_json::Value::Null),
        "/api/conversations/transcript" => json(serde_json::json!({
            "project":null,"entries":[],"next_before":null
        })),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_chat(7).unwrap();
    paste(&mut app, "kept draft");
    assert!(!app.send_message().unwrap());
    assert!(app.selected().transcript.status.is_empty());
    pump(&mut app, |app| app.selected().snapshot_loaded());
    assert_eq!(app.selected().editor.text(), "kept draft");
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);
}

#[test]
fn changed_saved_access_leaves_the_draft_unsent_in_either_direction() {
    use kanto_contracts::runs::{access::AccessScope, submissions::SubmitComposerRun};

    for (shown, current) in [
        (AccessScope::FullAccess, AccessScope::ReadOnly),
        (AccessScope::ReadOnly, AccessScope::FullAccess),
    ] {
        let mut first_runtime_read = true;
        let daemon = Loopback::new(move |route, body| match route {
            "/api/conversations/todos" => json(serde_json::json!([])),
            "/api/agent/run/active" => json(serde_json::Value::Null),
            "/api/conversations/transcript" => canonical_user(body, "kept draft"),
            "/api/app/chat/runtime/load" => {
                let access = if std::mem::take(&mut first_runtime_read) {
                    shown
                } else {
                    current
                };
                json(serde_json::json!({
                    "chat_id": 7,
                    "access_scope": access,
                    "agent_id": "saved-agent",
                    "provider_id": "saved-provider",
                    "model_id": "saved-model",
                    "thinking_variant": ThinkingVariant::Default,
                }))
            }
            "/api/v3/agent/composer/submit" => {
                let submitted: SubmitComposerRun =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                assert_eq!(submitted.intent.access_scope, current);
                original_admission(body, "fresh-access-run", 7)
            }
            _ => (404, b"null".to_vec(), false),
        });
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        app.open_chat(7).unwrap();
        pump(&mut app, |app| app.selected().snapshot_loaded());
        assert_eq!(app.selected().next_run_access(), shown);
        paste(&mut app, "kept draft");

        assert!(app.send_message().unwrap());
        pump(&mut app, |app| app.selected().pending().is_none());
        assert_eq!(app.selected().next_run_access(), current);
        assert_eq!(app.selected().editor.text(), "kept draft");
        assert!(!app.selected().transcript.running);
        assert!(app
            .selected()
            .transcript
            .status
            .contains("Saved access changed"));
        assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);

        assert!(app.send_message().unwrap());
        pump(&mut app, |app| app.selected().pending().is_none());
        assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
        assert!(app.selected().editor.is_empty());
    }
}

struct Flow {
    app: TuiApp,
    owner: RequestOwner,
    sequence: i64,
}
impl Flow {
    fn new(prompt: &str) -> Self {
        let mut app = super::app();
        app.selected_mut().context.agent = Some("Build".into());
        app.selected_mut().context.model = Some("Example model".into());
        app.selected_mut().context.thinking = Some(ThinkingVariant::Low);
        app.selected_mut().context.selected_access =
            Some(kanto_contracts::runs::access::AccessScope::WorkspaceWrite);
        paste(&mut app, prompt);
        let owner = app
            .sessions
            .begin_submission(app.selected_id(), prompt.into())
            .unwrap();
        started(&mut app, &owner, 7);
        Self {
            app,
            owner,
            sequence: 0,
        }
    }
    fn event(&mut self, event: AgentEvent) {
        self.sequence += 1;
        observed(&mut self.app, &self.owner, self.sequence, event);
    }
    fn text(&mut self, text: &str) {
        self.event(AgentEvent::AssistantDelta { text: text.into() });
    }
    fn tool(&mut self, name: &str, p: ToolPresentation, output: &str) {
        self.timed_tool(name, p, output, 24);
    }
    fn timed_tool(&mut self, name: &str, p: ToolPresentation, output: &str, duration_ms: u64) {
        self.event(AgentEvent::ToolResult {
            call_id: format!("flow-{}", self.sequence),
            name: name.into(),
            target: p.target.clone(),
            presentation_json: Some(serde_json::to_string(&p).unwrap()),
            output: output.into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: Some(duration_ms),
        });
    }
    fn finish(mut self) -> TuiApp {
        self.event(AgentEvent::RunCompleted);
        self.app
    }
}

#[test]
fn dump_scenes_interactive_retry_is_one_turn_row_until_work_resumes() {
    let mut flow = Flow::new("Check the docs links");
    for user_started in [false, true] {
        flow.event(AgentEvent::RetryScheduled {
            turn: 1,
            attempt: 1,
            max: 5,
            delay_ms: 2_000,
            reason: kanto_contracts::providers::ProviderFailureReason::RateLimit,
            user_started,
        });
        let text = screen(&mut flow.app, 80, 24);
        assert_eq!(
            text.matches("Rate limited · retrying in 2s (1/5)").count(),
            usize::from(user_started)
        );
    }
    if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
        super::super::test_support::dump_scene(
            std::path::Path::new(&dir),
            "chat-rate-limit-retry",
            &mut flow.app,
        );
    }
    flow.event(AgentEvent::TurnStarted {
        turn: 1,
        attempt: 2,
    });
    assert!(!screen(&mut flow.app, 80, 24).contains("Rate limited"));
}

#[test]
fn dump_scenes_failed_turn_retry_preserves_draft_and_adopts_the_receipt() {
    use kanto_contracts::runs::submissions::{RetryOutcome, RetryReceipt, RetryRequest};
    let mut flow = Flow::new("Check the docs links");
    flow.event(AgentEvent::RunFailed {
        message: "private diagnostic".into(),
        stop: None,
        user_started: true,
    });
    let app = &mut flow.app;
    let id = app.selected_id();
    app.selected_mut().editor.insert("Unsent follow-up");
    let dir = std::env::var_os("KANTO_TUI_DUMP_DIR");
    let capture = |app: &mut TuiApp, name: &str| {
        if let Some(dir) = &dir {
            super::super::test_support::dump_terminal_scene(std::path::Path::new(dir), name, app);
        }
    };
    assert!(screen(app, 80, 24).contains("Couldn't finish.  Alt+T Try again"));
    capture(app, "chat-failed-turn-retry");
    key(app, KeyCode::Char('t'), KeyModifiers::ALT);
    assert!(screen(app, 80, 24).contains("Couldn't retry."));
    capture(app, "chat-failed-turn-retry-error");

    let request = RetryRequest {
        runtime_id: app.selected().session().context().runtime_id.clone(),
        chat_id: 7,
        source_run_id: format!("fixture-run-{}", id.0),
        operation_id: "retry-operation-fixture".into(),
    };
    let (sender, receiver) = mpsc::channel();
    app.begin_retry_presentation(request.clone());
    let pending = screen(app, 80, 24);
    assert!(pending.contains("Retrying…"));
    assert!(!pending.contains("Couldn't retry."));
    capture(app, "chat-failed-turn-retrying");
    key(app, KeyCode::Char('t'), KeyModifiers::ALT);
    assert!(app.selected().transcript.transcript.retry_pending());
    assert!(app
        .selected()
        .transcript
        .transcript
        .retry_target()
        .is_some());
    assert!(!app.send_message().unwrap());
    let owner = app
        .sessions
        .capture_request(id, RequestKind::Mutation)
        .unwrap();
    let run = serde_json::from_value(serde_json::json!({
        "run_id":"fresh-retry", "chat_id":7, "title":"Check the docs links"
    }))
    .unwrap();
    sender
        .send(Completion::Retry(
            owner,
            crate::tui::retry::Reply {
                request: request.clone(),
                was_unconfirmed: false,
                result: Ok(RetryOutcome::Accepted(RetryReceipt { request, run })),
            },
        ))
        .unwrap();
    app.apply_completion(receiver.recv().unwrap()).unwrap();
    assert_eq!(app.selected().run().unwrap().ticket.run_id, "fresh-retry");
    assert_eq!(app.selected().editor.text(), "Unsent follow-up");
    assert!(!screen(app, 80, 24).contains("Alt+T Try again"));
    capture(app, "chat-failed-turn-retried");
}

#[test]
fn dump_scenes_activity_fold_toggles_steps_without_hiding_prose() {
    let mut flow = Flow::new("Check the greeting");
    flow.timed_tool(
        "read",
        ToolPresentation {
            kind: K::Read,
            title: "Read".into(),
            target: Some("greeting.rs".into()),
            ..Default::default()
        },
        "greeting source",
        70_000,
    );
    flow.text("The function returns a greeting.");
    flow.event(AgentEvent::AssistantMessageCompleted);
    flow.timed_tool(
        "list",
        ToolPresentation {
            kind: K::List,
            title: "List".into(),
            target: Some("tests/".into()),
            ..Default::default()
        },
        "test files",
        60_000,
    );
    flow.text("Keep the existing checks.");
    let mut app = flow.finish();

    for (width, height) in [(80, 24), (120, 40)] {
        let folded = screen(&mut app, width, height);
        assert_eq!(
            folded.matches("Worked for 2m 10s · 2 steps").count(),
            1,
            "{folded}"
        );
        assert!(folded.contains("The function returns a greeting."));
        assert!(folded.contains("Keep the existing checks."));
        assert!(!folded.contains("greeting.rs"), "{folded}");
    }
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    for (width, height) in [(80, 24), (120, 40)] {
        let opened = screen(&mut app, width, height);
        assert!(
            opened.contains("greeting.rs") && opened.contains("tests/"),
            "{opened}"
        );
    }
    if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
        super::super::test_support::dump_scene(
            std::path::Path::new(&dir),
            "chat-activity-fold-open",
            &mut app,
        );
    }
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!screen(&mut app, 80, 24).contains("greeting.rs"));
}

fn stop_at_limit() -> kanto_contracts::runs::RunStop {
    kanto_contracts::runs::RunStop::UsageLimit {
        provider: "claude".into(),
        account_id: "original".into(),
        account_label: "Personal".into(),
        model: "fixture-model".into(),
        resets_at: Some(kanto_platform::clock::unix_timestamp() + 7_500),
    }
}

#[test]
fn dump_scenes_usage_limit_distinguishes_interactive_and_background_stops() {
    for user_started in [true, false] {
        let mut flow = Flow::new("Review the greeting");
        let mut stop = stop_at_limit();
        let now = 1_794_657_600;
        let kanto_contracts::runs::RunStop::UsageLimit { resets_at, .. } = &mut stop;
        *resets_at = Some(now + 7_500);
        flow.app
            .selected_mut()
            .transcript
            .transcript
            .capture_unix_time = Some(now);
        flow.text("The first check passed.");
        flow.event(AgentEvent::RunFailed {
            message: "Internal provider diagnostic".into(),
            stop: Some(stop),
            user_started,
        });
        for (width, height) in [(80, 24), (120, 40)] {
            let shown = screen(&mut flow.app, width, height);
            assert_eq!(
                shown.matches("Usage limit reached ·").count(),
                usize::from(user_started)
            );
            assert_eq!(shown.contains("Alt+S Resume at reset"), user_started);
            assert_eq!(shown.contains("Alt+U Use another account"), user_started);
            assert!(
                !shown.contains("Internal provider diagnostic")
                    && !shown.contains("Couldn't finish.")
            );
        }
        if user_started {
            if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
                super::super::test_support::dump_scene(
                    std::path::Path::new(&dir),
                    "chat-usage-limit",
                    &mut flow.app,
                );
            }
        }
    }
}

#[test]
fn usage_limit_keys_write_real_continuations_without_sending_the_draft() {
    use kanto_contracts::runs::{
        AgentRunInspection, ResumedRun, RunLifecycleState, RunPhase, UsageLimitResume,
    };
    let stop = stop_at_limit();
    let server_stop = stop.clone();
    let mut scheduled = false;
    let mut resumed = false;
    let mut attempted = 0;
    let daemon = Loopback::new(move |path, body| {
        let limit = |scheduled, resumed: bool| UsageLimitResume {
            stop: server_stop.clone(),
            can_resume: !resumed,
            resume_at_reset: scheduled,
            resumed: resumed.then(|| ResumedRun {
                at: Some(1),
                account_label: Some("Team".into()),
                trigger: Some(kanto_contracts::runs::ResumeTrigger::OtherAccount),
            }),
        };
        match path {
            "/api/runs/fixture-run-1/resume-at-reset" => {
                assert_eq!(body["on"], true);
                attempted += 1;
                if attempted == 1 {
                    return (400, b"null".to_vec(), false);
                }
                scheduled = true;
                json(serde_json::to_value(limit(scheduled, resumed)).unwrap())
            }
            "/api/provider/accounts/list" => {
                assert_eq!(body["provider_id"], "claude");
                json(serde_json::json!([
                    {"provider_id":"claude","id":"original","label":"Personal","enabled":true,"credential_present":true},
                    {"provider_id":"claude","id":"off","label":"Disabled","enabled":false,"credential_present":true},
                    {"provider_id":"claude","id":"team","label":"Team","enabled":true,"credential_present":true}
                ]))
            }
            "/api/runs/fixture-run-1/resume" => {
                assert_eq!(body["account_id"], "team");
                resumed = true;
                json(serde_json::json!({"run_id":"successor","chat_id":7,"title":"Greeting"}))
            }
            "/api/agent/run/inspect" => json(
                serde_json::to_value(AgentRunInspection {
                    run_id: "fixture-run-1".into(),
                    chat_id: 7,
                    status: RunLifecycleState::Failed,
                    phase: RunPhase::Terminal,
                    root_run_id: "fixture-run-1".into(),
                    parent_run_id: None,
                    depth: 0,
                    attempt: 1,
                    last_sequence: 1,
                    settled_through: None,
                    elapsed_ms: None,
                    latest_continuation_run_id: resumed.then(|| "successor".into()),
                    usage_limit: Some(limit(scheduled, resumed)),
                    bot_id: None,
                })
                .unwrap(),
            ),
            _ => json(serde_json::Value::Null),
        }
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let state = |app: &TuiApp| {
        let transcript = &app.selected().transcript.transcript;
        transcript
            .current_limit_block()
            .and_then(|id| transcript.usage_limits.get(&id))
            .unwrap()
            .test_state()
    };
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "Review greeting".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::RunFailed {
            message: stop.message().into(),
            stop: Some(stop),
            user_started: true,
        },
    );
    paste(&mut app, "kept draft");
    key(&mut app, KeyCode::Char('s'), KeyModifiers::ALT);
    pump(&mut app, |app| state(app).0);
    assert_eq!(
        screen(&mut app, 120, 40).matches("Couldn't save.").count(),
        1
    );
    key(&mut app, KeyCode::Char('s'), KeyModifiers::ALT);
    pump(&mut app, |app| state(app).1);
    assert!(screen(&mut app, 120, 40).contains("✓ Alt+S Resume at reset"));

    key(&mut app, KeyCode::Char('u'), KeyModifiers::ALT);
    pump(&mut app, |app| state(app).2 == Some(1));
    let menu = screen(&mut app, 120, 40);
    assert!(
        menu.contains("▌ Team") && !menu.contains("Disabled"),
        "{menu}"
    );
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| state(app).3);
    assert_eq!(app.selected().run().unwrap().ticket.run_id, "successor");
    assert!(screen(&mut app, 120, 40).contains("Resumed on"));
    assert_eq!(app.selected().editor.text(), "kept draft");
    assert_eq!(daemon.count("/api/runs/fixture-run-1/resume-at-reset"), 2);
    assert_eq!(daemon.count("/api/runs/fixture-run-1/resume"), 1);
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);
}

pub(super) fn changes() -> TuiApp {
    let mut flow = Flow::new("Add a greeting function, then make its message clearer.");
    let original = "pub fn greeting() -> &'static str {\n    \"Hello, Kanto!\"\n}\n";
    let changed = "pub fn greeting() -> &'static str {\n    \"Hello, terminal!\"\n}\n";
    flow.text("I'll read the example first, then add a small Rust function.");
    flow.tool(
        "file_read",
        ToolPresentation {
            kind: K::Read,
            target: Some("demo/greeting.txt".into()),
            after: Some("Hello, Kanto!\n".into()),
            ..Default::default()
        },
        "Hello, Kanto!\n",
    );
    flow.text(
        "The example is straightforward. I'll write `demo/greeting.rs` with the same greeting.",
    );
    flow.tool(
        "write_file",
        ToolPresentation {
            kind: K::Write,
            target: Some("demo/greeting.rs".into()),
            before: Some(String::new()),
            after: Some(original.into()),
            ..Default::default()
        },
        "{\"written\":true}",
    );
    flow.text("Now I'll change only the greeting text; the function signature stays the same.");
    flow.tool(
        "edit_file",
        ToolPresentation {
            kind: K::Edit,
            target: Some("demo/greeting.rs".into()),
            before: Some(original.into()),
            after: Some(changed.into()),
            ..Default::default()
        },
        "{\"replacements\":1}",
    );
    flow.text("I'll finish with a small shell-output check.");
    let outcome = CommandOutcome {
        scope: "fixture-only".into(),
        status: CommandStatus::Exited,
        exit_code: Some(0),
        signal: None,
        stdout_bytes: 19,
        stderr_bytes: 0,
        output_lossy: false,
        output_truncated: false,
        cleanup_confirmed: true,
    };
    let output = format!(
        "{}\nstdout:\ngreeting output ok\nstderr:\n",
        serde_json::to_string(&outcome).unwrap()
    );
    flow.tool(
        "command_run",
        ToolPresentation {
            kind: K::Command,
            arguments: serde_json::json!({"command":"printf 'greeting output ok\\n'"}),
            project_details: Some(ProjectToolDetails::Command(outcome)),
            ..Default::default()
        },
        &output,
    );
    flow.text("The greeting is ready. Only the message changed in the edit.");
    flow.finish()
}

pub(super) fn exploration() -> TuiApp {
    let mut flow = Flow::new("Where is the greeting used, and what should we check?");
    flow.text("I'll find the source files and check where `greeting` appears.");
    flow.tool(
        "list_files",
        ToolPresentation {
            kind: K::List,
            target: Some("src/".into()),
            ..Default::default()
        },
        "{\"entries\":[\"main.rs\",\"greeting.rs\"]}",
    );
    flow.tool("grep", ToolPresentation { kind: K::Search, search_query: Some("greeting".into()), ..Default::default() },
        "{\"matches\":[{\"path\":\"src/main.rs\",\"line\":7,\"text\":\"println!(\\\"{}\\\", greeting());\"}]}");
    flow.text("The call is in `src/main.rs`. I'll read the function before suggesting checks.");
    flow.tool(
        "file_read",
        ToolPresentation {
            kind: K::Read,
            target: Some("src/greeting.rs".into()),
            after: Some(
                "pub fn greeting() -> &'static str {\n    \"Hello, terminal!\"\n}\n".into(),
            ),
            ..Default::default()
        },
        "Captured greeting source",
    );
    flow.text("A focused test should verify the returned text:\n\n```rust\nassert_eq!(greeting(), \"Hello, terminal!\");\n```\n\n- Keep the function signature unchanged.\n- Check the exact punctuation in the result.\n\nI'll ask a reviewer to check the edge cases.");
    flow.tool("subagent_start", ToolPresentation { kind: K::Delegate, target: Some("test reviewer".into()), ..Default::default() },
        "{\"status\":\"completed\",\"summary\":\"Check punctuation and the Unicode example\",\"run_id\":\"fixture-review\"}");
    flow.text("The review is back. No source files were changed by this inspection.");
    flow.finish()
}

#[test]
fn mounted_user_inset_keeps_accented_header_and_text_without_blank_accent_rows() {
    let source = "Review the greeting function.\nKeep café and 界 unchanged.";
    for admitted in [false, true] {
        for no_color in [false, true] {
            let mut app = super::app();
            app.state.no_color = no_color;
            if admitted {
                paste(&mut app, source);
                let owner = app
                    .sessions
                    .begin_submission(app.selected_id(), source.into())
                    .unwrap();
                started(&mut app, &owner, 7);
            } else {
                app.selected_mut()
                    .transcript
                    .transcript
                    .upsert_entry(entry(1, "user", source))
                    .unwrap();
            }
            for width in [80, 186] {
                let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
                let mut feedback = None;
                let completed = terminal
                    .draw(|frame| {
                        app.viewport = frame.area();
                        app.prepare_navigation_draw(frame.area());
                        feedback = Some(render(frame, &app));
                    })
                    .unwrap();
                let buffer = completed.buffer.clone();
                let feedback = feedback.unwrap();
                let g = feedback.geometry;
                app.feedback(feedback);
                app.navigation_painted(Rect::new(0, 0, width, 24));
                let rows = buffer
                    .content
                    .chunks(width as usize)
                    .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                    .collect::<Vec<_>>();
                let first = rows
                    .iter()
                    .enumerate()
                    .find(|(y, row)| {
                        *y >= usize::from(g.transcript.y)
                            && row.contains("Review the greeting function.")
                    })
                    .unwrap()
                    .0;
                assert!(
                    rows[first + 1].contains("Keep café and ")
                        && rows[first + 1].contains('界')
                        && rows[first + 1].contains("unchanged.")
                );
                assert!(rows[first - 1].contains("▌ You"));
                assert_ne!(rows[first + 2].trim_matches(['│', ' ']), "▌");
                assert!(rows[first].contains("▌"));
                assert!(rows[first + 1].contains("▌"));
                for y in (first - 1..=first + 1)
                    .chain(g.composer.y as usize..g.composer.bottom() as usize)
                {
                    let area = if y >= g.composer.y as usize {
                        g.composer
                    } else {
                        g.user_surface
                    };
                    for x in area.x..area.right() {
                        assert_eq!(
                            buffer[(x, y as u16)].bg,
                            if no_color {
                                ratatui::style::Color::Reset
                            } else {
                                theme::RAISED
                            },
                            "band fill at {width} ({x}, {y}), admitted={admitted}"
                        );
                    }
                    assert_eq!(
                        buffer[(area.x, y as u16)].symbol(),
                        if area == g.composer { " " } else { "▌" },
                    );
                    assert_eq!(buffer[(area.right() - 1, y as u16)].symbol(), " ");
                }
                assert_eq!(buffer[(g.transcript.x + 2, first as u16)].symbol(), "R");
                assert_eq!(g.editor.x, g.composer.x + 3);
                assert!(!rows[first - 1..=first + 2]
                    .iter()
                    .any(|row| row.contains('▎')));
                assert!(
                    rows[first - 1..=first + 2]
                        .iter()
                        .all(|row| !row.contains("Select model")),
                    "sent messages have no composer model row"
                );
            }
        }
    }
}

#[test]
fn mounted_escape_stops_once_from_transcript_or_composer_without_losing_drafts() {
    for focus in [FocusTarget::Transcript, FocusTarget::Composer] {
        let daemon = Loopback::new(|_, _| json(serde_json::Value::Null));
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        paste(&mut app, "kept draft");
        key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
        assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(daemon.count("/api/agent/run/cancel"), 0);
        let owner = app
            .sessions
            .begin_submission(app.selected_id(), "Review greeting".into())
            .unwrap();
        started(&mut app, &owner, 7);
        paste(&mut app, "kept draft");
        app.selected_mut().transcript.focus = focus;
        for no_color in [false, true] {
            app.state.no_color = no_color;
            for (width, height) in [(80, 24), (160, 48)] {
                let text = screen(&mut app, width, height);
                assert!(text.contains("kept draft"));
                println!("stop {focus:?} {width}x{height} NO_COLOR={no_color}:\n{text}");
            }
        }
        assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
        assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
        app.dispatch_intent(UiIntent::Stop).unwrap();
        pump(&mut app, |app| {
            app.selected().transcript.status == "Waiting for the run to stop…"
        });
        assert_eq!(daemon.count("/api/agent/run/cancel"), 1);
        assert_eq!(app.selected().transcript.focus, focus);
        assert_eq!(app.selected().editor.text(), "kept draft");
        assert!(app.selected().transcript.running);
    }
}

#[test]
fn mounted_picker_escape_dismisses_before_stopping_an_active_run() {
    let daemon = Loopback::new(|_, _| json(serde_json::Value::Null));
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let owner = app
        .sessions
        .begin_submission(app.selected_id(), "Review greeting".into())
        .unwrap();
    started(&mut app, &owner, 7);
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
    paste(&mut app, "Stop");
    assert!(app.selected().transcript.palette.is_open());
    for no_color in [false, true] {
        app.state.no_color = no_color;
        for (width, height) in [(80, 24), (160, 48)] {
            let text = screen(&mut app, width, height);
            assert!(text.contains("Stop generating"));
            println!("stop picker {width}x{height} NO_COLOR={no_color}:\n{text}");
        }
    }
    assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.selected().transcript.palette.is_open());
    assert_eq!(app.selected().transcript.focus, FocusTarget::Transcript);
    assert!(!app.selected().transcript.cancel_requested);
    assert_eq!(daemon.count("/api/agent/run/cancel"), 0);
    assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
    pump(&mut app, |app| {
        app.selected().transcript.status == "Waiting for the run to stop…"
    });
    assert_eq!(daemon.count("/api/agent/run/cancel"), 1);
}

#[test]
fn mounted_chat_tabs_keep_working_until_the_final_status_settles() {
    use kanto_frontend_shared::presentation::row_status::RowStatus;
    let mut flow = Flow::new("Review greeting");
    screen(&mut flow.app, 80, 24);
    assert_eq!(flow.app.sidebar.status_for(7), RowStatus::Working);
    flow.event(AgentEvent::Done);
    screen(&mut flow.app, 80, 24);
    assert_eq!(flow.app.sidebar.status_for(7), RowStatus::Working);
    flow.event(AgentEvent::RunCompleted);
    screen(&mut flow.app, 80, 24);
    assert_eq!(flow.app.sidebar.status_for(7), RowStatus::Working);
}

#[test]
fn compact_flow_keeps_prose_between_tools_and_exact_sources_available() {
    let mut app = changes();
    app.selected_mut()
        .transcript
        .transcript
        .set_tool_calls(ToolCallView::Compressed);
    app.selected_mut().transcript.transcript.open_runs();
    let image = screen(&mut app, 186, 60);
    assert!(
        image.contains("same greeting")
            && image.contains("function signature stays")
            && image.contains("greeting output ok")
    );
    assert!(
        image.contains("demo/greeting.txt")
            && image.contains("demo/greeting.rs")
            && image.contains("Hello, terminal!")
    );
    assert!(
        !image.contains("{\"written\"")
            && !image.contains("{\"replacements\"")
            && !image.contains("stdout_bytes")
    );
    assert!(
        !image.contains("c copy"),
        "copy is offered only on an explicitly selected call"
    );
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.clipboard_request.take().unwrap().text,
        "Hello, Kanto!\n"
    );
}

#[test]
fn long_inset_navigation_keeps_the_selected_call_header_visible_not_its_padding() {
    let mut flow = Flow::new("Review these captured files.");
    flow.tool(
        "file_read",
        ToolPresentation {
            kind: K::Read,
            target: Some("small.txt".into()),
            ..Default::default()
        },
        "small source",
    );
    let source = (0..100)
        .map(|line| format!("captured source row {line}\n"))
        .collect::<String>();
    flow.tool(
        "write_file",
        ToolPresentation {
            kind: K::Write,
            target: Some("long.txt".into()),
            before: Some(String::new()),
            after: Some(source.clone()),
            ..Default::default()
        },
        "write receipt",
    );
    let mut app = flow.finish();
    app.selected_mut().transcript.transcript.open_runs();
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    for width in [80, 120, 186] {
        let image = screen(&mut app, width, 24);
        assert!(
            image.contains("✓ Wrote long.txt") && image.contains("c copy…"),
            "width {width}: selecting an inset must not scroll its header out of view"
        );
        assert!(screen(&mut app, width, 24).contains("✓ Wrote long.txt"));
    }
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.clipboard_request.take().unwrap().text, source);
}

#[test]
fn binding_reads_recover_quietly_without_replacing_the_workspace_or_draft() {
    let mut reads = 0;
    let daemon = Loopback::new(move |route, _| {
        if matches!(
            route,
            "/api/events" | "/api/conversations/page" | "/api/attention/list" | "/api/runs/list"
        ) {
            return (404, b"null".to_vec(), false);
        }
        assert_eq!(route, "/api/conversations/transcript");
        reads += 1;
        if reads == 1 {
            return (503, b"null".to_vec(), false);
        }
        json(
            serde_json::json!({"entries":[],"next_before":null,"project":{
                "record":null,"directory":{"id":if reads == 2 { "" } else { "fixture-project" },
                "label":"Garden","path":"/work/garden"}
            }}),
        )
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let session = app.state.connection.clone();
    app.sessions
        .open_chat(&session, 7, || {
            (
                ChatView::new(&session, false, &Default::default()),
                WorkbenchOwner::default(),
            )
        })
        .unwrap();
    let tab = app.selected_id();
    app.selected_mut()
        .workbench
        .mount(&session, 7, "fixture-project", tab)
        .unwrap();
    app.selected_mut().chat_project = Some(
        serde_json::from_value(serde_json::json!({
            "record":null,"directory":{"id":"fixture-project","label":"Kept","path":"/work/kept"}
        }))
        .unwrap(),
    );
    paste(&mut app, "kept draft");
    let status = app.selected().transcript.status.clone();
    app.load_binding(tab).unwrap();
    pump(&mut app, |app| {
        assert_eq!(app.selected().transcript.status, status);
        assert_eq!(app.selected().editor.text(), "kept draft");
        assert_eq!(
            app.selected().workbench.pane.as_ref().unwrap().project_id(),
            "fixture-project"
        );
        app.selected()
            .chat_project
            .as_ref()
            .unwrap()
            .directory
            .as_ref()
            .unwrap()
            .label
            == "Garden"
    });
    assert_eq!(daemon.count("/api/conversations/transcript"), 3);
    for width in [80, 120] {
        println!(
            "BINDING {width}\n{}\nEND FRAME",
            screen_rows(&mut app, width, 24).join("\n")
        );
    }
}

#[test]
fn failed_project_choice_stays_in_the_picker_and_keeps_the_project_and_draft() {
    check_failed_project_choice(None);
}

pub(super) fn check_failed_project_choice(dir: Option<&std::path::Path>) {
    let mut choices = 0;
    let daemon = Loopback::new(move |route, body| match route {
        "/api/workspaces/list" => json(serde_json::json!([
            {"id":"garden","label":"Garden","path":"/work/garden"}
        ])),
        "/api/projects/open" => {
            choices += 1;
            if choices == 1 {
                (403, b"null".to_vec(), false)
            } else {
                opened_garden(body, "garden")
            }
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.selected_mut().context.project = ContextPin::Pinned("kept".into());
    paste(&mut app, "kept draft");
    app.open_picker(PickerKind::Projects.into(), false).unwrap();
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .palette
            .rows()
            .iter()
            .any(|row| row.label == "Garden")
    });
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let message = "Couldn't switch the project.";
    pump(&mut app, |app| {
        app.selected().transcript.palette.status() == message
    });
    for width in [80, 120] {
        let text = screen_rows(&mut app, width, 24).join("\n");
        assert_eq!(text.matches(message).count(), 1);
        println!("PROJECT {width}\n{text}\nEND FRAME");
    }
    if let Some(dir) = dir {
        crate::tui::test_support::dump_scene(dir, "project-picker-rejection", &mut app);
    }
    assert!(!app.selected().transcript.status.contains(message));
    assert_eq!(app.selected().effective_project().as_deref(), Some("kept"));
    assert_eq!(app.selected().editor.text(), "kept draft");
    assert_eq!(daemon.count("/api/projects/open"), 1);
    // A disconnected choice has the same local failure, without sending a write.
    app.state.runtime = None;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.selected().transcript.palette.status(), message);
    assert_eq!(daemon.count("/api/projects/open"), 1);
    app.state.runtime = Some(runtime.handle().clone());
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.selected().transcript.palette.status().contains(message));
    pump(&mut app, |app| {
        app.selected().effective_project().as_deref() == Some("garden")
    });
    assert!(!app.selected().transcript.palette.is_open());
    assert_eq!(app.selected().editor.text(), "kept draft");
}

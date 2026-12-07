//! Fixtures for the same production retained observation owner.
//! These are not packaged/native/authority acceptance.
use super::*;
use crate::tui::observation::{RunResume, RunSnapshot};
use kanto_contracts::runs::{ActiveAgentRun, RunLifecycleState};

fn snapshot(
    ticket: RunTicket,
    cursor: i64,
    sequence: i64,
    through: i64,
    replay_after: i64,
    entries: Vec<TranscriptEntry>,
) -> RunSnapshot {
    let run = ActiveAgentRun {
        run_id: ticket.run_id.clone(),
        chat_id: ticket.chat_id,
        status: RunLifecycleState::Completed,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        snapshot_sequence: sequence,
        transcript_message_id: through,
        replay_after,
        pending_questions: Vec::new(),
    };
    RunSnapshot::new(
        ticket,
        cursor,
        run,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries,
            next_before: None,
        },
    )
    .unwrap()
}
fn first_output(app: &TuiApp) -> BlockId {
    BlockId(
        app.selected()
            .transcript
            .transcript
            .lines()
            .iter()
            .find(|line| {
                line.anchor.line == 0 && !matches!(line.layout, SourceLayout::UserText { .. })
            })
            .unwrap()
            .anchor
            .block,
    )
}

fn source(app: &TuiApp, id: TabId, block: BlockId) -> String {
    let transcript = &app.sessions.get(id).unwrap().transcript.transcript;
    let ActionResult::Copy(text) = transcript
        .action(TranscriptAction::CopyBlock(
            transcript.block_target(block).unwrap(),
        ))
        .unwrap()
    else {
        panic!("not source")
    };
    text
}

#[test]
fn initial_history_read_stays_quiet_keeps_text_and_recovers() {
    let mut reads = 0;
    let daemon = Loopback::new(move |path, _| match path {
        "/api/app/chat/runtime/load" => {
            reads += 1;
            if reads == 1 {
                (500, b"null".to_vec(), false)
            } else {
                json(serde_json::Value::Null)
            }
        }
        "/api/agent/run/active" => json(serde_json::Value::Null),
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/conversations/transcript" => {
            let mut row = entry(10, "assistant", "Shown text");
            if reads == 2 {
                row.content_chars = 0;
            }
            json(
                serde_json::to_value(TranscriptPage {
                    started_by: None,
                    bot_ids: Vec::new(),
                    running_since: None,
                    project: None,
                    seen_through: None,
                    next_before: None,
                    entries: vec![row],
                })
                .unwrap(),
            )
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let handle = app.state.runtime.take();
    app.open_chat(7).unwrap();
    let id = app.selected_id();
    let block = app
        .selected_mut()
        .transcript
        .transcript
        .upsert_entry(entry(10, "assistant", "Shown text"))
        .unwrap();
    app.selected_mut().transcript.content.insert(10, block);
    app.selected_mut().transcript.next_before = Some(10);
    app.selected_mut().transcript.status.clear();
    paste(&mut app, "Next draft");
    let reading = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: block.0,
            line: 0,
            byte: 0,
        },
        viewport_row: 0,
    };
    app.selected_mut().reading = reading;
    let revision = app.selected().editor.revision();
    app.state.runtime = handle;
    app.load_initial_history(id).unwrap();
    pump(&mut app, |app| {
        app.selected().transcript.history_read.1 == 1
    });
    assert_eq!(source(&app, id, block), "Shown text");
    assert!(app.selected().transcript.status.is_empty());
    assert_eq!(app.selected().transcript.next_before, Some(10));
    assert!(!app.selected().snapshot_loaded());
    assert_eq!(app.selected().reading, reading);
    for width in [120, 80] {
        println!(
            "FRAME initial-{width}\n{}\nEND FRAME",
            screen_rows(&mut app, width, 24).join("\n")
        );
    }
    pump(&mut app, |app| {
        app.selected().transcript.history_read.1 == 2
    });
    assert_eq!(source(&app, id, block), "Shown text");
    assert_eq!(app.selected().transcript.next_before, Some(10));
    assert!(app.selected().transcript.status.is_empty());
    assert!(!app.selected().snapshot_loaded());
    pump(&mut app, |app| app.selected().snapshot_loaded());
    assert_eq!(source(&app, id, block), "Shown text");
    assert!(app.selected().transcript.status.is_empty());
    assert_eq!(app.selected().editor.revision(), revision);
    assert_eq!(app.selected().editor.text(), "Next draft");
    app.selected_mut().editor.undo();
    assert!(app.selected().editor.is_empty());
    assert_eq!(daemon.count("/api/app/chat/runtime/load"), 3);
}

#[test]
fn history_reload_hydrates_clipped_script_with_only_one_child_loaded() {
    use kanto_contracts::{
        conversations::transcript::CONTENT_CHARS, device_preferences::CodemodeCallView,
        tools::ToolPresentation,
    };

    let prefix = CONTENT_CHARS as usize;
    let audit = serde_json::json!({
        "code": "return 'done';",
        "model": {"text": "script result"},
        "calls": [
            {"call_id": "script:js:0", "name": "read", "ok": false,
             "output_preview": format!("Missing file 雪\n{}", "雪".repeat(prefix * 2))},
            {"call_id": "script:js:1", "name": "list", "ok": true}
        ]
    })
    .to_string();
    let total = audit.chars().count() as u64;
    let allow_content = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let content_enabled = allow_content.clone();
    let daemon = Loopback::new(move |path, body| match path {
        "/api/agent/run/active" | "/api/app/chat/runtime/load" => json(serde_json::Value::Null),
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/conversations/transcript" => {
            let mut child = entry(9, "tool", "ok");
            child.tool_call_id = Some("script:js:1".into());
            child.message.tool_name = Some("list".into());
            child.message.tool_success = Some(true);
            child.message.tool_presentation_json = Some(
                serde_json::to_string(&ToolPresentation {
                    parent_call_id: Some("script".into()),
                    script_method: Some("files.list".into()),
                    ..Default::default()
                })
                .unwrap(),
            );
            let mut exec = entry(11, "tool", &audit.chars().take(prefix).collect::<String>());
            exec.tool_call_id = Some("script".into());
            exec.message.tool_name = Some("exec".into());
            exec.message.tool_success = Some(true);
            exec.content_chars = total;
            let entries = if body["request"]["through"] == 0 {
                vec![]
            } else {
                vec![child, exec]
            };
            json(
                serde_json::to_value(TranscriptPage {
                    started_by: None,
                    bot_ids: Vec::new(),
                    running_since: None,
                    project: None,
                    entries,
                    next_before: None,
                    seen_through: None,
                })
                .unwrap(),
            )
        }
        "/api/conversations/content" => {
            assert_eq!(body["request"]["message_id"], 11);
            if !content_enabled.load(std::sync::atomic::Ordering::Relaxed) {
                return (500, b"null".to_vec(), false);
            }
            let offset = body["request"]["offset"].as_u64().unwrap() as usize;
            assert!(offset == prefix || offset == 2 * prefix);
            json(
                serde_json::to_value(ContentPage {
                    text: audit.chars().skip(offset).take(prefix).collect(),
                    total_chars: total,
                })
                .unwrap(),
            )
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_chat(7).unwrap();
    let transcript = &mut app.selected_mut().transcript.transcript;
    transcript.set_codemode_calls(CodemodeCallView::Script);
    transcript.set_tool_calls(ToolCallView::Full);
    let shown = |app: &TuiApp| {
        app.selected()
            .transcript
            .transcript
            .lines()
            .iter()
            .map(SourceLine::searchable_text)
            .collect::<Vec<_>>()
            .join("\n")
    };
    pump(&mut app, |app| app.selected().snapshot_loaded());
    let preview = shown(&app);
    assert!(preview.contains("Ran a script · 1 tool"), "{preview}");
    assert!(preview.contains("files.list"), "{preview}");

    allow_content.store(true, std::sync::atomic::Ordering::Relaxed);
    let block = app.selected().transcript.content[&11];
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .transcript
            .next_content_request(block)
            .is_none()
    });
    let shown = shown(&app);
    assert!(shown.contains("Ran a script · 2 tools"), "{shown}");
    assert!(shown.contains("Failed  read"), "{shown}");
    assert!(shown.contains("files.list"), "{shown}");
    assert!(shown.contains("script result"), "{shown}");
}

#[test]
fn older_history_read_stays_quiet_rejects_stale_pages_and_recovers() {
    let mut reads = 0;
    let daemon = Loopback::new(move |path, _| {
        if path != "/api/conversations/transcript" {
            return json(serde_json::Value::Null);
        }
        reads += 1;
        if reads == 1 {
            return (500, b"null".to_vec(), false);
        }
        json(
            serde_json::to_value(TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                next_before: None,
                entries: vec![entry(
                    if reads == 2 { 11 } else { 9 },
                    "assistant",
                    "Earlier text",
                )],
            })
            .unwrap(),
        )
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let handle = app.state.runtime.take();
    app.open_chat(7).unwrap();
    let id = app.selected_id();
    let block = app
        .selected_mut()
        .transcript
        .transcript
        .upsert_entry(entry(10, "assistant", "Shown text"))
        .unwrap();
    app.selected_mut().transcript.content.insert(10, block);
    app.selected_mut().transcript.next_before = Some(10);
    app.selected_mut().transcript.status.clear();
    paste(&mut app, "Next draft");
    app.state.runtime = handle;
    app.load_older().unwrap();
    for attempt in [1, 2] {
        pump(&mut app, |app| {
            app.selected().transcript.history_read.1 == attempt
        });
        assert!(app.selected().transcript.status.is_empty());
        assert_eq!(app.selected().transcript.next_before, Some(10));
        assert_eq!(source(&app, id, block), "Shown text");
        assert!(!app.selected().transcript.content.contains_key(&11));
    }
    pump(&mut app, |app| !app.selected().transcript.history_pending);
    assert!(app.selected().transcript.content.contains_key(&9));
    assert!(app.selected().transcript.status.is_empty());
    assert_eq!(app.selected().editor.text(), "Next draft");
    assert_eq!(daemon.count("/api/conversations/transcript"), 3);
}

#[test]
fn content_read_stays_quiet_keeps_its_frontier_and_recovers() {
    let mut reads = 0;
    let daemon = Loopback::new(move |path, _| {
        if path != "/api/conversations/content" {
            return json(serde_json::Value::Null);
        }
        reads += 1;
        if reads == 1 || reads == 3 {
            return (500, b"null".to_vec(), false);
        }
        json(
            serde_json::to_value(ContentPage {
                text: " text".into(),
                total_chars: if reads == 2 { 11 } else { 10 },
            })
            .unwrap(),
        )
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let handle = app.state.runtime.take();
    app.open_chat(7).unwrap();
    let id = app.selected_id();
    let mut row = entry(10, "assistant", "Shown");
    row.content_chars = 10;
    let block = app
        .selected_mut()
        .transcript
        .transcript
        .upsert_entry(row)
        .unwrap();
    app.selected_mut().transcript.content.insert(10, block);
    app.selected_mut().transcript.status.clear();
    paste(&mut app, "Next draft");
    let frontier = app
        .selected()
        .transcript
        .transcript
        .next_content_request(block);
    app.state.runtime = handle;
    app.prefetch_content(id).unwrap();
    for attempt in [1, 2] {
        pump(&mut app, |app| {
            app.selected().transcript.content_read.1 == attempt
        });
        assert!(app.selected().transcript.status.is_empty());
        assert!(app.selected().transcript.content_errors.is_empty());
        assert_eq!(
            app.selected()
                .transcript
                .transcript
                .next_content_request(block),
            frontier
        );
        assert!(screen(&mut app, 120, 24).contains("Shown"));
    }
    pump(&mut app, |app| !app.selected().transcript.content_pending);
    assert_eq!(daemon.count("/api/conversations/content"), 3);
    assert_eq!(app.selected().transcript.content_errors.get(&10), Some(&5));
    assert_eq!(
        app.selected()
            .transcript
            .transcript
            .next_content_request(block),
        frontier
    );
    app.prefetch_content(id).unwrap();
    assert!(!app.selected().transcript.content_pending);
    app.handle_command("/reload-content").unwrap();
    pump(&mut app, |app| !app.selected().transcript.content_pending);
    assert_eq!(source(&app, id, block), "Shown text");
    assert!(app.selected().transcript.status.is_empty());
    assert_eq!(app.selected().editor.text(), "Next draft");
    assert_eq!(daemon.count("/api/conversations/content"), 4);
}

#[test]
fn exact_terminal_snapshot_installs_committed_history_before_sparse_replay_from_its_cursor() {
    let committed = "已提交 e\u{301} 👩‍💻▎\r\n\r末尾\n";
    let daemon = Loopback::new(move |path, body| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/app/runtime/default/load" => json(serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => original_admission(body, "captured-run", 7),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            assert_eq!(body["run_id"], "captured-run");
            json(
                serde_json::json!({"run_id":"captured-run","chat_id":7,"status":"completed",
                "mode":"build","snapshot_sequence":5,"transcript_message_id":2,"replay_after":3}),
            )
        }
        "/api/conversations/transcript" => {
            let request: TranscriptRequest =
                serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.chat_id, 7);
            json(
                serde_json::to_value(TranscriptPage {
                    started_by: None,
                    bot_ids: Vec::new(),
                    running_since: None,
                    project: None,
                    seen_through: None,
                    next_before: None,
                    entries: if request.through == 0 {
                        vec![]
                    } else {
                        assert_eq!(request.through, 2);
                        vec![
                            entry(1, "user", "original"),
                            entry(2, "assistant", committed),
                        ]
                    },
                })
                .unwrap(),
            )
        }
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            assert_eq!(body["run_id"], "captured-run");
            assert_eq!(body["after_sequence"], 3);
            (
                200,
                [
                    stream_frame(
                        4,
                        AgentEvent::ThinkingDelta {
                            text: "未提交▎\r\n尾\n".into(),
                        },
                    ),
                    stream_frame(5, AgentEvent::RunCompleted),
                ]
                .concat(),
                true,
            )
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "original");
    let id = app.selected_id();
    let editor = &app.selected().editor as *const _;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.sessions
            .get(id)
            .unwrap()
            .run()
            .is_some_and(|run| run.ending == Some(RunEnding::Completed))
    });
    let block = app.selected().transcript.content[&2];
    assert_eq!(source(&app, id, block).as_bytes(), committed.as_bytes());
    assert_eq!(
        app.selected().transcript.transcript.revision(block),
        Some(1)
    );
    assert_eq!(&app.selected().editor as *const _, editor);
    assert_eq!(user_messages(&app.selected().transcript), ["original"]);
    let rendered = screen(&mut app, 120, 40);
    assert!(rendered.contains("已提交") && rendered.contains("未提交"));
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
    for forbidden in [
        "/api/v2/agent/run/start",
        "/api/agent/run/inspect",
        "/api/agent/run/active",
    ] {
        assert_eq!(daemon.count(forbidden), 0);
    }
}

#[test]
fn exact_snapshot_unsupported_404_is_incompatible_and_never_looks_up_latest_or_restarts() {
    let daemon = Loopback::new(|path, body| match path {
        "/api/app/runtime/default/load" => json(serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => original_admission(body, "captured-run", 7),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => (404, b"null".to_vec(), false),
        "/api/agent/run/cancel" => {
            assert_eq!(body["run_id"], "captured-run");
            json(serde_json::Value::Null)
        }
        "/api/conversations/transcript" => canonical_user(body, "original"),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "original");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        daemon.count(kanto_contracts::daemon::observation::RUN_SNAPSHOT) == 4
            && app
                .selected()
                .run()
                .is_some_and(|run| run.unresolved() && run.transport_error.is_some())
    });
    assert!(app.pipes.is_empty());
    assert_eq!(
        daemon.count(kanto_contracts::daemon::observation::RUN_SNAPSHOT),
        4
    );
    assert_eq!(app.selected().transcript.status, runs::OBSERVATION_LOST);
    assert!(!app.selected().transcript.running);
    assert!(app.selected().run().unwrap().ending.is_none());

    app.selected_mut().transcript.focus = FocusTarget::Composer;
    paste(&mut app, "next draft");
    let revision = app.selected().editor.revision();
    assert!(app.picker_context(false).run_active);
    assert!(!key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL));
    pump(&mut app, |app| {
        app.selected().transcript.status == "Waiting for the run to stop…"
    });
    assert_eq!(daemon.count("/api/agent/run/cancel"), 1);
    assert_eq!(app.selected().editor.text(), "next draft");
    assert_eq!(app.selected().editor.revision(), revision);
    app.selected_mut().editor.undo();
    assert!(app.selected().editor.is_empty());
    assert!(app.selected().run().unwrap().ending.is_none());

    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
    assert_eq!(
        daemon.count(kanto_contracts::daemon::observation::RUN_EVENTS),
        0
    );
    for forbidden in [
        "/api/v2/agent/run/start",
        "/api/agent/run/inspect",
        "/api/agent/run/active",
        "/api/conversations/access",
    ] {
        assert_eq!(daemon.count(forbidden), 0);
    }
}

#[test]
fn snapshot_cannot_split_a_live_block_across_the_commit_cursor_and_retains_source_and_undo() {
    let mut app = app();
    paste(&mut app, "original");
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    let exact = format!("{}▎\r\n\r尾\n", "文 e\u{301} 👩‍💻".repeat(12_000));
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::ThinkingDelta {
            text: exact.clone(),
        },
    );
    let reasoning = first_output(&app);
    app.selected_mut()
        .transcript
        .transcript
        .set_block_expanded(reasoning, Some(true));
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::AssistantDelta {
            text: "unfinished▎\r\n".into(),
        },
    );
    observed(
        &mut app,
        &owner,
        3,
        AgentEvent::ThinkingDelta {
            text: "later reasoning".into(),
        },
    );
    let exact = format!("{exact}later reasoning");
    let reading = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: reasoning.0,
            line: 1,
            byte: 2,
        },
        viewport_row: 3,
    };
    app.selected_mut().reading = reading;
    app.selected_mut()
        .transcript
        .transcript
        .set_reading(reading);
    paste(&mut app, "next draft");
    let revision = app.selected().editor.revision();
    app.selected_mut()
        .context
        .attachments
        .push("new-upload".into());
    let old = app.selected().run().unwrap().ticket.clone();
    let changed = snapshot(
        old.clone(),
        3,
        4,
        2,
        2,
        vec![
            entry(1, "user", "original"),
            entry(2, "assistant", "canonical committed answer"),
        ],
    );
    let error = app
        .install_run_observation(&owner, changed)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Could not match the live answer"));
    assert_eq!(source(&app, id, reasoning).as_bytes(), exact.as_bytes());
    assert_eq!(app.selected().reading, reading);
    assert_eq!(app.selected().editor.revision(), revision);
    assert_eq!(app.selected().context.attachments, ["new-upload"]);
    assert_eq!(app.selected().run().unwrap().ticket, old);
    assert_eq!(app.selected().run().unwrap().cursor, 3);
    assert!(app.selected().run().unwrap().ending.is_none());
    assert!(!app.selected().transcript.content.contains_key(&2));
    app.selected_mut().editor.undo();
    assert!(app.selected().editor.is_empty());
}

#[test]
fn reconnect_after_a_missed_save_uses_canonical_history_and_replays_only_the_tail() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::AssistantDelta {
            text: "partial answer".into(),
        },
    );
    let ticket = app.selected().run().unwrap().ticket.clone();
    let resume = app
        .install_run_observation(
            &owner,
            snapshot(
                ticket,
                1,
                3,
                2,
                2,
                vec![
                    entry(1, "user", "original"),
                    entry(2, "assistant", "partial answer, now saved"),
                ],
            ),
        )
        .unwrap();
    let saved = app.selected().transcript.content[&2];
    assert_eq!(source(&app, id, saved), "partial answer, now saved");
    assert_eq!(resume.after_sequence, 2);
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::SequencedAgent(
            owner.request_generation,
            resume.ticket,
            SequencedAgentEvent {
                sequence: 3,
                event: AgentEvent::RunCompleted,
            },
        ),
    })
    .unwrap();
    assert_eq!(
        app.selected().run().unwrap().ending,
        Some(RunEnding::Completed)
    );
    assert_eq!(
        screen(&mut app, 120, 40).matches("partial answer").count(),
        1
    );
}

#[test]
fn reconnect_after_save_replaces_committed_live_blocks_and_keeps_the_uncommitted_tail() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::AssistantDelta {
            text: "saved answer 界\n".into(),
        },
    );
    observed(&mut app, &owner, 2, AgentEvent::AssistantMessageCompleted);
    observed(
        &mut app,
        &owner,
        3,
        AgentEvent::ThinkingDelta {
            text: "unfinished thought 🙂\n".into(),
        },
    );
    let tail = BlockId(
        app.selected()
            .transcript
            .transcript
            .lines()
            .last()
            .unwrap()
            .anchor
            .block,
    );
    app.selected_mut()
        .transcript
        .transcript
        .set_block_expanded(tail, Some(true));
    paste(&mut app, "next unsent draft");
    let old = app.selected().run().unwrap().ticket.clone();
    let resume = app
        .install_run_observation(
            &owner,
            snapshot(
                old,
                3,
                4,
                2,
                2,
                vec![
                    entry(1, "user", "original"),
                    entry(2, "assistant", "saved answer 界\n"),
                ],
            ),
        )
        .unwrap();
    let saved = app.selected().transcript.content[&2];
    assert_eq!(source(&app, id, saved), "saved answer 界\n");
    assert_eq!(source(&app, id, tail), "unfinished thought 🙂\n");
    assert_eq!(app.selected().editor.text(), "next unsent draft");
    for (sequence, text) in [(3, "unfinished thought 🙂\n"), (4, "continued\n")] {
        app.apply_runtime_envelope(RuntimeEnvelope {
            owner: owner.clone(),
            payload: RuntimeEvent::SequencedAgent(
                owner.request_generation,
                resume.ticket.clone(),
                SequencedAgentEvent {
                    sequence,
                    event: AgentEvent::ThinkingDelta { text: text.into() },
                },
            ),
        })
        .unwrap();
    }
    assert_eq!(source(&app, id, tail), "unfinished thought 🙂\ncontinued\n");
    // A later completion for the retained tail must not touch retired blocks.
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::SequencedAgent(
            owner.request_generation,
            resume.ticket.clone(),
            SequencedAgentEvent {
                sequence: 5,
                event: AgentEvent::RunCompleted,
            },
        ),
    })
    .unwrap();
    assert_eq!(
        app.selected().run().unwrap().ending,
        Some(RunEnding::Completed)
    );
    let rendered = screen(&mut app, 120, 40);
    assert_eq!(rendered.matches("saved answer").count(), 1);
}

#[test]
fn unchanged_canonical_snapshot_rebases_floor_without_reappending_received_tail_or_resetting_stop()
{
    let mut app = app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::ThinkingDelta {
            text: "思考▎\r\n\r\n".into(),
        },
    );
    let block = first_output(&app);
    app.selected_mut()
        .transcript
        .transcript
        .set_block_expanded(block, Some(true));
    app.selected_mut().transcript.cancel_requested = true;
    let old = app.selected().run().unwrap().ticket.clone();
    let snap = snapshot(old, 1, 2, 0, 0, vec![]);
    let resume = app.install_run_observation(&owner, snap).unwrap();
    assert!(app.selected().transcript.cancel_requested);
    for (sequence, event) in [
        (
            1,
            AgentEvent::ThinkingDelta {
                text: "思考▎\r\n\r\n".into(),
            },
        ),
        (
            2,
            AgentEvent::ThinkingDelta {
                text: "追加\n".into(),
            },
        ),
        (
            3,
            AgentEvent::RunCancelled {
                message: "observed stop".into(),
            },
        ),
    ] {
        app.apply_runtime_envelope(RuntimeEnvelope {
            owner: owner.clone(),
            payload: RuntimeEvent::SequencedAgent(
                owner.request_generation,
                resume.ticket.clone(),
                SequencedAgentEvent { sequence, event },
            ),
        })
        .unwrap();
    }
    assert_eq!(source(&app, id, block), "思考▎\r\n\r\n追加\n");
    assert!(!app.selected().transcript.cancel_requested);
    assert_eq!(
        app.selected().run().unwrap().ending,
        Some(RunEnding::Cancelled)
    );
    assert_eq!(app.selected().run().unwrap().cursor, 3);
}

#[test]
fn stale_reader_same_label_new_epoch_and_wrong_cursor_cannot_install_a_snapshot() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    let ticket = app.selected().run().unwrap().ticket.clone();
    let mut stale = owner.clone();
    stale.session = Session::new(
        owner.session.connection().clone(),
        owner.session.context().clone(),
    );
    assert!(app
        .install_run_observation(&stale, snapshot(ticket.clone(), 0, 1, 0, 0, vec![]))
        .is_err());
    let new_owner = app.sessions.capture_request(id, RequestKind::Run).unwrap();
    assert!(app
        .install_run_observation(&owner, snapshot(ticket.clone(), 0, 1, 0, 0, vec![]))
        .is_err());
    assert!(app
        .install_run_observation(&new_owner, snapshot(ticket, 1, 1, 0, 0, vec![]))
        .is_err());
    assert_eq!(app.selected().run().unwrap().cursor, 0);
    assert!(app.selected().run().unwrap().ending.is_none());
}

#[test]
fn sent_message_is_replaced_only_by_its_canonical_user_id() {
    let mut app = app();
    let view = &mut app.selected_mut().transcript;
    view.transcript
        .sent_message(7, Some(3), "same prompt".into());
    let block = view.transcript.lines()[0].anchor.block;
    view.transcript
        .upsert_entry(entry(4, "user", "same prompt"))
        .unwrap();
    assert_eq!(user_messages(view), ["same prompt", "same prompt"]);
    assert!(view
        .transcript
        .upsert_entry(entry(3, "assistant", "same prompt"))
        .is_err());
    assert_eq!(user_messages(view), ["same prompt", "same prompt"]);
    view.transcript
        .upsert_entry(entry(3, "user", "actual canonical display"))
        .unwrap();
    assert_eq!(
        user_messages(view),
        ["actual canonical display", "same prompt"]
    );
    assert_eq!(view.transcript.lines()[0].anchor.block, block);
}

#[test]
fn genuine_preparation_failure_before_submit_is_definite_and_keeps_newer_unicode_undo() {
    let daemon = Loopback::new(|path, _| match path {
        "/api/app/runtime/default/load" => {
            std::thread::sleep(std::time::Duration::from_millis(25));
            (403, b"null".to_vec(), false)
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "original");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    paste(&mut app, " newer 界👩‍💻\r\n");
    pump(&mut app, |app| !app.selected().transcript.running);
    assert!(app.selected().pending().is_none());
    assert_eq!(
        app.selected().transcript.status,
        "Couldn't send the message."
    );
    assert_eq!(app.selected().editor.text(), "original newer 界👩‍💻\r\n");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "original");
    for route in [
        "/api/v3/agent/composer/submit",
        "/api/v3/agent/composer/submission/status",
        "/api/v2/agent/run/start",
    ] {
        assert_eq!(daemon.count(route), 0);
    }
}

#[test]
fn run_resume_requires_exact_snapshot_bounds_not_guessed_terminal_sequences() {
    let ticket = RunTicket {
        run_id: "exact".into(),
        chat_id: 7,
        accepted_sequence: 4,
    };
    let snap = snapshot(ticket.clone(), 4, 8, 0, 3, vec![]);
    let mut resume = RunResume {
        ticket: RunTicket {
            accepted_sequence: 8,
            ..ticket
        },
        after_sequence: 3,
        replay_through: 8,
    };
    assert!(resume.valid_for(&snap.run));
    resume.after_sequence = 0;
    assert!(!resume.valid_for(&snap.run));
    resume.after_sequence = 3;
    resume.ticket.accepted_sequence = 7;
    assert!(!resume.valid_for(&snap.run));
}

#[test]
fn canonical_pages_require_exact_chat_cutoff_order_cursor_and_full_bounded_scalar_prefix() {
    let request = TranscriptRequest {
        chat_id: 7,
        before: Some(5),
        through: 4,
        limit: 2,
    };
    let page = TranscriptPage {
        started_by: None,
        bot_ids: Vec::new(),
        running_since: None,
        project: None,
        seen_through: None,
        entries: vec![entry(2, "user", "文\r\n"), entry(4, "assistant", "▎\r尾\n")],
        next_before: Some(2),
    };
    assert!(sessions::valid_transcript_page(&request, &page));
    let mut wrong = page.clone();
    wrong.entries[0].message.chat_id = 8;
    assert!(!sessions::valid_transcript_page(&request, &wrong));
    wrong = page.clone();
    wrong.entries[1].message.id = 5;
    assert!(!sessions::valid_transcript_page(&request, &wrong));
    wrong = page.clone();
    wrong.entries.reverse();
    assert!(!sessions::valid_transcript_page(&request, &wrong));
    wrong = page.clone();
    wrong.next_before = Some(3);
    assert!(!sessions::valid_transcript_page(&request, &wrong));
    wrong = page.clone();
    wrong.entries.pop();
    assert!(!sessions::valid_transcript_page(&request, &wrong));
    wrong = page.clone();
    wrong.entries[0].content_chars += 1;
    assert!(!sessions::valid_transcript_page(&request, &wrong));
}

#[test]
fn changed_partial_canonical_metadata_cannot_clip_already_loaded_exact_ranges() {
    let mut app = app();
    let id = app.selected_id();
    let mut row = entry(9, "assistant", "界");
    row.content_chars += 3;
    let block = app
        .selected_mut()
        .transcript
        .transcript
        .upsert_entry(row.clone())
        .unwrap();
    let request = app
        .selected()
        .transcript
        .transcript
        .next_content_request(block)
        .unwrap();
    app.selected_mut()
        .transcript
        .transcript
        .append_content(
            &request,
            ContentPage {
                text: "▎\r\n".into(),
                total_chars: 4,
            },
        )
        .unwrap();
    row.content_chars -= 1;
    assert!(app
        .selected_mut()
        .transcript
        .transcript
        .upsert_entry(row)
        .is_err());
    assert_eq!(source(&app, id, block), "界▎\r\n");
}

#[test]
fn a_new_chat_snapshot_replaces_only_the_durably_settled_runs_live_copies() {
    let mut app = app();
    let id = app.selected_id();
    let original = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &original, 7);
    observed(
        &mut app,
        &original,
        1,
        AgentEvent::AssistantDelta {
            text: "committed live▎\r\n".into(),
        },
    );
    observed(&mut app, &original, 2, AgentEvent::RunCompleted);
    let block = first_output(&app);
    let read = app.sessions.capture_request(id, RequestKind::View).unwrap();
    let canonical = sessions::ChatSnapshot::new(
        read.clone(),
        None,
        None,
        Vec::new(),
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![entry(4, "assistant", "committed live▎\r\n")],
            next_before: None,
        },
    )
    .unwrap();
    app.apply_completion(Completion::Snapshot(read, Ok(canonical)))
        .unwrap();
    assert!(app.selected().transcript.content.contains_key(&4));
    assert!(!app
        .selected()
        .transcript
        .transcript
        .lines()
        .iter()
        .any(|line| line.anchor.block == block.0));
    let canonical = app.selected().transcript.content[&4];
    assert_eq!(source(&app, id, canonical), "committed live▎\r\n");
    assert!(app.selected().run().is_none());
}

#[test]
fn closed_origin_snapshot_and_stop_ack_keep_same_owner_and_do_not_fabricate_a_terminal() {
    let mut app = app();
    let id = app.selected_id();
    let original = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &original, 7);
    let mutation = app
        .sessions
        .capture_request(id, RequestKind::Mutation)
        .unwrap();
    let ticket = app.selected().run().unwrap().ticket.clone();
    app.selected_mut().transcript.cancel_requested = true;
    app.sessions
        .close(id, CloseResolution::Retain, ResourceBlockers::default())
        .unwrap();
    let session = app.state.connection.clone();
    let other = app
        .sessions
        .fresh_draft(
            &session,
            (
                ChatView::new(&session, false, &Default::default()),
                WorkbenchOwner::default(),
            ),
        )
        .unwrap();
    paste(&mut app, "unrelated draft");
    let resume = app
        .install_run_observation(&original, snapshot(ticket, 0, 2, 0, 0, vec![]))
        .unwrap();
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: mutation.clone(),
        payload: RuntimeEvent::CancellationResult(mutation.request_generation, Ok(())),
    })
    .unwrap();
    assert!(app
        .sessions
        .get(id)
        .unwrap()
        .run()
        .unwrap()
        .ending
        .is_none());
    assert!(app.sessions.get(id).unwrap().transcript.cancel_requested);
    assert!(
        app.sessions.with_request(&mutation, |_| ()).is_none(),
        "same-run stop ACK survives a changed projection floor"
    );
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: original.clone(),
        payload: RuntimeEvent::SequencedAgent(
            original.request_generation,
            resume.ticket,
            SequencedAgentEvent {
                sequence: 1,
                event: AgentEvent::RunCancelled {
                    message: "actual durable fact before cosmetic Done".into(),
                },
            },
        ),
    })
    .unwrap();
    assert_eq!(
        app.sessions.get(id).unwrap().run().unwrap().ending,
        Some(RunEnding::Cancelled)
    );
    assert!(app.sessions.get(id).unwrap().is_closed());
    assert_eq!(app.selected_id(), other);
    assert_eq!(app.selected().editor.text(), "unrelated draft");
}

#[test]
fn a_running_tool_can_straddle_the_assistant_save_boundary() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app.sessions.begin_submission(id, "read".into()).unwrap();
    started(&mut app, &owner, 7);
    let started_tool = || AgentEvent::ToolStarted {
        call_id: "read-call".into(),
        name: "file_read".into(),
        target: Some("file.rs".into()),
        presentation_json: None,
    };
    observed(&mut app, &owner, 1, started_tool());
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::ToolArgumentsDelta {
            call_id: "read-call".into(),
            delta: "{}".into(),
        },
    );
    observed(&mut app, &owner, 3, AgentEvent::AssistantMessageCompleted);
    observed(&mut app, &owner, 4, started_tool());
    let ticket = app.selected().run().unwrap().ticket.clone();
    let mut snap = snapshot(ticket, 4, 4, 2, 3, vec![entry(2, "assistant", "")]);
    snap.run.status = RunLifecycleState::Running;
    app.install_run_observation(&owner, snap).unwrap();
    assert_eq!(
        app.selected()
            .transcript
            .transcript
            .run_projection()
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.tool.is_some())
            .count(),
        1
    );
    observed(
        &mut app,
        &owner,
        5,
        AgentEvent::ToolResult {
            call_id: "read-call".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
            output: "file contents".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: None,
        },
    );
    let projection = app
        .selected()
        .transcript
        .transcript
        .run_projection()
        .unwrap();
    let tools = projection
        .messages
        .iter()
        .filter_map(|message| message.tool.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].id, "read-call");
    assert!(tools[0].details.contains("file contents"));
}

#[test]
fn next_run_snapshot_replaces_the_previous_streamed_answer_with_its_canonical_row() {
    let mut app = app();
    let id = app.selected_id();
    let first = app.sessions.begin_submission(id, "first".into()).unwrap();
    started(&mut app, &first, 7);
    observed(
        &mut app,
        &first,
        1,
        AgentEvent::AssistantDelta {
            text: "committed live▎\r\n".into(),
        },
    );
    observed(&mut app, &first, 2, AgentEvent::RunCompleted);
    let live = first_output(&app);
    let second = app.sessions.begin_submission(id, "second".into()).unwrap();
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: second.clone(),
        payload: RuntimeEvent::Started {
            generation: second.request_generation,
            run_id: "run-two".into(),
            chat_id: 7,
        },
    })
    .unwrap();
    let next = app.selected().run().unwrap().ticket.clone();
    let snap = snapshot(
        next.clone(),
        next.accepted_sequence,
        next.accepted_sequence,
        4,
        next.accepted_sequence,
        vec![
            entry(1, "user", "first"),
            entry(2, "assistant", "committed live▎\r\n"),
        ],
    );
    app.install_run_observation(&second, snap).unwrap();
    let transcript = &app.selected().transcript;
    assert!(transcript.content.contains_key(&2));
    assert!(!transcript
        .transcript
        .lines()
        .iter()
        .any(|line| line.anchor.block == live.0));
}

#[test]
fn dropped_run_reader_recovers_without_a_notice_or_another_execution() {
    let mut reads = 0;
    let daemon = Loopback::new(move |path, body| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            assert_eq!(body["run_id"], "fixture-run-1");
            json(
                serde_json::json!({"run_id":"fixture-run-1","chat_id":7,"status":"running",
                "mode":"build","snapshot_sequence":0,"transcript_message_id":2,"replay_after":0}),
            )
        }
        "/api/conversations/transcript" => json(
            serde_json::to_value(TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                next_before: None,
                entries: vec![entry(2, "assistant", "Shown text")],
            })
            .unwrap(),
        ),
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            reads += 1;
            if reads == 1 {
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            assert_eq!(body["after_sequence"], 0);
            (
                200,
                if reads == 1 {
                    vec![]
                } else {
                    stream_frame(1, AgentEvent::RunCompleted)
                },
                true,
            )
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    paste(&mut app, "Next draft");
    app.subscribe(id).unwrap();
    pump(&mut app, |app| {
        app.selected().transcript.content.contains_key(&2)
    });
    let block = app.selected().transcript.content[&2];
    app.selected_mut().transcript.status.clear();
    let reader_generation = app.pipes[0].owner.request_generation;
    pump(&mut app, |app| {
        app.pipes
            .iter()
            .any(|pipe| pipe.owner.request_generation > reader_generation)
    });
    assert!(app.selected().transcript.status.is_empty());
    assert!(app.selected().run().unwrap().transport_error.is_none());
    let revision = app.selected().editor.revision();
    assert_eq!(source(&app, id, block), "Shown text");
    assert!(app.selected().transcript.running);
    assert!(app.selected().run().unwrap().ending.is_none());
    for width in [120, 80] {
        println!(
            "FRAME dropped-{width}\n{}\nEND FRAME",
            screen_rows(&mut app, width, 24).join("\n")
        );
    }
    pump(&mut app, |app| {
        app.selected().run().unwrap().ending == Some(RunEnding::Completed)
    });
    assert_eq!(source(&app, id, block), "Shown text");
    assert_eq!(app.selected().editor.revision(), revision);
    assert_eq!(app.selected().editor.text(), "Next draft");
    assert_eq!(app.selected().transcript.status, "completed");
    for width in [120, 80] {
        println!(
            "FRAME recovered-{width}\n{}\nEND FRAME",
            screen_rows(&mut app, width, 24).join("\n")
        );
    }
    assert_eq!(
        daemon.count(kanto_contracts::daemon::observation::RUN_SNAPSHOT),
        2
    );
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);
    assert_eq!(daemon.count("/api/v2/agent/run/start"), 0);
    app.selected_mut().editor.undo();
    assert!(app.selected().editor.is_empty());
}

#[test]
fn gap_and_bad_snapshot_keep_the_text_and_run_state_without_notices() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "original".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::AssistantDelta {
            text: "Shown text".into(),
        },
    );
    app.selected_mut().transcript.status.clear();
    let block = first_output(&app);
    let ticket = app.selected().run().unwrap().ticket.clone();
    observed(&mut app, &owner, 3, AgentEvent::RunCompleted);
    let other_chat = RunTicket {
        chat_id: 8,
        ..ticket.clone()
    };
    let bad = snapshot(other_chat, 1, 1, 0, 0, vec![]);
    assert!(RunSnapshot::new(ticket.clone(), 1, bad.run.clone(), bad.history.clone(),).is_err());
    let (installed, mut ready) = tokio::sync::oneshot::channel();
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::RunSnapshot {
            generation: owner.request_generation,
            snapshot: bad,
            installed,
        },
    })
    .unwrap();
    assert!(ready.try_recv().unwrap().is_err());
    assert_eq!(source(&app, id, block), "Shown text");
    assert_eq!(app.selected().run().unwrap().ticket, ticket);
    assert_eq!(app.selected().run().unwrap().cursor, 1);
    assert!(app.selected().run().unwrap().ending.is_none());
    assert!(app.selected().transcript.running);
    assert!(app.selected().transcript.status.is_empty());
    assert!(app.selected().pending().is_none());
    assert!(app.pipes.is_empty());
}

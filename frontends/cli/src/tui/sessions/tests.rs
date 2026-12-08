use super::super::projection::SourceAnchor;
use super::*;
use kanto_client::{connection::ResourceContext, http::HttpConnection};
use kanto_contracts::{
    conversations::{
        sessions::ChatRuntimeSelection,
        transcript::{TranscriptEntry, TranscriptMessage, TranscriptPage},
    },
    projects::{ProjectDirectory, ProjectSelection},
    runs::{ActiveAgentRun, AgentEvent, RunLifecycleState, SequencedAgentEvent},
};

// No Clone implementation: moving a genuine buffer owner is required. This is
// a test resource owner, not a claim that a production workbench is mounted.
struct Resources {
    editor: Editor,
    blockers: ResourceBlockers,
}
type Registry = RetainedSessions<Vec<String>, Resources>;
fn owners() -> (Vec<String>, Resources) {
    (
        Vec::new(),
        Resources {
            editor: Editor::default(),
            blockers: ResourceBlockers::default(),
        },
    )
}
fn session(runtime: &str, principal: &str, project: &str) -> Session {
    Session::new(
        HttpConnection::new("http://localhost:8192", "fixture-only")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: runtime.into(),
            principal_id: principal.into(),
            project_directory_id: Some(project.into()),
        },
    )
}
fn fixture() -> (Registry, Session, TabId) {
    let connection = session("machine-a", "principal", "project-a");
    let mut registry = Registry::default();
    let tab = registry.new_draft(&connection, owners).unwrap();
    (registry, connection, tab)
}
fn command(owner: &RequestOwner, result: Result<String, String>) -> RuntimeEnvelope {
    RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::CommandResult(owner.request_generation, result),
    }
}
fn ticket(chat: i64, run: &str, floor: i64) -> RunTicket {
    RunTicket {
        chat_id: chat,
        run_id: run.into(),
        accepted_sequence: floor,
    }
}
fn frame(
    owner: &RequestOwner,
    run: &RunTicket,
    sequence: i64,
    event: AgentEvent,
) -> RuntimeEnvelope {
    RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::SequencedAgent(
            owner.request_generation,
            run.clone(),
            SequencedAgentEvent { sequence, event },
        ),
    }
}
fn admit(registry: &mut Registry, tab: TabId, chat: i64, run: &str) -> RequestOwner {
    registry.get_mut(tab).unwrap().editor.insert("request");
    let owner = registry.begin_submission(tab, "request".into()).unwrap();
    registry.admit(&owner, ticket(chat, run, 0)).unwrap();
    owner
}
fn project(id: &str) -> ProjectSelection {
    ProjectSelection {
        record: None,
        directory: Some(ProjectDirectory {
            id: id.into(),
            label: id.into(),
            path: format!("/fixture/{id}"),
            record_id: None,
        }),
    }
}
fn snapshot(owner: &RequestOwner, active: Option<ActiveAgentRun>) -> ValidatedChatSnapshot {
    ChatSnapshot::new(owner.clone(), None, active, Vec::new(), history(owner)).unwrap()
}

fn history(owner: &RequestOwner) -> TranscriptPage {
    TranscriptPage {
        started_by: None,
        bot_ids: Vec::new(),
        running_since: None,
        project: Some(project("historical-project")),
        entries: vec![TranscriptEntry {
            signed_out: None,
            message: TranscriptMessage {
                created_at: None,
                reminder_prompt_names: Vec::new(),
                sender: None,
                steered: false,
                bot_id: None,
                id: 4,
                chat_id: owner.source_chat,
                role: "assistant".into(),
                content: "historical answer".into(),
                attachments: Vec::new(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
            },
            content_chars: 17,
            tool_call_id: None,
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        }],
        next_before: None,
        seen_through: None,
    }
}
fn active(chat: i64) -> ActiveAgentRun {
    ActiveAgentRun {
        run_id: "actual-run".into(),
        chat_id: chat,
        status: RunLifecycleState::Running,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        snapshot_sequence: 12,
        transcript_message_id: 4,
        replay_after: 8,
        pending_questions: Vec::new(),
    }
}

#[test]
fn tab_moves_clamp_and_skip_closed_or_other_epoch_slots() {
    let (mut registry, connection, a) = fixture();
    registry.move_selected(&connection, false);
    registry.move_selected(&connection, true);
    let closed = registry.open_chat(&connection, 2, owners).unwrap();
    registry
        .close(closed, CloseResolution::Retain, ResourceBlockers::default())
        .unwrap();
    let other = session("machine-b", "principal", "project-b");
    let elsewhere = registry.open_chat(&other, 3, owners).unwrap();
    let b = registry.open_chat(&connection, 4, owners).unwrap();
    registry.move_selected(&connection, true);
    let order = |registry: &Registry| {
        registry
            .tabs(&connection, |_, _| ResourceBlockers::default())
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&registry), [a, b]);
    registry.move_selected(&connection, false);
    registry.move_selected(&connection, false);
    assert_eq!(order(&registry), [b, a]);
    assert_eq!(registry.selected(&connection).unwrap().id(), b);
    assert!(registry.get(closed).unwrap().is_closed());
    assert_eq!(registry.slots[2].id, elsewhere);
    let stale = session("machine-a", "principal", "project-a");
    registry.move_selected(&stale, true);
    assert_eq!(order(&registry), [b, a]);
}

#[test]
fn new_reuses_unsent_owner_without_constructing_a_second_editor_or_backend_chat() {
    let (mut registry, connection, tab) = fixture();
    let editor = &registry.get(tab).unwrap().editor as *const Editor;
    let state = registry.get_mut(tab).unwrap();
    state.editor.insert("a👩‍💻z");
    state.editor.left();
    state.editor.backspace();
    assert_eq!(state.editor.text(), "az");
    state.context.attachments.push("saved-reference".into());
    let reused = registry
        .new_draft(&connection, || panic!("New must reuse actual draft owner"))
        .unwrap();
    assert_eq!(reused, tab);
    assert_eq!(registry.get(tab).unwrap().chat_id(), 0);
    assert_eq!(&registry.get(tab).unwrap().editor as *const Editor, editor);
    let state = registry.get_mut(tab).unwrap();
    state.editor.undo();
    assert_eq!(state.editor.text(), "a👩‍💻z");
    state.editor.insert("!");
    assert_eq!(
        state.editor.text(),
        "a👩‍💻!z",
        "Undo restored the REAL input caret"
    );
    assert_eq!(state.context.attachments, ["saved-reference"]);
}

#[test]
fn switching_closing_reopening_retains_real_undo_cursor_reading_and_moved_resources() {
    let (mut registry, connection, a) = fixture();
    let pointer = &registry.get(a).unwrap().editor as *const Editor;
    let resource_pointer = &registry.get(a).unwrap().workbench.editor as *const Editor;
    let reading = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: 7,
            line: 3,
            byte: 2,
        },
        viewport_row: 4,
    };
    {
        let state = registry.get_mut(a).unwrap();
        state.editor.insert("a界z");
        state.editor.left();
        state.editor.backspace();
        state.workbench.editor.insert("first");
        state.workbench.editor.insert(" second");
        state.reading = reading;
        state.transcript.push("received reasoning".into());
        state.context.selected_access = Some(AccessScope::ReadOnly);
    }
    let b = registry.open_chat(&connection, 20, owners).unwrap();
    registry
        .get_mut(b)
        .unwrap()
        .editor
        .insert("independent draft");
    registry.activate(a, &connection).unwrap();
    assert_eq!(registry.get(a).unwrap().reading, reading);
    assert_eq!(registry.get(a).unwrap().transcript, ["received reasoning"]);
    assert!(matches!(
        registry.close(a, CloseResolution::IfSafe, ResourceBlockers::default()),
        Err(SessionError::Guarded(_))
    ));
    registry
        .close(a, CloseResolution::Retain, ResourceBlockers::default())
        .unwrap();
    assert_eq!(registry.selected(&connection).unwrap().id(), b);
    assert_eq!(registry.reopen_last(&connection).unwrap(), Some(a));
    let state = registry.get_mut(a).unwrap();
    assert_eq!(&state.editor as *const Editor, pointer);
    assert_eq!(&state.workbench.editor as *const Editor, resource_pointer);
    state.editor.undo();
    state.editor.insert("!");
    assert_eq!(state.editor.text(), "a界!z");
    state.workbench.editor.undo();
    assert_eq!(state.workbench.editor.text(), "first");
    state.workbench.editor.redo();
    assert_eq!(state.workbench.editor.text(), "first second");
    assert_eq!(state.context.selected_access, Some(AccessScope::ReadOnly));
    assert_eq!(registry.get(b).unwrap().editor.text(), "independent draft");
}

#[test]
fn admission_keeps_the_editor_and_newer_draft_undo() {
    let (mut registry, connection, tab) = fixture();
    let pointer = &registry.get(tab).unwrap().editor as *const Editor;
    registry.get_mut(tab).unwrap().editor.insert("before");
    registry.get_mut(tab).unwrap().editor.insert(" sent");
    registry
        .get_mut(tab)
        .unwrap()
        .context
        .attachments
        .push("attachment".into());
    let owner = registry
        .begin_submission(tab, "before sent".into())
        .unwrap();
    registry.get_mut(tab).unwrap().editor.insert(" newer");
    registry.get_mut(tab).unwrap().context.selected_access = Some(AccessScope::FullAccess);
    let b = registry.open_chat(&connection, 9, owners).unwrap();
    let admission = registry.admit(&owner, ticket(42, "admitted", 0)).unwrap();
    assert!(!admission.cleared_unchanged_draft);
    assert_eq!(registry.selected(&connection).unwrap().id(), b);
    registry.activate(tab, &connection).unwrap();
    let state = registry.get_mut(tab).unwrap();
    assert_eq!(&state.editor as *const Editor, pointer);
    assert_eq!(state.chat_id(), 42);
    state.editor.undo();
    assert_eq!(state.editor.text(), "before sent");
    state.editor.redo();
    assert_eq!(state.editor.text(), "before sent newer");
    assert_eq!(state.context.attachments, ["attachment"]);
    assert_eq!(admission.receipt.context.selected_access, None);
    assert_eq!(state.context.selected_access, Some(AccessScope::FullAccess));
}

#[test]
fn matching_admission_clears_only_consumed_draft_once_and_intent_is_not_historical_authority() {
    let (mut registry, _, tab) = fixture();
    registry.get_mut(tab).unwrap().editor.insert("submitted");
    registry.get_mut(tab).unwrap().context.selected_access = Some(AccessScope::ReadOnly);
    registry
        .get_mut(tab)
        .unwrap()
        .context
        .attachments
        .push("attachment".into());
    let owner = registry.begin_submission(tab, "submitted".into()).unwrap();
    let envelope = RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::Started {
            generation: owner.request_generation,
            run_id: "run".into(),
            chat_id: 3,
        },
    };
    let admission = registry.admit_started(&envelope, 0).unwrap();
    assert!(admission.cleared_unchanged_draft);
    assert!(registry.get(tab).unwrap().editor.is_empty());
    assert!(registry.get(tab).unwrap().context.attachments.is_empty());
    assert!(matches!(
        registry.admit_started(&envelope, 0),
        Err(SessionError::StaleOwner)
    ));
}

#[test]
fn uncertain_closed_custody_survives_new_switch_and_late_admission_without_resubmission() {
    let (mut registry, connection, tab) = fixture();
    registry.get_mut(tab).unwrap().editor.insert("uncertain");
    registry
        .get_mut(tab)
        .unwrap()
        .context
        .attachments
        .push("pinned".into());
    let owner = registry.begin_submission(tab, "uncertain".into()).unwrap();
    registry
        .submission_failed(&owner, false, "response lost".into())
        .unwrap();
    assert!(matches!(
        registry.begin_submission(tab, "retry".into()),
        Err(SessionError::SubmissionUnresolved)
    ));
    registry
        .close(tab, CloseResolution::Retain, ResourceBlockers::default())
        .unwrap();
    let other = registry.new_draft(&connection, owners).unwrap();
    assert_ne!(other, tab);
    assert_eq!(
        registry
            .get(tab)
            .unwrap()
            .pending()
            .unwrap()
            .context
            .attachments,
        ["pinned"]
    );
    assert!(registry.get(tab).unwrap().pending().unwrap().uncertain);
    assert!(matches!(
        registry.retire_scope("machine-a", "principal", |_, _| ResourceBlockers::default()),
        Err(SessionError::Guarded(_))
    ));
    registry.admit(&owner, ticket(5, "late-run", 0)).unwrap();
    assert!(registry.get(tab).unwrap().is_closed());
    let completed = frame(
        &owner,
        &ticket(5, "late-run", 0),
        1,
        AgentEvent::RunCompleted,
    );
    assert_eq!(
        registry
            .reconcile(&completed, &connection, |state, _| {
                state.transcript.push("actual completed".into());
                Ok(())
            })
            .unwrap(),
        ReconcileResult::Applied { visible: false }
    );
    assert!(registry.get(other).unwrap().transcript.is_empty());
    assert_eq!(registry.reopen_last(&connection).unwrap(), Some(tab));
    assert_eq!(
        registry.get(tab).unwrap().run().unwrap().ending,
        Some(RunEnding::Completed)
    );
}

#[test]
fn definite_refusal_never_restores_overwrites_or_clears_newer_editor() {
    let (mut registry, _, tab) = fixture();
    registry.get_mut(tab).unwrap().editor.insert("old");
    let owner = registry.begin_submission(tab, "old".into()).unwrap();
    registry.get_mut(tab).unwrap().editor.clear();
    registry.get_mut(tab).unwrap().editor.insert("new");
    let mut stale = owner.clone();
    stale.source_chat = 99;
    assert_eq!(
        registry.submission_failed(&stale, true, "wrong error".into()),
        Err(SessionError::StaleOwner)
    );
    assert!(registry.get(tab).unwrap().pending().is_some());
    registry
        .submission_failed(&owner, true, "refused before admission".into())
        .unwrap();
    assert!(registry.get(tab).unwrap().pending().is_none());
    assert_eq!(registry.get(tab).unwrap().editor.text(), "new");
    registry.get_mut(tab).unwrap().editor.undo();
    assert!(registry.get(tab).unwrap().editor.is_empty());
}

#[test]
fn view_aba_and_exact_envelopes_reject_success_errors_wrong_chat_epoch_and_payload_generation() {
    let (mut registry, connection, a) = fixture();
    let old = registry.capture_request(a, RequestKind::View).unwrap();
    let b = registry.open_chat(&connection, 7, owners).unwrap();
    registry.activate(a, &connection).unwrap();
    for result in [Ok("late success".into()), Err("late error".into())] {
        assert_eq!(
            registry
                .reconcile(&command(&old, result), &connection, |_, _| panic!(
                    "stale reducer ran"
                ))
                .unwrap(),
            ReconcileResult::Stale
        );
    }
    let current = registry.capture_request(a, RequestKind::View).unwrap();
    let mut wrongs = Vec::new();
    let mut owner = current.clone();
    owner.source_chat = 100;
    wrongs.push(owner);
    let mut owner = current.clone();
    owner.tab = b;
    wrongs.push(owner);
    let mut owner = current.clone();
    owner.selection_generation += 1;
    wrongs.push(owner);
    let mut owner = current.clone();
    owner.request_generation += 1;
    wrongs.push(owner);
    let mut owner = current.clone();
    owner.session = session("machine-a", "principal", "project-a");
    wrongs.push(owner);
    for owner in wrongs {
        assert_eq!(
            registry
                .reconcile(
                    &command(&owner, Err("wrong error".into())),
                    &connection,
                    |_, _| panic!("wrong envelope ran")
                )
                .unwrap(),
            ReconcileResult::Stale
        );
    }
    let mismatch = RuntimeEnvelope {
        owner: current.clone(),
        payload: RuntimeEvent::CommandResult(
            current.request_generation + 1,
            Ok("wrong payload".into()),
        ),
    };
    assert_eq!(
        registry
            .reconcile(&mismatch, &connection, |_, _| panic!("wrong payload ran"))
            .unwrap(),
        ReconcileResult::Stale
    );
    assert_eq!(
        registry
            .reconcile(
                &command(&current, Ok("current".into())),
                &connection,
                |state, _| {
                    state.transcript.push("only current".into());
                    Ok(())
                }
            )
            .unwrap(),
        ReconcileResult::Applied { visible: true }
    );
    assert_eq!(registry.get(a).unwrap().transcript, ["only current"]);
}

#[test]
fn same_chat_numbers_in_distinct_runtime_principal_project_contexts_do_not_alias() {
    let a = session("a", "alice", "project-a");
    let b = session("b", "alice", "project-b");
    let c = session("a", "bob", "project-c");
    let mut registry = Registry::default();
    let a_tab = registry.open_chat(&a, 7, owners).unwrap();
    registry.get_mut(a_tab).unwrap().editor.insert("alice-a");
    let b_tab = registry.open_chat(&b, 7, owners).unwrap();
    registry.get_mut(b_tab).unwrap().editor.insert("alice-b");
    let c_tab = registry.open_chat(&c, 7, owners).unwrap();
    registry.get_mut(c_tab).unwrap().editor.insert("bob-a");
    assert_eq!(registry.activate(a_tab, &c), Err(SessionError::WrongScope));
    assert!(
        registry.selected(&a).is_none(),
        "Different principal cannot borrow selected view"
    );
    assert_eq!(
        registry
            .tabs(&a, |_, resource| resource.blockers)
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>(),
        [a_tab]
    );
    registry.activate(a_tab, &a).unwrap();
    registry.get_mut(a_tab).unwrap().editor.undo();
    assert!(registry.get(a_tab).unwrap().editor.is_empty());
    assert_eq!(registry.get(b_tab).unwrap().editor.text(), "alice-b");
    assert_eq!(registry.get(c_tab).unwrap().editor.text(), "bob-a");
    registry
        .close(a_tab, CloseResolution::IfSafe, ResourceBlockers::default())
        .unwrap();
    assert!(
        registry.selected(&a).is_none(),
        "Close never silently switches to another runtime/principal"
    );
}

#[test]
fn inactive_run_completion_commits_sequence_once_and_terminal_survives_read_error() {
    let (mut registry, connection, a) = fixture();
    let owner = admit(&mut registry, a, 3, "a-run");
    let run = ticket(3, "a-run", 0);
    let b = registry.new_draft(&connection, owners).unwrap();
    let reading = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: 1,
            line: 2,
            byte: 0,
        },
        viewport_row: 1,
    };
    registry.get_mut(b).unwrap().reading = reading;
    let wrong = frame(
        &owner,
        &ticket(3, "not-a-run", 0),
        1,
        AgentEvent::RunCompleted,
    );
    assert_eq!(
        registry
            .reconcile(&wrong, &connection, |_, _| panic!("wrong run"))
            .unwrap(),
        ReconcileResult::WrongRun
    );
    let complete = frame(&owner, &run, 2, AgentEvent::RunCompleted);
    assert_eq!(
        registry
            .reconcile(&complete, &connection, |state, _| {
                state.transcript.push("completed".into());
                Ok(())
            })
            .unwrap(),
        ReconcileResult::Applied { visible: false }
    );
    assert_eq!(
        registry
            .reconcile(&complete, &connection, |_, _| panic!("duplicate"))
            .unwrap(),
        ReconcileResult::Duplicate
    );
    assert_eq!(registry.get(a).unwrap().run().unwrap().cursor, 2);
    let failed = RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::Failed(owner.request_generation, "late read error".into()),
    };
    registry
        .reconcile(&failed, &connection, |_, _| panic!("terminal downgraded"))
        .unwrap();
    assert_eq!(
        registry.get(a).unwrap().run().unwrap().ending,
        Some(RunEnding::Completed)
    );
    assert_eq!(
        registry
            .get(a)
            .unwrap()
            .run()
            .unwrap()
            .transport_error
            .as_deref(),
        Some("late read error")
    );
    assert_eq!(registry.get(b).unwrap().reading, reading);
    assert!(registry.get(b).unwrap().transcript.is_empty());
}

#[test]
fn tab_completion_requires_its_own_durable_success_not_text_framing_or_eof() {
    for (event, expected) in [
        (AgentEvent::RunCompleted, "completed"),
        (
            AgentEvent::RunCancelled {
                message: "stopped".into(),
            },
            "failed",
        ),
        (
            AgentEvent::RunFailed {
                message: "failed".into(),
                stop: None,
                user_started: false,
            },
            "failed",
        ),
        (
            AgentEvent::RunInterrupted {
                message: "interrupted".into(),
            },
            "failed",
        ),
    ] {
        let (mut registry, connection, tab) = fixture();
        let mark = |registry: &Registry| {
            registry.tabs(&connection, |_, resources| resources.blockers)[0]
                .indicator
                .to_owned()
        };
        registry
            .get_mut(tab)
            .unwrap()
            .transcript
            .push("completed".into());
        assert_eq!(
            mark(&registry),
            "",
            "idle or visible prose is not a terminal fact"
        );
        let owner = admit(&mut registry, tab, 7, "run");
        assert_eq!(mark(&registry), "live");
        let run = ticket(7, "run", 0);
        registry
            .reconcile(
                &frame(&owner, &run, 1, AgentEvent::Done),
                &connection,
                |_, _| Ok(()),
            )
            .unwrap();
        assert_eq!(mark(&registry), "live", "stream framing never means done");
        let lost = RuntimeEnvelope {
            owner: owner.clone(),
            payload: RuntimeEvent::Failed(owner.request_generation, "reader lost".into()),
        };
        registry
            .reconcile(&lost, &connection, |_, _| Ok(()))
            .unwrap();
        assert_eq!(
            mark(&registry),
            "unconfirmed",
            "reader loss is not success or known live activity"
        );
        registry
            .reconcile(
                &frame(&owner, &ticket(7, "wrong", 0), 2, AgentEvent::RunCompleted),
                &connection,
                |_, _| panic!("wrong run"),
            )
            .unwrap();
        assert_eq!(mark(&registry), "unconfirmed");
        registry
            .reconcile(&frame(&owner, &run, 3, event), &connection, |_, _| Ok(()))
            .unwrap();
        assert_eq!(mark(&registry), expected);
        registry
            .reconcile(
                &frame(&owner, &run, 4, AgentEvent::RunCompleted),
                &connection,
                |_, _| Ok(()),
            )
            .unwrap();
        registry
            .reconcile(&lost, &connection, |_, _| {
                panic!("durable fact must survive later reader errors")
            })
            .unwrap();
        assert_eq!(
            mark(&registry),
            expected,
            "cancel/failure/interruption cannot be relabelled successful"
        );
    }
}

#[test]
fn tab_badges_preserve_pending_dirty_and_retained_resource_priority() {
    let (mut registry, connection, tab) = fixture();
    let mark = |registry: &Registry| {
        registry.tabs(&connection, |_, resources| resources.blockers)[0]
            .indicator
            .to_owned()
    };
    registry.get_mut(tab).unwrap().editor.insert("request");
    assert_eq!(mark(&registry), "dirty");
    let owner = registry.begin_submission(tab, "request".into()).unwrap();
    assert_eq!(mark(&registry), "starting");
    registry
        .submission_failed(&owner, false, "admission response lost".into())
        .unwrap();
    assert_eq!(mark(&registry), "unconfirmed");
    registry.admit(&owner, ticket(7, "run", 0)).unwrap();
    assert_eq!(mark(&registry), "live");
    registry
        .reconcile(
            &frame(&owner, &ticket(7, "run", 0), 1, AgentEvent::RunCompleted),
            &connection,
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(mark(&registry), "completed");
    registry.get_mut(tab).unwrap().workbench.blockers.dirty = true;
    assert_eq!(
        mark(&registry),
        "dirty",
        "unsaved work must not look retired"
    );
    registry.get_mut(tab).unwrap().workbench.blockers.live = true;
    assert_eq!(
        mark(&registry),
        "live",
        "a retained running terminal still owns live work"
    );
    registry
        .get_mut(tab)
        .unwrap()
        .workbench
        .blockers
        .pending_effect = true;
    assert_eq!(mark(&registry), "unconfirmed operation");
}

#[test]
fn failed_projection_does_not_ack_cursor_and_explicit_reconnect_invalidates_old_reader() {
    let (mut registry, connection, tab) = fixture();
    let owner = admit(&mut registry, tab, 4, "run");
    let event = frame(
        &owner,
        &ticket(4, "run", 0),
        2,
        AgentEvent::AssistantDelta {
            text: "received".into(),
        },
    );
    assert_eq!(
        registry.reconcile(&event, &connection, |_, _| Err(
            ClientError::InvalidResponse
        )),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(registry.get(tab).unwrap().run().unwrap().cursor, 0);
    let new_reader = registry.capture_request(tab, RequestKind::Run).unwrap();
    assert_eq!(
        registry
            .reconcile(&event, &connection, |_, _| panic!("old reader revived"))
            .unwrap(),
        ReconcileResult::Stale
    );
    let current = frame(
        &new_reader,
        &ticket(4, "run", 0),
        2,
        AgentEvent::AssistantDelta {
            text: "received".into(),
        },
    );
    registry
        .reconcile(&current, &connection, |state, _| {
            state.transcript.push("received".into());
            Ok(())
        })
        .unwrap();
    assert_eq!(registry.get(tab).unwrap().run().unwrap().cursor, 2);
    assert_eq!(registry.get(tab).unwrap().transcript, ["received"]);
}

#[test]
fn unknown_stream_outcome_remains_owned_and_cancel_ack_is_not_physical_stop() {
    let (mut registry, connection, tab) = fixture();
    let run_owner = admit(&mut registry, tab, 8, "run");
    let mutation = registry
        .capture_request(tab, RequestKind::Mutation)
        .unwrap();
    let cancel = RuntimeEnvelope {
        owner: mutation.clone(),
        payload: RuntimeEvent::CancellationResult(mutation.request_generation, Ok(())),
    };
    registry
        .reconcile(&cancel, &connection, |_, _| Ok(()))
        .unwrap();
    registry.finish_request(&mutation).unwrap();
    let done = frame(&run_owner, &ticket(8, "run", 0), 1, AgentEvent::Done);
    registry
        .reconcile(&done, &connection, |_, _| Ok(()))
        .unwrap();
    assert_eq!(
        registry.get(tab).unwrap().run().unwrap().ending,
        None,
        "Framing is not a terminal fact"
    );
    let failed = RuntimeEnvelope {
        owner: run_owner.clone(),
        payload: RuntimeEvent::Failed(run_owner.request_generation, "EOF without terminal".into()),
    };
    registry
        .reconcile(&failed, &connection, |_, _| Ok(()))
        .unwrap();
    assert_eq!(registry.get(tab).unwrap().run().unwrap().ending, None);
    assert!(matches!(
        registry.close(tab, CloseResolution::IfSafe, ResourceBlockers::default()),
        Err(SessionError::Guarded(CloseBlockers { live: true, .. }))
    ));
    assert_eq!(
        registry.finish_request(&run_owner),
        Err(SessionError::RunUnresolved)
    );
    assert!(matches!(
        registry.begin_submission(tab, "retry".into()),
        Err(SessionError::RunUnresolved)
    ));
}

#[test]
fn hidden_command_error_and_closed_mutation_ack_only_reduce_their_captured_origin() {
    let (mut registry, connection, a) = fixture();
    let mutation = registry.capture_request(a, RequestKind::Mutation).unwrap();
    let b = registry.open_chat(&connection, 7, owners).unwrap();
    registry
        .close(a, CloseResolution::Retain, ResourceBlockers::default())
        .unwrap();
    assert_eq!(
        registry
            .reconcile(
                &command(&mutation, Err("real origin error".into())),
                &connection,
                |state, payload| {
                    if let RuntimeEvent::CommandResult(_, Err(error)) = payload {
                        state.transcript.push(error.clone());
                    }
                    Ok(())
                }
            )
            .unwrap(),
        ReconcileResult::Applied { visible: false }
    );
    assert!(registry.get(b).unwrap().transcript.is_empty());
    assert_eq!(registry.get(a).unwrap().transcript, ["real origin error"]);
    registry.finish_request(&mutation).unwrap();
    assert_eq!(registry.reopen_last(&connection).unwrap(), Some(a));
}

#[test]
fn guarded_retirement_checks_closed_resource_custody_and_preserves_other_scope() {
    let (mut registry, connection, a) = fixture();
    registry.get_mut(a).unwrap().workbench.blockers.dirty = true;
    registry
        .close(
            a,
            CloseResolution::Retain,
            ResourceBlockers {
                dirty: true,
                ..Default::default()
            },
        )
        .unwrap();
    let other_session = session("machine-b", "principal", "project-b");
    let b = registry.open_chat(&other_session, 2, owners).unwrap();
    let guard = |_: &Vec<String>, resource: &Resources| resource.blockers;
    assert!(matches!(
        registry.retire_scope("machine-a", "principal", guard),
        Err(SessionError::Guarded(CloseBlockers { dirty: true, .. }))
    ));
    registry.get_mut(a).unwrap().workbench.blockers = ResourceBlockers {
        live: true,
        pending_effect: true,
        dirty: false,
    };
    assert!(matches!(
        registry.retire_scope("machine-a", "principal", guard),
        Err(SessionError::Guarded(CloseBlockers {
            live: true,
            pending_effect: true,
            ..
        }))
    ));
    registry.get_mut(a).unwrap().workbench.blockers = ResourceBlockers::default();
    registry
        .retire_scope("machine-a", "principal", guard)
        .unwrap();
    assert!(registry.get(a).is_none());
    assert_eq!(registry.selected(&other_session).unwrap().id(), b);
    let fresh = registry.new_draft(&connection, owners).unwrap();
    assert!(
        fresh.0 > b.0,
        "Retirement must not reuse IDs and revive old envelopes"
    );
}

#[test]
fn settled_history_opens_without_active_run_and_saved_access_is_only_next_send_preference() {
    let (mut registry, connection, _) = fixture();
    let tab = registry.open_chat(&connection, 10, owners).unwrap();
    registry
        .get_mut(tab)
        .unwrap()
        .editor
        .insert("unsent in historical chat");
    let owner = registry.capture_request(tab, RequestKind::View).unwrap();
    let runtime = ChatRuntimeSelection {
        chat_id: 10,
        model_selection: None,
        access_scope: Some(AccessScope::FullAccess),
        agent_id: "saved-agent".into(),
        provider_id: "saved-provider".into(),
        model_id: "saved-model".into(),
        thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
        worktree: None,
    };
    let data = ChatSnapshot::new(
        owner.clone(),
        Some(runtime),
        None,
        Vec::new(),
        history(&owner),
    )
    .unwrap();
    registry
        .install_snapshot(data, |transcript, data| {
            transcript.extend(
                data.history()
                    .entries
                    .iter()
                    .map(|entry| entry.message.content.clone()),
            );
        })
        .unwrap();
    let state = registry.get_mut(tab).unwrap();
    assert!(state.snapshot_loaded());
    assert!(state.run().is_none());
    assert_eq!(state.chat_project, Some(project("historical-project")));
    assert_eq!(state.saved_next_access, Some(AccessScope::FullAccess));
    state.editor.undo();
    assert!(
        state.editor.is_empty(),
        "History load did not remount/reset actual Undo"
    );
    assert_eq!(state.transcript, ["historical answer"]);
}

#[test]
fn active_snapshot_installs_actual_ticket_floor_and_cannot_replace_new_run_custody() {
    let (mut registry, connection, _) = fixture();
    let tab = registry.open_chat(&connection, 10, owners).unwrap();
    let owner = registry.capture_request(tab, RequestKind::View).unwrap();
    registry
        .install_snapshot(snapshot(&owner, Some(active(10))), |_, _| {})
        .unwrap();
    let state = registry.get(tab).unwrap();
    assert_eq!(state.run().unwrap().ticket, ticket(10, "actual-run", 12));
    assert_eq!(state.run().unwrap().cursor, 12);
    let refresh = registry.capture_request(tab, RequestKind::View).unwrap();
    assert_eq!(
        registry.install_snapshot(snapshot(&refresh, None), |_, _| {
            panic!("live custody overwritten")
        }),
        Err(SessionError::RunUnresolved)
    );
}

#[test]
fn snapshots_reject_aba_wrong_chat_and_invalid_active_run() {
    let (mut registry, connection, _) = fixture();
    let tab = registry.open_chat(&connection, 10, owners).unwrap();
    let old = registry.capture_request(tab, RequestKind::View).unwrap();
    let other = registry.open_chat(&connection, 11, owners).unwrap();
    registry.activate(tab, &connection).unwrap();
    assert_eq!(
        registry.install_snapshot(snapshot(&old, None), |_, _| { panic!("stale snapshot") }),
        Err(SessionError::StaleOwner)
    );
    let current = registry.capture_request(tab, RequestKind::View).unwrap();
    let validate = |active, page| ChatSnapshot::new(current.clone(), None, active, vec![], page);
    let mut wrong_chat = history(&current);
    wrong_chat.entries[0].message.chat_id = 11;
    assert!(matches!(
        validate(None, wrong_chat),
        Err(ClientError::InvalidResponse)
    ));
    assert!(matches!(
        validate(Some(active(11)), history(&current)),
        Err(ClientError::InvalidResponse)
    ));
    let mut stopped = active(10);
    stopped.status = RunLifecycleState::Completed;
    assert!(matches!(
        validate(Some(stopped), history(&current)),
        Err(ClientError::InvalidResponse)
    ));
    assert!(registry.get(other).unwrap().transcript.is_empty());
}

#[test]
fn chat_collision_and_request_exhaustion_leave_existing_state_intact() {
    let (mut registry, connection, a) = fixture();
    let b = registry.open_chat(&connection, 7, owners).unwrap();
    registry.get_mut(a).unwrap().editor.insert("draft");
    let owner = registry.begin_submission(a, "draft".into()).unwrap();
    registry.get_mut(a).unwrap().editor.insert(" newer");
    let admission = registry.admit(&owner, ticket(7, "collision", 0)).unwrap();
    assert_eq!(admission.existing_tab, Some(b));
    let draft = registry.get(a).unwrap();
    assert!(draft.pending().is_none());
    assert!(!draft.blockers(ResourceBlockers::default()).pending_effect);
    assert_eq!(draft.chat_id(), 0);
    assert!(draft.run().is_none());
    assert_eq!(draft.editor.text(), "draft newer");
    registry.get_mut(b).unwrap().request_generation = u64::MAX;
    assert!(matches!(
        registry.capture_request(b, RequestKind::View),
        Err(SessionError::GenerationExhausted)
    ));
    registry.activate(a, &connection).unwrap();
    assert_eq!(registry.selected(&connection).unwrap().id(), a);
}

fn intent(chat: i64) -> kanto_contracts::runs::AgentChatIntent {
    kanto_contracts::runs::AgentChatIntent {
        codemode: None,
        model_selection: None,
        project_directory_id: Some("project-a".into()),
        preferred_account_id: None,
        chat_id: chat,
        bot_id: None,
        access_scope: AccessScope::ReadOnly,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        prompt: "request".into(),
        agent_id: None,
        preferred_provider_id: None,
        preferred_model_id: Some("captured-model".into()),
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    }
}

#[test]
fn one_preparation_capture_freezes_actual_public_intent_without_following_selector_edits() {
    let (mut registry, connection, a) = fixture();
    registry.get_mut(a).unwrap().context.selected_access = Some(AccessScope::ReadOnly);
    registry.get_mut(a).unwrap().context.model = Some("captured-model".into());
    let owner = registry.begin_submission(a, "request".into()).unwrap();
    let preparation = registry.capture_preparation(&owner).unwrap();
    assert!(matches!(
        registry.capture_preparation(&owner),
        Err(SessionError::SubmissionUnresolved)
    ));
    registry.get_mut(a).unwrap().context.model = Some("next-model".into());
    registry.get_mut(a).unwrap().context.selected_access = Some(AccessScope::FullAccess);
    let b = registry.open_chat(&connection, 9, owners).unwrap();
    let prepared = preparation.freeze_intent(intent(0)).unwrap();
    assert_eq!(
        prepared.preferred_model_id.as_deref(),
        Some("captured-model")
    );
    assert_eq!(prepared.access_scope, AccessScope::ReadOnly);
    assert!(matches!(
        preparation.freeze_intent(intent(0)),
        Err(SessionError::SubmissionUnresolved)
    ));
    registry
        .submission_failed(&owner, false, "lost response".into())
        .unwrap();
    let receipt = registry.get(a).unwrap().pending().unwrap();
    assert_eq!(
        receipt.submitted().map(|request| &request.intent),
        Some(&prepared)
    );
    assert!(matches!(
        registry.capture_preparation(&owner),
        Err(SessionError::SubmissionUnresolved)
    ));
    assert_eq!(registry.selected(&connection).unwrap().id(), b);
    assert_eq!(
        registry.get(a).unwrap().context.model.as_deref(),
        Some("next-model")
    );
}

#[test]
fn unpinned_send_freezes_the_displayed_access() {
    let (mut registry, connection, _) = fixture();
    let tab = registry.open_chat(&connection, 7, owners).unwrap();
    registry.get_mut(tab).unwrap().saved_next_access = Some(AccessScope::ReadOnly);
    let shown = registry.get(tab).unwrap().next_run_access();
    assert_eq!(shown, AccessScope::ReadOnly);
    let owner = registry.begin_submission(tab, "request".into()).unwrap();
    registry.get_mut(tab).unwrap().saved_next_access = Some(AccessScope::FullAccess);
    assert_eq!(
        registry.capture_preparation(&owner).unwrap().access(),
        shown
    );
}

#[test]
fn choosing_a_model_in_an_unsent_tab_is_not_unsaved_content() {
    let (mut registry, _connection, tab) = fixture();
    let state = registry.get_mut(tab).unwrap();
    state.context.model = Some("fixture-model".into());
    assert!(!state.blockers(ResourceBlockers::default()).dirty);
    state.context.attachments.push("notes.txt".into());
    assert!(state.blockers(ResourceBlockers::default()).dirty);
}

#[test]
fn scope_blockers_read_a_machine_without_retiring_it() {
    let mut registry = RetainedSessions::<(), ()>::default();
    let connection = session("machine-a", "principal", "project-a");
    registry.new_draft(&connection, || ((), ())).unwrap();
    let dirty = |_: &(), _: &()| ResourceBlockers {
        dirty: true,
        ..Default::default()
    };
    assert!(
        registry
            .scope_blockers("machine-a", "principal", dirty)
            .dirty
    );
    assert!(!registry
        .scope_blockers("machine-b", "principal", dirty)
        .any());
    assert!(matches!(
        registry.retire_scope("machine-a", "principal", dirty),
        Err(SessionError::Guarded(blockers)) if blockers.dirty
    ));
    assert!(registry.selected(&connection).is_some());
}

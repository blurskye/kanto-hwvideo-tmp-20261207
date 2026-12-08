use super::*;
use crate::features::{chat_sessions, draft::Edit, run_view::RetainedSubmission};
use kanto_contracts::{
    identity::SessionBinding,
    projects::{ProjectDirectory, ProjectSelection},
    runs::StartedAgentRun,
};
use std::{cell::RefCell, rc::Rc};

fn app() -> AppState {
    let mut app = AppState::default();
    app.auth.binding = Some(SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "owner".into(),
        session_id: "b".repeat(64),
    });
    app.projects.selected_id = Some("project".into());
    chat_sessions::state::synchronize(&mut app);
    app
}
fn assignment(id: &str) -> ProjectSelection {
    ProjectSelection {
        record: None,
        directory: Some(ProjectDirectory {
            id: id.into(),
            label: id.into(),
            path: "/fixture".into(),
            record_id: None,
        }),
    }
}
#[test]
fn inactive_admission_changes_only_origin_pane_and_exact_project_ticket() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    crate::features::authority_retirement::fixtures::settle(&mut dom);
    let mut app = probe.borrow().guard.unwrap().app;
    dom.in_scope(ScopeId::APP, || {
        let old = Scope::capture(&app.peek()).unwrap();
        let owner = old.owner.unwrap();
        app.with_mut(|s| {
            s.workspace.toggle(old.clone());
            s.workspace.get_mut(&old).unwrap().add(Tool::Subagents);
        });
        let pane = app.peek().workspace.get(&old).unwrap().id;
        let ticket = Edit::default();
        app.with_mut(|s| {
            s.chat.input = "submitted".into();
            s.chat.pending_submission = Some(ticket.clone());
        });
        let (custody, reference) = chat_sessions::pending_send::retain_pending_for_test(app);
        assert_eq!(custody.owner, owner);
        assert!(custody.ticket == ticket);
        app.with_mut(|s| {
            chat_sessions::state::activate(s, 9).unwrap();
            s.projects.selected_id = Some("other".into());
        });
        let current = Scope::capture(&app.peek()).unwrap();
        app.write().workspace.toggle(current.clone());
        let current_id = app.peek().workspace.get(&current).unwrap().id;
        let started = StartedAgentRun {
            run_id: "run".into(),
            chat_id: 17,
            title: "Accepted".into(),
        };
        use kanto_contracts::runs::submissions::{
            ComposerAdmission, ComposerDraftDisposition, ComposerStartup, ComposerSubmissionReceipt,
        };
        let admission = ComposerAdmission {
            receipt: ComposerSubmissionReceipt {
                reference: reference.clone(),
                run: started.clone(),
                user_message_id: 1,
                accepted_at: 1,
                draft: ComposerDraftDisposition::NotSubmitted,
            },
            startup: ComposerStartup::NotAttemptedForObservedAcceptance,
        };
        assert!(chat_sessions::pending_send::settle_pending_for_test(
            app, &custody, &reference, &admission
        ));
        assert!(!chat_sessions::pending_send::settle_pending_for_test(
            app, &custody, &reference, &admission
        ));
        let binding = custody.retained.binding.as_ref().unwrap();
        app.with_mut(|s| {
            assert!(!accepted_origin(
                s,
                &old,
                binding,
                &Edit::default(),
                &started,
                &assignment("project")
            ));
            assert!(!accepted_origin(
                s,
                &old,
                binding,
                &ticket,
                &started,
                &assignment("other")
            ));
            assert!(!accepted_origin(
                s,
                &old,
                binding,
                &ticket,
                &started,
                &ProjectSelection {
                    record: None,
                    directory: None
                }
            ));
            assert!(accepted_origin(
                s,
                &old,
                binding,
                &ticket,
                &started,
                &assignment("project")
            ));
        });
        let durable = Scope {
            chat_id: 17,
            ..old.clone()
        };
        assert_eq!(app.peek().workspace.get(&durable).unwrap().id, pane);
        assert_eq!(app.peek().workspace.get(&current).unwrap().id, current_id);
        assert_eq!(Scope::capture(&app.peek()), Some(current));
        assert_eq!(app.peek().chat.selected_chat, 9);
        app.with_mut(|s| {
            chat_sessions::state::activate(s, 0).unwrap();
            s.projects.selected_id = Some("project".into());
        });
        let fresh = Scope::capture(&app.peek()).unwrap();
        assert_ne!(old.owner, fresh.owner);
        assert!(app.peek().workspace.get(&fresh).is_none());
    });
}
#[test]
fn changed_active_project_never_retargets_retained_origin_model() {
    let mut app = app();
    let old = Scope::capture(&app).unwrap();
    let owner = old.owner.unwrap();
    app.workspace.toggle(old.clone());
    let ticket = Edit::default();
    app.chat.pending_submission = Some(ticket.clone());
    let retained = RetainedSubmission {
        binding: app.auth.owner_identity(),
        chat_id: 0,
        project_directory_id: Some("project".into()),
        prompt: "submitted".into(),
        attachments: vec![],
    };
    let started = StartedAgentRun {
        run_id: "captured-run".into(),
        chat_id: 17,
        title: "Accepted".into(),
    };
    assert!(chat_sessions::state::record_admission(
        &mut app, owner, &ticket, &retained, &started
    ));
    assert!(chat_sessions::state::materialize(
        &mut app, 0, 17, "Accepted"
    ));
    app.projects.selected_id = Some("new-pin".into());
    app.ui.project_selection_view = Edit::default();
    let selected = Scope::capture(&app).unwrap();
    assert!(!accepted_origin(
        &mut app,
        &old,
        retained.binding.as_ref().unwrap(),
        &ticket,
        &started,
        &assignment("new-pin")
    ));
    assert!(accepted_origin(
        &mut app,
        &old,
        retained.binding.as_ref().unwrap(),
        &ticket,
        &started,
        &assignment("project")
    ));
    assert_eq!(Scope::capture(&app), Some(selected.clone()));
    assert!(
        app.workspace.get(&selected).is_none(),
        "dirty origin is not attached to the new project"
    );
}
#[test]
fn reauthenticated_active_receipt_cannot_retarget_workspace() {
    let mut app = app();
    let old = Scope::capture(&app).unwrap();
    let owner = old.owner.unwrap();
    app.workspace.toggle(old.clone());
    let ticket = Edit::default();
    app.chat.pending_submission = Some(ticket.clone());
    let retained = RetainedSubmission {
        binding: app.auth.owner_identity(),
        chat_id: 0,
        project_directory_id: Some("project".into()),
        prompt: "submitted".into(),
        attachments: vec![],
    };
    let started = StartedAgentRun {
        run_id: "old-session".into(),
        chat_id: 17,
        title: "Accepted".into(),
    };
    assert!(chat_sessions::state::record_admission(
        &mut app, owner, &ticket, &retained, &started
    ));
    assert!(chat_sessions::state::materialize(
        &mut app, 0, 17, "Accepted"
    ));
    app.auth.binding.as_mut().unwrap().session_id = "c".repeat(64);
    assert!(!accepted_origin(
        &mut app,
        &old,
        retained.binding.as_ref().unwrap(),
        &ticket,
        &started,
        &assignment("project")
    ));
    assert!(app.workspace.get(&old).is_some());
}

#[derive(Default)]
struct Probe {
    guard: Option<Retirement>,
    editor: Option<Signal<EditorStore>>,
    scope: Option<EditorScope>,
}
impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
fn root(probe: Rc<RefCell<Probe>>) -> Element {
    let app = use_signal(app);
    crate::features::authority_retirement::fixtures::provide(app);
    let stores = use_context::<Stores>();
    let scope = EditorScope::capture(&app.peek()).unwrap();
    use_hook(move || {
        *probe.borrow_mut() = Probe {
            guard: capture_retirement(Some(app)),
            editor: Some(stores.editor),
            scope: Some(scope),
        };
    });
    rsx! {}
}
#[test]
fn actual_root_guard_reads_closed_models_synchronously_and_fails_closed() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    crate::features::authority_retirement::fixtures::settle(&mut dom);
    let guard = probe.borrow().guard.unwrap();
    let mut editor = probe.borrow().editor.unwrap();
    assert!(!guard.blocked());
    assert!(retirement_blocked(None));
    let scope = probe.borrow().scope.clone().unwrap();
    editor.set(EditorStore::dirty_fixture(&scope));
    // No render/effect tick is needed; even a closed/unvisited pane blocks.
    assert!(guard.blocked());
    editor.set(EditorStore::default());
    assert!(!guard.blocked());
    let held = editor.write();
    assert!(
        guard.blocked(),
        "unreadable owner cannot grant root retirement"
    );
    drop(held);
    assert!(!guard.blocked());
    let mut terminal = guard.terminal;
    let scope = TerminalScope {
        target: kanto_contracts::projects::terminal::TerminalScope {
            runtime_id: "a".repeat(32),
            project_directory_id: "project".into(),
            chat_id: 17,
        },
        principal_id: "owner".into(),
        binding: guard.app.peek().auth.owner_identity().unwrap(),
        retained_owner: crate::features::chat_sessions::active_owner(&guard.app.peek()),
        tab: 0,
        epoch: 1,
    };
    let owner = Rc::new(());
    terminal.write().activate(&scope, owner.clone());
    let mut snapshot = kanto_contracts::projects::terminal::TerminalSnapshot {
        scope: scope.target.clone(),
        session_id: "fixture-terminal".into(),
        revision: 1,
        next_sequence: 1,
        screen: None,
        status: kanto_contracts::projects::terminal::TerminalStatus {
            phase: kanto_contracts::projects::terminal::TerminalPhase::Running,
            exit_code: None,
            signal: None,
            cleanup_confirmed: false,
            output_bytes: 0,
            detail: None,
        },
    };
    let start = terminal
        .write()
        .model_mut(&scope)
        .session
        .start(
            "retention",
            kanto_contracts::projects::terminal::TerminalSize::default(),
        )
        .unwrap();
    terminal
        .write()
        .model_mut(&scope)
        .finish(kanto_frontend_shared::terminal::TerminalReply {
            request: start,
            result: Ok(snapshot.clone()),
        });
    terminal.write().owner = None;
    assert!(
        guard.blocked(),
        "closed/inactive retained terminal is still live"
    );
    terminal.write().activate(&scope, owner.clone());
    snapshot.revision = 2;
    snapshot.status.phase = kanto_contracts::projects::terminal::TerminalPhase::Closed;
    snapshot.status.cleanup_confirmed = true;
    let read = terminal.write().model_mut(&scope).session.read().unwrap();
    terminal
        .write()
        .model_mut(&scope)
        .finish(kanto_frontend_shared::terminal::TerminalReply {
            request: read,
            result: Ok(snapshot),
        });
    assert!(!guard.blocked());
}

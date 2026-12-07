//! Real mounted paired owners and typed services.
use super::*;
use super::{
    buffer::{Buffer, Selection, ViewState},
    store::Document,
};
use crate::features::{
    session::{fixtures, verify_paired_owner},
    workspace::paired_fixtures,
};
use kanto_client::{
    connection::ClientError,
    in_process::{InProcessBody, InProcessConnection},
};
use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};
use std::{cell::RefCell, rc::Rc};

const EXACT: &str = "PRIVATE 雪🙂 e\u{301}\r\n\rliteral ▎|\n";
fn file(path: &str) -> FileSnapshot {
    FileSnapshot {
        target: FileTarget {
            project_directory_id: "project".into(),
            path: path.into(),
        },
        revision: FileRevision("ab".repeat(32)),
        content: EXACT.into(),
    }
}
fn seed(store: &mut EditorStore, scope: &EditorScope) {
    let mut buffer = Buffer::open(file("private.rs")).unwrap();
    buffer.insert(0, "newer ").unwrap();
    buffer
        .select(vec![Selection {
            anchor: 6,
            head: 13,
        }])
        .unwrap();
    buffer.view = ViewState {
        top_line: 1,
        top_fraction: 0.25,
        visible_lines: 17,
        left_column: 2,
    };
    store.documents.push(Document {
        resource: scope.resource(),
        buffer,
        language: Default::default(),
        custody: None,
        pending_save: None,
        pending_inspect: None,
        observed: None,
        save_conflict: false,
        closed: false,
    });
    store.reopen(scope, 0);
    store.workspace(scope).selected = Some(0);
}

#[tokio::test]
async fn paired_mounted_editor_settings_and_revocation_keep_exact_buffer_undo_ime_selection_and_read_position(
) {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let owner = verify_paired_owner(fixtures::session(
        fixtures::endpoint(status.clone(), Default::default()),
        &runtime,
        "alice",
    ))
    .await
    .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let scope = probe.borrow().scope.clone().unwrap();
    let mut store = probe.borrow().editor.unwrap();
    let mut active = probe.borrow().active.unwrap();
    seed(&mut store.write(), &scope);
    paired_fixtures::settle(&mut dom).await;
    assert!(
        dioxus::ssr::render(&dom).contains("class=\"kanto-editor-glyph\""),
        "positive paired projection uses current actual root, not a CSS selector"
    );
    let (source, selections, view, revision) = {
        let mut state = store.write();
        let b = &mut state.documents[0].buffer;
        b.start_composition();
        b.update_composition("未確定🙂\r\n".into());
        (
            b.source(),
            b.selections().to_vec(),
            b.view.clone(),
            b.revision(),
        )
    };
    assert!(
        probe
            .borrow()
            .relay
            .as_ref()
            .unwrap()
            .retire(&probe.borrow().relay.as_ref().unwrap().capture())
            .is_err(),
        "real dirty/IME owner blocks retirement without an effect tick"
    );
    for shown in [false, true, false, true] {
        active.set(shown);
        let edits = dom.render_immediate_to_vec();
        paired_fixtures::settle(&mut dom).await;
        assert!(!edits.edits.iter().any(|m| matches!(m, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")), "same receiver must remain mounted");
        let state = store.peek();
        let b = &state.documents[0].buffer;
        assert_eq!(b.source().as_bytes(), source.as_bytes());
        assert_eq!(b.revision(), revision);
        assert_eq!(b.selections(), selections);
        assert_eq!(b.view, view);
        assert!(b.composing());
        assert_eq!(b.preedit(), "未確定🙂\r\n");
        assert!(
            !b.can_undo(),
            "IME gates Undo without discarding its history"
        );
    }
    status.borrow_mut().authenticated = false;
    app.write().chat.attachment_epoch += 1;
    paired_fixtures::settle(&mut dom).await;
    let html = dioxus::ssr::render(&dom);
    assert!(
        !html.contains("class=\"kanto-editor-glyph\"")
            && !html.contains("private.rs")
            && !html.contains("未確定"),
        "unverified private bytes cannot stay in hidden DOM"
    );
    assert!(
        !html.contains("PRIVATE")
            && !html.contains("newer ")
            && !html.contains("雪")
            && !html.contains("literal ▎|")
    );
    let mut state = store.write();
    let b = &mut state.documents[0].buffer;
    assert_eq!(b.source().as_bytes(), source.as_bytes());
    assert_eq!(b.selections(), selections);
    assert_eq!(b.view, view);
    assert!(b.composing());
    b.cancel_composition();
    b.undo(b.revision()).unwrap();
    assert_eq!(b.source().as_bytes(), EXACT.as_bytes());
    b.redo(b.revision()).unwrap();
    assert_eq!(b.source().as_bytes(), source.as_bytes());
}

#[tokio::test]
async fn missing_current_scope_hides_private_nodes_without_remounting_or_cancelling_retained_receiver(
) {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let owner = verify_paired_owner(fixtures::session(
        fixtures::endpoint(status, Default::default()),
        &runtime,
        "alice",
    ))
    .await
    .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let scope = probe.borrow().scope.clone().unwrap();
    let mut store = probe.borrow().editor.unwrap();
    seed(&mut store.write(), &scope);
    paired_fixtures::settle(&mut dom).await;
    assert!(dioxus::ssr::render(&dom).contains("class=\"kanto-editor-glyph\""));
    let (source, selections, position) = {
        let mut state = store.write();
        let b = &mut state.documents[0].buffer;
        b.start_composition();
        b.update_composition("未確定\r\n".into());
        (b.source(), b.selections().to_vec(), b.view.clone())
    };
    app.with_mut(|s| {
        s.projects.selected_id = None;
        s.chat.attachment_epoch += 1;
    });
    let edits = dom.render_immediate_to_vec();
    paired_fixtures::settle(&mut dom).await;
    assert!(!edits.edits.iter().any(
        |m| matches!(m, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")
    ));
    let hidden = dioxus::ssr::render(&dom);
    assert!(
        hidden.contains("<textarea"),
        "the original native receiver remains mounted"
    );
    assert!(
        !hidden.contains("class=\"kanto-editor-glyph\"")
            && !hidden.contains("private.rs")
            && !hidden.contains("未確定")
    );
    {
        let state = store.peek();
        let b = &state.documents[0].buffer;
        assert_eq!(b.source().as_bytes(), source.as_bytes());
        assert_eq!(b.selections(), selections);
        assert_eq!(b.view, position);
        assert!(b.composing());
        assert_eq!(b.preedit(), "未確定\r\n");
    }
    app.with_mut(|s| {
        s.projects.selected_id = Some("project".into());
        s.chat.attachment_epoch += 1;
    });
    let edits = dom.render_immediate_to_vec();
    paired_fixtures::settle(&mut dom).await;
    assert!(!edits.edits.iter().any(
        |m| matches!(m, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")
    ));
    assert!(dioxus::ssr::render(&dom).contains("class=\"kanto-editor-glyph\""));
    let mut state = store.write();
    let b = &mut state.documents[0].buffer;
    assert!(b.composing());
    b.cancel_composition();
    b.undo(b.revision()).unwrap();
    assert_eq!(b.source().as_bytes(), EXACT.as_bytes());
}

#[tokio::test]
async fn paired_actual_open_and_matching_save_ack_keep_newer_edits_and_exact_checkpoint() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let auth = status.clone();
    let submitted = Rc::new(RefCell::new(None::<String>));
    let captured = submitted.clone();
    let (finish, wait) = futures_channel::oneshot::channel::<FileSnapshot>();
    let wait = Rc::new(RefCell::new(Some(wait)));
    let pending = wait.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, body, _| {
        if path == "/api/projects/editor/save" {
            *captured.borrow_mut() = Some(body["request"]["content"].as_str().unwrap().into());
            let wait = pending.borrow_mut().take().expect("one save, no retry");
            Box::pin(async move {
                let file = wait.await.map_err(|_| ClientError::Offline)?;
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&kanto_contracts::projects::editor::SaveOutcome::Saved {
                        file,
                    })
                    .unwrap(),
                ))
            })
        } else {
            let result = match path {
                "/api/auth/status" => Ok(serde_json::to_vec(&*auth.borrow()).unwrap()),
                "/api/projects/editor/open" => Ok(serde_json::to_vec(&file("private.rs")).unwrap()),
                _ => Err(ClientError::Incompatible),
            };
            Box::pin(async move { result.map(InProcessBody::from_bytes) })
        }
    });
    let owner = verify_paired_owner(fixtures::session(endpoint, &runtime, "alice"))
        .await
        .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    let app = probe.borrow().app.unwrap();
    let mut store = probe.borrow().editor.unwrap();
    let scope = probe.borrow().scope.clone().unwrap();
    let owner_scope = probe.borrow().source.as_ref().unwrap().connection.owner;
    dom.in_scope(owner_scope, || {
        controller::open_path(app, store, scope.clone(), "private.rs".into())
    });
    paired_fixtures::settle(&mut dom).await;
    assert_eq!(store.peek().documents.len(), 1);
    assert_eq!(
        store.peek().documents[0].buffer.source().as_bytes(),
        EXACT.as_bytes()
    );
    store.write().documents[0]
        .buffer
        .insert(0, "saved-edit ")
        .unwrap();
    dom.in_scope(owner_scope, || {
        controller::save(app, store, scope.clone(), 0)
    });
    paired_fixtures::settle(&mut dom).await;
    let sent = submitted.borrow().clone().unwrap();
    {
        let mut state = store.write();
        let b = &mut state.documents[0].buffer;
        b.insert(b.revision(), "newer ").unwrap();
    }
    let newer = store.peek().documents[0].buffer.source();
    finish
        .send(FileSnapshot {
            content: sent.clone(),
            revision: FileRevision("cd".repeat(32)),
            ..file("private.rs")
        })
        .unwrap();
    paired_fixtures::settle(&mut dom).await;
    let state = store.peek();
    let b = &state.documents[0].buffer;
    assert_eq!(b.source().as_bytes(), newer.as_bytes());
    assert_eq!(b.saved_snapshot().content.as_bytes(), sent.as_bytes());
    assert!(b.dirty() && b.can_undo());
    assert!(state.documents[0].pending_save.is_none());
    assert!(app.peek().auth.binding.is_none());
}

#[tokio::test]
async fn paired_actual_open_rejects_mount_aba_reply_and_does_not_overwrite_newer_buffer() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let (finish, wait) = futures_channel::oneshot::channel::<FileSnapshot>();
    let wait = Rc::new(RefCell::new(Some(wait)));
    let pending = wait.clone();
    let auth = status.clone();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, _, streaming| {
        assert!(!streaming);
        seen.borrow_mut().push(path.to_owned());
        if path == "/api/projects/editor/open" {
            let wait = pending
                .borrow_mut()
                .take()
                .expect("one captured open, no retry");
            Box::pin(async move {
                let file = wait.await.map_err(|_| ClientError::Offline)?;
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&file).unwrap(),
                ))
            })
        } else {
            let result = if path == "/api/auth/status" {
                Ok(serde_json::to_vec(&*auth.borrow()).unwrap())
            } else {
                Err(ClientError::Incompatible)
            };
            Box::pin(async move { result.map(InProcessBody::from_bytes) })
        }
    });
    let session = fixtures::session(endpoint, &runtime, "alice");
    let owner = verify_paired_owner(session.clone()).await.unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner.clone(), probe.clone()));
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let mut store = probe.borrow().editor.unwrap();
    let scope = probe.borrow().scope.clone().unwrap();
    dom.in_scope(
        probe.borrow().source.as_ref().unwrap().connection.owner,
        || controller::open_path(app, store, scope.clone(), "private.rs".into()),
    );
    paired_fixtures::settle(&mut dom).await;
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|p| p.as_str() == "/api/projects/editor/open")
            .count(),
        1
    );
    seed(&mut store.write(), &scope);
    let newer = store.peek().documents[0].buffer.source();
    let other = verify_paired_owner(fixtures::session(
        session.connection().clone(),
        &runtime,
        "alice",
    ))
    .await
    .unwrap();
    app.with_mut(|s| {
        s.auth.set_paired_owner(other);
        crate::features::chat_sessions::state::synchronize(s);
    });
    app.with_mut(|s| {
        s.auth.set_paired_owner(owner);
        crate::features::chat_sessions::state::synchronize(s);
    });
    finish.send(file("private.rs")).unwrap();
    paired_fixtures::settle(&mut dom).await;
    assert!(!scope.current(&app.peek()));
    assert_eq!(store.peek().documents.len(), 1);
    assert_eq!(
        store.peek().documents[0].buffer.source().as_bytes(),
        newer.as_bytes()
    );
    assert!(store.peek().documents[0].buffer.can_undo());
    assert!(app.peek().auth.binding.is_none());
}

#[tokio::test]
async fn selecting_a_worktree_during_editor_save_validation_keeps_the_edits() {
    let runtime = "a".repeat(32);
    let status = serde_json::to_vec(&fixtures::paired_status(&runtime, "alice")).unwrap();
    let validation = Rc::new(RefCell::new(None::<futures_channel::oneshot::Receiver<()>>));
    let pending = validation.clone();
    let saves = Rc::new(std::cell::Cell::new(0));
    let seen = saves.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, _, _| {
        let wait = if path == "/api/auth/status" {
            pending.borrow_mut().take()
        } else {
            if path == "/api/projects/editor/save" {
                seen.set(seen.get() + 1);
            }
            return Box::pin(async { Err(ClientError::Incompatible) });
        };
        let status = status.clone();
        Box::pin(async move {
            if let Some(wait) = wait {
                wait.await.map_err(|_| ClientError::Offline)?;
            }
            Ok(InProcessBody::from_bytes(status))
        })
    });
    let owner = verify_paired_owner(fixtures::session(endpoint, &runtime, "alice"))
        .await
        .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let mut store = probe.borrow().editor.unwrap();
    let scope = probe.borrow().scope.clone().unwrap();
    seed(&mut store.write(), &scope);
    paired_fixtures::settle(&mut dom).await;

    let (finish, wait) = futures_channel::oneshot::channel();
    *validation.borrow_mut() = Some(wait);
    dom.in_scope(
        probe.borrow().source.as_ref().unwrap().connection.owner,
        || controller::save(app, store, scope.clone(), 0),
    );
    paired_fixtures::settle(&mut dom).await;
    assert!(validation.borrow().is_none());
    assert!(store.peek().documents[0].pending_save.is_some());

    app.with_mut(|state| state.chat.worktree = Some(".kanto/worktrees/topic".into()));
    finish.send(()).unwrap();
    paired_fixtures::settle(&mut dom).await;
    assert_eq!(saves.get(), 0);
    let state = store.peek();
    let document = &state.documents[0];
    assert!(document.pending_save.is_none());
    assert!(document.buffer.dirty() && document.buffer.can_undo());
    assert_eq!(document.buffer.source(), format!("newer {EXACT}"));
}

#[tokio::test]
async fn paired_unknown_save_keeps_buffer_and_private_publication_never_forges_cookie_or_retries() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let auth = status.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, body, _| {
        seen.borrow_mut().push(path.to_owned());
        let result = if path == "/api/auth/status" {
            Ok(serde_json::to_vec(&*auth.borrow()).unwrap())
        } else if path == "/api/projects/editor/save" {
            assert_eq!(body["request"]["content"], format!("newer {EXACT}"));
            Err(ClientError::Offline)
        } else {
            Err(ClientError::Incompatible)
        };
        Box::pin(async move { result.map(InProcessBody::from_bytes) })
    });
    let owner = verify_paired_owner(fixtures::session(endpoint, &runtime, "alice"))
        .await
        .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    let app = probe.borrow().app.unwrap();
    let mut store = probe.borrow().editor.unwrap();
    let scope = probe.borrow().scope.clone().unwrap();
    seed(&mut store.write(), &scope);
    dom.in_scope(
        probe.borrow().source.as_ref().unwrap().connection.owner,
        || controller::save(app, store, scope.clone(), 0),
    );
    paired_fixtures::settle(&mut dom).await;
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|p| p.as_str() == "/api/projects/editor/save")
            .count(),
        1
    );
    assert!(store.peek().documents[0].buffer.dirty());
    assert!(store.peek().documents[0].buffer.can_undo());
    assert_eq!(
        store.peek().documents[0].buffer.source().as_bytes(),
        format!("newer {EXACT}").as_bytes()
    );
    let ticket = store.peek().documents[0].buffer.save_ticket().unwrap();
    let acknowledged = FileSnapshot {
        target: ticket.request.target.clone(),
        revision: FileRevision("cd".repeat(32)),
        content: ticket.request.content.clone(),
    };
    assert!(store.write().documents[0]
        .buffer
        .acknowledge(&ticket, &acknowledged));
    assert_eq!(
        store
            .write()
            .capture_external_editor(&app.peek(), &scope, 0),
        Err(ClientError::Incompatible)
    );
    assert!(
        store.peek().documents[0].custody.is_none(),
        "unsupported paired publication creates neither proof nor lock"
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|p| p.as_str() == "/api/projects/editor/save")
            .count(),
        1
    );
}

#[tokio::test]
async fn quiet_editor_chrome_has_no_toolbar_and_no_diagnostic_rows() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let owner = verify_paired_owner(fixtures::session(
        fixtures::endpoint(status, Default::default()),
        &runtime,
        "alice",
    ))
    .await
    .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner, probe.clone()));
    dom.rebuild_in_place();
    let scope = probe.borrow().scope.clone().unwrap();
    let mut store = probe.borrow().editor.unwrap();
    seed(&mut store.write(), &scope);
    store.write().documents[0].buffer.view.left_column = 0;
    paired_fixtures::settle(&mut dom).await;
    let html = dioxus::ssr::render(&dom);
    assert!(
        html.contains("class=\"kanto-editor-glyph\""),
        "inspect the mounted source, not stylesheet selectors"
    );
    assert!(
        !html.contains("class=\"kanto-editor-toolbar\"")
            && !html.contains("<details class=\"kanto-editor-options\""),
        "the editor has no toolbar row; Find, Undo, Redo and Save are keys"
    );
    for clutter in [
        "External editor unavailable",
        "Paired external editor handoff",
        "Tree-sitter revision",
        "Reopen syntax",
        "Release language session",
        "Inspect runtime file",
        "UTF-8 · revision",
        "class=\"kanto-editor-column-controls\"",
    ] {
        assert!(
            !html.contains(clutter),
            "internal diagnostic leaked into normal editor chrome: {clutter}"
        );
    }
    assert!(
        !html.contains("Open in external editor"),
        "never advertise a missing physical bridge"
    );
    assert!(html.contains("Ln ") && html.contains("Unsaved"));
    let state = store.peek();
    assert_eq!(
        state.documents[0].buffer.source().as_bytes(),
        format!("newer {EXACT}").as_bytes()
    );
    assert_eq!(
        state.documents[0].buffer.selections(),
        &[Selection {
            anchor: 6,
            head: 13
        }]
    );
    assert!(state.documents[0].buffer.can_undo());
}

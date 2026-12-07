use super::*;
use crate::features::{
    chat_sessions::state as tabs,
    draft::Edit,
    session::{fixtures, verify_paired_owner},
};
use kanto_client::connection::ClientError;
use kanto_contracts::{
    projects::{ProjectDirectory, ProjectSelection},
    runs::StartedAgentRun,
};

#[tokio::test]
async fn paired_scope_stamp_retirement_and_mount_aba_use_actual_registered_root() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let session = fixtures::session(
        fixtures::endpoint(status.clone(), calls.clone()),
        &runtime,
        "alice",
    );
    let owner = verify_paired_owner(session.clone()).await.unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (owner.clone(), probe.clone()));
    dom.rebuild_in_place();
    let source = probe.borrow().source.clone().unwrap();
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    let stamp = state::Stamp::capture(&app.peek());
    assert!(scope.owner.is_some());
    assert!(app.peek().auth.binding.is_none());
    assert_eq!(source.revalidate().await, Ok(()));
    let raw = serde_json::to_string(&scope).unwrap();
    assert!(!raw.contains("owner") && !raw.contains("proof") && !raw.contains("session_id"));
    let decoded: Scope = serde_json::from_str(&raw).unwrap();
    assert!(decoded.owner.is_none());
    assert!(!decoded.current(&app.peek()));
    status.borrow_mut().authenticated = false;
    assert_eq!(source.revalidate().await, Err(ClientError::StaleContext));
    status.borrow_mut().authenticated = true;
    assert_eq!(source.revalidate().await, Ok(()));
    let relay = probe.borrow().relay.clone().unwrap();
    let mut device = probe.borrow().device.unwrap();
    device.ready.set(true);
    let permit = device.effect_permit().unwrap();
    relay.retire(&relay.capture()).unwrap();
    assert!(!permit.current());
    assert!(device.effect_permit().is_none());
    assert_eq!(source.revalidate().await, Err(ClientError::StaleContext));
    assert_eq!(source.revalidate_retained().await, Ok(()));
    let replacement = verify_paired_owner(fixtures::session(
        session.connection().clone(),
        &runtime,
        "alice",
    ))
    .await
    .unwrap();
    app.with_mut(|s| {
        s.auth.set_paired_owner(replacement);
        tabs::synchronize(s);
    });
    app.with_mut(|s| {
        s.auth.set_paired_owner(owner);
        tabs::synchronize(s);
    });
    assert!(!stamp.current(&app.peek()));
    assert_eq!(
        source.revalidate_retained().await,
        Err(ClientError::StaleContext)
    );
    assert!(
        app.peek().auth.binding.is_none(),
        "no synthetic cookie or second store"
    );
}

#[tokio::test]
async fn paired_accepted_origin_maps_only_matched_retained_pane_without_selectors_or_newer_text() {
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
    dom.in_scope(
        probe.borrow().source.as_ref().unwrap().connection.owner,
        || {
            app.with_mut(|s| {
                tabs::activate(s, 0).unwrap();
                s.projects.selected_id = Some("project".into());
            });
        },
    );
    let old = Scope::capture(&app.peek()).unwrap();
    let retained_owner = old.owner.unwrap();
    app.write().workspace.toggle(old.clone());
    app.write()
        .workspace
        .get_mut(&old)
        .unwrap()
        .add(Tool::Subagents);
    app.write().workspace.get_mut(&old).unwrap().width = Some(713.0);
    let pane = app.peek().workspace.get(&old).unwrap().id;
    let ticket = Edit::default();
    let binding = app.peek().auth.owner_identity().unwrap();
    app.with_mut(|s| {
        s.chat.input = "submitted\r\n".into();
        s.chat.pending_submission = Some(ticket.clone());
    });
    let (custody, reference) = dom.in_scope(
        probe.borrow().source.as_ref().unwrap().connection.owner,
        || crate::features::chat_sessions::pending_send::retain_pending_for_test(app),
    );
    assert_eq!(custody.owner, retained_owner);
    assert!(custody.ticket == ticket);
    assert_eq!(custody.source.revalidate().await, Ok(()));
    app.with_mut(|s| {
        tabs::activate(s, 9).unwrap();
        s.projects.selected_id = Some("other".into());
        s.chat.input = "newer 雪🙂 e\u{301}\r\n\r▎|\n".into();
        s.chat.draft_activity.composition(true);
    });
    let current = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(current.clone());
    let newer = app.peek().chat.clone();
    let selected = app.peek().runtime.clone();
    let started = StartedAgentRun {
        run_id: "accepted-original".into(),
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
    assert!(
        crate::features::chat_sessions::pending_send::settle_pending_for_test(
            app, &custody, &reference, &admission
        )
    );
    assert!(
        !crate::features::chat_sessions::pending_send::settle_pending_for_test(
            app, &custody, &reference, &admission
        )
    );
    let assignment = ProjectSelection {
        record: None,
        directory: Some(ProjectDirectory {
            id: "project".into(),
            label: "Project".into(),
            path: "/fixture/not-opened".into(),
            record_id: None,
        }),
    };
    let origin_source = custody.source.clone();
    assert!(origin_source.root_current());
    assert_eq!(origin_source.revalidate_retained().await, Ok(()));
    assert!(!accepted_origin(
        &mut app.write(),
        &old,
        &binding,
        &Edit::default(),
        &started,
        &assignment
    ));
    assert!(accepted_origin(
        &mut app.write(),
        &old,
        &binding,
        &ticket,
        &started,
        &assignment
    ));
    let durable = Scope {
        chat_id: 17,
        ..old.clone()
    };
    assert_eq!(app.peek().workspace.get(&durable).unwrap().id, pane);
    assert_eq!(
        app.peek().workspace.get(&durable).unwrap().width,
        Some(713.0)
    );
    assert_eq!(Scope::capture(&app.peek()), Some(current));
    assert_eq!(app.peek().chat.input.as_bytes(), newer.input.as_bytes());
    assert_eq!(app.peek().chat.draft_activity, newer.draft_activity);
    assert!(app.peek().runtime == selected);
    assert!(app.peek().auth.binding.is_none());
}

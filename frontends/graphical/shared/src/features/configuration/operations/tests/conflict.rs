use super::*;
#[tokio::test]
async fn recorded_cas_refusal_exposes_real_review_and_only_explicit_new_intent_can_save_reviewed_name(
) {
    let transport = Transport::new();
    *transport.rejection.borrow_mut() = Some(ConfigurationOperationRejection::Conflict);
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Retained name".into();
    start(&dom, &probe);
    pump(&mut dom);
    let refused = original(app);
    assert!(!app.peek().configuration_pending);
    assert!(app.peek().settings.original.name_conflict() == Some(NameChange::Machine));
    assert_eq!(*transport.writes.borrow(), 0);
    assert_eq!(app.peek().machine_name, "Retained name");
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("Read saved configuration for review"));
    assert!(!html.contains("Check or retry save"));
    let mut latest = app.peek().configuration.clone().unwrap();
    latest.revision = 8;
    latest.machine_name = Some("Changed remotely".into());
    latest.preferences.display_name = "Changed remotely too".into();
    latest.set_primary_agent_prompt_text(EXACT.into());
    *transport.loaded.borrow_mut() = Some(latest.clone());
    dom.in_scope(ScopeId::APP, || super::super::super::reload(app));
    pump(&mut dom);
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
    assert_eq!(app.peek().machine_name, "Retained name");
    let review = app.peek().settings.original.review.clone().unwrap();
    dom.in_scope(ScopeId::APP, || super::super::rebase(app, review));
    pump(&mut dom);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 8);
    assert_eq!(
        app.peek().preferences.display_name,
        latest.preferences.display_name
    );
    assert_eq!(app.peek().machine_name, "Retained name");
    *transport.rejection.borrow_mut() = None;
    start(&dom, &probe);
    let next = original(app);
    assert_ne!(
        next.0.submitted.reference.nonce,
        refused.0.submitted.reference.nonce
    );
    pump(&mut dom);
    assert_eq!(transport.submit_count(), 2);
    assert_eq!(*transport.writes.borrow(), 1);
    latest.revision = 9;
    latest.machine_name = Some("Retained name".into());
    assert_eq!(app.peek().configuration.as_ref(), Some(&latest));
    assert!(!settle(
        app,
        &refused,
        ConfigurationOperationStatus::Rejected {
            reference: refused.0.submitted.reference.clone(),
            expected_revision: 4,
            reason: ConfigurationOperationRejection::Conflict
        }
    ));
    assert_eq!(app.peek().configuration.as_ref(), Some(&latest));
}

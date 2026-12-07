use super::*;
#[tokio::test]
async fn read_only_review_and_explicit_rebase_preserve_all_drafts_then_new_name_intent_uses_latest_unrelated_bytes(
) {
    let transport = Transport::new();
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    let mut latest = app.peek().configuration.clone().unwrap();
    latest.revision = 6;
    latest.machine_name = Some("Remote name".into());
    latest.set_primary_agent_prompt_text("保存済み e\u{301}\r\n\r▎\n".into());
    *transport.loaded.borrow_mut() = Some(latest.clone());
    app.write().machine_name = "未送信 name".into();
    app.write().preferences.prompts.set_personal_text(
        kanto_contracts::configuration::SISYPHUS_AGENT_ID,
        EXACT.into(),
    );
    app.write().chat.input = EXACT.into();
    app.write().chat.attachment_uploads = 3;
    app.write().configuration_edit.edited();
    let activity = app.peek().configuration_edit.clone();
    let defaults = app.peek().empty_runtime.clone();
    let agents = app.peek().agents.items.clone();
    dom.in_scope(ScopeId::APP, || super::super::super::reload(app));
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
    assert_eq!(app.peek().machine_name, "未送信 name");
    assert_eq!(
        app.peek()
            .preferences
            .prompts
            .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
            .as_bytes(),
        EXACT.as_bytes()
    );
    assert_eq!(app.peek().configuration_edit, activity);
    assert!(app.peek().settings.original.review.is_some());
    assert_eq!(transport.submit_count(), 0);
    let review = app.peek().settings.original.review.clone().unwrap();
    dom.in_scope(ScopeId::APP, || super::super::rebase(app, review));
    pump(&mut dom);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 6);
    assert_eq!(app.peek().machine_name, "未送信 name");
    assert_eq!(
        app.peek()
            .preferences
            .prompts
            .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
            .as_bytes(),
        EXACT.as_bytes()
    );
    assert!(app.peek().agents.items == agents);
    assert_eq!(app.peek().empty_runtime, defaults);
    start(&dom, &probe);
    pump(&mut dom);
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(*transport.writes.borrow(), 1);
    let mut expected = latest;
    expected.revision = 7;
    expected.machine_name = Some("未送信 name".into());
    assert_eq!(app.peek().configuration.as_ref(), Some(&expected));
    assert_eq!(
        app.peek()
            .preferences
            .prompts
            .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
            .as_bytes(),
        EXACT.as_bytes()
    );
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    assert_eq!(app.peek().chat.attachment_uploads, 3);
}
#[tokio::test]
async fn discard_cannot_forget_uncertain_original_even_if_an_unowned_boolean_was_cleared() {
    let mut transport = Transport::new();
    transport.lost_ack = true;
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    start(&dom, &probe);
    pump(&mut dom);
    let flight = original(app);
    assert!(app.peek().settings.original.outcome == Outcome::Unknown);
    app.write().machine_name = "Newer text".into();
    app.write().configuration_pending = false;
    assert!(super::super::blocks_retirement(&app.peek()));
    dom.in_scope(ScopeId::APP, || super::super::super::discard(app, false));
    assert_eq!(app.peek().machine_name, "Newer text");
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    start(&dom, &probe);
    pump(&mut dom);
    assert_eq!(transport.submit_count(), 1);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert!(!app.peek().settings.original.blocked());
    assert_eq!(transport.submit_count(), 1);
}
#[tokio::test]
async fn changed_edit_during_review_revalidation_cannot_rebase_equal_text_or_newer_revision() {
    let transport = Transport::new();
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    let mut latest = app.peek().configuration.clone().unwrap();
    latest.revision = 6;
    *transport.loaded.borrow_mut() = Some(latest);
    app.write().machine_name = "Local".into();
    app.write().configuration_edit.edited();
    dom.in_scope(ScopeId::APP, || super::super::super::reload(app));
    pump(&mut dom);
    let review = app.peek().settings.original.review.clone().unwrap();
    let release = transport.delay("/api/auth/status");
    dom.in_scope(ScopeId::APP, || super::super::rebase(app, review));
    pump(&mut dom);
    app.write().configuration_edit.edited();
    app.write().machine_name = "Local".into();
    release.send(()).unwrap();
    pump(&mut dom);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
    assert_eq!(app.peek().machine_name, "Local");
    assert_eq!(transport.submit_count(), 0);
}

//! Actual typed client/device-baseline regression; no OS/provider/store effects.
use super::*;
use crate::features::{
    chat_sessions::{pending_send, state},
    session::{fixtures, verify_paired_owner, VerifiedPairedOwner},
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    source: Option<Source>,
    relay: Option<crate::features::authority_retirement::Relay>,
    send: Option<(
        pending_send::Send,
        kanto_contracts::runs::submissions::ComposerSubmissionReference,
    )>,
}
fn root((owner, probe): (VerifiedPairedOwner, Rc<RefCell<Probe>>)) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    use_context_provider(|| owner.clone());
    let app = use_signal(|| {
        let mut app = AppState::default();
        app.auth.set_paired_owner(owner);
        state::synchronize(&mut app);
        app.chat.pending_submission = Some(Edit::default());
        app
    });
    use_hook(|| {
        let source = capture(app);
        assert!(
            source.current(),
            "positive typed paired fixture starts with actual relay/root authority"
        );
        *probe.borrow_mut() = Probe {
            app: Some(app),
            source: Some(source),
            relay: Some(relay),
            send: Some(pending_send::retain_pending_for_test(app)),
        };
    });
    rsx! {}
}

#[tokio::test]
async fn paired_source_fences_wrong_identity_mount_aba_and_retired_new_effects_but_keeps_original_reads(
) {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let session = fixtures::session(
        fixtures::endpoint(status.clone(), calls.clone()),
        &runtime,
        "alice",
    );
    let owner = verify_paired_owner(session.clone()).await.unwrap();
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (owner.clone(), probe.clone()));
    dom.rebuild_in_place();
    let source = probe.borrow().source.clone().unwrap();
    let mut app = probe.borrow().app.unwrap();
    assert!(app.peek().auth.binding.is_none());
    assert_eq!(source.revalidate().await, Ok(()));
    status.borrow_mut().runtime_id = "c".repeat(32);
    assert_eq!(source.revalidate().await, Err(ClientError::StaleContext));
    status.borrow_mut().runtime_id = runtime.clone();
    status.borrow_mut().principal_id = Some("bob".into());
    assert_eq!(
        source.revalidate_retained().await,
        Err(ClientError::StaleContext)
    );
    status.borrow_mut().principal_id = Some("alice".into());
    assert_eq!(source.revalidate_retained().await, Ok(()));
    let relay = probe.borrow().relay.clone().unwrap();
    relay.retire(&relay.capture()).unwrap();
    assert!(!source.current());
    assert!(!source.runtime_current());
    assert_eq!(source.revalidate().await, Err(ClientError::StaleContext));
    assert_eq!(
        source.revalidate_retained().await,
        Ok(()),
        "exact original reads/stop do not reopen new effects"
    );
    assert!(source.retained_endpoint().is_ok());
    assert!(source.endpoint().is_err());
    let before = calls.borrow().len();
    let (send, reference) = probe.borrow_mut().send.take().unwrap();
    crate::features::conversations::run::message_sent(send, super::tests::admission(reference, 7))
        .await;
    assert!(app.peek().chat.pending_submission.is_none());
    assert!(
        app.peek().projects.chats.is_empty(),
        "retirement fences new sidebar/transcript projection too"
    );
    let replacement = fixtures::session(session.connection().clone(), &runtime, "alice");
    let replacement = verify_paired_owner(replacement).await.unwrap();
    app.with_mut(|s| {
        s.auth.set_paired_owner(replacement);
        state::synchronize(s);
    });
    app.with_mut(|s| {
        s.auth.set_paired_owner(owner);
        state::synchronize(s);
    });
    assert!(
        !source.authority_current(),
        "A-B-A labels cannot restore an old mount/source ticket"
    );
    assert_eq!(
        source.revalidate_retained().await,
        Err(ClientError::StaleContext)
    );
    assert_eq!(
        calls.borrow().len(),
        before + 1,
        "stale original source issues no backend read/effect"
    );
}

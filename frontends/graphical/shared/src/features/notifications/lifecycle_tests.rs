//! Source/retained-root/CAS boundary fixtures. No OS or installation store access.
use super::*;
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};
fn finish<T>(future: impl Future<Output = T>) -> T {
    let mut future = Box::pin(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("synchronous fixture unexpectedly waited"),
    }
}
#[test]
fn synchronous_retirement_revokes_native_queue_before_session_aba_and_keeps_composer_bytes() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(crate::models::AppState::default);
        let owner = use_notification_state();
        use_hook(move || {
            let binding = kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            };
            app.write().auth.binding = Some(binding.clone());
            app.write().chat.input = "Ω\r\n你好\n\n".into();
            app.write().chat.draft_activity.composition(true);
            let activity = app.peek().chat.draft_activity.clone();
            let attachments = app.peek().chat.attachment_epoch;
            let source = crate::features::run_view::capture(app);
            assert!(
                source.runtime_current(),
                "fixture has current root authority before retirement"
            );
            owner.begin(source.clone(), 8);
            let held = owner.feed.borrow().as_ref().unwrap().permit.clone();
            owner.disconnect();
            assert!(
                !held.current(),
                "physical callback must be revoked before logout mutates identity"
            );
            owner.begin(source.clone(), 9);
            assert!(
                !owner.feed_current(),
                "a reader retry cannot re-arm during a pending logout ACK"
            );
            app.write().auth.binding = None;
            app.write().auth.selection_epoch = crate::features::draft::Edit::default();
            app.write().auth.binding = Some(binding);
            app.write().auth.selection_epoch = crate::features::draft::Edit::default();
            assert!(!source.runtime_current());
            owner.begin(crate::features::run_view::capture(app), 10);
            assert!(
                !owner.feed_current(),
                "equal/new labels alone cannot recover a retired root"
            );
            assert!(!held.current());
            owner.resubscribe();
            assert!(
                !owner.feed_current(),
                "a baseline button is not verified recovery"
            );
            owner.verified_baseline(&crate::features::run_view::capture(app));
            assert!(
                !owner.feed_current(),
                "an unavailable captured endpoint cannot recover authority"
            );
            assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
            assert_eq!(app.peek().chat.draft_activity, activity);
            assert_eq!(app.peek().chat.attachment_epoch, attachments);
        });
        rsx! {p {"Retained notification owner"}}
    }
    VirtualDom::new(root).rebuild_in_place();
}
#[test]
fn root_disposal_revokes_permits_even_when_a_native_callback_retains_owner_and_permit() {
    #[derive(Default)]
    struct Held {
        owner: Option<Notifications>,
        permit: Option<Permit>,
    }
    fn root(held: Rc<RefCell<Held>>) -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(crate::models::AppState::default);
        let owner = use_notification_state();
        use_hook(move || {
            app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            owner.begin(crate::features::run_view::capture(app), 4);
            let permit = owner.feed.borrow().as_ref().unwrap().permit.clone();
            *held.borrow_mut() = Held {
                owner: Some(owner),
                permit: Some(permit),
            };
        });
        rsx! {p {"Root"}}
    }
    let held = Rc::new(RefCell::new(Held::default()));
    let mut dom = VirtualDom::new_with_props(root, held.clone());
    dom.rebuild_in_place();
    assert!(held.borrow().permit.as_ref().unwrap().current());
    drop(dom);
    assert!(!held.borrow().permit.as_ref().unwrap().current());
    assert!(held
        .borrow()
        .owner
        .as_ref()
        .unwrap()
        .feed
        .borrow()
        .is_none());
}
#[test]
fn cas_fixture_loser_never_dispatches_and_lost_settlement_ack_is_unknown_not_replay() {
    let stored = Rc::new(RefCell::new(None::<String>));
    let effects = Rc::new(std::cell::Cell::new(0));
    let mut journal = Journal {
        receipts: vec![Receipt {
            runtime: "runtime".into(),
            principal: "owner".into(),
            event_id: "event".into(),
            state: ReceiptState::Pending,
        }],
        ..Default::default()
    };
    receipts::claim(&mut journal, "runtime", "owner", 7).unwrap();
    let raw = serde_json::to_string(&journal).unwrap();
    let writer = stored.clone();
    let committed = raw.clone();
    let native = effects.clone();
    let inspect = stored.clone();
    assert_eq!(
        finish(deliver_after_commit(
            async move {
                *writer.borrow_mut() = Some(committed);
                Ok(())
            },
            move || async move {
                assert_eq!(
                    serde_json::from_str::<Journal>(inspect.borrow().as_ref().unwrap())
                        .unwrap()
                        .receipts[0]
                        .state,
                    ReceiptState::Pending
                );
                native.set(native.get() + 1);
                Delivery::Unknown
            }
        ))
        .unwrap(),
        Delivery::Unknown
    );
    let writer = stored.clone();
    let native = effects.clone();
    let stale = finish(deliver_after_commit(
        async move {
            // Two process snapshots both expected None; the persisted winner makes
            // the second actual CAS fail. This is a fixture, not native validation.
            if writer.borrow().is_some() {
                Err("stale receipt CAS".into())
            } else {
                Ok(())
            }
        },
        move || async move {
            native.set(native.get() + 1);
            Delivery::Accepted
        },
    ));
    assert!(stale.is_err());
    assert_eq!(effects.get(), 1);
    assert_eq!(stored.borrow().as_ref().unwrap(), &raw);
    // Crash/lost settlement ACK leaves durable Pending. Reload consumes that
    // identity as Unknown; it does not invoke the native adapter a second time.
    let restored = decode_receipts(stored.borrow().as_deref()).unwrap();
    assert!(receipts::valid(&restored));
    assert_eq!(restored.receipts[0].state, ReceiptState::Unknown);
    assert_eq!(effects.get(), 1);
}
#[test]
fn saved_preference_revision_rejects_other_process_choice_and_same_choice_aba() {
    let mut value = kanto_contracts::device_preferences::DevicePreferences::default();
    value.revision = 4;
    value.notifications.completion = true;
    let captured = value.notifications;
    let raw = serde_json::to_string(&value).unwrap();
    assert_eq!(saved_choices_match(Some(&raw), 4, captured), Ok(true));
    value.revision = 5;
    value.notifications.completion = false;
    let raw = serde_json::to_string(&value).unwrap();
    assert_eq!(saved_choices_match(Some(&raw), 4, captured), Ok(false));
    value.revision = 6;
    value.notifications = captured;
    let raw = serde_json::to_string(&value).unwrap();
    assert_eq!(saved_choices_match(Some(&raw), 4, captured), Ok(false));
    assert_eq!(saved_choices_match(None, 4, captured), Ok(false));
    assert!(saved_choices_match(Some("not JSON"), 4, captured).is_err());
}

//! Typed paired publication baseline and SAME journal/feed scope regressions.
use super::*;
use crate::features::{
    chat_sessions::state,
    session::{fixtures, verify_paired_owner, VerifiedPairedOwner},
};
use kanto_client::{
    connection::{ClientSession, ResourceContext},
    in_process::{InProcessBody, InProcessConnection},
};

#[derive(Default)]
struct Probe {
    app: Option<Signal<crate::models::AppState>>,
    owner: Option<Notifications>,
    source: Option<Source>,
}
fn root((paired, probe): (VerifiedPairedOwner, Rc<RefCell<Probe>>)) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    use_context_provider(|| paired.clone());
    let app = use_signal(|| {
        let mut s = crate::models::AppState::default();
        s.auth.set_paired_owner(paired);
        state::synchronize(&mut s);
        s
    });
    use_context_provider(|| app);
    let owner = use_notification_state();
    use_hook(|| {
        let source = crate::features::run_view::capture(app);
        assert!(source.runtime_current());
        *probe.borrow_mut() = Probe {
            app: Some(app),
            owner: Some(owner),
            source: Some(source),
        };
    });
    rsx! {}
}

#[tokio::test]
async fn typed_paired_baseline_skips_history_and_reconnect_does_not_replay() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let status_reads = Arc::new(AtomicUsize::new(0));
    let reads = status_reads.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, body, streaming| {
        assert!(!streaming);
        let result = match path {
            "/api/auth/status" => {
                reads.fetch_add(1, Ordering::Relaxed);
                serde_json::to_vec(&fixtures::paired_status(&"a".repeat(32), "alice")).unwrap()
            }
            "/api/settings/notifications/page" => {
                assert!(
                    body.get("principal").is_none() && body["request"].get("principal").is_none()
                );
                let after = body["request"]["after"].as_u64();
                let page = NotificationPage {
                    open_requests: vec![],
                    runtime_id: "a".repeat(32),
                    baseline: 11,
                    next: 11,
                    more: false,
                    events: if after.is_none() {
                        vec![]
                    } else {
                        vec![CommittedNotification {
                            event_id: "run-completed:original".into(),
                            cursor: 11,
                            kind: kanto_contracts::device_preferences::NotificationKind::Completion,
                        }]
                    },
                };
                serde_json::to_vec(&page).unwrap()
            }
            _ => panic!("notification baseline called an effect/alternate feed: {path}"),
        };
        Box::pin(async move { Ok(InProcessBody::from_bytes(result)) })
    });
    let session = Rc::new(ClientSession::new(
        endpoint,
        ResourceContext {
            runtime_id: "a".repeat(32),
            principal_id: "alice".into(),
            project_directory_id: None,
        },
    ));
    let paired = verify_paired_owner(session.clone()).await.unwrap();
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (paired, probe.clone()));
    dom.rebuild_in_place();
    let owner = probe.borrow().owner.clone().unwrap();
    let source = probe.borrow().source.clone().unwrap();
    let app = probe.borrow().app.unwrap();
    assert!(app.peek().auth.binding.is_none());
    assert_eq!(source.revalidate_runtime().await, Ok(()));
    let baseline = session.connection().notification_page(None).await.unwrap();
    assert!(current_page(&baseline, &"a".repeat(32), None));
    assert!(baseline.events.is_empty());
    dom.in_scope(ScopeId::APP, || {
        owner.begin(source.clone(), baseline.baseline);
        assert_eq!(owner.feed.borrow().as_ref().unwrap().cursor, 11);
        let held = owner.feed.borrow().as_ref().unwrap().permit.clone();
        owner.disconnect();
        assert!(!held.current());
        owner.begin(source.clone(), 11);
        assert!(
            !owner.feed_current(),
            "transport retry cannot revive retired authority"
        );
        owner.verified_baseline(&source);
        assert!(!owner.retired());
        owner.begin(source.clone(), 11);
        assert!(owner.feed_current());
        assert!(
            !held.current(),
            "verified NEW baseline uses the same feed owner, never an old native permit"
        );
    });
    let page = session
        .connection()
        .notification_page(Some(10))
        .await
        .unwrap();
    assert!(current_page(&page, &"a".repeat(32), Some(10)));
    assert!(!current_page(&page, &"c".repeat(32), Some(10)));
}

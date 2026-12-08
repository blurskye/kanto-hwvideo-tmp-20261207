use super::*;
use crate::features::settings_services::paired_tests::{mount, Transport, EXACT};
use kanto_client::connection::ClientError;
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};
fn transport(failure: bool) -> Transport {
    Transport::new(move |path, _| {
        assert_eq!(path, "/api/data-maintenance/diagnostics");
        if failure {
            return Err(ClientError::Offline);
        }
        Ok(serde_json::to_vec(&DiagnosticsView {
            runtime_metadata: None,
            observed_at: 7,
            runtime_version: "fixture-source-not-native-acceptance".into(),
            checks: vec![],
            events: vec![],
            exclusions: vec!["No private text, credentials or unsent buffers".into()],
            protected_backup_support: "Not a protected-secret backup".into(),
        })
        .unwrap())
    })
}
#[tokio::test]
async fn real_diagnostic_observation_freshly_validates_original_pair_on_success_and_failure() {
    for failure in [false, true] {
        let transport = transport(failure);
        let (dom, probe) = mount(transport.owner().await);
        let mut app = probe.borrow().app.unwrap();
        app.write().chat.input = EXACT.into();
        let (stamp, generation) = dom.in_scope(ScopeId::APP, || {
            (RequestStamp::capture(app, 1), Signal::new(1u64))
        });
        assert!(stamp.current(1));
        let response = observe(&stamp, generation).await;
        if failure {
            assert_eq!(response, Err(ClientError::Offline));
        } else {
            assert_eq!(response.unwrap().observed_at, 7);
        }
        let calls = transport.calls.borrow();
        let at = calls
            .iter()
            .position(|p| p == "/api/data-maintenance/diagnostics")
            .unwrap();
        assert_eq!(calls[at - 1], "/api/auth/status");
        assert_eq!(calls[at + 1], "/api/auth/status");
        assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    }
}
#[tokio::test]
async fn a_changed_sign_in_never_asks_the_machine_for_diagnostics() {
    let transport = transport(false);
    let (dom, probe) = mount(transport.owner().await);
    let app = probe.borrow().app.unwrap();
    let (stamp, generation) = dom.in_scope(ScopeId::APP, || {
        (RequestStamp::capture(app, 1), Signal::new(1u64))
    });
    transport.status.borrow_mut().principal_id = Some("bob".into());
    assert!(observe(&stamp, generation).await.is_err());
    assert!(!transport
        .calls
        .borrow()
        .iter()
        .any(|p| p == "/api/data-maintenance/diagnostics"));
}
#[tokio::test]
async fn delayed_diagnostic_reply_never_recaptures_runtime_or_export_generation() {
    for generation_aba in [false, true] {
        let transport = transport(false);
        let (dom, probe) = mount(transport.owner().await);
        let mut app = probe.borrow().app.unwrap();
        app.write().chat.input = EXACT.into();
        let (stamp, mut generation) = dom.in_scope(ScopeId::APP, || {
            (RequestStamp::capture(app, 1), Signal::new(1u64))
        });
        let release = transport.delay("/api/data-maintenance/diagnostics");
        let mut request = Box::pin(observe(&stamp, generation));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(request.as_mut().poll(&mut cx).is_pending());
        if generation_aba {
            generation.set(2);
        } else {
            app.write().runtime.selection_epoch = Default::default();
            app.write().runtime.selection_epoch = Default::default();
        }
        release.send(()).unwrap();
        assert!(matches!(
            request.as_mut().poll(&mut cx),
            Poll::Ready(Err(ClientError::StaleContext))
        ));
        assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    }
}

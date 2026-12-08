//! Real captured paired/root lifetimes through typed in-process transport.
//! No native store, provider, OS acquisition or second owner is involved.
use super::*;
use crate::features::{
    authority_retirement::{self, Relay},
    session::{fixtures, verify_paired_owner, VerifiedPairedOwner},
};
use kanto_client::in_process::{InProcessBody, InProcessConnection};
use kanto_contracts::identity::AuthStatus;
use std::{
    cell::RefCell,
    future::Future,
    rc::Rc,
    task::{Context, Poll, Waker},
};

pub(crate) const EXACT: &str = "設定 👩‍💻 e\u{301}\r\n\r▎\n  trailing  \r\n";
pub(crate) struct Transport {
    pub status: Rc<RefCell<AuthStatus>>,
    pub calls: Rc<RefCell<Vec<String>>>,
    gate: Rc<RefCell<Option<(String, futures_channel::oneshot::Receiver<()>)>>>,
    handler: Rc<dyn Fn(&str, serde_json::Value) -> Result<Vec<u8>, ClientError>>,
    events: Option<Vec<u8>>,
}
impl Transport {
    pub fn new(
        handler: impl Fn(&str, serde_json::Value) -> Result<Vec<u8>, ClientError> + 'static,
    ) -> Self {
        Self {
            status: Rc::new(RefCell::new(fixtures::paired_status(
                &"a".repeat(32),
                "alice",
            ))),
            calls: Default::default(),
            gate: Default::default(),
            handler: Rc::new(handler),
            events: None,
        }
    }
    pub fn with_events(mut self, events: Vec<u8>) -> Self {
        self.events = Some(events);
        self
    }
    fn endpoint(&self) -> InProcessConnection {
        let status = self.status.clone();
        let calls = self.calls.clone();
        let gate = self.gate.clone();
        let handler = self.handler.clone();
        let events = self.events.clone();
        InProcessConnection::from_dispatch(move |path, body, streaming| {
            if let Some(events) = events.as_ref().filter(|_| path == "/api/events") {
                assert!(streaming);
                let bytes = events.clone();
                return Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) });
            }
            assert!(!streaming);
            assert!(body.get("principal").is_none() && body.get("grants").is_none());
            calls.borrow_mut().push(path.into());
            let response = if path == "/api/auth/status" {
                Ok(serde_json::to_vec(&*status.borrow()).unwrap())
            } else {
                handler(path, body)
            };
            let wait = if gate
                .borrow()
                .as_ref()
                .is_some_and(|(target, _)| target == path)
            {
                gate.borrow_mut().take().map(|(_, wait)| wait)
            } else {
                None
            };
            Box::pin(async move {
                if let Some(wait) = wait {
                    wait.await.map_err(|_| ClientError::Offline)?;
                }
                response.map(InProcessBody::from_bytes)
            })
        })
    }
    pub async fn owner(&self) -> VerifiedPairedOwner {
        verify_paired_owner(fixtures::session(self.endpoint(), &"a".repeat(32), "alice"))
            .await
            .unwrap()
    }
    pub fn delay(&self, path: &str) -> futures_channel::oneshot::Sender<()> {
        let (send, wait) = futures_channel::oneshot::channel();
        *self.gate.borrow_mut() = Some((path.into(), wait));
        send
    }
}
#[derive(Default)]
pub(crate) struct Probe {
    pub app: Option<Signal<AppState>>,
    pub source: Option<run_view::Source>,
    pub relay: Option<Relay>,
}
fn root(
    (owner, probe, panel): (
        VerifiedPairedOwner,
        Rc<RefCell<Probe>>,
        Option<fn(Signal<AppState>) -> Element>,
    ),
) -> Element {
    crate::primitives::focus::provide();
    let relay = authority_retirement::provide();
    let epoch = relay.capture();
    let authority = authority_retirement::provide_root_authority(&epoch);
    use_context_provider(|| owner.clone());
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.set_paired_owner(owner.clone());
        let mut configuration = kanto_contracts::configuration::Configuration {
            revision: 4,
            ..Default::default()
        };
        configuration.preferences.subagents_enabled = false;
        configuration.preferences.composer_motion = false;
        state.preferences = configuration.preferences.clone();
        state.configuration = Some(configuration);
        state.ui.bootstrap_loading = false;
        state.chat.selected_chat = 1;
        state.projects.selected_id = Some("project-a".into());
        crate::features::chat_sessions::state::synchronize(&mut state);
        state
    });
    use_context_provider(|| app);
    let scope = dioxus::core::current_scope_id();
    use_context_provider(|| super::super::session::Connection {
        endpoint: Ok(owner.endpoint()),
        owner: scope,
        run_observer: Default::default(),
    });
    let notifications = crate::features::notifications::retained_state_for_test();
    let device = crate::features::device_preferences::provide(app);
    crate::features::conversations::composer::access::provide();
    crate::features::workspace::provide(app);
    let _registration = authority_retirement::register(&epoch, app, notifications, device)
        .expect("SAME actual root registration");
    super::provide();
    use_hook(|| {
        let source = run_view::capture(app);
        assert!(
            source.current() && source.runtime_current() && authority.current(),
            "positive registered root before stale assertions"
        );
        let mut p = probe.borrow_mut();
        p.app = Some(app);
        p.source = Some(source);
        p.relay = Some(relay);
    });
    rsx! { if let Some(render)=panel { Feature { app, render } } }
}
#[component]
fn Feature(app: Signal<AppState>, render: fn(Signal<AppState>) -> Element) -> Element {
    render(app)
}
pub(crate) fn mount(owner: VerifiedPairedOwner) -> (VirtualDom, Rc<RefCell<Probe>>) {
    mount_panel(owner, None)
}
pub(crate) fn mount_panel(
    owner: VerifiedPairedOwner,
    panel: Option<fn(Signal<AppState>) -> Element>,
) -> (VirtualDom, Rc<RefCell<Probe>>) {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (owner, probe.clone(), panel));
    dom.rebuild_in_place();
    (dom, probe)
}
pub(crate) async fn pump_until(dom: &mut VirtualDom, ready: impl Fn(&VirtualDom) -> bool) {
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        std::future::poll_fn(|cx| loop {
            pump(dom);
            if ready(dom) {
                return Poll::Ready(());
            }
            // Polling can publish an unobserved test signal without dirtying a
            // render scope. Check the result even when the scheduler is pending.
            let work = std::pin::pin!(dom.wait_for_work()).poll(cx);
            if work.is_pending() {
                return if ready(dom) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                };
            }
        }),
    )
    .await
    .expect("settings read did not finish");
}

pub(crate) fn pump(dom: &mut VirtualDom) {
    for _ in 0..8 {
        dom.render_immediate_to_vec();
    }
}

#[tokio::test]
async fn cookie_less_original_pair_and_runtime_project_aba_have_distinct_exact_fences() {
    let transport = Transport::new(|path, _| panic!("unexpected private effect: {path}"));
    let (dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    let source = probe.borrow().source.clone().unwrap();
    assert!(app.peek().auth.binding.is_none());
    let runtime = RequestOwner::runtime(source.clone());
    let view = RequestOwner::view(source);
    assert_eq!(runtime.revalidate().await, Ok(()));
    assert_eq!(view.revalidate().await, Ok(()));
    app.write().chat.input = EXACT.into();
    app.write().chat.draft_activity.composition(true);
    app.write().chat.attachment_uploads = 2;
    app.with_mut(|s| {
        s.projects.selected_id = Some("project-b".into());
        s.ui.project_selection_view = Default::default();
    });
    app.with_mut(|s| {
        s.projects.selected_id = Some("project-a".into());
        s.ui.project_selection_view = Default::default();
    });
    assert!(!view.current());
    assert_eq!(view.revalidate().await, Err(ClientError::StaleContext));
    assert!(runtime.current());
    let fresh = dom.in_scope(ScopeId::APP, || {
        RequestOwner::runtime(run_view::capture(app))
    });
    assert_eq!(fresh.revalidate().await, Ok(()));
    app.write().runtime.selection_epoch = Default::default();
    app.write().runtime.selection_epoch = Default::default();
    assert!(!runtime.current() && !fresh.current());
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    assert!(app.peek().chat.draft_activity.composing);
    assert_eq!(app.peek().chat.attachment_uploads, 2);
}

#[tokio::test]
async fn exact_session_replacement_missing_ambiguous_and_failed_fresh_proof_never_gain_authority() {
    let transport = Transport::new(|path, _| panic!("unexpected private effect: {path}"));
    let original = transport.owner().await;
    let (_dom, probe) = mount(original.clone());
    let mut app = probe.borrow().app.unwrap();
    let captured = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    assert_eq!(captured.revalidate().await, Ok(()));
    transport.status.borrow_mut().authenticated = false;
    assert!(captured.revalidate().await.is_err());
    transport.status.borrow_mut().authenticated = true;
    let replacement = transport.owner().await;
    app.with_mut(|s| {
        s.auth.set_paired_owner(replacement);
        crate::features::chat_sessions::state::synchronize(s);
    });
    app.with_mut(|s| {
        s.auth.set_paired_owner(original);
        crate::features::chat_sessions::state::synchronize(s);
    });
    assert!(!captured.current());
    assert_eq!(captured.revalidate().await, Err(ClientError::StaleContext));
    let fresh = _dom.in_scope(ScopeId::APP, || {
        RequestOwner::runtime(run_view::capture(app))
    });
    assert_eq!(fresh.revalidate().await, Ok(()));
    app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "alice".into(),
        session_id: "b".repeat(64),
    });
    assert!(app.peek().auth.owner_identity().is_none());
    assert!(!fresh.current());
    app.write().auth.clear_owner_identity();
    app.write().auth.username = Some("Administrator label only".into());
    let missing = _dom.in_scope(ScopeId::APP, || {
        RequestOwner::runtime(run_view::capture(app))
    });
    assert!(missing.revalidate().await.is_err());
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
}

#[tokio::test]
async fn real_typed_request_validates_before_and_after_success_and_failure() {
    let transport = Transport::new(|path, _| match path {
        "/api/embeddings/descriptors" => {
            Ok(serde_json::to_vec(&Vec::<EmbeddingDescriptor>::new()).unwrap())
        }
        _ => panic!("unexpected effect: {path}"),
    });
    let (dom, probe) = mount(transport.owner().await);
    let result = dom
        .in_scope(ScopeId::APP, super::list_embedding_descriptors)
        .await;
    assert!(result.is_ok());
    let count = transport.calls.borrow().len();
    assert_eq!(
        &transport.calls.borrow()[count - 3..],
        &[
            "/api/auth/status",
            "/api/embeddings/descriptors",
            "/api/auth/status"
        ]
    );
    let release = transport.delay("/api/embeddings/descriptors");
    let mut request = Box::pin(dom.in_scope(ScopeId::APP, super::list_embedding_descriptors));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(request.as_mut().poll(&mut cx).is_pending());
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    assert!(matches!(
        request.as_mut().poll(&mut cx),
        Poll::Ready(Err(ClientError::StaleContext))
    ));
    assert_eq!(
        probe
            .borrow()
            .app
            .unwrap()
            .peek()
            .configuration
            .as_ref()
            .unwrap()
            .revision,
        4
    );
}

#[tokio::test]
async fn retired_registered_root_cannot_be_rearmed_by_fresh_leaf_or_metadata_baseline() {
    let transport =
        Transport::new(|path, _| panic!("retired root dispatched a private effect: {path}"));
    let (dom, probe) = mount(transport.owner().await);
    let app = probe.borrow().app.unwrap();
    let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    assert_eq!(owner.revalidate().await, Ok(()));
    let relay = probe.borrow().relay.clone().unwrap();
    dom.in_scope(ScopeId::APP, || relay.retire(&relay.capture()).unwrap());
    let count = transport.calls.borrow().len();
    assert!(!owner.current());
    let fresh = dom.in_scope(ScopeId::APP, || {
        RequestOwner::runtime(run_view::capture(app))
    });
    assert_eq!(fresh.revalidate().await, Err(ClientError::StaleContext));
    assert_eq!(
        dom.in_scope(ScopeId::APP, super::list_embedding_descriptors)
            .await,
        Err(ClientError::StaleContext)
    );
    assert_eq!(transport.calls.borrow().len(), count);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
}

#[tokio::test]
async fn typed_failed_reply_is_freshly_validated_and_preload_failure_never_dispatches() {
    let transport = Transport::new(|path, _| {
        assert_eq!(path, "/api/embeddings/descriptors");
        Err(ClientError::Offline)
    });
    let (dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().chat.input = EXACT.into();
    assert_eq!(
        dom.in_scope(ScopeId::APP, super::list_embedding_descriptors)
            .await,
        Err(ClientError::Offline)
    );
    assert_eq!(transport.calls.borrow().last().unwrap(), "/api/auth/status");
    let previous = transport
        .calls
        .borrow()
        .iter()
        .filter(|p| p.as_str() == "/api/embeddings/descriptors")
        .count();
    transport.status.borrow_mut().authenticated = false;
    assert!(dom
        .in_scope(ScopeId::APP, super::list_embedding_descriptors)
        .await
        .is_err());
    assert_eq!(
        transport
            .calls
            .borrow()
            .iter()
            .filter(|p| p.as_str() == "/api/embeddings/descriptors")
            .count(),
        previous
    );
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
}

#[test]
fn unknown_write_cannot_become_settled_or_replay_permission() {
    for failure in [
        ClientError::Offline,
        ClientError::InvalidResponse,
        ClientError::ResponseTooLarge,
        ClientError::StaleContext,
        ClientError::Rejected(500),
        ClientError::Incompatible,
    ] {
        assert!(!write_settled::<()>(&Err(failure)));
    }
    assert!(write_settled(&Ok(())));
    assert!(write_settled::<()>(&Err(ClientError::Conflict)));
}

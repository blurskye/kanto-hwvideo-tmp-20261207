//! Genuine verified paired session, registered SAME root, actual typed transport.
//! No protected home/device store is used.
mod conflict;
mod review;
use super::*;
use crate::features::{
    authority_retirement::{self, Relay},
    session::{fixtures, verify_paired_owner, VerifiedPairedOwner},
};
use kanto_client::in_process::{InProcessBody, InProcessConnection};
use kanto_contracts::identity::AuthStatus;
use std::cell::RefCell;

pub(crate) const EXACT: &str = "設定 👩‍💻 e\u{301}\r\n\r▎\n  trailing  \r\n";
pub(crate) struct Transport {
    pub status: Rc<RefCell<AuthStatus>>,
    pub calls: Rc<RefCell<Vec<String>>>,
    pub row: Rc<RefCell<Option<ConfigurationOperationStatus>>>,
    pub writes: Rc<RefCell<usize>>,
    gate: Rc<RefCell<Option<(String, futures_channel::oneshot::Receiver<()>)>>>,
    pub lost_ack: bool,
    pub miss_first_write: Rc<std::cell::Cell<bool>>,
    pub load_error: bool,
    pub loaded: Rc<RefCell<Option<Configuration>>>,
    pub rejection: Rc<RefCell<Option<ConfigurationOperationRejection>>>,
}
impl Transport {
    pub(crate) fn new() -> Self {
        Self {
            status: Rc::new(RefCell::new(fixtures::paired_status(
                &"a".repeat(32),
                "alice",
            ))),
            calls: Default::default(),
            row: Default::default(),
            writes: Default::default(),
            gate: Default::default(),
            lost_ack: false,
            miss_first_write: Default::default(),
            load_error: false,
            loaded: Default::default(),
            rejection: Default::default(),
        }
    }
    pub(crate) async fn owner(&self) -> VerifiedPairedOwner {
        let status = self.status.clone();
        let calls = self.calls.clone();
        let row = self.row.clone();
        let writes = self.writes.clone();
        let gate = self.gate.clone();
        let lost_ack = self.lost_ack;
        let miss_first_write = self.miss_first_write.clone();
        let load_error = self.load_error;
        let loaded = self.loaded.clone();
        let rejection = self.rejection.clone();
        let endpoint = InProcessConnection::from_dispatch(move |path, body, streaming| {
            assert!(!streaming);
            assert!(body.get("principal").is_none() && body.get("grants").is_none());
            calls.borrow_mut().push(path.into());
            let response = match path {
                "/api/auth/status" => Ok(serde_json::to_vec(&*status.borrow()).unwrap()),
                SUBMIT => {
                    let request: SubmitConfigurationOperation =
                        serde_json::from_value(body["submitted"].clone()).unwrap();
                    assert!(request.reference.valid());
                    if miss_first_write.replace(false) {
                        return Box::pin(async { Err(ClientError::Offline) });
                    }
                    if let Some(previous) = row.borrow().clone().filter(|p| p.matches(&request)) {
                        return Box::pin(async move {
                            Ok(InProcessBody::from_bytes(
                                serde_json::to_vec(&previous).unwrap(),
                            ))
                        });
                    }
                    let mut configuration = request.configuration.clone();
                    configuration.revision += 1;
                    let accepted = if let Some(reason) = *rejection.borrow() {
                        ConfigurationOperationStatus::Rejected {
                            reference: request.reference,
                            expected_revision: request.configuration.revision,
                            reason,
                        }
                    } else {
                        *writes.borrow_mut() += 1;
                        ConfigurationOperationStatus::Accepted(ConfigurationOperationReceipt {
                            reference: request.reference,
                            expected_revision: request.configuration.revision,
                            configuration,
                        })
                    };
                    *row.borrow_mut() = Some(accepted.clone());
                    if lost_ack {
                        Err(ClientError::Offline)
                    } else {
                        Ok(serde_json::to_vec(&accepted).unwrap())
                    }
                }
                STATUS => {
                    let reference: ConfigurationOperationReference =
                        serde_json::from_value(body["reference"].clone()).unwrap();
                    let outcome = row
                        .borrow()
                        .clone()
                        .unwrap_or(ConfigurationOperationStatus::NotObserved { reference });
                    Ok(serde_json::to_vec(&outcome).unwrap())
                }
                "/api/app/configuration/load" => {
                    if load_error {
                        Err(ClientError::Offline)
                    } else {
                        Ok(serde_json::to_vec(
                            loaded
                                .borrow()
                                .as_ref()
                                .expect("actual supplied saved document"),
                        )
                        .unwrap())
                    }
                }
                _ => panic!("unexpected private operation/legacy fallback: {path}"),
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
        });
        verify_paired_owner(fixtures::session(endpoint, &"a".repeat(32), "alice"))
            .await
            .unwrap()
    }
    pub(crate) fn delay(&self, path: &str) -> futures_channel::oneshot::Sender<()> {
        let (send, wait) = futures_channel::oneshot::channel();
        *self.gate.borrow_mut() = Some((path.into(), wait));
        send
    }
    pub(crate) fn submit_count(&self) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|path| path.as_str() == SUBMIT)
            .count()
    }
}
#[derive(Default)]
pub(crate) struct Probe {
    pub app: Option<Signal<AppState>>,
    pub show: Option<Signal<bool>>,
    pub child: Option<ScopeId>,
    pub relay: Option<Relay>,
    pub lifetime: Option<Owner>,
}
impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
fn root((owner, probe): (VerifiedPairedOwner, Rc<RefCell<Probe>>)) -> Element {
    crate::primitives::focus::provide();
    let relay = authority_retirement::provide();
    let epoch = relay.capture();
    let authority = authority_retirement::provide_root_authority(&epoch);
    use_context_provider(|| owner.clone());
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.set_paired_owner(owner.clone());
        let mut configuration = Configuration {
            revision: 4,
            machine_name: Some("Saved machine".into()),
            ..Default::default()
        };
        configuration.preferences.chat_budget = None;
        configuration.preferences.subagents_enabled = false;
        configuration.preferences.composer_motion = false;
        let pin = kanto_contracts::providers::pools::ModelSelection::Direct {
            provider_id: "disabled-provider".into(),
            account_id: "exact-disabled".into(),
            model_id: "exact/模型".into(),
            protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
        };
        configuration
            .agents
            .push(kanto_contracts::configuration::StoredAgent {
                tools: None,
                id: "disabled".into(),
                name: "Kept".into(),
                is_main_agent: false,
                is_subagent: false,
                description: " kept\r\n".into(),
                icon: String::new(),
                provider: "disabled-provider".into(),
                model: "exact/模型".into(),
                default_thinking_variant: "future-exact-effort".into(),
                prompt: EXACT.into(),
                tail: None,
                model_selection: Some(pin.clone()),
            });
        configuration.default_runtime = Some(
            kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                agent_id: "disabled".into(),
                provider_id: "disabled-provider".into(),
                model_id: "exact/模型".into(),
                thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
                model_selection: Some(pin),
            },
        );
        state.preferences = configuration.preferences.clone();
        state.agents.items = configuration
            .agents
            .clone()
            .into_iter()
            .map(crate::features::agents::state::agent_from_store)
            .collect();
        state.empty_runtime = configuration.default_runtime.clone();
        state.configuration = Some(configuration);
        state.machine_name = "Saved machine".into();
        state.ui.bootstrap_loading = false;
        state.chat.selected_chat = 1;
        state.projects.selected_id = Some("project-a".into());
        crate::features::chat_sessions::state::synchronize(&mut state);
        state
    });
    use_context_provider(|| app);
    let scope = dioxus::core::current_scope_id();
    use_context_provider(|| crate::features::session::Connection {
        endpoint: Ok(owner.endpoint()),
        owner: scope,
        run_observer: Default::default(),
    });
    let notifications = crate::features::notifications::retained_state_for_test();
    let device = crate::features::device_preferences::provide(app);
    crate::features::conversations::composer::access::provide();
    crate::features::workspace::provide(app);
    let _registration = authority_retirement::register(&epoch, app, notifications, device)
        .expect("actual SAME registered root");
    crate::features::settings_services::provide();
    // Exact parent assembly seam: one shared root owner, not a Settings owner.
    let lifetime = crate::features::session::operations::use_owner();
    use_context_provider(|| lifetime.clone());
    let show = use_signal(|| true);
    use_hook(|| {
        assert!(crate::features::run_view::capture(app).runtime_current() && authority.current());
        let mut p = probe.borrow_mut();
        p.app = Some(app);
        p.show = Some(show);
        p.relay = Some(relay);
        p.lifetime = Some(lifetime);
    });
    rsx! {super::super::ConfigurationPending {app} if show() {Editor {probe}}}
}
#[component]
fn Editor(probe: Rc<RefCell<Probe>>) -> Element {
    use_hook(|| probe.borrow_mut().child = Some(dioxus::core::current_scope_id()));
    rsx! {div {"Mounted configuration editor"}}
}
pub(crate) fn mount(owner: VerifiedPairedOwner) -> (VirtualDom, Rc<RefCell<Probe>>) {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (owner, probe.clone()));
    dom.rebuild_in_place();
    (dom, probe)
}
pub(crate) fn pump(dom: &mut VirtualDom) {
    for _ in 0..8 {
        dom.render_immediate_to_vec();
    }
}
fn start(dom: &VirtualDom, probe: &Rc<RefCell<Probe>>) {
    let app = probe.borrow().app.unwrap();
    dom.in_scope(probe.borrow().child.unwrap(), || {
        drop(super::super::save_machine_name(app))
    });
}
fn original(app: Signal<AppState>) -> Flight {
    app.peek().settings.original.flight.clone().unwrap()
}

#[tokio::test]
async fn actual_lost_ack_retains_original_after_editor_close_and_reconciles_without_replay_or_newer_ime_loss(
) {
    let mut transport = Transport::new();
    transport.lost_ack = true;
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original machine".into();
    app.write().chat.input = EXACT.into();
    app.write().chat.attachment_uploads = 2;
    start(&dom, &probe);
    let flight = original(app);
    assert!(app.peek().configuration_pending);
    assert_eq!(
        flight.0.submitted.configuration.machine_name.as_deref(),
        Some("Original machine")
    );
    probe.borrow().show.unwrap().set(false);
    app.write().machine_name = "Newer machine".into();
    app.write().configuration_edit.composition(true);
    let edit = app.peek().configuration_edit.clone();
    // Edit BEFORE preflight completes proves no dispatch and exact refusal.
    pump(&mut dom);
    assert_eq!(transport.submit_count(), 0);
    assert!(!app.peek().configuration_pending);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    assert_eq!(app.peek().configuration_edit, edit);
    app.write().configuration_edit.composition(false);
    probe.borrow().show.unwrap().set(true);
    pump(&mut dom);
    app.write().machine_name = "Original machine".into();
    let release = transport.delay(SUBMIT);
    start(&dom, &probe);
    pump(&mut dom);
    let flight = original(app);
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(*transport.writes.borrow(), 1);
    probe.borrow().show.unwrap().set(false);
    app.write().machine_name = "新しい draft".into();
    app.write().configuration_edit.composition(true);
    let activity = app.peek().configuration_edit.clone();
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(app.peek().configuration_pending);
    assert!(app.peek().settings.original.outcome == Outcome::Unknown);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    dom.in_scope(ScopeId::APP, || super::super::reload(app));
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert!(matches!(
        &app.peek().settings.original.outcome,
        Outcome::Settled(ConfigurationOperationStatus::Accepted(_))
    ));
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 5);
    assert_eq!(app.peek().machine_name, "新しい draft");
    assert_eq!(app.peek().configuration_edit, activity);
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    assert_eq!(app.peek().chat.attachment_uploads, 2);
    assert!(
        app.peek().preferences.chat_budget.is_none()
            && !app.peek().preferences.subagents_enabled
            && !app.peek().preferences.composer_motion
    );
    assert_eq!(
        app.peek().configuration.as_ref().unwrap().agents,
        flight.0.submitted.configuration.agents
    );
    assert_eq!(
        app.peek().empty_runtime,
        flight.0.submitted.configuration.default_runtime
    );
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(*transport.writes.borrow(), 1);
    probe.borrow().show.unwrap().set(true);
    pump(&mut dom);
    assert_eq!(app.peek().machine_name, "新しい draft");
}
#[tokio::test]
async fn retired_root_keeps_unknown_custody_and_only_original_status_can_settle_without_rearming_or_projection(
) {
    let mut transport = Transport::new();
    transport.lost_ack = true;
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    let release = transport.delay(SUBMIT);
    start(&dom, &probe);
    pump(&mut dom);
    let flight = original(app);
    let relay = probe.borrow().relay.clone().unwrap();
    relay.suspend(&relay.capture()).unwrap();
    let retired = app.peek().auth.selection_epoch.clone();
    app.write().machine_name = EXACT.into();
    app.write().configuration_edit.composition(true);
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(app.peek().configuration_pending);
    assert_eq!(transport.submit_count(), 1);
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    assert_eq!(
        app.peek().configuration.as_ref().unwrap().revision,
        4,
        "retired root must not publish old configuration"
    );
    assert_eq!(app.peek().auth.selection_epoch, retired);
    assert!(!flight.0.invocation.current());
    assert!(!flight.0.source.runtime_current());
    assert_eq!(app.peek().machine_name.as_bytes(), EXACT.as_bytes());
    assert!(app.peek().configuration_edit.composing);
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(*transport.writes.borrow(), 1);
}
#[tokio::test]
async fn original_auth_failure_keeps_request_and_missing_status_retries_it_unchanged() {
    let mut transport = Transport::new();
    transport.lost_ack = true;
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    let release = transport.delay(SUBMIT);
    start(&dom, &probe);
    pump(&mut dom);
    let flight = original(app);
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(app.peek().configuration_pending);
    transport.row.borrow_mut().take();
    transport.status.borrow_mut().authenticated = true;
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert!(app.peek().configuration_pending);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    assert_eq!(transport.submit_count(), 2);
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert_eq!(transport.submit_count(), 2);
}
#[tokio::test]
async fn a_save_lost_before_the_writer_retries_the_exact_submission_once() {
    let transport = Transport::new();
    transport.miss_first_write.set(true);
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    start(&dom, &probe);
    pump(&mut dom);
    let flight = original(app);
    assert!(app.peek().configuration_pending);
    assert_eq!(*transport.writes.borrow(), 0);
    app.write().auth.selection_epoch = Default::default();
    app.write().runtime.selection_epoch = Default::default();
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 5);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    assert_eq!(transport.submit_count(), 2);
    assert_eq!(*transport.writes.borrow(), 1);
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert_eq!(*transport.writes.borrow(), 1);
}

#[tokio::test]
async fn agent_save_lost_before_the_writer_retries_after_switching_retained_chats() {
    let transport = Transport::new();
    transport.miss_first_write.set(true);
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.with_mut(|state| {
        crate::features::chat_sessions::state::activate(state, 2).unwrap();
        state.runtime.selection_epoch = Edit::default();
        crate::features::chat_sessions::state::activate(state, 1).unwrap();
        state.agents.items[0].name = "Renamed profile".into();
        state.configuration_edit.edited();
    });
    dom.in_scope(probe.borrow().child.unwrap(), || {
        drop(super::super::save_agents(app))
    });
    pump(&mut dom);
    let flight = original(app);
    assert!(app.peek().settings.original.needs_check());
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(*transport.writes.borrow(), 0);

    app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 2).unwrap());
    assert!(!flight.0.source.runtime_current());
    assert!(flight.0.source.authority_current());
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);

    assert!(!app.peek().configuration_pending);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    assert!(transport
        .row
        .borrow()
        .as_ref()
        .unwrap()
        .matches(&flight.0.submitted));
    assert_eq!(transport.submit_count(), 2);
    assert_eq!(*transport.writes.borrow(), 1);
    assert_eq!(
        app.peek().configuration.as_ref().unwrap().agents[0].name,
        "Renamed profile"
    );
}

#[tokio::test]
async fn exact_before_dispatch_refusal_settles_retired_flight_but_old_refusal_or_receipt_cannot_clear_replacement(
) {
    let transport = Transport::new();
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    let release = transport.delay("/api/auth/status");
    start(&dom, &probe);
    pump(&mut dom);
    let old = original(app);
    let relay = probe.borrow().relay.clone().unwrap();
    relay.suspend(&relay.capture()).unwrap();
    app.write().machine_name = EXACT.into();
    app.write().configuration_edit.composition(true);
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert_eq!(transport.submit_count(), 0);
    assert_eq!(app.peek().machine_name.as_bytes(), EXACT.as_bytes());
    // Separate genuinely registered mount for replacement identity reducer probe.
    let (dom2, probe2) = mount(transport.owner().await);
    let mut app2 = probe2.borrow().app.unwrap();
    app2.write().machine_name = "Replacement".into();
    start(&dom2, &probe2);
    let replacement = original(app2);
    before_dispatch(app2, &old, ClientError::StaleContext);
    assert!(app2.peek().configuration_pending);
    assert!(app2.peek().settings.original.flight.as_ref() == Some(&replacement));
    assert!(!settle(
        app2,
        &old,
        ConfigurationOperationStatus::NotObserved {
            reference: old.0.submitted.reference.clone()
        }
    ));
    assert!(app2.peek().configuration_pending);
    assert_eq!(app2.peek().machine_name, "Replacement");
}
#[tokio::test]
async fn same_root_replacement_and_newer_revision_ignore_older_receipt_without_touching_selection()
{
    let transport = Transport::new();
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    let release = transport.delay(SUBMIT);
    start(&dom, &probe);
    pump(&mut dom);
    let old = original(app);
    app.write().configuration.as_mut().unwrap().revision = 9;
    app.write().machine_name = EXACT.into();
    app.write().configuration_edit.edited();
    app.write().empty_runtime = None;
    let runtime_edit = app.peek().default_runtime_edit.clone();
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(!app.peek().configuration_pending);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 9);
    assert_eq!(app.peek().machine_name.as_bytes(), EXACT.as_bytes());
    assert_eq!(app.peek().default_runtime_edit, runtime_edit);
    let receipt = transport.row.borrow().clone().unwrap();
    app.write().machine_name = "Replacement".into();
    start(&dom, &probe);
    let replacement = original(app);
    assert!(!settle(app, &old, receipt));
    before_dispatch(app, &old, ClientError::StaleContext);
    assert!(app.peek().configuration_pending);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&replacement));
    assert_eq!(app.peek().machine_name, "Replacement");
}
#[tokio::test]
async fn runtime_and_session_aba_cannot_publish_older_ack_or_restore_an_original_write() {
    let transport = Transport::new();
    let paired = transport.owner().await;
    let (mut dom, probe) = mount(paired.clone());
    let mut app = probe.borrow().app.unwrap();
    app.write().machine_name = "Original".into();
    let release = transport.delay(SUBMIT);
    start(&dom, &probe);
    pump(&mut dom);
    let flight = original(app);
    app.write().runtime.selection_epoch = Default::default();
    app.write().runtime.selection_epoch = Default::default();
    let replacement = transport.owner().await;
    app.with_mut(|s| {
        s.auth.set_paired_owner(replacement);
        crate::features::chat_sessions::state::synchronize(s);
    });
    app.with_mut(|s| {
        s.auth.set_paired_owner(paired);
        crate::features::chat_sessions::state::synchronize(s);
    });
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(app.peek().configuration_pending);
    assert!(app.peek().settings.original.flight.as_ref() == Some(&flight));
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
    dom.in_scope(ScopeId::APP, || check(app));
    pump(&mut dom);
    assert!(app.peek().configuration_pending);
    assert_eq!(transport.submit_count(), 1);
}

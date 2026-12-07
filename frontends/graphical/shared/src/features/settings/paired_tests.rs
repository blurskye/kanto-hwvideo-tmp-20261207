//! Typed paired Settings regressions with the actual registered root and SAME
//! device/notification/retained feature owners. No native record, OS or paid call.
use super::*;
use crate::features::{
    authority_retirement::{self, Relay, RootAuthority},
    device_preferences::DeviceExperience,
    draft::{Activity, Edit},
    notifications::Notifications,
    run_view::{self, Source},
    session::VerifiedPairedOwner,
    settings_services::paired_tests::Transport,
};
use kanto_client::connection::ClientError;
use kanto_contracts::{
    extension_settings::{ExtensionKind, ExtensionPage, ExtensionRef, ExtensionView},
    mcp_settings::{DiscoveryState, McpDefinition, McpPage, McpRef, McpServerView, McpTransport},
    network_settings::{NetworkConfiguration, NetworkSettingsView, ProxyEndpoint},
};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    rc::Rc,
    task::{Context, Poll, Waker},
};

const EXACT: &str = "設定 👩‍💻 e\u{301}\r\n\r▎\n  trailing  \r\n";
#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    source: Option<Source>,
    relay: Option<Relay>,
    authority: Option<RootAuthority>,
    machine: Option<ownership::PanelOwner>,
    project: Option<ownership::PanelOwner>,
    device_page: Option<ownership::PanelOwner>,
    notifications: Option<Notifications>,
    device: Option<DeviceExperience>,
    draft: Option<Signal<String>>,
    activity: Option<Signal<Activity>>,
    mounts: usize,
}
fn editor(props: SettingsPanelProps) -> Element {
    let probe = use_context::<Rc<RefCell<Probe>>>();
    let draft = use_signal(|| EXACT.to_owned());
    let activity = use_signal(|| {
        let mut activity = Activity::default();
        activity.composition(true);
        activity
    });
    use_hook(|| {
        let mut p = probe.borrow_mut();
        p.draft = Some(draft);
        p.activity = Some(activity);
        p.mounts += 1;
    });
    rsx! { p { "Mounted paired Settings draft, active {props.active}" } pre { "{draft}" } }
}
fn root((owner, probe, metadata): (VerifiedPairedOwner, Rc<RefCell<Probe>>, bool)) -> Element {
    crate::primitives::focus::provide();
    let relay = authority_retirement::provide();
    let epoch = relay.capture();
    let authority = authority_retirement::provide_root_authority(&epoch);
    use_context_provider(|| owner.clone());
    use_context_provider(|| probe.clone());
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.set_paired_owner(owner);
        state.configuration = Some(kanto_contracts::configuration::Configuration {
            revision: 4,
            ..Default::default()
        });
        state.ui.bootstrap_loading = false;
        state.projects.selected_id = Some("project-a".into());
        state.machine_name = "Selected fixture machine".into();
        state.preferences.prompts.set_personal_text(
            kanto_contracts::configuration::SISYPHUS_AGENT_ID,
            EXACT.into(),
        );
        crate::features::chat_sessions::state::synchronize(&mut state);
        state
    });
    use_context_provider(|| app);
    let notifications = crate::features::notifications::retained_state_for_test();
    // This module's cfg excludes real native stores; the ACTUAL device owner
    // has its honest non-native load refusal, not another preference owner.
    let device = crate::features::device_preferences::provide(app);
    crate::features::conversations::composer::access::provide();
    crate::features::workspace::provide(app);
    let _registration = authority_retirement::register(&epoch, app, notifications.clone(), device)
        .expect("same actual root registration");
    crate::features::notifications::follow(app, device);
    use_context_provider(|| SettingsPanelAssembly {
        providers_accounts: Some(editor),
        ..Default::default()
    });
    use_hook(|| {
        let source = run_view::capture(app);
        assert!(
            source.current() && source.runtime_current() && authority.current(),
            "positive real root BEFORE every stale assertion"
        );
        let machine = ownership::PanelOwner::capture(app, SettingsScope::Machine);
        let project = ownership::PanelOwner::capture(app, SettingsScope::Project);
        assert!(machine.current(&app.peek(), SettingsScope::Machine));
        assert!(project.current(&app.peek(), SettingsScope::Project));
        let mut p = probe.borrow_mut();
        p.app = Some(app);
        p.source = Some(source);
        p.relay = Some(relay);
        p.authority = Some(authority);
        p.machine = Some(machine);
        p.project = Some(project);
        p.device_page = Some(ownership::PanelOwner::capture(app, SettingsScope::Device));
        p.notifications = Some(notifications);
        p.device = Some(device);
    });
    rsx! {
        RetainedPanel { tab: SettingsTab::Providers, app, compact: false, active: true, visible: true, on_navigate: |_| {} }
        if metadata {
            RetainedPanel { tab: SettingsTab::ExtensionsMcp, app, compact: true, active: true, visible: true, on_navigate: |_| {} }
        }
        notifications::NotificationsPanel {}
    }
}
fn transport(failure: Rc<Cell<bool>>) -> Transport {
    use dioxus::fullstack::{encode_stream_frame, JsonEncoding};
    use kanto_contracts::events::{AppEvent, ChangeDomain};

    let events = [
        ChangeDomain::All,
        ChangeDomain::Notifications,
        ChangeDomain::Notifications,
    ]
    .into_iter()
    .flat_map(|domain| {
        encode_stream_frame::<_, JsonEncoding>(&AppEvent::DataChanged { domain })
            .unwrap()
            .to_vec()
    })
    .collect();
    Transport::new(move |path, body| match path {
        "/api/settings/network/load" if failure.get() => Err(ClientError::Offline),
        "/api/settings/network/load" => Ok(serde_json::to_vec(&NetworkSettingsView {
            revision: 3,
            configuration: NetworkConfiguration {
                proxies: vec![ProxyEndpoint {
                    id: "original-proxy".into(),
                    label: "Cosmetic proxy label".into(),
                    url: "https://proxy.example.test".into(),
                    username: None,
                    password: None,
                    bypass_hosts: vec![],
                }],
                ..Default::default()
            },
            applicability: vec![],
        })
        .unwrap()),
        "/api/provider/accounts/list" => {
            let accounts = if body["provider_id"] == "claude" {
                ["one", "two"]
                    .into_iter()
                    .map(
                        |id| kanto_contracts::providers::accounts::ProviderAccountView {
                            region: String::new(),
                            connection_message: None,
                            method: String::new(),
                            revision: Some(1),
                            operation_id: None,
                            claim_required: false,
                            id: id.into(),
                            provider_id: "claude".into(),
                            label: id.into(),
                            enabled: true,
                            credential_present: true,
                            signed_in_as: None,
                            plan: None,
                        },
                    )
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            Ok(serde_json::to_vec(&accounts).unwrap())
        }
        "/api/hooks/list" => {
            Ok(serde_json::to_vec(&Vec::<kanto_contracts::hooks::HookDefinition>::new()).unwrap())
        }
        // MCP reads the tool policy for its per-tool Off, On or Always allow.
        "/api/settings/permissions/load" => Ok(serde_json::to_vec(
            &kanto_contracts::tools::policy::ToolPolicyView {
                tools: vec![],
                revision: 1,
                policy: kanto_contracts::tools::policy::ToolPolicy::default(),
            },
        )
        .unwrap()),
        "/api/settings/secrets/list" => {
            Ok(serde_json::to_vec(&kanto_contracts::secrets::SecretList {
                items: vec![],
                next_after: None,
            })
            .unwrap())
        }
        "/api/settings/mcp/list" => Ok(serde_json::to_vec(&McpPage {
            items: vec![McpServerView {
                reference: McpRef {
                    id: "saved-mcp".into(),
                    revision: 7,
                },
                definition: McpDefinition {
                    id: "saved-mcp".into(),
                    label: "Cosmetic MCP label".into(),
                    transport: McpTransport::StreamableHttp {
                        endpoint: "https://mcp.example.test".into(),
                        bearer: None,
                    },
                },
                enabled: false,
                policy_revision: 0,
                allowed_tools: vec![],
                tools: vec![],
                discovery: DiscoveryState::Never,
            }],
            next_after: None,
        })
        .unwrap()),
        "/api/settings/extensions/list" => Ok(serde_json::to_vec(&ExtensionPage {
            items: vec![ExtensionView {
                reference: ExtensionRef {
                    id: "saved-extension".into(),
                    revision: 2,
                },
                name: "Cosmetic extension label".into(),
                version: "1".into(),
                kind: ExtensionKind::Wasm,
                enabled: false,
                policy_revision: 0,
                allowed_tools: vec![],
                instructions_granted: false,
                available_tools: vec!["read".into()],
                digest: "fixture-digest".into(),
                versions: vec![2],
            }],
            next_after: None,
        })
        .unwrap()),
        "/api/settings/notifications/page" => Ok(serde_json::to_vec(
            &kanto_contracts::device_notifications::NotificationPage {
                open_requests: vec![],
                runtime_id: "a".repeat(32),
                baseline: body["request"]["after"].as_u64().unwrap_or(19),
                next: body["request"]["after"].as_u64().unwrap_or(19),
                more: false,
                events: vec![],
            },
        )
        .unwrap()),
        _ => {
            panic!("Settings fixture unexpectedly called another store/feed/effect: {path}")
        }
    })
    .with_events(events)
}
fn mount(owner: VerifiedPairedOwner) -> (VirtualDom, Rc<RefCell<Probe>>) {
    mount_settings(owner, false)
}

fn mount_settings(owner: VerifiedPairedOwner, metadata: bool) -> (VirtualDom, Rc<RefCell<Probe>>) {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (owner, probe.clone(), metadata));
    dom.rebuild_in_place();
    (dom, probe)
}
fn assert_retained(probe: &Rc<RefCell<Probe>>) {
    let p = probe.borrow();
    assert_eq!(p.mounts, 1);
    assert_eq!(p.draft.unwrap().peek().as_str(), EXACT);
    assert!(p.activity.unwrap().peek().composing);
    assert_eq!(
        p.app
            .unwrap()
            .peek()
            .preferences
            .prompts
            .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
            .as_bytes(),
        EXACT.as_bytes()
    );
}

#[tokio::test]
async fn genuine_cookie_less_metadata_and_exact_panel_owner_reject_session_auth_runtime_and_project_aba(
) {
    let transport = transport(Rc::new(Cell::new(false)));
    let original = transport.owner().await;
    let (mut dom, probe) = mount_settings(original.clone(), true);
    let mut app = probe.borrow().app.unwrap();
    let source = probe.borrow().source.clone().unwrap();
    assert_eq!(source.revalidate().await, Ok(()));
    assert!(app.peek().auth.binding.is_none());
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    let html = dioxus::ssr::render(&dom);
    assert!(!html.contains("Not authenticated"));
    for (route, label) in [
        ("/api/settings/extensions/list", "Cosmetic extension label"),
        ("/api/settings/mcp/list", "Cosmetic MCP label"),
    ] {
        assert!(transport.calls.borrow().iter().any(|call| call == route));
        assert!(html.contains(label), "missing paired row {label}: {html}");
    }
    let machine = probe.borrow().machine.clone().unwrap();
    let project = probe.borrow().project.clone().unwrap();
    let device = probe.borrow().device_page.clone().unwrap();
    app.with_mut(|s| {
        s.projects.selected_id = Some("project-b".into());
        s.ui.project_selection_view = Edit::default();
    });
    app.with_mut(|s| {
        s.projects.selected_id = Some("project-a".into());
        s.ui.project_selection_view = Edit::default();
    });
    assert!(!project.current(&app.peek(), SettingsScope::Project));
    assert!(machine.current(&app.peek(), SettingsScope::Machine));
    // Picking a model is not leaving the machine; its pages stay usable.
    app.write().runtime.set_model_override("direct", "B".into());
    app.write().runtime.set_model_override("direct", "A".into());
    assert!(machine.current(&app.peek(), SettingsScope::Machine));
    assert!(device.current(&app.peek(), SettingsScope::Device));
    let session_source = dom.in_scope(ScopeId::APP, || run_view::capture(app));
    let session_page = dom.in_scope(ScopeId::APP, || {
        ownership::PanelOwner::capture(app, SettingsScope::Machine)
    });
    assert!(
        session_source.current() && session_page.current(&app.peek(), SettingsScope::Machine),
        "independent positive current owner before paired-mount A-B-A"
    );
    let before = session_source.identity().cloned();
    let replacement = transport.owner().await;
    app.with_mut(|s| {
        s.auth.set_paired_owner(replacement);
        crate::features::chat_sessions::state::synchronize(s);
    });
    app.with_mut(|s| {
        s.auth.set_paired_owner(original);
        crate::features::chat_sessions::state::synchronize(s);
    });
    assert_eq!(app.peek().auth.owner_identity(), before);
    assert!(!session_source.runtime_current());
    assert!(!session_page.current(&app.peek(), SettingsScope::Machine));
    assert!(!source.runtime_current());
    assert!(!machine.current(&app.peek(), SettingsScope::Machine));
    dom.render_immediate_to_vec();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("a machine or project you left") && html.contains("Discard these edits"));
    assert_retained(&probe);
}

#[tokio::test]
async fn labels_configuration_and_ambiguous_cookie_plus_pair_never_supply_an_authenticated_owner() {
    let transport = transport(Rc::new(Cell::new(false)));
    let (mut dom, probe) = mount_settings(transport.owner().await, true);
    let mut app = probe.borrow().app.unwrap();
    app.write().auth.clear_owner_identity();
    app.with_mut(|s| {
        s.auth.username = Some("Administrator label only".into());
        s.auth.principal_id = Some("alice".into());
    });
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    let html = dioxus::ssr::render(&dom);
    assert!(app.peek().configuration.is_some());
    assert!(app.peek().auth.owner_identity().is_none());
    assert!(html.contains("Extensions"), "{html}");
    assert!(html.contains("a machine or project you left"), "{html}");
    assert!(!html.contains("Cosmetic MCP label"));
    assert!(!html.contains("Cosmetic extension label"));
    assert!(!transport
        .calls
        .borrow()
        .iter()
        .any(|path| path == "/api/settings/extensions/list"));
    let restored = transport.owner().await;
    app.write().auth.set_paired_owner(restored);
    app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "alice".into(),
        session_id: "b".repeat(64),
    });
    assert!(app.peek().auth.owner_identity().is_none());
    assert_retained(&probe);
}

#[tokio::test]
async fn current_typed_consumer_catalogs_use_original_pair_without_mutating_grants_or_drafts() {
    let failure = Rc::new(Cell::new(false));
    let transport = transport(failure.clone());
    let (_dom, probe) = mount(transport.owner().await);
    let before = probe.borrow().app.unwrap().peek().clone();
    let generation = Edit::default();
    let flight = Rc::new(RefCell::new(generation.clone()));
    let captured = _dom.in_scope(ScopeId::APP, || {
        consumer_catalogs::CatalogCapture::capture(probe.borrow().app.unwrap())
    });
    failure.set(true);
    let release = transport.delay("/api/settings/network/load");
    let mut refresh = Box::pin(consumer_catalogs::refresh(&captured, || {
        *flight.borrow() == generation
    }));
    assert!(refresh
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    failure.set(false);
    release.send(()).unwrap();
    let catalog = refresh.await.unwrap();
    assert_eq!(catalog.secrets.len(), 3);
    assert!(catalog.secrets[0].choice == kanto_frontend_shared::presentation::secrets::shell_use());
    assert_eq!(catalog.secrets[1].choice.consumer.id, "saved-mcp");
    use kanto_contracts::network_settings::NetworkScope;
    assert_eq!(
        catalog
            .network
            .iter()
            .map(|target| target.scope.clone())
            .collect::<Vec<_>>(),
        vec![
            NetworkScope::Provider("claude".into()),
            NetworkScope::Account("one".into()),
            NetworkScope::Account("two".into()),
            NetworkScope::Mcp("saved-mcp".into()),
        ]
    );
    assert_eq!(
        catalog.tools,
        vec![(
            "extension:saved-extension:read".into(),
            "Cosmetic extension label, read".into()
        )]
    );
    assert!(*probe.borrow().app.unwrap().peek() == before);
    assert_retained(&probe);
    assert!(transport.calls.borrow().iter().all(|p| matches!(
        p.as_str(),
        "/api/auth/status"
            | "/api/settings/network/load"
            | "/api/settings/mcp/list"
            | "/api/settings/extensions/list"
            | "/api/hooks/list"
            | "/api/provider/accounts/list"
    )));
}

#[tokio::test]
async fn consumer_failures_and_inflight_aba_keep_drafts_and_cannot_restore_original_authority() {
    let failure = Rc::new(Cell::new(false));
    let transport = transport(failure.clone());
    let (dom, probe) = mount(transport.owner().await);
    let source = probe.borrow().source.clone().unwrap();
    let generation = Edit::default();
    let flight = Rc::new(RefCell::new(generation.clone()));
    let captured = dom.in_scope(ScopeId::APP, || {
        consumer_catalogs::CatalogCapture::capture(probe.borrow().app.unwrap())
    });
    let mut app = probe.borrow().app.unwrap();
    app.write().settings.error = Some("unconfirmed outcome fixture; no automatic replay".into());
    let before = app.peek().clone();
    failure.set(true);
    assert!(matches!(
        consumer_catalogs::load(&captured, || *flight.borrow() == generation).await,
        Err(consumer_catalogs::CatalogFailure::Unavailable)
    ));
    assert!(source.current());
    assert!(*app.peek() == before);
    assert_retained(&probe);
    failure.set(false);
    let release = transport.delay("/api/settings/network/load");
    let mut request = Box::pin(consumer_catalogs::load(&captured, || {
        *flight.borrow() == generation
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(request.as_mut().poll(&mut cx).is_pending());
    dom.in_scope(ScopeId::APP, || {
        app.write().auth.selection_epoch = Edit::default();
        app.write().auth.selection_epoch = Edit::default();
    });
    release.send(()).unwrap();
    assert!(matches!(
        request.as_mut().poll(&mut cx),
        Poll::Ready(Err(consumer_catalogs::CatalogFailure::Stale))
    ));
    assert!(!source.current());
    assert_retained(&probe);
    assert!(
        !transport
            .calls
            .borrow()
            .iter()
            .any(|p| p == "/api/settings/mcp/list" || p == "/api/settings/extensions/list"),
        "stale response stops later private calls"
    );
}

#[tokio::test]
async fn post_request_fresh_auth_failure_discards_catalog() {
    let transport = transport(Rc::new(Cell::new(false)));
    let (_dom, probe) = mount(transport.owner().await);
    let generation = Edit::default();
    let flight = Rc::new(RefCell::new(generation.clone()));
    let captured = _dom.in_scope(ScopeId::APP, || {
        consumer_catalogs::CatalogCapture::capture(probe.borrow().app.unwrap())
    });
    let release = transport.delay("/api/settings/network/load");
    let mut request = Box::pin(consumer_catalogs::load(&captured, || {
        *flight.borrow() == generation
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(request.as_mut().poll(&mut cx).is_pending());
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    assert!(matches!(
        request.as_mut().poll(&mut cx),
        Poll::Ready(Err(consumer_catalogs::CatalogFailure::Denied))
    ));
    assert_retained(&probe);
    assert!(
        probe.borrow().authority.unwrap().current(),
        "metadata failure does not replace or renew root authority"
    );
}

#[tokio::test]
async fn verified_baseline_recovers_only_the_same_feed_and_never_a_retired_application_root_or_native_permit(
) {
    let transport = transport(Rc::new(Cell::new(false)));
    let (dom, probe) = mount(transport.owner().await);
    let source = probe.borrow().source.clone().unwrap();
    let owner = probe.borrow().notifications.clone().unwrap();
    let mut device = probe.borrow().device.unwrap();
    dom.in_scope(ScopeId::APP, || {
        let mut ready = owner.ready;
        ready.set(true);
        device.ready.set(true);
        owner.begin(source.clone(), 11);
    });
    let held = owner.held_permit_for_test().unwrap();
    let physical = dom.in_scope(ScopeId::APP, || device.effect_permit().unwrap());
    dom.in_scope(ScopeId::APP, || owner.disconnect());
    assert!(!held.current());
    assert!(owner.retired());
    notifications::request_baseline(&source, &owner, device, device.value.peek().revision)
        .await
        .unwrap();
    assert!(!owner.retired());
    assert!(!held.current());
    dom.in_scope(ScopeId::APP, || owner.begin(source.clone(), 19));
    assert!(owner.feed_current());
    let new_permit = owner.held_permit_for_test().unwrap();
    let relay = probe.borrow().relay.clone().unwrap();
    dom.in_scope(ScopeId::APP, || {
        assert!(matches!(
            relay.retire(&relay.capture()),
            Err(crate::features::authority_retirement::Refusal::RetainedCustody)
        ));
        // Observed authority loss disarms this SAME root without switching or
        // throwing away the exact retained draft merely to bypass its guard.
        relay.suspend(&relay.capture()).unwrap();
    });
    assert!(!new_permit.current() && !physical.current());
    assert!(!probe.borrow().authority.unwrap().current());
    assert!(owner.retired());
    let count = transport.calls.borrow().len();
    let fresh = dom.in_scope(ScopeId::APP, || {
        run_view::capture(probe.borrow().app.unwrap())
    });
    assert!(
        notifications::request_baseline(&fresh, &owner, device, device.value.peek().revision)
            .await
            .is_err()
    );
    dom.in_scope(ScopeId::APP, || {
        owner.resubscribe();
        owner.verified_baseline(&fresh);
        device.ready.set(true);
        assert!(device.effect_permit().is_none());
    });
    assert!(owner.retired() && !owner.feed_current());
    assert!(!held.current() && !new_permit.current());
    assert_eq!(
        transport.calls.borrow().len(),
        count,
        "retired root cannot issue even an auth request through this button"
    );
    assert_retained(&probe);
}

#[tokio::test]
async fn late_baseline_validation_after_root_retirement_or_device_revision_change_does_not_rearm_feed(
) {
    for retire_root in [false, true] {
        let transport = transport(Rc::new(Cell::new(false)));
        let (dom, probe) = mount(transport.owner().await);
        let source = probe.borrow().source.clone().unwrap();
        let owner = probe.borrow().notifications.clone().unwrap();
        let mut device = probe.borrow().device.unwrap();
        dom.in_scope(ScopeId::APP, || {
            let mut ready = owner.ready;
            ready.set(true);
            device.ready.set(true);
            owner.begin(source.clone(), 7);
            owner.disconnect();
        });
        let release = transport.delay("/api/auth/status");
        let revision = device.value.peek().revision;
        let mut request = Box::pin(notifications::request_baseline(
            &source, &owner, device, revision,
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(request.as_mut().poll(&mut cx).is_pending());
        dom.in_scope(ScopeId::APP, || {
            if retire_root {
                let relay = probe.borrow().relay.clone().unwrap();
                assert!(matches!(
                    relay.retire(&relay.capture()),
                    Err(crate::features::authority_retirement::Refusal::RetainedCustody)
                ));
                relay.suspend(&relay.capture()).unwrap();
            } else {
                device.value.write().revision += 1;
            }
        });
        release.send(()).unwrap();
        assert!(matches!(
            request.as_mut().poll(&mut cx),
            Poll::Ready(Err(_))
        ));
        assert!(owner.retired() && !owner.feed_current());
        assert_retained(&probe);
    }
}

#[tokio::test]
async fn project_edit_aba_and_load_ticket_replacement_fence_catalog_even_before_an_effect_can_update_memos(
) {
    for project_change in [true, false] {
        let transport = transport(Rc::new(Cell::new(false)));
        let (dom, probe) = mount(transport.owner().await);
        let source = probe.borrow().source.clone().unwrap();
        let mut app = probe.borrow().app.unwrap();
        let captured = dom.in_scope(ScopeId::APP, || {
            consumer_catalogs::CatalogCapture::capture(app)
        });
        let generation = Edit::default();
        let flight = Rc::new(RefCell::new(generation.clone()));
        let release = transport.delay("/api/settings/network/load");
        let mut request = Box::pin(consumer_catalogs::load(&captured, || {
            *flight.borrow() == generation
        }));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(request.as_mut().poll(&mut cx).is_pending());
        dom.in_scope(ScopeId::APP, || {
            if project_change {
                app.with_mut(|s| {
                    s.projects.selected_id = Some("project-b".into());
                    s.ui.project_selection_view = Edit::default();
                });
                app.with_mut(|s| {
                    s.projects.selected_id = Some("project-a".into());
                    s.ui.project_selection_view = Edit::default();
                });
            } else {
                *flight.borrow_mut() = Edit::default();
                *flight.borrow_mut() = Edit::default();
            }
        });
        assert!(source.current(), "source labels alone stay equal; the original project/edit or load ticket must still reject the reply");
        release.send(()).unwrap();
        assert!(matches!(
            request.as_mut().poll(&mut cx),
            Poll::Ready(Err(consumer_catalogs::CatalogFailure::Stale))
        ));
        assert_retained(&probe);
        assert!(!transport
            .calls
            .borrow()
            .iter()
            .any(|p| p == "/api/settings/mcp/list"));
    }
}

#[tokio::test]
async fn failed_fresh_baseline_auth_preserves_retirement_and_unknown_feedback_without_rearming_current_root(
) {
    let transport = transport(Rc::new(Cell::new(false)));
    let (dom, probe) = mount(transport.owner().await);
    let source = probe.borrow().source.clone().unwrap();
    let owner = probe.borrow().notifications.clone().unwrap();
    let mut device = probe.borrow().device.unwrap();
    let epoch = probe.borrow().authority.unwrap().capture().unwrap();
    dom.in_scope(ScopeId::APP, || {
        let mut ready = owner.ready;
        ready.set(true);
        device.ready.set(true);
        owner.begin(source.clone(), 13);
        owner.disconnect();
        let mut error = owner.error;
        error.set(Some(
            "Original notification outcome remains unknown; no retry".into(),
        ));
    });
    transport.status.borrow_mut().authenticated = false;
    let revision = device.value.peek().revision;
    assert!(
        notifications::request_baseline(&source, &owner, device, revision)
            .await
            .is_err()
    );
    assert!(owner.retired() && !owner.feed_current());
    assert!(owner.error.peek().as_ref().unwrap().contains("unknown"));
    assert!(
        probe.borrow().authority.unwrap().capture().unwrap() == epoch,
        "a validation error does not replace or renew the root epoch"
    );
    assert_retained(&probe);
}

#[tokio::test]
async fn settings_baseline_requests_keep_the_existing_single_committed_reader_through_navigation_and_root_retirement(
) {
    let transport = transport(Rc::new(Cell::new(false)));
    let (mut dom, probe) = mount(transport.owner().await);
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    let source = probe.borrow().source.clone().unwrap();
    let owner = probe.borrow().notifications.clone().unwrap();
    let mut device = probe.borrow().device.unwrap();
    assert_eq!(owner.reader_starts_for_test(), 1);
    assert!(source.runtime_current());
    dom.in_scope(ScopeId::APP, || {
        let mut ready = owner.ready;
        ready.set(true);
        device.ready.set(true);
        owner.disconnect();
    });
    let revision = device.value.peek().revision;
    notifications::request_baseline(&source, &owner, device, revision)
        .await
        .unwrap();
    let mut app = probe.borrow().app.unwrap();
    app.write().ui.active_modal = Some(crate::models::ModalView::Settings);
    app.write().ui.active_modal = None;
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert_eq!(owner.reader_starts_for_test(), 1);
    assert_eq!(
        transport
            .calls
            .borrow()
            .iter()
            .filter(|path| *path == "/api/settings/notifications/page")
            .count(),
        1,
        "the initial wake and queued notification changes share one page read"
    );
    assert!((*owner.last_delivery.peek()).is_none());
    let relay = probe.borrow().relay.clone().unwrap();
    dom.in_scope(ScopeId::APP, || {
        assert!(matches!(
            relay.retire(&relay.capture()),
            Err(crate::features::authority_retirement::Refusal::RetainedCustody)
        ));
        relay.suspend(&relay.capture()).unwrap();
    });
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert_eq!(owner.reader_starts_for_test(), 1);
    assert!(owner.retired() && !owner.feed_current());
    assert_retained(&probe);
}

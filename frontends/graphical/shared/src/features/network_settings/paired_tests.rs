use super::*;
use crate::features::settings_services::{
    paired_tests::{mount, mount_panel, pump, Transport, EXACT},
    RequestOwner,
};
fn panel(app: Signal<AppState>) -> Element {
    rsx! {NetworkSettingsPanel {app}}
}
fn transport() -> Transport {
    Transport::new(|path, _| match path {
        "/api/settings/network/load" => Ok(serde_json::to_vec(&NetworkSettingsView {
            revision: 3,
            configuration: NetworkConfiguration {
                default_egress: EgressBinding::Direct,
                proxies: vec![ProxyEndpoint {
                    id: "fixture-proxy".into(),
                    label: "Original paired proxy".into(),
                    url: "https://proxy.example.test".into(),
                    username: None,
                    password: None,
                    bypass_hosts: vec![],
                }],
                overrides: vec![],
            },
            applicability: vec![],
        })
        .unwrap()),
        "/api/settings/secrets/list" => Ok(serde_json::to_vec(&SecretList {
            items: vec![],
            next_after: None,
        })
        .unwrap()),
        "/api/settings/network/user-agent/load" => Ok(serde_json::to_vec(&UserAgentView {
            revision: 1,
            settings: UserAgentSettings {
                default: Some("fixture-agent/1".into()),
                providers: Default::default(),
                accounts: Default::default(),
            },
        })
        .unwrap()),
        _ => panic!("unexpected effect: {path}"),
    })
}
#[tokio::test]
async fn actual_network_panel_genuine_pair_validates_each_private_metadata_request_separately() {
    let transport = transport();
    let (mut dom, probe) = mount_panel(transport.owner().await, Some(panel));
    pump(&mut dom);
    assert!(probe.borrow().app.unwrap().peek().auth.binding.is_none());
    let html = dioxus::ssr::render(&dom);
    // The wide page: the proxy row, the default proxy, the service list and the user agent.
    for text in [
        "Original paired proxy",
        "Per-service proxies",
        "No services",
        "Default user agent",
        "fixture-agent/1",
    ] {
        assert!(html.contains(text), "missing {text}: {html}");
    }
    assert!(!html.contains("<select"), "{html}");
    let calls = transport.calls.borrow();
    for path in [
        "/api/settings/network/load",
        "/api/settings/secrets/list",
        "/api/settings/network/user-agent/load",
    ] {
        let at = calls.iter().position(|p| p == path).unwrap();
        assert_eq!(calls[at - 1], "/api/auth/status");
        assert_eq!(calls[at + 1], "/api/auth/status");
    }
}
#[tokio::test]
async fn failed_postload_proof_does_not_publish_proxy_or_acquire_next_private_secret_metadata() {
    let transport = transport();
    let owner = transport.owner().await;
    let release = transport.delay("/api/settings/network/load");
    let (mut dom, _) = mount_panel(owner, Some(panel));
    pump(&mut dom);
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(!dioxus::ssr::render(&dom).contains("Original paired proxy"));
    assert!(!transport
        .calls
        .borrow()
        .iter()
        .any(|p| p == "/api/settings/secrets/list"));
}
#[tokio::test]
async fn retained_network_revision_and_ime_draft_survive_view_changes() {
    let transport = transport();
    let (_dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().chat.input = EXACT.into();
    let source = RequestOwner::machine(probe.borrow().source.clone().unwrap());
    assert_eq!(source.revalidate().await, Ok(()));
    let mut draft = Draft {
        revision: 3,
        configuration: NetworkConfiguration::default(),
        baseline: NetworkConfiguration::default(),
        activity: Activity::default(),
        source,
    };
    draft.configuration.default_egress = EgressBinding::Direct;
    draft.activity.edited();
    draft.activity.composition(true);
    app.write().ui.project_selection_view = Default::default();
    app.write().ui.project_selection_view = Default::default();
    app.with_mut(|state| {
        state.chat.selected_chat = 2;
        state.chat.attachment_epoch += 1;
        state.auth.selection_epoch = Default::default();
        state.runtime.selection_epoch = Default::default();
    });
    assert!(draft.source.current());
    assert_eq!(draft.source.revalidate().await, Ok(()));
    assert!(draft.dirty() && draft.activity.composing);
    assert_eq!(draft.revision, 3);
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
}

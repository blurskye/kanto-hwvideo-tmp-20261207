use super::*;
use crate::features::settings_services::paired_tests::{mount_panel, pump, Transport};
fn panel(app: Signal<AppState>) -> Element {
    rsx! {PermissionsSettingsPanel {app}}
}
fn transport() -> Transport {
    Transport::new(|path, _| {
        assert_eq!(path, "/api/settings/permissions/load");
        Ok(serde_json::to_vec(&ToolPolicyView {
            tools: vec![
                "browser".into(),
                "lsp".into(),
                "generate_media".into(),
                "start_workflow".into(),
            ],
            revision: 3,
            policy: ToolPolicy {
                internet: true,
                rules: vec![ToolRule {
                    tool: "paired_fixture_rule".into(),
                    approval: ToolApproval::Off,
                    previous_approval: None,
                    projects: Some(vec![]),
                    paths: None,
                    programs: None,
                    hosts: None,
                }],
            },
        })
        .unwrap())
    })
}
#[tokio::test]
async fn actual_permissions_panel_reads_original_pair_without_converting_catalogs_to_grants() {
    let transport = transport();
    let (mut dom, probe) = mount_panel(transport.owner().await, Some(panel));
    pump(&mut dom);
    assert!(probe.borrow().app.unwrap().peek().auth.binding.is_none());
    let rendered = dioxus::ssr::render(&dom);
    assert!(rendered.contains("paired_fixture_rule"));
    for tool in ["browser", "lsp", "generate_media", "start_workflow"] {
        assert!(
            rendered.contains(&format!("value=\"{tool}\"")),
            "{tool} missing from switches"
        );
    }
    assert!(rendered.contains("role=\"switch\""));
    let calls = transport.calls.borrow();
    let at = calls
        .iter()
        .position(|p| p == "/api/settings/permissions/load")
        .unwrap();
    assert_eq!(calls[at - 1], "/api/auth/status");
    assert_eq!(calls[at + 1], "/api/auth/status");
    assert!(!calls.iter().any(|p| p == "/api/settings/permissions/save"));
}
#[tokio::test]
async fn failed_fresh_proof_after_policy_reply_preserves_unavailable_not_successful_policy() {
    let transport = transport();
    let owner = transport.owner().await;
    let release = transport.delay("/api/settings/permissions/load");
    let (mut dom, _) = mount_panel(owner, Some(panel));
    pump(&mut dom);
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(!dioxus::ssr::render(&dom).contains("paired_fixture_rule"));
    assert_eq!(transport.calls.borrow().last().unwrap(), "/api/auth/status");
}

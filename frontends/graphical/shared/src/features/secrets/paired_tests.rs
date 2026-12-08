use super::*;
use crate::features::settings_services::{
    paired_tests::{mount, mount_panel, pump, Transport, EXACT},
    RequestOwner,
};
fn panel(app: Signal<AppState>) -> Element {
    rsx! {SecretsSettingsPanel {app}}
}
fn transport() -> Transport {
    Transport::new(|path, _| {
        assert_eq!(path, "/api/settings/secrets/list");
        Ok(serde_json::to_vec(&SecretList {
            items: vec![SecretView {
                reference: SecretRef {
                    id: "fixture-reference".into(),
                    revision: 2,
                },
                definition: SecretDefinition {
                    metadata: None,
                    name: "Paired credential metadata".into(),
                    owner: SecretOwner::You,
                    consumers: vec![SecretConsumer {
                        kind: SecretConsumerKind::HookEnvironment,
                        id: "installed-hook".into(),
                        slot: "APP_TOKEN".into(),
                    }],
                    expires_at: None,
                },
                state: SecretState::Configured,
                updated_at: 7,
            }],
            next_after: None,
        })
        .unwrap())
    })
}
#[tokio::test]
async fn actual_secret_panel_load_uses_genuine_cookie_less_owner_and_fresh_metadata_checks() {
    let transport = transport();
    let (mut dom, probe) = mount_panel(transport.owner().await, Some(panel));
    pump(&mut dom);
    assert!(probe.borrow().app.unwrap().peek().auth.binding.is_none());
    assert!(dioxus::ssr::render(&dom).contains("Paired credential metadata"));
    let calls = transport.calls.borrow();
    let at = calls
        .iter()
        .position(|p| p == "/api/settings/secrets/list")
        .unwrap();
    assert_eq!(calls[at - 1], "/api/auth/status");
    assert_eq!(calls[at + 1], "/api/auth/status");
}
#[tokio::test]
async fn delayed_secret_metadata_without_fresh_proof_is_not_published() {
    let transport = transport();
    let owner = transport.owner().await;
    let release = transport.delay("/api/settings/secrets/list");
    let (mut dom, _probe) = mount_panel(owner, Some(panel));
    pump(&mut dom);
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert!(!html.contains("Paired credential metadata"));
    assert!(html.contains("Retry"));
    assert_eq!(transport.calls.borrow().last().unwrap(), "/api/auth/status");
}
#[tokio::test]
async fn original_editor_project_edit_aba_keeps_write_only_exact_input_and_activity() {
    let transport = transport();
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    let source = RequestOwner::view(probe.borrow().source.clone().unwrap());
    assert_eq!(source.revalidate().await, Ok(()));
    let draft = Editor {
        id: "unchanged-operation".into(),
        expected: Some(3),
        definition: SecretDefinition {
            metadata: None,
            name: "Draft".into(),
            owner: SecretOwner::Project {
                id: "project-a".into(),
            },
            consumers: vec![],
            expires_at: None,
        },
        expiry: Expiry::Never,
        baseline: None,
        conflict: false,
        saved_conflict: None,
        replacement: ProtectedValue(EXACT.into()),
        activity: Activity::default(),
        source,
    };
    let activity = draft.activity.clone();
    let release = transport.delay("/api/auth/status");
    let before = transport.calls.borrow().len();
    let (mut editor, busy) = dom.in_scope(ScopeId::APP, || {
        let editor = Signal::new(Some(draft));
        let busy = Signal::new(false);
        submit_secret(
            editor,
            busy,
            app,
            Signal::new(Default::default()),
            Signal::new(0),
            || panic!("the stale save must not reach conflict handling"),
        );
        (editor, busy)
    });
    pump(&mut dom);
    assert!(*busy.peek());
    assert_eq!(&transport.calls.borrow()[before..], ["/api/auth/status"]);

    app.with_mut(|state| {
        state.projects.selected_id = Some("project-b".into());
        state.ui.project_selection_view = Default::default();
    });
    app.with_mut(|state| {
        state.projects.selected_id = Some("project-a".into());
        state.ui.project_selection_view = Default::default();
    });
    release.send(()).unwrap();
    pump(&mut dom);

    assert!(!*busy.peek());
    assert!(!transport
        .calls
        .borrow()
        .iter()
        .any(|route| route == "/api/settings/secrets/save"));
    let mut editor = editor.write();
    let draft = editor.as_mut().unwrap();
    assert!(!draft.source.current());
    assert_eq!(draft.activity, activity);
    draft.activity.composition(true);
    assert!(!draft.activity.accepts(&activity.edit));
    assert_eq!(
        draft
            .request()
            .replacement
            .unwrap()
            .expose_for_write()
            .as_bytes(),
        EXACT.as_bytes()
    );
    assert_eq!(format!("{:?}", draft.replacement), "[REDACTED]");
}
fn wide_panel(app: Signal<AppState>) -> Element {
    rsx! {SecretsSettingsPanel {app, compact: false}}
}
#[tokio::test]
async fn wide_secrets_list_shows_names_and_uses_without_values_or_native_select() {
    let transport = transport();
    let (mut dom, _probe) = mount_panel(transport.owner().await, Some(wide_panel));
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    for text in ["Paired credential metadata", "1 use", "Add secret"] {
        assert!(html.contains(text), "missing {text}: {html}");
    }
    // Configured is the normal state: no chip for it.
    assert!(
        !html.contains("Configured") && !html.contains("sk-chip"),
        "{html}"
    );
    assert!(!html.contains("<select"), "{html}");
}

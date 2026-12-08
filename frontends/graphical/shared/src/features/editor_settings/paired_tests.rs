use super::*;
use crate::features::{
    draft::Edit,
    settings_services::{
        paired_tests::{mount, pump, Transport, EXACT},
        RequestOwner,
    },
};
use kanto_client::connection::ClientError;
fn transport() -> Transport {
    Transport::new(|path, body| {
        assert_eq!(path, "/api/app/configuration/save");
        let mut saved: Configuration =
            serde_json::from_value(body["configuration"].clone()).unwrap();
        assert_eq!(saved.revision, 4);
        assert_eq!(
            saved
                .preferences
                .editor
                .external_editor
                .as_ref()
                .unwrap()
                .arguments[1]
                .as_bytes(),
            EXACT.as_bytes()
        );
        assert!(saved.preferences.chat_budget.is_none());
        saved.revision += 1;
        Ok(serde_json::to_vec(&saved).unwrap())
    })
}
fn form(app: Signal<AppState>) -> Draft {
    let mut d = Draft::new(app.peek().configuration.clone().unwrap());
    d.value.external_editor = Some(EditorCommand {
        executable: "editor-test".into(),
        arguments: vec!["--wait".into(), EXACT.into()],
    });
    d.edited();
    d
}

#[tokio::test]
async fn real_editor_save_uses_original_pair_and_exact_argument_cas_without_launching() {
    let transport = transport();
    let (mut dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().chat.input = EXACT.into();
    let (draft, error) = dom.in_scope(ScopeId::APP, || {
        (Signal::new(Some(form(app))), Signal::new(None::<String>))
    });
    let source = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    assert_eq!(source.revalidate().await, Ok(()));
    dom.in_scope(ScopeId::APP, || save(app, draft, error, source, None));
    pump(&mut dom);
    assert!(!draft.peek().as_ref().unwrap().pending);
    assert_eq!(draft.peek().as_ref().unwrap().base.revision, 5);
    assert!(error.peek().is_none());
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    assert_eq!(
        transport
            .calls
            .borrow()
            .iter()
            .filter(|p| p.as_str() == "/api/app/configuration/save")
            .count(),
        1
    );
}

#[tokio::test]
async fn delayed_editor_ack_rejects_runtime_edit_and_fresh_auth_failure_while_retaining_pending_bytes(
) {
    for kind in 0..3 {
        let transport = transport();
        let (mut dom, probe) = mount(transport.owner().await);
        let mut app = probe.borrow().app.unwrap();
        app.write().chat.input = EXACT.into();
        let (mut draft, error) = dom.in_scope(ScopeId::APP, || {
            (Signal::new(Some(form(app))), Signal::new(None::<String>))
        });
        let source = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
        assert_eq!(source.revalidate().await, Ok(()));
        let release = transport.delay("/api/app/configuration/save");
        dom.in_scope(ScopeId::APP, || save(app, draft, error, source, None));
        pump(&mut dom);
        match kind {
            0 => {
                app.write().runtime.selection_epoch = Edit::default();
                app.write().runtime.selection_epoch = Edit::default();
            }
            1 => draft.with_mut(|d| {
                let d = d.as_mut().unwrap();
                d.value
                    .external_editor
                    .as_mut()
                    .unwrap()
                    .arguments
                    .push("new".into());
                d.edited();
                d.value.external_editor.as_mut().unwrap().arguments.pop();
                d.edited();
            }),
            _ => transport.status.borrow_mut().authenticated = false,
        }
        release.send(()).unwrap();
        pump(&mut dom);
        let d = draft.peek();
        let d = d.as_ref().unwrap();
        assert!(d.pending);
        assert_eq!(d.base.revision, 4);
        assert_eq!(
            d.value.external_editor.as_ref().unwrap().arguments[1].as_bytes(),
            EXACT.as_bytes()
        );
        assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 4);
        assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
        assert!(error.peek().is_none());
    }
}

#[test]
fn original_review_edit_operation_and_unknown_same_revision_never_rebase_or_release_save() {
    let mut d = Draft::new(Configuration {
        revision: 4,
        ..Default::default()
    });
    d.value.external_editor = Some(EditorCommand {
        executable: "editor-test".into(),
        arguments: vec![EXACT.into()],
    });
    d.edited();
    d.pending = true;
    d.advance();
    let capture = d.capture();
    let mut comparison = Reviewed {
        saved: d.base.clone(),
        capture,
    };
    assert!(!d.can_review(&comparison));
    assert!(d.pending);
    comparison.saved.revision += 1;
    assert!(d.can_review(&comparison));
    d.edited();
    d.edited();
    assert!(!d.can_review(&comparison));
    assert!(!d.matches(capture));
    assert!(d.pending);
    assert_eq!(
        d.value.external_editor.as_ref().unwrap().arguments[0].as_bytes(),
        EXACT.as_bytes()
    );
}

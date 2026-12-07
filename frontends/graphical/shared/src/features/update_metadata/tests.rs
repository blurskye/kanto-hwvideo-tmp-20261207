//! Context/lifecycle seams without an installation or updater effect.
//! Native journal fixture uses actual disposable record load/save.
use super::*;
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
struct Probe {
    owner: Option<Updates>,
    app: Option<Signal<AppState>>,
}
fn binding(user: &str) -> kanto_contracts::identity::SessionBinding {
    kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: user.into(),
        session_id: "b".repeat(64),
    }
}
fn root(p: Rc<RefCell<Probe>>) -> Element {
    let app = use_signal(|| {
        let mut s = AppState::default();
        s.auth.binding = Some(binding("alice"));
        s.chat.input = "Ω\r\n你好\n\n".into();
        s
    });
    crate::features::authority_retirement::fixtures::provide(app);
    let owner = use_update_state(None);
    use_hook(|| {
        let mut p = p.borrow_mut();
        p.owner = Some(owner);
        p.app = Some(app);
    });
    VNode::empty()
}
fn mount() -> (VirtualDom, Rc<RefCell<Probe>>) {
    let p = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, p.clone());
    dom.rebuild_in_place();
    crate::features::authority_retirement::fixtures::settle(&mut dom);
    (dom, p)
}
#[test]
fn captured_metadata_responses_reject_runtime_principal_session_and_request_aba() {
    let (dom, p) = mount();
    let owner = p.borrow().owner.unwrap();
    let mut app = p.borrow().app.unwrap();
    dom.in_scope(owner.owner, || {
        let source = capture(app);
        let epoch = owner.start(source.clone()).unwrap();
        assert!(owner.accepts(&source, &epoch));
        app.write()
            .runtime
            .set_model_override("provider", "b".into());
        app.write()
            .runtime
            .set_model_override("provider", "a".into());
        assert!(!owner.accepts(&source, &epoch));
        let mut owner = owner;
        owner.invalidate();
        let current = capture(app);
        let new = owner.start(current.clone()).unwrap();
        assert!(owner.accepts(&current, &new));
        assert!(!owner.accepts(&current, &epoch));
        app.write().auth.binding = Some(binding("bob"));
        app.write().auth.binding = Some(binding("alice"));
        app.write().auth.selection_epoch = Edit::default();
        assert!(!owner.accepts(&current, &new));
        assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
    });
}
#[test]
fn a_new_read_retires_only_the_stale_flight_and_preserves_unknown_intent_bytes() {
    let (dom, p) = mount();
    let mut owner = p.borrow().owner.unwrap();
    let mut app = p.borrow().app.unwrap();
    dom.in_scope(owner.owner, || {
        let intent = RetainedIntent {
            runtime: "a".repeat(32),
            principal: "alice".into(),
            request: ApplyUpdate {
                operation_id: "original".into(),
                expected_revision: 4,
                preview_id: "preview".into(),
                candidate_id: "candidate".into(),
            },
        };
        let raw = "retained original bytes\r\n\n".to_owned();
        owner.retained.set(Some(intent.clone()));
        owner.raw.set(Some(raw.clone()));
        let old = capture(app);
        let old_epoch = owner.start(old.clone()).unwrap();
        app.write().runtime.selection_epoch = Edit::default();
        app.write().runtime.selection_epoch = Edit::default();
        let current = capture(app);
        let current_epoch = owner.start(current.clone()).unwrap();
        assert!(owner.accepts(&current, &current_epoch));
        assert!(!owner.accepts(&old, &old_epoch));
        assert!(*owner.pending.peek());
        assert_eq!(owner.raw.peek().as_ref(), Some(&raw));
        assert_eq!(
            owner.retained.peek().as_ref().unwrap().request,
            intent.request
        );
        assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
    });
}
#[test]
fn update_settlement_accepts_only_the_original_reference_and_real_installed_metadata() {
    for outcome in [
        UpdateOutcome::Accepted {
            operation_id: "other".into(),
        },
        UpdateOutcome::Unknown {
            operation_id: "other".into(),
        },
        UpdateOutcome::Blocked {
            operation_id: "other".into(),
            reason: "not ours".into(),
        },
    ] {
        assert!(!matches_outcome(&outcome, "original"));
    }
    assert!(matches_outcome(
        &UpdateOutcome::Unknown {
            operation_id: "original".into()
        },
        "original"
    ));
    assert!(!matches_outcome(
        &UpdateOutcome::Unknown {
            operation_id: String::new()
        },
        ""
    ));
    let mut installed = InstalledBuild {
        version: "1".into(),
        build_id: "build".into(),
        source_revision: "source".into(),
        target: "linux".into(),
        installed_at: None,
    };
    assert!(!matches_outcome(
        &UpdateOutcome::Applied {
            operation_id: "other".into(),
            installed: installed.clone()
        },
        "original"
    ));
    assert!(matches_outcome(
        &UpdateOutcome::Applied {
            operation_id: "original".into(),
            installed: installed.clone()
        },
        "original"
    ));
    installed.build_id.clear();
    assert!(!matches_outcome(
        &UpdateOutcome::Applied {
            operation_id: "original".into(),
            installed
        },
        "original"
    ));
}

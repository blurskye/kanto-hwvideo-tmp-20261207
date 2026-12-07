//! Save-flow ownership tests. Controlled completion is a unit seam, not OS
//! persistence acceptance; storage tests and native/AgentFox runs cover that.
use super::*;
use crate::features::notice::{use_notices, Notices};
use crate::models::AppState;
use crate::primitives::controls::Button;
use std::{cell::RefCell, rc::Rc};
use tokio::sync::oneshot;

#[derive(Default)]
struct Control {
    appearance: Option<Appearance>,
    app: Option<Signal<AppState>>,
    feedback: Option<Notices>,
    show: Option<Signal<bool>>,
    child: Option<ScopeId>,
}

fn root(control: Rc<RefCell<Control>>) -> Element {
    let app = use_context_provider(|| Signal::new(AppState::default()));
    let appearance = use_appearance_state(crate::platform::appearance::boot::initial());
    let show = use_signal(|| true);
    use_hook(|| {
        let mut control = control.borrow_mut();
        control.appearance = Some(appearance);
        control.app = Some(app);
        control.show = Some(show);
    });
    rsx! {
        if show() {
            Panel { on_mount: move |(scope, feedback)| {
                let mut control = control.borrow_mut();
                control.child = Some(scope);
                control.feedback = Some(feedback);
            } }
        }
    }
}

#[component]
fn Panel(on_mount: EventHandler<(ScopeId, Notices)>) -> Element {
    let feedback = use_notices();
    use_hook(|| on_mount.call((current_scope_id(), feedback)));
    rsx! { Button { "Transient settings panel" } }
}

fn mount() -> (dioxus::core::VirtualDom, Rc<RefCell<Control>>) {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = dioxus::core::VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    let mut appearance = control.borrow().appearance.unwrap();
    appearance.ready.set(true);
    (dom, control)
}

#[test]
fn pending_save_survives_panel_disposal_but_not_application_disposal() {
    let (mut dom, control) = mount();
    let appearance = control.borrow().appearance.unwrap();
    let app = control.borrow().app.unwrap();
    let feedback = control.borrow().feedback.unwrap();
    let child = control.borrow().child.unwrap();
    let mut show = control.borrow().show.unwrap();
    let next = DeviceAppearance {
        theme: Theme::Dark,
        ..Default::default()
    };
    let previous = *appearance.value.peek();
    let (complete, pending) = oneshot::channel();
    dom.in_scope(child, || {
        appearance.persist(next, feedback, Setting::Scheme, async move {
            pending.await.unwrap()
        })
    });
    dom.render_immediate_to_vec();
    assert!(*appearance.saving.peek());
    assert_eq!(*appearance.value.peek(), previous);
    show.set(false);
    dom.render_immediate_to_vec();
    assert!(dom.get_scope(child).is_none(), "panel really unmounted");
    complete
        .send(Err(()))
        .expect("save must belong to the feature, not the panel");
    dom.render_immediate_to_vec();
    assert_eq!(*appearance.value.peek(), previous);
    assert!(!*appearance.saving.peek());
    assert_eq!(
        app.peek().ui.notice.text(),
        Some(SAVE_ERROR),
        "a closed panel still shows its failed save"
    );

    show.set(true);
    dom.render_immediate_to_vec();
    let feedback = control.borrow().feedback.unwrap();
    let child = control.borrow().child.unwrap();
    let (complete, pending) = oneshot::channel();
    dom.in_scope(child, || {
        appearance.persist(next, feedback, Setting::Scheme, async move {
            pending.await.unwrap()
        })
    });
    dom.render_immediate_to_vec();
    show.set(false);
    dom.render_immediate_to_vec();
    complete.send(Ok(())).unwrap();
    dom.render_immediate_to_vec();
    assert_eq!(*appearance.value.peek(), next);
    assert!(!*appearance.saving.peek());
    assert_eq!(app.peek().ui.notice.text(), None);

    show.set(true);
    dom.render_immediate_to_vec();
    let feedback = control.borrow().feedback.unwrap();
    let child = control.borrow().child.unwrap();
    let (complete, pending) = oneshot::channel();
    dom.in_scope(child, || {
        appearance.persist(
            DeviceAppearance::default(),
            feedback,
            Setting::Scheme,
            async move { pending.await.unwrap() },
        )
    });
    dom.render_immediate_to_vec();
    drop(dom);
    assert!(
        complete.send(Ok(())).is_err(),
        "root disposal cancels the scoped continuation"
    );
}

#[test]
fn invalid_overlapping_and_failed_writes_cannot_replace_the_accepted_value() {
    let (mut dom, control) = mount();
    let appearance = control.borrow().appearance.unwrap();
    let app = control.borrow().app.unwrap();
    let feedback = control.borrow().feedback.unwrap();
    let child = control.borrow().child.unwrap();
    let next = DeviceAppearance {
        motion: Motion::On,
        ..Default::default()
    };
    dom.in_scope(child, || {
        appearance.persist(
            DeviceAppearance { scale: 99, ..next },
            feedback,
            Setting::Size,
            async { panic!("invalid preferences reached storage") },
        )
    });
    assert_eq!(app.peek().ui.notice.text(), Some(SAVE_ERROR));
    assert!(!*appearance.saving.peek());
    let (complete, pending) = oneshot::channel();
    dom.in_scope(child, || {
        appearance.persist(next, feedback, Setting::Scheme, async move {
            pending.await.unwrap()
        });
        appearance.persist(
            DeviceAppearance::default(),
            feedback,
            Setting::Scheme,
            async { panic!("overlapping write dispatched") },
        );
    });
    dom.render_immediate_to_vec();
    complete.send(Err(())).unwrap();
    dom.render_immediate_to_vec();
    assert_eq!(*appearance.value.peek(), DeviceAppearance::default());
    assert_eq!(app.peek().ui.notice.text(), Some(SAVE_ERROR));
    assert!(!*appearance.saving.peek());
    dom.in_scope(child, || {
        appearance.persist(next, feedback, Setting::Scheme, async { Ok(()) })
    });
    dom.render_immediate_to_vec();
    assert_eq!(*appearance.value.peek(), next);
    assert_eq!(app.peek().ui.notice.text(), None);
    assert!(!*appearance.saving.peek());
}

#[test]
fn two_application_roots_do_not_share_pending_saves_or_disposal() {
    let (mut first, first_control) = mount();
    let (mut second, second_control) = mount();
    let a = first_control.borrow().appearance.unwrap();
    let b = second_control.borrow().appearance.unwrap();
    let (finish_a, pending_a) = oneshot::channel();
    let (finish_b, pending_b) = oneshot::channel();
    let next = DeviceAppearance {
        theme: Theme::Light,
        ..Default::default()
    };
    first.in_scope(a.owner, || {
        a.persist(
            next,
            first_control.borrow().feedback.unwrap(),
            Setting::Scheme,
            async move { pending_a.await.unwrap() },
        )
    });
    second.in_scope(b.owner, || {
        b.persist(
            next,
            second_control.borrow().feedback.unwrap(),
            Setting::Scheme,
            async move { pending_b.await.unwrap() },
        )
    });
    first.render_immediate_to_vec();
    second.render_immediate_to_vec();
    drop(first);
    assert!(finish_a.send(Ok(())).is_err());
    assert!(*b.saving.peek());
    finish_b.send(Ok(())).unwrap();
    second.render_immediate_to_vec();
    assert_eq!(*b.value.peek(), next);
    assert!(!*b.saving.peek());
}

#[test]
fn unreadable_preferences_keep_the_boot_theme_without_a_notice() {
    let (mut dom, control) = mount();
    let mut appearance = control.borrow().appearance.unwrap();
    appearance.ready.set(false);
    appearance.value.set(DeviceAppearance {
        theme: Theme::Light,
        ..Default::default()
    });
    appearance.accept_read(DeviceAppearance::parse("{").map(Some));
    assert_eq!(appearance.value.peek().theme, Theme::Light);
    assert!(
        !*appearance.ready.peek(),
        "do not overwrite an unreadable record"
    );
    assert!(*appearance.read_failed.peek());
    let feedback = control.borrow().feedback.unwrap();
    let app = control.borrow().app.unwrap();
    assert_eq!(app.peek().ui.notice.text(), None);
    dom.in_scope(control.borrow().child.unwrap(), || {
        appearance.persist(
            DeviceAppearance::default(),
            feedback,
            Setting::Reset,
            async { Ok(()) },
        )
    });
    dom.render_immediate_to_vec();
    assert_eq!(*appearance.value.peek(), DeviceAppearance::default());
    assert!(*appearance.ready.peek());
    assert!(!*appearance.read_failed.peek());
}

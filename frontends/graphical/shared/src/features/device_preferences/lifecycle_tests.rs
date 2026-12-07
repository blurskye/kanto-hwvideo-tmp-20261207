//! Mounted save lifecycle; controlled storage future never touches a user record.
use super::*;
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
struct Probe {
    device: Option<DeviceExperience>,
    app: Option<Signal<AppState>>,
    show: Option<Signal<bool>>,
    child: Option<ScopeId>,
}
fn root(probe: Rc<RefCell<Probe>>) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    let app = use_signal(AppState::default);
    let device = use_device_state();
    let show = use_signal(|| true);
    use_hook(|| {
        let mut p = probe.borrow_mut();
        p.device = Some(device);
        p.app = Some(app);
        p.show = Some(show);
    });
    rsx! { if show() { Panel { on_scope: move |s| probe.borrow_mut().child = Some(s) } } }
}
#[component]
fn Panel(on_scope: EventHandler<ScopeId>) -> Element {
    use_hook(|| on_scope.call(current_scope_id()));
    rsx! { p { "Device settings" } }
}
fn mount() -> (VirtualDom, Rc<RefCell<Probe>>) {
    let p = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, p.clone());
    dom.rebuild_in_place();
    let mut d = p.borrow().device.unwrap();
    d.ready.set(true);
    (dom, p)
}
#[test]
fn scoped_save_survives_settings_close_and_keeps_ime_text_exact() {
    let (mut dom, probe) = mount();
    let d = probe.borrow().device.unwrap();
    let mut app = probe.borrow().app.unwrap();
    let child = probe.borrow().child.unwrap();
    app.write().chat.input = "Ω\r\n你好\n\n".into();
    app.write().chat.draft_activity.composition(true);
    let activity = app.peek().chat.draft_activity.clone();
    let mut next = d.value();
    next.revision = 1;
    next.chat.thinking = ThinkingView::Compressed;
    let (finish, wait) = futures_channel::oneshot::channel();
    dom.in_scope(child, || {
        d.persist(app, next.clone(), async move { wait.await.unwrap() })
    });
    dom.render_immediate_to_vec();
    assert!(*d.saving.peek());
    assert_eq!(d.value.peek().revision, 0);
    probe.borrow().show.unwrap().set(false);
    dom.render_immediate_to_vec();
    assert!(dom.get_scope(child).is_none());
    finish.send(Ok(())).unwrap();
    dom.render_immediate_to_vec();
    assert_eq!(*d.value.peek(), next);
    assert_eq!(app.peek().chat.thinking, ThinkingView::Compressed);
    assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
    assert_eq!(app.peek().chat.draft_activity, activity);
}
#[test]
fn failed_and_overlapping_saves_cannot_replace_preferences_or_buffers() {
    let (mut dom, p) = mount();
    let d = p.borrow().device.unwrap();
    let app = p.borrow().app.unwrap();
    let child = p.borrow().child.unwrap();
    let mut next = d.value();
    next.revision = 1;
    next.chat.thinking = ThinkingView::Compressed;
    let (finish, wait) = futures_channel::oneshot::channel();
    dom.in_scope(child, || {
        d.persist(app, next.clone(), async move { wait.await.unwrap() });
        d.persist(app, next, async { panic!("overlap reached storage") });
    });
    dom.render_immediate_to_vec();
    finish.send(Err("owned storage refused".into())).unwrap();
    dom.render_immediate_to_vec();
    assert_eq!(*d.value.peek(), DevicePreferences::default());
    assert_eq!(d.error.peek().as_deref(), Some("owned storage refused"));
    assert_eq!(
        d.failed_setting.peek().as_ref().copied(),
        Some(DeviceSetting::Thinking)
    );
    assert_eq!(app.peek().chat.thinking, ThinkingView::Full);
}
#[test]
fn root_disposal_cancels_held_save_without_touching_another_root() {
    let (mut first, p) = mount();
    let (mut second, q) = mount();
    let a = p.borrow().device.unwrap();
    let b = q.borrow().device.unwrap();
    let mut next = a.value();
    next.revision = 1;
    let (finish, wait) = futures_channel::oneshot::channel();
    first.in_scope(a.owner, || {
        a.persist(
            p.borrow().app.unwrap(),
            next,
            async move { wait.await.unwrap() },
        )
    });
    first.render_immediate_to_vec();
    drop(first);
    assert!(finish.send(Ok(())).is_err());
    second.render_immediate_to_vec();
    assert_eq!(b.value.peek().revision, 0);
    assert!(!*b.saving.peek());
}
#[test]
fn current_send_key_waits_for_saved_choice_and_preserves_newline_text() {
    let (dom, probe) = mount();
    let mut device = probe.borrow().device.unwrap();
    let mut app = probe.borrow().app.unwrap();
    app.write().chat.input = "Ω\r\n你好\n\n".into();
    let key = |modifiers| {
        Event::new(
            Rc::new(KeyboardData::new(Keys {
                modifiers,
                composing: false,
                repeat: false,
            })),
            true,
        )
    };
    device.ready.set(false);
    dom.in_scope(device.owner, || {
        assert!(!submit_key_current(&key(Modifiers::empty())))
    });
    device.value.write().chat.send_shortcut = SendShortcut::ControlEnter;
    device.ready.set(true);
    dom.in_scope(device.owner, || {
        assert!(!submit_key_current(&key(Modifiers::empty())));
        assert!(submit_key_current(&key(Modifiers::CONTROL)));
    });
    assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
}

#[test]
fn saved_send_shortcut_changes_only_after_ack_and_never_rewrites_text_or_ime() {
    let (mut dom, p) = mount();
    let d = p.borrow().device.unwrap();
    let mut app = p.borrow().app.unwrap();
    app.write().chat.input = "Ω\r\n你好\n\n".into();
    app.write().chat.draft_activity.composition(true);
    let activity = app.peek().chat.draft_activity.clone();
    let mut next = d.value();
    next.revision = 1;
    next.chat.send_shortcut = SendShortcut::ControlEnter;
    let (finish, wait) = futures_channel::oneshot::channel();
    dom.in_scope(d.owner, || {
        d.persist(app, next, async move { wait.await.unwrap() })
    });
    dom.render_immediate_to_vec();
    let key = |modifiers| {
        Event::new(
            Rc::new(KeyboardData::new(Keys {
                modifiers,
                composing: false,
                repeat: false,
            })),
            true,
        )
    };
    dom.in_scope(d.owner, || {
        assert!(submit_key_current(&key(Modifiers::empty())));
        assert!(!submit_key_current(&key(Modifiers::CONTROL)));
    });
    finish.send(Ok(())).unwrap();
    dom.render_immediate_to_vec();
    dom.in_scope(d.owner, || {
        assert!(!submit_key_current(&key(Modifiers::empty())));
        assert!(submit_key_current(&key(Modifiers::CONTROL)));
    });
    assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
    assert_eq!(app.peek().chat.draft_activity, activity);
}
struct Keys {
    modifiers: Modifiers,
    composing: bool,
    repeat: bool,
}
impl ModifiersInteraction for Keys {
    fn modifiers(&self) -> Modifiers {
        self.modifiers
    }
}
impl dioxus::html::HasKeyboardData for Keys {
    fn key(&self) -> Key {
        Key::Enter
    }
    fn code(&self) -> Code {
        Code::Enter
    }
    fn location(&self) -> Location {
        Location::Standard
    }
    fn is_auto_repeating(&self) -> bool {
        self.repeat
    }
    fn is_composing(&self) -> bool {
        self.composing
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
#[test]
fn save_ack_and_unknown_save_revoke_queued_native_effects_without_mutating_drafts() {
    let (mut dom, p) = mount();
    let d = p.borrow().device.unwrap();
    let mut app = p.borrow().app.unwrap();
    app.write().chat.input = "Ω\r\n你好\n\n".into();
    let mut next = d.value();
    next.revision = 1;
    next.chat.clipboard_copy = false;
    let held = dom.in_scope(d.owner, || d.effect_permit().unwrap());
    let (finish, wait) = futures_channel::oneshot::channel();
    dom.in_scope(d.owner, || {
        d.persist(app, next, async move { wait.await.unwrap() })
    });
    dom.render_immediate_to_vec();
    assert!(held.current());
    finish.send(Ok(())).unwrap();
    dom.render_immediate_to_vec();
    assert!(!held.current());
    assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
    let held = dom.in_scope(d.owner, || d.effect_permit().unwrap());
    let mut next = d.value();
    next.revision = 2;
    dom.in_scope(d.owner, || {
        d.persist(app, next, async { Err("unknown native save".into()) })
    });
    dom.render_immediate_to_vec();
    assert!(!held.current());
    assert!(!*d.ready.peek());
    assert!(dom.in_scope(d.owner, || d.effect_permit()).is_none());
    assert_eq!(d.value.peek().revision, 1);
    assert_eq!(app.peek().chat.input, "Ω\r\n你好\n\n");
}
#[test]
fn send_key_consumer_never_steals_ime_newlines_or_repeat_events() {
    for composing in [false, true] {
        for repeat in [false, true] {
            for modifiers in [
                Modifiers::empty(),
                Modifiers::CONTROL,
                Modifiers::SHIFT,
                Modifiers::ALT,
                Modifiers::META,
                Modifiers::CONTROL | Modifiers::SHIFT,
            ] {
                let event = Event::new(
                    Rc::new(KeyboardData::new(Keys {
                        modifiers,
                        composing,
                        repeat,
                    })),
                    true,
                );
                for shortcut in [SendShortcut::Enter, SendShortcut::ControlEnter] {
                    let expected = !composing
                        && !repeat
                        && match shortcut {
                            SendShortcut::Enter => modifiers.is_empty(),
                            SendShortcut::ControlEnter => modifiers == Modifiers::CONTROL,
                        };
                    assert_eq!(
                        submit_key(
                            &event,
                            ChatPreferences {
                                send_shortcut: shortcut,
                                ..Default::default()
                            }
                        ),
                        expected
                    );
                }
            }
        }
    }
}

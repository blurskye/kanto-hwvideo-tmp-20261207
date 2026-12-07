use super::*;
use futures_channel::oneshot;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Default)]
struct Harness(Rc<RefCell<Option<(Shortcuts, Signal<bool>, ScopeId)>>>);
fn fixture(harness: Harness) -> Element {
    let mut shortcuts = state();
    let show = use_signal(|| true);
    use_hook(|| {
        shortcuts.ready.set(true);
        *harness.0.borrow_mut() = Some((shortcuts, show, current_scope_id()));
    });
    if show() {
        rsx! { Panel {} }
    } else {
        rsx! {}
    }
}
#[component]
fn Panel() -> Element {
    let app = use_signal(crate::models::AppState::default);
    rsx! { ShortcutSettingsPanel { app } }
}
fn mount() -> (VirtualDom, Harness) {
    let harness = Harness::default();
    let mut dom = VirtualDom::new_with_props(fixture, harness.clone());
    dom.rebuild_in_place();
    (dom, harness)
}
fn custom(shortcuts: Shortcuts) -> Bindings {
    shortcuts
        .value
        .peek()
        .changed(
            ShortcutAction::NewChat,
            Some(0),
            Some(Chord {
                key: "j".into(),
                control: true,
                meta: false,
                alt: true,
                shift: false,
            }),
            ShortcutPlatform::WindowsLinux,
        )
        .unwrap()
}
#[test]
fn settings_render_descriptions_edit_remove_add_and_reset_without_fake_actions() {
    let (dom, _) = mount();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("shortcut-search"));
    assert!(html.contains("Start a new conversation"));
    assert!(html.contains("Edit Ctrl+Shift+O for New chat"));
    assert!(html.contains("Remove Ctrl+Shift+O for New chat"));
    assert!(html.contains("Add another shortcut for New chat"));
    assert!(html.contains("Restore defaults"));
    // The mock's groups, single-key commands included.
    let order: Vec<usize> = [
        "Leader key",
        "General",
        "Navigation",
        "Chat",
        "Transcript",
        "Focus",
        "Tabs",
        "Website",
        "Editor",
        "Subagents",
    ]
    .iter()
    .map(|group| {
        html.find(&format!(">{group}</h2>"))
            .unwrap_or_else(|| panic!("{group} group"))
    })
    .collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(!html.contains(">Runtime</h2>") && !html.contains(">Composer</h2>"));
    assert!(html.contains(">Terminal below<") && html.contains(">then<"));
    assert!(!html.contains(">Main chat<"));
    assert_eq!(html.matches("Add keybinding").count(), 1);
    assert!(!html.contains("Edit Esc"));
    assert!(!html.contains("Archive chat"));
    assert!(!html.contains("New Temporary Chat"));
}
#[test]
fn saved_map_survives_settings_disposal_and_failed_writes_keep_previous_bindings() {
    let (mut dom, harness) = mount();
    let (shortcuts, mut show, owner) = harness.0.borrow().unwrap();
    use kanto_frontend_shared::commands::shortcut_bindings::{Resolution, ShortcutSequence};
    use kanto_frontend_shared::commands::shortcuts::{EffectiveBinding, ShortcutContext};
    let platform = ShortcutPlatform::WindowsLinux;
    let chord = Chord {
        key: "j".into(),
        control: true,
        meta: false,
        alt: true,
        shift: false,
    };
    let candidate = Bindings::default()
        .changed(
            ShortcutAction::Leader,
            Some(0),
            Some(chord.clone()),
            platform,
        )
        .unwrap();
    let next = candidate.clone();
    let app = dom.in_scope(owner, || Signal::new(crate::models::AppState::default()));
    let notices = Notices::from(app);
    let failed = dom.in_scope(owner, || Signal::new(false));
    let (complete, pending) = oneshot::channel();
    dom.in_scope(owner, || {
        assert!(shortcuts.persist(
            next.clone(),
            ShortcutPlatform::WindowsLinux,
            notices,
            failed,
            async move { pending.await.unwrap() }
        ))
    });
    dom.render_immediate_to_vec();
    assert_eq!(*shortcuts.value.peek(), Bindings::default());
    assert!(*shortcuts.saving.peek());
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("Edit Leader key") && html.contains("disabled"));
    dom.in_scope(owner, || {
        assert!(!shortcuts.persist(
            Bindings::default(),
            ShortcutPlatform::WindowsLinux,
            notices,
            failed,
            async { panic!("overlapping save") }
        ))
    });
    show.set(false);
    dom.render_immediate_to_vec();
    complete.send(Ok(())).unwrap();
    dom.render_immediate_to_vec();
    assert_eq!(*shortcuts.value.peek(), next);
    dom.in_scope(owner, || {
        shortcuts.persist(
            Bindings::default(),
            ShortcutPlatform::WindowsLinux,
            notices,
            failed,
            async { Err("Storage denied".into()) },
        );
    });
    dom.render_immediate_to_vec();
    assert_eq!(*shortcuts.value.peek(), next);
    // Storage wording is intentionally not forwarded to the notice.
    assert!(*failed.peek());
    assert_eq!(app.peek().ui.notice.text(), Some(SAVE_ERROR));
    assert_eq!(
        candidate.chords(ShortcutAction::Leader, ShortcutPlatform::WindowsLinux)[0].key,
        "j"
    );
    let mut sequence = ShortcutSequence::default();
    let map = shortcuts.value.peek();
    let context = ShortcutContext {
        editable: true,
        ..Default::default()
    };
    let resolve = |sequence: &mut ShortcutSequence, event| {
        sequence.resolve(&map, platform, context, 1, event, |_| true)
    };
    let defaults = Bindings::default().chords(ShortcutAction::Leader, platform);
    assert_eq!(
        resolve(&mut sequence, defaults[0].effective()),
        Resolution::Pass
    );
    assert_eq!(
        resolve(&mut sequence, chord.effective()),
        Resolution::LeaderPending
    );
    assert_eq!(
        resolve(
            &mut sequence,
            EffectiveBinding {
                key: ":",
                control: false,
                meta: false,
                alt: false,
                shift: true
            }
        ),
        Resolution::Action(ShortcutAction::CommandPalette)
    );
}

#[test]
fn unreadable_keymap_keeps_effective_bindings_and_blocks_writes_quietly() {
    let (mut dom, harness) = mount();
    let (mut shortcuts, _, owner) = harness.0.borrow().unwrap();
    let previous = custom(shortcuts);
    shortcuts.value.set(previous.clone());
    shortcuts.ready.set(false);
    shortcuts.accept_read(Err("Storage denied".into()));
    assert_eq!(*shortcuts.value.peek(), previous);
    assert!(!*shortcuts.ready.peek());
    dom.in_scope(owner, || {
        assert!(!shortcuts.persist(
            Bindings::default(),
            ShortcutPlatform::WindowsLinux,
            Notices::from(Signal::new(crate::models::AppState::default())),
            Signal::new(false),
            async { panic!("unread keymap must not be overwritten") }
        ));
    });
    dom.render_immediate_to_vec();
    assert!(!dioxus::ssr::render(&dom).contains("role=\"alert\""));
}

#[test]
fn application_disposal_cancels_publication_not_another_windows_state() {
    let (mut first, a) = mount();
    let (second, b) = mount();
    let (shortcuts, _, owner) = a.0.borrow().unwrap();
    let (complete, pending) = oneshot::channel();
    first.in_scope(owner, || {
        shortcuts.persist(
            custom(shortcuts),
            ShortcutPlatform::WindowsLinux,
            Notices::from(Signal::new(crate::models::AppState::default())),
            Signal::new(false),
            async move { pending.await.unwrap() },
        );
    });
    first.render_immediate_to_vec();
    drop(first);
    assert!(complete.send(Ok(())).is_err());
    assert_eq!(*b.0.borrow().unwrap().0.value.peek(), Bindings::default());
    drop(second);
}

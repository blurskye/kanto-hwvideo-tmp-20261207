//! The leader's Website and Editor keys (mock `leaderGroups`): the shortcut
//! layer sends one, and the panel's shown website or editor tab acts on it.
use dioxus::prelude::*;
use std::{cell::Cell, cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelKey {
    Back,
    Forward,
    Reload,
    Files,
    GoToFile,
    PreviousFile,
    NextFile,
    CloseFile,
}

/// The last key sent, numbered so the same key twice still arrives twice.
#[derive(Clone, Copy)]
struct PanelKeys(Signal<(u64, Option<PanelKey>)>);

pub(super) fn provide() {
    let keys = use_signal(|| (0_u64, None));
    use_context_provider(|| PanelKeys(keys));
}

/// Sends a key to the shown website or editor tab. Nothing happens when none listens.
pub(crate) fn send(key: PanelKey) {
    if let Some(PanelKeys(mut keys)) = try_consume_context::<PanelKeys>() {
        let next = keys.peek().0.wrapping_add(1);
        keys.set((next, Some(key)));
    }
}

/// A tab's listener. Each render clears it; the tab calls `listen` only while
/// it is the one on screen, so a hidden tab never acts.
#[derive(Clone)]
pub(crate) struct Listener(Rc<RefCell<Option<Rc<dyn Fn(PanelKey)>>>>);

impl Listener {
    pub(crate) fn listen(&self, handler: impl Fn(PanelKey) + 'static) {
        *self.0.borrow_mut() = Some(Rc::new(handler));
    }
}

pub(crate) fn use_listener() -> Listener {
    let keys = try_use_context::<PanelKeys>();
    let listener = use_hook(|| Listener(Rc::new(RefCell::new(None))));
    *listener.0.borrow_mut() = None;
    let seen = use_hook(|| Rc::new(Cell::new(keys.map_or(0, |PanelKeys(keys)| keys.peek().0))));
    let current = listener.clone();
    use_effect(move || {
        let Some(PanelKeys(keys)) = keys else {
            return;
        };
        let (number, key) = keys();
        if number == seen.get() {
            return;
        }
        seen.set(number);
        let handler = current.0.borrow().clone();
        if let (Some(key), Some(handler)) = (key, handler) {
            handler(key);
        }
    });
    listener
}

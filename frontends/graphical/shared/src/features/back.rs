//! A back request, answered by the app's own navigation stack.
//!
//! Nothing here hardcodes a chain: every surface that can be popped registers a
//! handler for as long as it is mounted, and the newest handler wins.
use dioxus::{core::current_scope_id, prelude::*};
use std::{cell::RefCell, rc::Rc};

type Handler = Rc<RefCell<dyn FnMut() -> bool>>;

#[derive(Clone, Copy)]
pub(crate) struct Back {
    handlers: Signal<Vec<(ScopeId, Handler)>>,
}

pub(crate) fn provide() -> Back {
    use_context_provider(|| Back {
        handlers: Signal::new(Vec::new()),
    })
}

/// Register a back handler for as long as this component is mounted. The
/// closure returns whether it consumed the press, so one surface can cover
/// several levels (a page, then its menu, then closing).
pub(crate) fn use_back_handler(mut handler: impl FnMut() -> bool + 'static) {
    let Some(mut back) = try_consume_context::<Back>() else {
        return;
    };
    let scope = current_scope_id();
    // Registration order is stable, but props captured by the handler are not.
    // Retained outgoing pages must stop claiming Back as soon as they close.
    let branch = try_consume_context::<crate::primitives::focus::Branch>();
    let focus = crate::primitives::focus::current();
    let current = use_callback(move |()| {
        branch
            .as_ref()
            .is_none_or(|branch| focus.branch_active(branch))
            && handler()
    });
    let handler: Handler = Rc::new(RefCell::new(move || current.call(())));
    use_hook(move || {
        back.handlers.write().push((scope, handler.clone()));
    });
    use_drop(move || {
        back.handlers.write().retain(|(id, _)| *id != scope);
    });
}

/// Answer one press, newest surface first.
#[cfg(test)]
fn pop(back: &Back) -> bool {
    let handlers = back.handlers.read().clone();
    handlers
        .iter()
        .rev()
        .any(|(_, handler)| (handler.borrow_mut())())
}

#[cfg(test)]
pub(crate) fn press(back: &Back) -> bool {
    pop(back)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Probe {
        back: Option<Back>,
        enabled: Option<Signal<bool>>,
    }
    impl PartialEq for Probe {
        fn eq(&self, other: &Self) -> bool {
            std::ptr::eq(self, other)
        }
    }

    fn root(probe: Rc<RefCell<Probe>>) -> Element {
        let back = provide();
        let enabled = use_signal(|| true);
        use_hook(move || {
            *probe.borrow_mut() = Probe {
                back: Some(back),
                enabled: Some(enabled),
            };
        });
        rsx! { Page { enabled: enabled() } }
    }
    #[component]
    fn Page(enabled: bool) -> Element {
        use_back_handler(move || enabled);
        rsx! { span {} }
    }
    fn inert_root(probe: Rc<RefCell<Probe>>) -> Element {
        let back = provide();
        let enabled = use_signal(|| true);
        use_hook(move || {
            *probe.borrow_mut() = Probe {
                back: Some(back),
                enabled: Some(enabled),
            };
        });
        rsx! { crate::primitives::controls::Div {inert:if enabled(){None}else{Some("")},Page {enabled:true}} }
    }
    #[test]
    fn an_inert_parent_releases_back_even_when_child_props_are_unchanged() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(inert_root, probe.clone());
        dom.rebuild_in_place();
        let back = probe.borrow().back.unwrap();
        assert!(pop(&back));
        probe.borrow().enabled.unwrap().set(false);
        dom.render_immediate_to_vec();
        assert!(!pop(&back));
        probe.borrow().enabled.unwrap().set(true);
        dom.render_immediate_to_vec();
        assert!(pop(&back));
        assert_eq!(back.handlers.read().len(), 1);
    }
    #[test]
    fn retained_page_uses_current_props_without_reregistering_back() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, probe.clone());
        dom.rebuild_in_place();
        let back = probe.borrow().back.unwrap();
        assert!(pop(&back));
        probe.borrow().enabled.unwrap().set(false);
        dom.render_immediate_to_vec();
        assert!(!pop(&back));
        assert_eq!(back.handlers.read().len(), 1);
    }
}

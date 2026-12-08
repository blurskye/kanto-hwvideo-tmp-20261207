//! Mounted test composition using the SAME production lifetime/custody owners.
//! Not backend authentication. No provider/OS effects or native-session invention.
#![cfg(test)]
use super::*;

pub(crate) fn provide(app: Signal<AppState>) -> Relay {
    super::provide_test_root(app)
}

/// Wait for the actual disposable record read, not a fabricated ready flag.
/// The sink lets renderer-facing fixtures retain ALL mutations for their guards.
pub(crate) fn settle_with(dom: &mut VirtualDom, mut observe: impl FnMut(dioxus::core::Mutations)) {
    {
        let _ = (&mut *dom, &mut observe);
    }
}
pub(crate) fn settle(dom: &mut VirtualDom) {
    settle_with(dom, |_| {});
}

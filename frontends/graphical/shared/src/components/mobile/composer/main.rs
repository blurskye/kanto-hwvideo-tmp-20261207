//! Phone presentation of the retained composer. Native IME stays native-owned;
//! draft/slash/send/editor behavior has one implementation shared with wide Web.
use crate::models::AppState;
use dioxus::prelude::*;

mod choices;
mod drawer;
pub(crate) use choices::{provider_label, DrawerChoices};
pub(crate) use drawer::{page_height, ComposerDrawer, DrawerPage};

#[component]
pub(crate) fn PhoneAccess(
    app: Signal<AppState>,
    mut controls: crate::components::responsive::PhoneComposer,
) -> Element {
    use crate::features::conversations::composer::access;
    let preference = try_consume_context::<access::Store>().map(|store| store.view(&app.read()));
    let label = preference
        .as_ref()
        .filter(|(_, pending, error)| !pending && error.is_none())
        .and_then(|(scope, _, _)| scope.map(access::label))
        .unwrap_or("Access");
    rsx! {
        crate::primitives::controls::Button {
            class: "phone-composer-access",
            aria_label: "Choose access scope", aria_haspopup: "dialog",
            disabled: app.read().chat.loading_chat,
            onclick: move |_| {
                controls.page.set(DrawerPage::Access);
                controls.open.set(true);
                crate::primitives::focus::request("mobile-composer-drawer");
            },
            "{label}"
            svg { width: "12", height: "12", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.5", "aria-hidden": "true", path { d: "m6 9 6 6 6-6" } }
        }
    }
}

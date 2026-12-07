//! Narrow Web/Desktop controls reuse the phone's real nested pages and custody.
//! Production sheet lives at the retained shell root, outside workspace clipping.
use super::*;
use crate::components::mobile::{page_height, ComposerDrawer, DrawerPage};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Compact {
    pub open: Signal<bool>,
    pub page: Signal<DrawerPage>,
    owner: Signal<
        Option<(
            crate::features::session::OwnerIdentity,
            crate::features::chat_sessions::EditorOwner,
        )>,
    >,
}
impl Compact {
    pub fn current(self, app: Signal<AppState>) -> bool {
        self.owner.peek().as_ref().is_some_and(|(identity, owner)| {
            app.try_peek().is_ok_and(|s| {
                s.auth.owner_identity().as_ref() == Some(identity)
                    && crate::features::chat_sessions::active_owner(&s) == Some(*owner)
            })
        })
    }
    pub fn show(mut self, app: Signal<AppState>, page: DrawerPage) {
        let state = app.peek();
        let (Some(identity), Some(owner)) = (
            state.auth.owner_identity(),
            crate::features::chat_sessions::active_owner(&state),
        ) else {
            return;
        };
        self.owner.set(Some((identity, owner)));
        self.page.set(page);
        self.open.set(true);
        crate::primitives::focus::request("mobile-composer-drawer");
    }
}
pub(crate) fn provide() -> Compact {
    Compact {
        open: use_signal(|| false),
        page: use_signal(|| DrawerPage::Actions),
        owner: use_signal(|| None),
    }
}

#[component]
pub(super) fn Trigger(mut controls: Compact, app: Signal<AppState>) -> Element {
    rsx! {
        Button { id: "compact-composer-trigger", r#type: "button",
            class: "composer-add min-h-[max(44px,calc(44px/var(--ui-scale,1)))] min-w-[max(44px,calc(44px/var(--ui-scale,1)))] hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent",
            aria_label: "Model and project", aria_haspopup: "dialog", aria_expanded: (controls.open)(),
            disabled: app.read().chat.loading_chat,
            onclick: move |_| controls.show(app, DrawerPage::Actions),
            crate::components::shared::icons::IconPlus {}
        }
    }
}

#[component]
pub(super) fn Access(mut controls: Compact, app: Signal<AppState>) -> Element {
    let store = try_use_context::<crate::features::conversations::composer::access::Store>();
    let snapshot = app.read();
    let Some(label) = store.and_then(|store| store.trigger_label(&snapshot)) else {
        return VNode::empty();
    };
    rsx! {
        Button { r#type: "button",
            class: "inline-flex min-h-[max(44px,calc(44px/var(--ui-scale,1)))] min-w-0 items-center gap-1 rounded-md border-0 bg-transparent px-1.5 text-xs text-kanto-secondary hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent",
            aria_label: format!("Access: {label}"), aria_haspopup: "dialog", disabled: snapshot.chat.loading_chat,
            onclick: move |_| controls.show(app, DrawerPage::Access),
            span { class: "min-w-0 truncate", "{label}" }
            crate::components::shared::icons::IconChevronDown {}
        }
    }
}

#[component]
pub(crate) fn Sheet(app: Signal<AppState>, mut controls: Compact, compact: bool) -> Element {
    let sheet_height = use_signal(|| None::<(DrawerPage, f64)>);
    let actions_height = use_signal(|| 378.0_f64);
    let focus = use_hook(crate::primitives::focus::current);
    let branch =
        use_hook(|| try_consume_context::<crate::primitives::focus::Branch>().unwrap_or_default());
    let mut drag = use_signal(|| None::<(i32, f64)>);
    let mut displacement = use_signal(|| 0.0_f64);
    let appearance = try_use_context::<crate::features::appearance::Appearance>();
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
    use_effect(use_reactive!(|compact| {
        let state = app.read();
        if !compact
            || !controls.current(app)
            || state.ui.active_modal.is_some()
            || state.ui.sidebar_open
            || state.chat.loading_chat
        {
            controls.open.set(false);
        }
    }));
    // Return only to this trigger; the focus owner checks Settings/scope/modal
    // inertness rather than focusing whichever chat happens to be selected.
    let close = use_callback(move |()| {
        controls.open.set(false);
        drag.set(None);
        displacement.set(0.0);
        if controls.current(app) {
            crate::primitives::focus::request("compact-composer-trigger");
        }
    });
    let shown =
        compact && (controls.open)() && controls.current(app) && focus.branch_active(&branch);
    let height = page_height((controls.page)(), actions_height(), sheet_height());
    rsx! {
        style { {include_str!("compact.css")} }
        Div { class: "retained-compact-composer-sheet fixed inset-x-0 top-0 h-[var(--kanto-viewport-height,100dvh)] z-[3200]",
            "data-open": shown.to_string(), "data-reduced": reduced.to_string(),
            "data-tracking": drag().is_some().to_string(),
            style: "--compact-sheet-height:{height}px;--compact-sheet-drag:{displacement}px",
            inert: (!shown).then_some(""), aria_hidden: (!shown).to_string(),
            onpointermove: move |event: PointerEvent| {
                let current_drag = *drag.peek();
                if let Some((id, start)) = current_drag {
                    if !shown || !controls.current(app) { drag.set(None); displacement.set(0.0); return; }
                    if id == event.pointer_id() {
                        displacement.set((event.client_coordinates().y / scale - start).max(0.0));
                        event.prevent_default(); event.stop_propagation();
                    }
                }
            },
            onpointerup: move |event: PointerEvent| {
                if drag.peek().is_some_and(|(id, _)| id == event.pointer_id()) {
                    let dismiss = shown && controls.current(app) && *displacement.peek() >= 64.0;
                    drag.set(None); displacement.set(0.0);
                    if dismiss { close.call(()); }
                }
            },
            onpointercancel: move |_| { drag.set(None); displacement.set(0.0); },
            onpointerleave: move |_| { drag.set(None); displacement.set(0.0); },
            ComposerDrawer { app, open: shown, page: controls.page, sheet_height, actions_height,
                on_close: move |_| close.call(()) }
            Div { class: "compact-sheet-handle absolute inset-x-0 bottom-0 z-[3220] h-7 [touch-action:none]",
                style: "bottom:calc(min(var(--compact-sheet-height),var(--kanto-viewport-height,100dvh)*.82) - 28px - var(--compact-sheet-drag))",
                hidden: !shown, aria_hidden: "true",
                onpointerdown: move |event: PointerEvent| {
                    if !event.is_primary() || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                    drag.set(Some((event.pointer_id(), event.client_coordinates().y / scale)));
                    event.stop_propagation();
                },
            }
        }
    }
}

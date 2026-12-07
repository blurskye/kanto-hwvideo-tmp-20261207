//! Explicit local discard, hosted above workspace clipping/transforms.
use super::store::EditorStore;
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Section},
};
use dioxus::prelude::*;

#[component]
pub(crate) fn DiscardHost(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    suspended: bool,
    phone: bool,
) -> Element {
    let form = store.read().discard.clone();
    let shown = !suspended
        && form.as_ref().is_some_and(|f| {
            let state = app.read();
            crate::features::chat_sessions::active_owner(&state) == f.scope.retained_owner
                && state.auth.owner_identity().as_ref() == Some(&f.scope.binding)
        });
    crate::features::back::use_back_handler(move || {
        if !shown {
            return false;
        }
        store.write().discard = None;
        true
    });
    // Closing clears the form; keep it on screen while the dialog leaves.
    let Some(form) = crate::primitives::motion::use_retained(form.filter(|_| shown)) else {
        return rsx! {};
    };
    let current = form.scope.current(&app.read())
        && store.read().documents.get(form.index).is_some_and(|d| {
            d.buffer.revision() == form.revision
                && !d.buffer.composing()
                && d.pending_save.is_none()
                && d.pending_inspect.is_none()
        });
    rsx! {
        crate::primitives::motion::Presented { open: shown,
        Div { class: if phone { "fixed inset-0 z-[7300] grid items-end justify-items-center" } else { "fixed inset-0 z-[7300] grid place-items-center p-4" },
            style: "height:var(--kanto-viewport-height,calc(100dvh / var(--ui-scale,1)));",
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Escape && !event.is_composing() {
                    event.prevent_default(); event.stop_propagation(); store.write().discard = None;
                }
            },
            Button { class: "absolute inset-0 bg-black/20", aria_hidden: "true", tabindex: "-1",
                onclick: move |_| { store.write().discard = None; } }
            Section { class: "relative flex w-full max-w-[440px] flex-col gap-3 rounded-2xl border border-kanto-border bg-kanto-panel p-4 text-sm text-kanto-primary",
                style: "max-height:calc(var(--kanto-viewport-height,100dvh) - 24px);overflow:auto;",
                role: "dialog", aria_modal: "true", aria_label: "Discard local editor changes",
                h2 { class: "font-medium", if form.close { "Close and discard edits?" } else { "Discard local edits?" } }
                p { class: "break-all", "{form.path}" }
                p { class: "text-kanto-secondary", if form.close { "The file closes at its last saved version. Undo still works if you reopen it." } else { "Go back to the last saved version? Undo still works." } }
                if !current { p { role: "alert", "The text changed. Review again." } }
                Div { class: "flex justify-end gap-2",
                    Button { r#type: "button", class: "min-h-11 px-3", autofocus: true,
                        onclick: move |_| { store.write().discard = None; }, "Cancel" }
                    Button { r#type: "button", class: "min-h-11 px-3 text-kanto-danger", disabled: !current,
                        onclick: move |_| {
                            if !form.scope.current(&app.peek()) { return; }
                            let mut state = store.write();
                            if state.discard(&form.scope, form.index, form.revision) {
                                let retired = if form.close {
                                    state.close_document(&form.scope, form.index)
                                } else {
                                    None
                                };
                                state.discard = None;
                                drop(state);
                                if let Some(version) = retired {
                                    super::language::close_server_copy(app, version);
                                }
                            } else { crate::features::notice::show(app, "Couldn't discard. Newer edits were kept."); }
                        }, if form.close { "Discard and close" } else { "Discard this buffer" } }
                }
            }
        }
        }
    }
}

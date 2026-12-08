//! Root-layer, focus-owned revision comparison. No automatic form LWW.
use super::*;
use crate::primitives::controls::{Div, Section};

#[component]
pub(super) fn PoolConflictDialog(
    mut state: Signal<State>,
    remote: PoolView,
    editor_key: String,
) -> Element {
    let Some(editor) = state.read().editors.get(&editor_key).cloned() else {
        return rsx! {};
    };
    let key = editor_key;
    let local = serde_json::to_string_pretty(&editor.draft)
        .unwrap_or_else(|_| "Couldn't show your version".into());
    let saved = serde_json::to_string_pretty(&remote.configuration)
        .unwrap_or_else(|_| "Couldn't show the saved version".into());
    let can_replace = editor.source.current()
        && editor
            .base
            .as_ref()
            .map_or(editor.draft.slug == remote.configuration.slug, |p| {
                p.id == remote.id
            });
    crate::features::back::use_back_handler(move || {
        let open = state.peek().conflict.is_some();
        if open {
            state.with_mut(|s| s.conflict = None);
        }
        open
    });
    rsx! {
        Div { class: "fixed inset-0 z-[5000] grid place-items-center bg-[var(--kanto-scrim)] p-4", role: "presentation",
            onclick: move |_| state.with_mut(|s| s.conflict = None),
            onkeydown: move |event: KeyboardEvent| { if event.key() == Key::Escape && !event.is_composing() { event.prevent_default(); event.stop_propagation(); state.with_mut(|s| s.conflict = None); } },
            Section { class: "kanto-dialog pool-conflict", role: "dialog", aria_modal: "true", aria_labelledby: "pool-conflict-title",
                onclick: move |event: MouseEvent| event.stop_propagation(),
                h2 { id: "pool-conflict-title", "Review changed pool: {editor.draft.label}" }
                p { "Your draft wasn't overwritten. Choose the saved version to discard it." }
                Div { class: "pool-conflict-columns",
                    Section { h3 { "Your draft" } pre { "{local}" } }
                    Section { h3 { "Saved version {remote.revision}" } pre { "{saved}" } }
                }
                p { "Keep editing to continue with your draft." }
                Div { class: "pool-actions",
                    Button { autofocus: true, onclick: move |_| state.with_mut(|s| s.conflict = None), "Keep editing" }
                    Button { disabled: !can_replace, onclick: { let remote = remote.clone(); let key = key.clone(); move |_| state.with_mut(|s| {
                        let Some(editor) = s.editors.get_mut(&key).filter(|e| e.source.current()
                            && e.base.as_ref().map_or(e.draft.slug == remote.configuration.slug, |p| p.id == remote.id)) else { return; };
                        editor.base = Some(remote.clone()); editor.draft = remote.configuration.clone(); editor.activity.edited(); editor.rekey();
                        s.conflict = None; s.conflict_key = None; s.error = None; s.unconfirmed = false;
                        s.publish(remote.clone());
                        s.prune_closed_editors();
                    }) },  "Use saved version; discard this draft" }
                }
            }
        }
    }
}

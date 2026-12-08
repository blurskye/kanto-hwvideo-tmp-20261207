//! The hover and completion popups. They show what the language server answered for the
//! pointer or the caret, and they close when the text moves on.
use super::super::store::{EditorScope, EditorStore};
use super::controller;
use crate::{features::appearance::Appearance, models::AppState, primitives::controls::Div};
use dioxus::prelude::*;
use std::rc::Rc;

/// Where the pointer rests. A hover shows by the pointer, and only for the character it names.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::features::projects::editor) struct Pointer {
    pub at: usize,
    pub x: f64,
    pub y: f64,
}

/// The server's text for the character under the pointer.
#[component]
pub(in crate::features::projects::editor) fn HoverPopup(
    x: f64,
    y: f64,
    model: Signal<Option<Rc<MountedData>>>,
    contents: Vec<String>,
) -> Element {
    let mut placement = use_signal(|| None);
    let scale = try_consume_context::<Appearance>().map_or(1.0, |a| (a.scale)());
    use_effect(use_reactive((&x, &y, &scale), move |(x, y, scale)| {
        let Some(model) = model() else {
            return;
        };
        spawn(async move {
            if let Ok(rect) = model.get_client_rect().await {
                let local_x = (x - rect.origin.x) / scale;
                let local_y = (y - rect.origin.y) / scale;
                let above = y - rect.origin.y > rect.size.height / 2.0;
                placement.set(Some((local_x, local_y, above)));
            }
        });
    }));
    let Some((x, y, above)) = placement() else {
        return rsx! {};
    };
    rsx! {
        Div { class: "kanto-editor-hover", role: "tooltip", "data-above": above.to_string(),
            style: "--hover-x:{x}px;--hover-y:{y}px;",
            for (i, text) in contents.into_iter().enumerate() { pre { key: "{i}", "{text}" } }
        }
    }
}

/// The completions for the caret, listed under its line. Picking one inserts it.
#[component]
pub(in crate::features::projects::editor) fn CompletionList(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
    top: f64,
    left: String,
) -> Element {
    let Some(completion) = store
        .read()
        .documents
        .get(index)
        .and_then(|d| d.language.completion.clone())
    else {
        return rsx! {};
    };
    let selected = completion.selected;
    rsx! {
        ul { class: "kanto-editor-completions", role: "listbox", aria_label: "Completions", style: "top:{top}px;left:{left};",
            for (i, item) in completion.items.into_iter().enumerate() {
                li { key: "{i}", role: "option", aria_selected: (i == selected).to_string(),
                    // The text keeps focus; a pick happens on click.
                    onmousedown: move |e: MouseEvent| e.prevent_default(),
                    onclick: { let scope = scope.clone(); move |_| controller::accept_completion(app, store, &scope, index, Some(i)) },
                    span { class: "kanto-editor-completion-label", "{item.label}" }
                    if let Some(detail) = item.detail { span { class: "kanto-editor-completion-detail", "{detail}" } }
                }
            }
        }
    }
}

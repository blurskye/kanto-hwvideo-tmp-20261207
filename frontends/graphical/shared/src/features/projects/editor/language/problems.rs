//! The Problems list: the diagnostics the server reported for the open file.
use super::super::store::{EditorScope, EditorStore};
use super::{controller, presentation::severity_name};
use crate::{models::AppState, primitives::controls::Button};
use dioxus::prelude::*;

#[component]
pub(in crate::features::projects::editor) fn ProblemsList(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
) -> Element {
    let rows: Vec<_> = {
        let state = store.read();
        let Some(d) = state.documents.get(index) else {
            return rsx! {};
        };
        d.language
            .diagnostics
            .iter()
            .enumerate()
            .map(|(i, problem)| {
                let (line, column) = d.buffer.position(problem.range.start as usize);
                (i, problem.clone(), line + 1, column + 1)
            })
            .collect()
    };
    if rows.is_empty() {
        return rsx! { p { class: "kanto-editor-problems-empty", role: "status", "No problems in this file." } };
    }
    rsx! {
        ul { class: "kanto-editor-problems", aria_label: "Problems",
            for (i, problem, line, column) in rows {
                li { key: "{i}",
                    Button { r#type: "button", class: "kanto-editor-problem",
                        onclick: { let scope = scope.clone(); let range = problem.range; move |_| controller::reveal(app, store, &scope, index, range) },
                        span { class: "kanto-editor-problem-severity", "data-severity": severity_name(problem.severity), "{severity_name(problem.severity)}" }
                        span { class: "kanto-editor-problem-message", "{problem.message}" }
                        span { class: "kanto-editor-problem-where", "Ln {line}, Col {column}" }
                    }
                }
            }
        }
    }
}

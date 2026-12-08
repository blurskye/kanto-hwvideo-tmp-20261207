//! Quick file selection across the project, reusing the Explorer's paged listings.
use super::{controller, explorer, file_tab_id, EditorScope, EditorStore};
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Input},
};
use dioxus::prelude::*;
use kanto_contracts::projects::editor::FileTarget;
use std::collections::BTreeSet;

const MAX_MATCHES: usize = 100;

fn matching(paths: Vec<String>, query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    let mut matches = BTreeSet::new();
    for path in paths {
        let lower = path.to_lowercase();
        if lower.contains(&query) {
            let prefix = lower
                .rsplit('/')
                .next()
                .unwrap_or(&lower)
                .starts_with(&query);
            matches.insert((!prefix, path));
            if matches.len() > MAX_MATCHES {
                matches.pop_last();
            }
        }
    }
    matches.into_iter().map(|(_, path)| path).collect()
}

#[component]
pub(super) fn QuickOpen(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    selected: Option<usize>,
    active: bool,
    on_close: EventHandler<()>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut cursor = use_signal(|| None::<String>);
    let next = (!query.read().trim().is_empty())
        .then(|| {
            store.read().view(&scope).map_or_else(
                || Some((String::new(), None)),
                |workspace| workspace.explorer.search_load(),
            )
        })
        .flatten();
    use_effect(use_reactive!(|active, next, scope| {
        if active {
            if let Some((path, cursor)) = next {
                explorer::list(app, store, scope, path, cursor);
            }
        }
    }));
    // Only re-rank once the file paths or the query change, not on buffer edits.
    let files = use_memo(use_reactive!(|scope| {
        let state = store.read();
        let resource = scope.resource();
        let mut paths = state
            .view(&scope)
            .map(|workspace| workspace.explorer.files())
            .unwrap_or_default();
        paths.extend(
            state
                .documents
                .iter()
                .filter(|document| document.resource == resource && !document.closed)
                .map(|document| document.buffer.target.path.clone()),
        );
        paths
    }));
    let matches = use_memo(move || matching(files(), &query.read()));
    let state = store.read();
    let workspace = state.view(&scope);
    let loading = workspace.is_none_or(|workspace| workspace.explorer.searching());
    let limited = workspace.is_some_and(|workspace| workspace.explorer.search_limited());
    let problems = workspace
        .map(|workspace| workspace.explorer.search_problems())
        .unwrap_or_default();
    let input = query();
    let mut paths = matches();
    let choice = cursor();
    let partial = loading || limited || !problems.is_empty();
    let typed_path = if partial || choice.as_deref() == Some(input.trim()) {
        let target = FileTarget {
            project_directory_id: scope.project_directory_id.clone(),
            path: input.trim().to_owned(),
        };
        (target.valid() && !paths.contains(&target.path)).then_some(target.path)
    } else {
        None
    };
    // A partial inventory can miss the typed path, but found files take priority.
    paths.extend(typed_path.iter().cloned());
    let selected_row = choice
        .and_then(|choice| paths.iter().position(|path| path == &choice))
        .unwrap_or(0);
    let key_paths = paths.clone();
    let key_scope = scope.clone();
    let restore_scope = scope.clone();
    let close = move || {
        on_close.call(());
        if let Some(index) = selected {
            crate::primitives::focus::current().request(&file_tab_id(&restore_scope, index));
        }
    };
    let key_close = close.clone();
    let backdrop_close = close.clone();
    let list = format!(
        "editor-quick-{}-{}",
        scope.retained_owner.unwrap_or(0),
        scope.view
    );
    drop(state);
    rsx! {
        Button { class: "kanto-quick-backdrop", r#type: "button", tabindex: "-1", aria_label: "Close go to file", onclick: move |_| backdrop_close() }
        Div { class: "kanto-quick-open",
            Input { class: "kanto-quick-field", role: "combobox", aria_expanded: "true", aria_controls: list.clone(), aria_autocomplete: "list",
                aria_activedescendant: (!paths.is_empty()).then(|| format!("{list}-{selected_row}")),
                aria_label: "Go to file", placeholder: "Go to file…", autocomplete: "off", spellcheck: "false", value: input,
                onmounted: move |event: MountedEvent| { spawn(async move { let _ = event.data().set_focus(true).await; }); },
                oninput: move |event: FormEvent| { query.set(event.value()); cursor.set(None); },
                onkeydown: move |event: KeyboardEvent| {
                    if event.is_composing() || !active { return; }
                    match event.key() {
                        Key::Escape => key_close(),
                        Key::ArrowDown => {
                            let next = (selected_row + 1).min(key_paths.len().saturating_sub(1));
                            cursor.set(key_paths.get(next).cloned());
                        }
                        Key::ArrowUp => cursor.set(key_paths.get(selected_row.saturating_sub(1)).cloned()),
                        Key::Enter => {
                            let path = key_paths.get(selected_row).cloned().unwrap_or_else(|| query.peek().trim().to_owned());
                            if !path.is_empty() && controller::open_path(app, store, key_scope.clone(), path) {
                                key_close();
                            }
                        }
                        _ => return,
                    }
                    event.prevent_default(); event.stop_propagation();
                },
            }
            Div { class: "kanto-quick-list", id: list.clone(), role: "listbox", aria_label: "Matching files",
                for (index, path) in paths.iter().enumerate() {
                    {
                        let typed = typed_path.as_ref() == Some(path);
                        let path = path.clone();
                        let open_path = path.clone();
                        let hover_path = path.clone();
                        let scope = scope.clone();
                        let close = close.clone();
                        rsx! {
                            button { key: "{path}", id: "{list}-{index}", class: "kanto-quick-item", r#type: "button", role: "option", tabindex: "-1",
                                aria_selected: (index == selected_row).to_string(),
                                onmouseenter: move |_| cursor.set(Some(hover_path.clone())),
                                onmousedown: move |event| event.prevent_default(),
                                onclick: move |_| {
                                    if active && controller::open_path(app, store, scope.clone(), open_path.clone()) { close(); }
                                },
                                crate::components::shared::icons::MatchIcon { name: "file" }
                                if typed {
                                    span { class: "kanto-quick-name", "Open path" }
                                    span { class: "kanto-quick-path", "{path}" }
                                } else {
                                    span { class: "kanto-quick-name", "{super::file_name(&path)}" }
                                    if path.contains('/') { span { class: "kanto-quick-path", "{path}" } }
                                }
                            }
                        }
                    }
                }
                if loading { crate::components::shared::loading::Loading { label: "Searching project files" } }
                else if paths.is_empty() && !partial { p { class: "kanto-quick-empty", role: "status", "No matching files." } }
                if partial { p { class: "kanto-quick-empty", role: "status", "Only part of this project was searched." } }
                for (path, error) in problems {
                    { let scope = scope.clone(); rsx! {
                        p { class: "kanto-editor-error", role: "alert", "{path}: {error}" }
                        Button { r#type: "button", class: "kanto-quick-item", onclick: move |_| explorer::list(app, store, scope.clone(), path.clone(), None), "Retry folder" }
                    } }
                }
            }
            if limited { p { class: "kanto-quick-empty", "Search limit reached. Enter a file path or browse Explorer." } }
            small { class: "kanto-quick-hint", "↑↓ to navigate · Enter to open · Esc to close" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching_deduplicates_paths_and_prefers_file_name_prefixes() {
        let paths = vec!["src/main.rs", "main/test.rs", "src/main.rs", "README.md"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(matching(paths, "MAIN"), ["src/main.rs", "main/test.rs"]);
        assert!(matching(vec!["src/main.rs".into()], "missing").is_empty());
    }
}

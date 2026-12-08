//! Retained Rust-owned project editor. The OS text receiver is not the model.
use kanto_frontend_shared::editor as buffer;
mod controller;
mod custody;
mod discard;
mod explorer;
mod history;
mod input;
mod language;
mod layout;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
mod projection;
mod quick_open;
mod store;
mod surface;
mod tabs;
#[cfg(test)]
mod tests;
pub(crate) use discard::DiscardHost;
use kanto_frontend_shared::editor::link::EditorLink;
pub(crate) use store::{EditorScope, EditorStore};
pub(crate) use tabs::EditorTabs;

use crate::{
    components::shared::icons::LineIcon,
    models::AppState,
    primitives::controls::{Aside, Button, Div},
};
use dioxus::prelude::*;
use explorer::Row;
use kanto_contracts::projects::language::LanguageOperation;

/// The project editor, laid out like the design mock: file tabs over the code, a
/// status row under it, and the History / Explorer side panel on the right. Keep
/// `store` above workspace tabs/Settings. Hidden panes do not reload buffers.
#[component]
pub(crate) fn EditorPane(
    app: Signal<AppState>,
    scope: Option<EditorScope>,
    store: Signal<EditorStore>,
    active: bool,
    #[props(default)] phone: bool,
    /// Phone: the top bar's back button.
    #[props(default)]
    on_back: Option<EventHandler<()>>,
) -> Element {
    // Authority loss may temporarily remove the caller's current context. Keep
    // the SAME native receiver below; only fresh scope + verification can
    // expose it. This retained address is custody, never read/effect authority.
    let retained = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<EditorScope>)));
    // A width the viewer dragged the side panel to, remembered per viewer. Until
    // then the panel takes the mock's share of the pane.
    let mut side_width = use_signal(|| None::<f64>);
    let mut measured_side = use_signal(|| 0.0_f64);
    let mut resize = use_signal(|| None::<Resize>);
    // Wide panes show the side panel until it is closed; narrow ones (600px and
    // under) show it on demand, or while no file is open.
    let mut pane_width = use_signal(|| 0.0_f64);
    let mut tree_closed = use_signal(|| false);
    let mut tree_open = use_signal(|| false);
    let mut history = use_signal(|| false);
    let mut go_to_file = use_signal(|| false);
    let mut files_sheet = use_signal(|| false);
    // Markdown files open on their preview; Source is chosen per file.
    let mut sources = use_signal(std::collections::HashSet::<String>::new);
    use_future(move || async move {
        if let Some(width) = layout::load().await {
            if let Ok(mut current) = side_width.try_write() {
                *current = Some(width);
            }
        }
    });
    if let Some(scope) = &scope {
        *retained.borrow_mut() = Some(scope.clone());
    }
    let panel_keys = crate::features::workspace::panel_keys::use_listener();
    let verified = crate::features::workspace::use_verified_source(
        app,
        active && scope.as_ref().is_some_and(|s| s.current(&app.read())),
    );
    let fresh = scope.is_some();
    let Some(scope) = scope.or_else(|| retained.borrow().clone()) else {
        return rsx! { Div { class: "kanto-editor-notice", role: "status", "Choose a project to open files." } };
    };
    // Keep the actual receiver/model mounted while private projections are
    // unverified. Neither a cached label nor a hidden DOM node is read authority.
    let exposed = fresh && verified.is_some() && scope.current(&app.read());
    let current = active && exposed;
    let snapshot = store.read();
    let workspace = snapshot.view(&scope);
    let selected = workspace.and_then(|w| w.selected);
    let composing = selected.is_some_and(|i| snapshot.documents[i].buffer.composing());
    let tabs: Vec<(usize, String, String, bool)> = snapshot
        .open_files(&scope)
        .into_iter()
        .filter_map(|i| snapshot.documents.get(i).map(|d| (i, d)))
        .map(|(i, d)| {
            let path = if exposed {
                d.buffer.target.path.clone()
            } else {
                String::new()
            };
            (i, file_name(&path), path, exposed && d.buffer.dirty())
        })
        .collect();
    let selected_path = selected
        .filter(|_| exposed)
        .map(|i| snapshot.documents[i].buffer.target.path.clone());
    drop(snapshot);
    let blocked = !current || composing;
    let narrow = phone || (pane_width() > 0.0 && pane_width() <= NARROW_PANE);
    let show_tree = if narrow {
        tree_open() || selected_path.is_none()
    } else {
        !tree_closed()
    };
    let markdown = selected_path.as_deref().is_some_and(is_markdown);
    let preview = markdown
        && selected_path
            .as_ref()
            .is_some_and(|path| !sources.read().contains(path));
    let tab_order: Vec<usize> = tabs.iter().map(|(index, ..)| *index).collect();
    let title = selected_path
        .as_deref()
        .map(file_name)
        .unwrap_or_else(|| "Editor".into());
    let side_style = side_width()
        .filter(|_| !narrow)
        .map(|width| format!("--editor-side-width:{width}px"));
    let (min, max) = (layout::MIN_WIDTH, layout::MAX_WIDTH);
    let now = side_width().unwrap_or(measured_side());
    // Leader then E, O, [, ] or X on the editor tab the panel shows, with the
    // same rules as the Files button, Go to file and the file tabs.
    if current {
        let scope = scope.clone();
        let order = tab_order.clone();
        let files_ready = !composing && !(narrow && selected_path.is_none());
        panel_keys.listen(move |key| {
            use crate::features::workspace::panel_keys::PanelKey;
            let (mut tree_open, mut tree_closed, mut go_to_file) =
                (tree_open, tree_closed, go_to_file);
            match key {
                PanelKey::Files if files_ready => {
                    if narrow {
                        tree_open.toggle();
                    } else {
                        tree_closed.toggle();
                    }
                }
                PanelKey::GoToFile if !blocked => go_to_file.set(true),
                PanelKey::PreviousFile | PanelKey::NextFile if !blocked => {
                    let Some(at) =
                        selected.and_then(|index| order.iter().position(|i| *i == index))
                    else {
                        return;
                    };
                    let next = if key == PanelKey::PreviousFile {
                        (at + order.len() - 1) % order.len()
                    } else {
                        (at + 1) % order.len()
                    };
                    controller::select(app, store, &scope, order[next]);
                }
                PanelKey::CloseFile if !blocked => {
                    if let Some(index) = selected {
                        controller::request_close(app, store, scope.clone(), index);
                    }
                }
                _ => {}
            }
        });
    }
    rsx! {
        style { dangerous_inner_html: include_str!("editor/editor.css") }
        if phone { style { dangerous_inner_html: include_str!("editor/phone.css") } }
        Div { class: "kanto-source-editor", "data-phone": phone.to_string(), "inert": (!current).then_some("true"), aria_label: "Project editor",
            onresize: move |event: ResizeEvent| {
                if let Ok(size) = event.data().get_border_box_size() {
                    if (size.width - *pane_width.peek()).abs() > 0.5 { pane_width.set(size.width); }
                }
            },
            // Ctrl/Cmd+S saves the selected file wherever focus is in the editor, and
            // Ctrl/Cmd+P goes to a file. The text receiver handles Save first.
            onkeydown: { let scope = scope.clone(); move |event: KeyboardEvent| {
                let modifiers = event.modifiers();
                let command = modifiers.intersects(Modifiers::CONTROL | Modifiers::META)
                    && !modifiers.contains(Modifiers::ALT)
                    && !event.is_composing();
                let key = |name: &str| matches!(event.key(), Key::Character(ref key) if key.eq_ignore_ascii_case(name));
                if let (true, Some(index)) = (command && key("s"), selected) {
                    event.prevent_default();
                    controller::save(app, store, scope.clone(), index);
                }
                if command && key("p") {
                    event.prevent_default(); event.stop_propagation();
                    go_to_file.set(true);
                }
            } },
            if scope.checkout_id.is_some() {
                p { class: "kanto-editor-error", role: "status", "Files aren't available for this checkout." }
            } else if !exposed {
                p { class: "kanto-editor-feedback", role: "status", "Editor contents are hidden until you sign in again. Your text and Undo history were kept." }
            }
            Div { class: "kanto-editor-layout", "data-tree": if show_tree { "open" } else { "closed" }, "data-narrow": narrow.to_string(), style: side_style,
                onpointermove: move |event: PointerEvent| {
                    if let Some(drag) = resize() {
                        let delta = event.client_coordinates().x - drag.start_x;
                        side_width.set(Some(layout::clamp(drag.start_width - delta)));
                    }
                },
                onpointerup: move |_| end_resize(resize, side_width),
                onpointercancel: move |_| end_resize(resize, side_width),
                onpointerleave: move |_| end_resize(resize, side_width),
                Div { class: "kanto-editor-main",
                    if phone {
                        header { class: "phone-tool-top kanto-editor-phonebar",
                            if let Some(on_back) = on_back {
                                Button { r#type: "button", class: "kanto-editor-phonebar-icon", aria_label: "Back to chat", onclick: move |_| on_back.call(()),
                                    LineIcon { size: 20, path { d: "m12 19-7-7 7-7" } path { d: "M19 12H5" } }
                                }
                            }
                            h2 { title: selected_path.clone(), "{title}" }
                            Button { r#type: "button", class: "kanto-editor-phonebar-icon", aria_label: "Files", aria_haspopup: "dialog", disabled: !current || composing,
                                onclick: move |_| files_sheet.set(true),
                                FolderTreeIcon { size: 20 }
                            }
                        }
                    } else {
                        Div { class: "kanto-editor-tabbar", "data-focus-region": "true", "data-focus-entry": "selected",
                            Div { class: "kanto-editor-file-tabs", role: "tablist", aria_label: "Open files",
                                for (index, label, path, dirty) in tabs.clone() {
                                    {
                                        let is_selected = selected == Some(index);
                                        let order = tab_order.clone();
                                        rsx! {
                                            Div { key: "{index}", class: if is_selected { "kanto-editor-file-tab active" } else { "kanto-editor-file-tab" }, role: "presentation",
                                                Button { id: file_tab_id(&scope, index), r#type: "button", role: "tab", class: "kanto-editor-file-tab-main",
                                                    aria_selected: is_selected.to_string(), tabindex: if is_selected { "0" } else { "-1" }, title: "{path}", disabled: blocked,
                                                    onclick: { let scope = scope.clone(); move |_| controller::select(app, store, &scope, index) },
                                                    onmousedown: { let scope = scope.clone(); move |event: MouseEvent| {
                                                        if event.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                                            event.prevent_default();
                                                            controller::request_close(app, store, scope.clone(), index);
                                                        }
                                                    } },
                                                    onkeydown: { let scope = scope.clone(); move |event: KeyboardEvent| {
                                                        if event.is_composing() || event.modifiers().intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT) { return; }
                                                        let at = order.iter().position(|i| *i == index).unwrap_or(0);
                                                        let next = match event.key() {
                                                            Key::ArrowRight => at.saturating_add(1).min(order.len().saturating_sub(1)),
                                                            Key::ArrowLeft => at.saturating_sub(1),
                                                            Key::Home => 0,
                                                            Key::End => order.len().saturating_sub(1),
                                                            Key::Delete => {
                                                                event.prevent_default(); event.stop_propagation();
                                                                controller::request_close(app, store, scope.clone(), index);
                                                                return;
                                                            }
                                                            _ => return,
                                                        };
                                                        event.prevent_default(); event.stop_propagation();
                                                        if let Some(target) = order.get(next).copied() {
                                                            controller::select(app, store, &scope, target);
                                                            crate::primitives::focus::current().request(&file_tab_id(&scope, target));
                                                        }
                                                    } },
                                                    span { class: "kanto-editor-file-tab-icon", style: "color:{file_tint(&path)}", FileIcon { path: path.clone(), size: 14 } }
                                                    span { class: "kanto-editor-file-tab-name", "{label}" }
                                                    if dirty { span { class: "kanto-modified-dot", role: "img", aria_label: "Unsaved changes" } }
                                                }
                                                Button { r#type: "button", class: "kanto-editor-file-tab-close", tabindex: "-1", aria_label: "Close {label}", title: "Close {label}", disabled: blocked,
                                                    onclick: { let scope = scope.clone(); move |_| controller::request_close(app, store, scope.clone(), index) },
                                                    LineIcon { size: 12, stroke: 1.8, path { d: "M18 6 6 18" } path { d: "m6 6 12 12" } }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            Button { r#type: "button", class: "kanto-editor-icon kanto-editor-files-toggle", aria_label: "Files", title: "Files",
                                aria_expanded: show_tree.to_string(), aria_pressed: show_tree.to_string(),
                                disabled: !current || composing || (narrow && selected_path.is_none()),
                                onclick: move |_| { if narrow { tree_open.toggle(); } else { tree_closed.toggle(); } },
                                FolderTreeIcon { size: 16 }
                            }
                        }
                    }
                    if let Some(index) = selected {
                        Div { class: "kanto-editor-code", "data-focus-region": "true", "data-focus-main": "true",
                            "data-focus-entry": (!preview).then_some("Source text input"),
                            if markdown && exposed {
                                Div { class: "kanto-editor-float",
                                    Div { class: "kanto-segmented", role: "group", aria_label: "View",
                                        Button { r#type: "button", aria_pressed: preview.to_string(), disabled: composing,
                                            onclick: { let path = selected_path.clone(); move |_| if let Some(path) = &path { sources.write().remove(path); } },
                                            "Preview" }
                                        Button { r#type: "button", aria_pressed: (!preview).to_string(), disabled: composing,
                                            onclick: { let path = selected_path.clone(); move |_| if let Some(path) = &path { sources.write().insert(path.clone()); } },
                                            "Source" }
                                    }
                                }
                            }
                            Div { class: "kanto-editor-source", hidden: preview,
                                surface::EditorSurface { key: "{index}", app, store, scope: scope.clone(), index, active: current && !preview, exposed }
                            }
                            if preview {
                                MarkdownPreview { store, index }
                            }
                            StatusRow { app, store, scope: scope.clone(), index, exposed, active: current, phone }
                        }
                    } else {
                        Div { class: "kanto-editor-empty", "data-focus-region": "true", "data-focus-main": "true",
                            p { class: "kanto-editor-empty-title", "No file open" }
                            Button { r#type: "button", class: "kanto-button", disabled: blocked, onclick: move |_| go_to_file.set(true), "Go to file…" }
                        }
                    }
                    if exposed && go_to_file() {
                        quick_open::QuickOpen { key: "{scope.view}:{scope.project_directory_id}", app, store, scope: scope.clone(), selected, active: current,
                            on_close: move |_| { go_to_file.set(false); tree_open.set(false); } }
                    }
                }
                if !narrow && show_tree {
                    Div { class: "kanto-editor-splitter", role: "separator", aria_orientation: "vertical", aria_label: "Resize side panel",
                        aria_valuemin: "{min}", aria_valuemax: "{max}", aria_valuenow: "{now}", tabindex: "0",
                        onpointerdown: move |event: PointerEvent| {
                            event.prevent_default();
                            let start = side_width.peek().unwrap_or(*measured_side.peek());
                            resize.set(Some(Resize { start_x: event.client_coordinates().x, start_width: start }));
                        },
                        onkeydown: move |event: KeyboardEvent| {
                            let step = match event.key() {
                                Key::ArrowLeft => 16.0,
                                Key::ArrowRight => -16.0,
                                _ => return,
                            };
                            event.prevent_default();
                            let next = layout::clamp(side_width.peek().unwrap_or(*measured_side.peek()) + step);
                            side_width.set(Some(next));
                            spawn(layout::save(next));
                        },
                    }
                }
                Aside { class: "kanto-editor-tree", aria_label: "Explorer", "data-focus-region": "true", "data-focus-entry": "selected",
                    onresize: move |event: ResizeEvent| {
                        if let Ok(size) = event.data().get_border_box_size() {
                            if size.width > 0.0 && (size.width - *measured_side.peek()).abs() > 0.5 { measured_side.set(size.width); }
                        }
                    },
                    Div { class: "kanto-explorer-head",
                        Div { class: "kanto-segmented", role: "group", aria_label: "Side panel",
                            Button { r#type: "button", aria_pressed: history().to_string(), onclick: move |_| history.set(true), "History" }
                            Button { r#type: "button", aria_pressed: (!history()).to_string(), onclick: move |_| history.set(false), "Explorer" }
                        }
                    }
                    if history() {
                        Div { class: "kanto-explorer-scroll",
                            history::History { app, scope: scope.clone(), active: current && show_tree }
                        }
                    } else {
                        ExplorerPane { app, store, scope: scope.clone(), exposed, active: current, blocked, selected: selected_path.clone(), go_to_file,
                            on_open: move |_| tree_open.set(false) }
                    }
                }
            }
        }
        if phone && files_sheet() {
            FilesSheet { app, store, scope: scope.clone(), tabs, selected, blocked,
                on_close: move |_| files_sheet.set(false),
                on_go_to_file: move |_| { files_sheet.set(false); go_to_file.set(true); } }
        }
    }
}

/// At this pane width and under, the side panel floats over the code on demand.
const NARROW_PANE: f64 = 600.0;

fn is_markdown(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(extension.as_deref(), Some("md" | "markdown" | "mdx"))
}

/// A Markdown file's preview, from the text in the editor (unsaved edits too).
#[component]
fn MarkdownPreview(store: Signal<EditorStore>, index: usize) -> Element {
    let content = store
        .read()
        .documents
        .get(index)
        .map(|d| d.buffer.source())
        .unwrap_or_default();
    rsx! {
        Div { class: "kanto-editor-preview", tabindex: "0", role: "region", aria_label: "Preview",
            crate::features::conversations::transcript::Markdown { content, class: "kanto-editor-preview-body" }
        }
    }
}

/// The row under the code: the path, Save while there are edits, the caret and
/// the language, which opens Code assistance.
#[component]
fn StatusRow(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
    exposed: bool,
    active: bool,
    phone: bool,
) -> Element {
    let mut menu = use_signal(|| false);
    let gate = crate::components::mobile::sheet::use_sheet_gate();
    let shown = exposed
        .then(|| {
            let state = store.read();
            state.documents.get(index).map(|d| {
                let (line, column) = d.buffer.position(d.buffer.selections()[0].head);
                (
                    d.buffer.target.path.clone(),
                    line + 1,
                    column + 1,
                    d.buffer.dirty(),
                    d.custody.is_some(),
                    d.pending_save.is_some(),
                    d.buffer.composing(),
                    language_name(buffer::language_id(&d.buffer.target.path)),
                )
            })
        })
        .flatten();
    let Some((path, line, column, dirty, held, saving, composing, language)) = shown else {
        return rsx! { Div { class: "kanto-editor-status" } };
    };
    let save_scope = scope.clone();
    rsx! {
        Div { class: "kanto-editor-status",
            if !phone { span { class: "kanto-editor-path", aria_label: "File path", title: "{path}", "{path}" } }
            if held { span { "Unconfirmed" } }
            else if saving { span { "Saving…" } }
            else if dirty {
                Button { r#type: "button", class: "kanto-button", disabled: composing || !active,
                    onclick: move |_| controller::save(app, store, save_scope.clone(), index), "Save" }
            }
            span { class: "grow" }
            span { class: "kanto-editor-cursor", "Ln {line}, Col {column}" }
            if phone {
                Button { r#type: "button", class: "kanto-editor-language-trigger", aria_haspopup: "dialog", onclick: move |_| menu.set(true), "{language}" }
            } else {
                if menu() {
                    Button { r#type: "button", class: "kanto-editor-language-backdrop", tabindex: "-1", aria_label: "Close code assistance",
                        onclick: move |_| menu.set(false) }
                }
                details { class: "kanto-editor-language", open: menu(),
                    onkeydown: move |event: KeyboardEvent| {
                        if event.key() == Key::Escape && menu() {
                            event.prevent_default(); event.stop_propagation(); menu.set(false);
                        }
                    },
                    summary { title: "Code assistance",
                        onclick: move |event: MouseEvent| { event.prevent_default(); menu.toggle(); },
                        "{language}" }
                    if menu() {
                        Div { class: "kanto-editor-language-body",
                            CodeAssistance { app, store, scope: scope.clone(), index, active, composing }
                        }
                    }
                }
            }
        }
        if phone && menu() {
            crate::components::mobile::sheet::Sheet { label: "{language}", gate, on_close: move |_| menu.set(false),
                h2 { class: "kanto-editor-sheet-title", "{language}" }
                CodeAssistance { app, store, scope: scope.clone(), index, active, composing }
            }
        }
    }
}

/// Code assistance for the open file: what its language server answers at the
/// caret, the problems it reported, and a way to end a request in flight.
#[component]
fn CodeAssistance(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
    active: bool,
    composing: bool,
) -> Element {
    let details = {
        let state = store.read();
        state.documents.get(index).map(|d| {
            let head = d.buffer.selections()[0].head;
            (
                head,
                d.language.selected_server.clone(),
                d.language.lsp.is_some() || d.language.queued.is_some(),
                d.language
                    .hover
                    .as_ref()
                    .filter(|hover| hover.at == head)
                    .map(|hover| hover.contents.join("\n\n")),
                d.language.completion.as_ref().map(|c| {
                    (
                        c.items.len(),
                        c.items
                            .iter()
                            .take(3)
                            .map(|i| i.label.clone())
                            .collect::<Vec<_>>(),
                    )
                }),
            )
        })
    };
    let Some((head, server, pending, hover, completion)) = details else {
        return rsx! {};
    };
    let can_request = active && !composing && !pending;
    let hover_scope = scope.clone();
    let completion_scope = scope.clone();
    let cancel_scope = scope.clone();
    rsx! {
        details { class: "kanto-editor-language-panel", open: true,
            summary { "Code assistance" }
            if let Some(server) = server { p { class: "kanto-editor-language-server", "{server}" } }
            Div { class: "kanto-editor-language-actions",
                Button { r#type: "button", class: "kanto-button", disabled: !can_request,
                    onclick: move |_| language::ask(app, store, &hover_scope, index, LanguageOperation::Hover { offset: head as u32 }),
                    "Hover at caret" }
                Button { r#type: "button", class: "kanto-button", disabled: !can_request,
                    onclick: move |_| language::ask(app, store, &completion_scope, index, LanguageOperation::Completion { offset: head as u32 }),
                    "Completion preview" }
                Button { r#type: "button", class: "kanto-button", disabled: !active || !pending,
                    onclick: move |_| language::cancel(app, store, &cancel_scope, index),
                    "Cancel request" }
            }
            if pending { p { role: "status", "Waiting…" } }
            if hover.is_some() || completion.is_some() {
                Div { class: "kanto-editor-language-result",
                    if let Some(hover) = hover { pre { "{hover}" } }
                    if let Some((count, labels)) = completion {
                        p { if count == 1 { "1 suggestion" } else { "{count} suggestions" } }
                        pre { {labels.join("\n")} }
                    }
                }
            }
            details { class: "kanto-editor-language-problems",
                summary { "Problems" }
                language::ProblemsList { app, store, scope: scope.clone(), index }
            }
        }
    }
}

/// Phone: the open files, and Go to file, behind the top bar's Files button.
#[component]
fn FilesSheet(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    tabs: Vec<(usize, String, String, bool)>,
    selected: Option<usize>,
    blocked: bool,
    on_close: EventHandler<()>,
    on_go_to_file: EventHandler<()>,
) -> Element {
    let gate = crate::components::mobile::sheet::use_sheet_gate();
    rsx! {
        crate::components::mobile::sheet::Sheet { label: "Files", gate, variant: "tools", on_close,
            h2 { class: "kanto-editor-sheet-title", "Files" }
            ul { class: "phone-tool-list", aria_label: "Open files",
                if tabs.is_empty() { li { class: "kanto-editor-sheet-empty", "No files open" } }
                for (index, label, path, _) in tabs {
                    li { key: "{index}", class: "phone-tool-card",
                        Button { class: "phone-tool-open", r#type: "button", aria_current: (selected == Some(index)).then_some("page"),
                            onclick: { let scope = scope.clone(); move |_| {
                                if gate.swallowed() { return; }
                                controller::select(app, store, &scope, index);
                                on_close.call(());
                            } },
                            span { class: "phone-tool-icon", style: "color:{file_tint(&path)}", FileIcon { path: path.clone(), size: 16 } }
                            span { class: "phone-tool-text",
                                span { class: "phone-tool-name", "{label}" }
                                span { class: "phone-tool-where", "{path}" }
                            }
                            if selected == Some(index) {
                                span { class: "kanto-editor-sheet-check", LineIcon { size: 16, path { d: "M20 6 9 17l-5-5" } } }
                            }
                        }
                        Button { class: "phone-tool-close", r#type: "button", aria_label: "Close {label}", disabled: blocked,
                            onclick: { let scope = scope.clone(); move |_| { if !gate.swallowed() { controller::request_close(app, store, scope.clone(), index); } } },
                            LineIcon { size: 16, stroke: 1.8, path { d: "M18 6 6 18" } path { d: "m6 6 12 12" } }
                        }
                    }
                }
                li { class: "phone-tool-card",
                    Button { class: "phone-tool-open", r#type: "button", disabled: blocked,
                        onclick: move |_| { if !gate.swallowed() { on_go_to_file.call(()); } },
                        span { class: "phone-tool-icon", LineIcon { size: 16, path { d: "m21 21-4.34-4.34" } circle { cx: "11", cy: "11", r: "8" } } }
                        span { class: "phone-tool-text", span { class: "phone-tool-name", "Go to file…" } }
                    }
                }
            }
        }
    }
}

/// The name a language is shown with, such as Rust for rust.
fn language_name(language_id: &str) -> String {
    let mut chars = language_id.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The Explorer: its tools (Collapse folders, Go to file, the working copy) and
/// the file tree. The root folder loads once per visible editor; other folders
/// load when they are expanded.
#[component]
fn ExplorerPane(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    exposed: bool,
    active: bool,
    blocked: bool,
    selected: Option<String>,
    mut go_to_file: Signal<bool>,
    on_open: EventHandler<()>,
) -> Element {
    let mut root_open = use_signal(|| true);
    let project = app
        .read()
        .projects
        .registered
        .iter()
        .find(|p| p.id == scope.project_directory_id)
        .map(|p| p.label.clone())
        .unwrap_or_default();
    let (rows, wanted) = {
        let snapshot = store.read();
        let workspace = snapshot.view(&scope);
        if exposed {
            (
                workspace
                    .map(|w| explorer::rows(&w.explorer))
                    .unwrap_or_default(),
                // Without a workspace record yet, the project root is what the tree needs first.
                workspace
                    .map(|w| w.explorer.wanted_loads())
                    .unwrap_or_else(|| vec![String::new()]),
            )
        } else {
            (Vec::new(), Vec::new())
        }
    };
    // Visible folders without a listing load now. A reply that arrived after a chat
    // switch leaves its folder unloaded, so this asks again when the tree is shown.
    use_effect(use_reactive(
        (&active, &wanted, &scope),
        move |(active, wanted, scope)| {
            if active {
                for path in wanted {
                    explorer::list(app, store, scope.clone(), path, None);
                }
            }
        },
    ));
    let rows: Vec<(String, Row)> = rows
        .into_iter()
        .map(|row| (format!("{row:?}"), row))
        .collect();
    let collapse_scope = scope.clone();
    rsx! {
        Div { class: "kanto-explorer-tools",
            Button { r#type: "button", class: "kanto-editor-icon", aria_label: "Collapse folders", title: "Collapse folders", disabled: blocked,
                onclick: move |_| {
                    if collapse_scope.current(&app.peek()) { store.write().workspace(&collapse_scope).explorer.collapse_all(); }
                },
                LineIcon { size: 15,
                    path { d: "M10 5h11" } path { d: "M10 12h11" } path { d: "M10 19h11" }
                    path { d: "m3 10 3-3-3-3" } path { d: "m3 20 3-3-3-3" }
                }
            }
            Button { r#type: "button", class: "kanto-editor-icon", aria_label: "Go to file", title: "Go to file (Ctrl+P)", aria_keyshortcuts: "Control+P Meta+P", disabled: blocked,
                onclick: move |_| go_to_file.set(true),
                LineIcon { size: 15, path { d: "m21 21-4.34-4.34" } circle { cx: "11", cy: "11", r: "8" } }
            }
            // Which branch and worktree the Editor shows; the agent and Terminal follow the same working copy.
            Div { class: "kanto-explorer-branch",
                crate::features::projects::worktrees::WorktreePicker { app }
            }
        }
        Div { class: "kanto-explorer-scroll",
            Div { class: "kanto-tree", role: "tree", aria_label: "Project files",
                if !project.is_empty() {
                    Button { r#type: "button", class: "kanto-tree-row", "data-kind": "root", role: "treeitem", aria_level: "1",
                        aria_expanded: root_open().to_string(), style: "--depth:0",
                        onclick: move |_| root_open.toggle(),
                        span { class: "kanto-tree-chevron", Chevron { open: root_open() } }
                        span { class: "kanto-tree-icon",
                            LineIcon { size: 15,
                                path { d: "M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" }
                                path { d: "m3.3 7 8.7 5 8.7-5" }
                                path { d: "M12 22V12" }
                            }
                        }
                        span { class: "kanto-tree-name", "{project}" }
                    }
                }
                if root_open() || project.is_empty() {
                    for (key, row) in rows {
                        TreeRow { key: "{key}", app, store, scope: scope.clone(), row, selected: selected.clone(), active: !blocked, on_open }
                    }
                }
            }
        }
    }
}

#[component]
fn TreeRow(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    row: Row,
    selected: Option<String>,
    active: bool,
    on_open: EventHandler<()>,
) -> Element {
    match row {
        Row::Folder {
            path,
            name,
            depth,
            expanded,
        } => rsx! {
            Button { r#type: "button", class: "kanto-tree-row", "data-kind": "dir", role: "treeitem", aria_level: "{depth + 2}",
                style: "--depth:{depth + 1}", aria_expanded: expanded.to_string(), disabled: !active,
                onclick: { let scope = scope.clone(); move |_| explorer::toggle(app, store, scope.clone(), path.clone()) },
                span { class: "kanto-tree-chevron", Chevron { open: expanded } }
                span { class: "kanto-tree-icon", FolderIcon { open: expanded } }
                span { class: "kanto-tree-name", "{name}" }
            }
        },
        Row::File { path, name, depth } => {
            let is_selected = selected.as_deref() == Some(path.as_str());
            let dirty = {
                let state = store.read();
                state.documents.iter().any(|d| {
                    d.resource == scope.resource()
                        && !d.closed
                        && d.buffer.target.path == path
                        && d.buffer.dirty()
                })
            };
            rsx! {
                Button { r#type: "button", class: "kanto-tree-row", "data-kind": "file", "data-selected": is_selected.to_string(), role: "treeitem",
                    aria_level: "{depth + 2}", aria_selected: is_selected.to_string(),
                    style: "--depth:{depth + 1}", title: "{path}", disabled: !active,
                    onclick: { let scope = scope.clone(); let path = path.clone(); move |_| {
                        controller::open_from_tree(app, store, scope.clone(), path.clone(), None);
                        on_open.call(());
                    } },
                    span { class: "kanto-tree-chevron" }
                    span { class: "kanto-tree-icon", style: "color:{file_tint(&path)}", FileIcon { path: path.clone(), size: 15 } }
                    span { class: "kanto-tree-name", "{name}" }
                    if dirty { span { class: "kanto-modified-dot", role: "img", aria_label: "Unsaved changes" } }
                }
            }
        }
        Row::Plain { name, depth, .. } => rsx! {
            Div { class: "kanto-tree-row kanto-tree-plain", style: "--depth:{depth + 1}",
                span { class: "kanto-tree-chevron" }
                span { class: "kanto-tree-name", "{name}" }
            }
        },
        Row::Note { text, depth, .. } => rsx! {
            Div { class: "kanto-tree-note", style: "--depth:{depth + 1}", "{text}" }
        },
        Row::Loading { depth, .. } => rsx! {
            Div { class: "kanto-tree-note", style: "--depth:{depth + 1}", crate::components::shared::loading::LoadingMark { label: "Loading folder" } }
        },
        Row::Retry { path, depth } => rsx! {
            Div { class: "kanto-tree-note", style: "--depth:{depth + 1}",
                Button { r#type: "button", class: "kanto-button kanto-tree-action", disabled: !active,
                    onclick: { let scope = scope.clone(); move |_| explorer::list(app, store, scope.clone(), path.clone(), None) },
                    "Try again" }
            }
        },
        Row::More { path, depth, busy } => rsx! {
            Div { class: "kanto-tree-note", style: "--depth:{depth + 1}",
                Button { r#type: "button", class: "kanto-button kanto-tree-action sk-busy-control", disabled: !active || busy, aria_busy: busy,
                    onclick: { let scope = scope.clone(); move |_| explorer::list_next(app, store, scope.clone(), path.clone()) },
                    crate::features::settings::kit::BusyLabel { label: "Show more", busy } }
            }
        },
    }
}

#[component]
fn Chevron(open: bool) -> Element {
    rsx! {
        LineIcon { size: 14, stroke: 1.8,
            if open { path { d: "m6 9 6 6 6-6" } } else { path { d: "m9 18 6-6-6-6" } }
        }
    }
}

#[component]
fn FolderIcon(open: bool) -> Element {
    rsx! {
        LineIcon { size: 15,
            if open {
                path { d: "m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2" }
            } else {
                path { d: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" }
            }
        }
    }
}

#[component]
fn FolderTreeIcon(size: u32) -> Element {
    rsx! {
        LineIcon { size,
            path { d: "M20 10a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1h-2.5a1 1 0 0 1-.8-.4l-.9-1.2A1 1 0 0 0 15 3h-2a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1Z" }
            path { d: "M20 21a1 1 0 0 0 1-1v-3a1 1 0 0 0-1-1h-2.9a1 1 0 0 1-.88-.55l-.42-.85a1 1 0 0 0-.92-.6H13a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1Z" }
            path { d: "M3 5a2 2 0 0 0 2 2h3" }
            path { d: "M3 3v13a2 2 0 0 0 2 2h3" }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FileKind {
    Code,
    Text,
    Config,
    Plain,
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default()
}

fn file_kind(path: &str) -> FileKind {
    match extension(path).as_str() {
        "py" | "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "svelte" | "css" | "html"
        | "sh" | "go" | "c" | "h" | "cpp" | "java" | "rb" | "dart" | "kt" | "swift" => {
            FileKind::Code
        }
        "md" | "mdx" | "markdown" | "txt" | "rst" => FileKind::Text,
        "json" | "toml" | "yaml" | "yml" | "lock" | "ini" | "cfg" | "env" => FileKind::Config,
        _ => FileKind::Plain,
    }
}

/// The colour a file's type icon takes, so a folder can be scanned by type.
fn file_tint(path: &str) -> &'static str {
    match extension(path).as_str() {
        "py" | "ts" | "tsx" | "go" | "c" | "h" | "cpp" => "var(--kanto-link)",
        "js" | "jsx" | "mjs" | "cjs" | "rs" | "java" | "json" | "toml" | "yaml" | "yml" => {
            "var(--orange, var(--kanto-text-muted))"
        }
        "md" | "mdx" | "css" => "var(--purple, var(--kanto-text-muted))",
        "svelte" | "html" | "rb" => "var(--kanto-danger)",
        "sh" => "var(--kanto-success)",
        _ => "var(--kanto-text-muted)",
    }
}

/// The file-type icon: Lucide File, FileCode, FileText or FileCog.
#[component]
fn FileIcon(path: String, size: u32) -> Element {
    let kind = file_kind(&path);
    rsx! {
        LineIcon { size,
            if kind == FileKind::Config {
                path { d: "M15 8a1 1 0 0 1-1-1V2a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8z" }
                path { d: "M20 8v12a2 2 0 0 1-2 2h-4.182" }
                path { d: "m3.305 19.53.923-.382" }
                path { d: "M4 10.592V4a2 2 0 0 1 2-2h8" }
                path { d: "m4.228 16.852-.924-.383" }
                path { d: "m5.852 15.228-.383-.923" }
                path { d: "m5.852 20.772-.383.924" }
                path { d: "m8.148 15.228.383-.923" }
                path { d: "m8.53 21.696-.382-.924" }
                path { d: "m9.773 16.852.922-.383" }
                path { d: "m9.773 19.148.922.383" }
                circle { cx: "7", cy: "18", r: "3" }
            } else {
                path { d: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z" }
                path { d: "M14 2v5a1 1 0 0 0 1 1h5" }
                if kind == FileKind::Code {
                    path { d: "M10 12.5 8 15l2 2.5" }
                    path { d: "m14 12.5 2 2.5-2 2.5" }
                }
                if kind == FileKind::Text {
                    path { d: "M10 9H8" }
                    path { d: "M16 13H8" }
                    path { d: "M16 17H8" }
                }
            }
        }
    }
}

fn file_tab_id(scope: &EditorScope, index: usize) -> String {
    format!(
        "editor-file-{}-{}-{index}",
        scope.retained_owner.unwrap_or(0),
        scope.view
    )
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or_default().to_owned()
}

/// The Editor tab on screen, if any. Its chat must be the active one.
pub(crate) fn showing(state: &AppState) -> Option<u64> {
    let active = crate::features::chat_sessions::active_owner(state);
    state.projects.editor_tabs.visible(active).map(|tab| tab.id)
}

/// A tab's scope. Only its own chat and the selected project qualify.
fn tab_scope(state: &AppState, id: u64) -> Option<EditorScope> {
    let tab = state.projects.editor_tabs.tab(id)?;
    let scope = EditorScope::capture(state)?;
    (scope.project_directory_id == tab.project && scope.retained_owner == Some(tab.owner))
        .then_some(EditorScope { view: id, ..scope })
}

/// The pointer drag that resizes the Explorer. Releasing the pointer saves the width.
#[derive(Clone, Copy)]
struct Resize {
    start_x: f64,
    start_width: f64,
}

/// Ends a drag and remembers the width the viewer chose.
fn end_resize(mut resize: Signal<Option<Resize>>, width: Signal<Option<f64>>) {
    if resize.peek().is_some() {
        resize.set(None);
        if let Some(width) = *width.peek() {
            spawn(layout::save(width));
        }
    }
}

/// Opens the selected project's Editor tab. The launcher's Editor button uses this.
pub(crate) fn open_selected_project(app: Signal<AppState>) -> bool {
    let project = app.peek().projects.selected_id.clone();
    if let Some(project) = project {
        open_link(
            app,
            EditorLink {
                project,
                path: None,
            },
        );
        showing(&app.peek()).is_some()
    } else {
        false
    }
}

/// The editor is bound to an exact registered directory, not just a project record.
fn project_value(state: &AppState, id: &str) -> Option<String> {
    state
        .projects
        .registered
        .iter()
        .any(|directory| directory.id == id)
        .then(|| format!("d:{id}"))
}

/// A chat link opens its project's Editor tab in the chat strip, with the file.
/// Another project is selected first, as the project picker would do. The file
/// opens once that selection settles.
pub(crate) fn open_link(mut app: Signal<AppState>, link: EditorLink) {
    let (owner, label, value, selected, blocked) = {
        let state = app.peek();
        let label = state
            .projects
            .registered
            .iter()
            .find(|d| d.id == link.project)
            .map_or_else(|| link.project.clone(), |d| d.label.clone());
        (
            crate::features::chat_sessions::active_owner(&state),
            label,
            project_value(&state, &link.project),
            state.projects.selected_id.as_deref() == Some(link.project.as_str()),
            crate::features::projects::controller::blocker(&state),
        )
    };
    let Some(owner) = owner else {
        crate::features::notice::show(app, "Open a chat to see its project files.");
        return;
    };
    let show = move || {
        app.with_mut(|state| {
            if crate::features::chat_sessions::active_owner(state) == Some(owner)
                && state.projects.selected_id.as_deref() == Some(link.project.as_str())
            {
                crate::features::workspace::tabs::show_chat(state);
                state.projects.editor_tabs.open(owner, &link, label);
            }
        });
    };
    if selected {
        show();
    } else {
        match (value, blocked) {
            (_, Some(reason)) => {
                crate::features::notice::show(app, reason);
                return;
            }
            (None, None) => {
                crate::features::notice::show(app, "That project isn't on this machine.");
                return;
            }
            (Some(value), None) => {
                crate::features::projects::controller::select_for_editor_link(app, &value, show);
            }
        }
    }
}

/// A chat tab or a sidebar chat takes the main area back from an Editor tab.
pub(crate) fn show_chat(mut app: Signal<AppState>) {
    if app.peek().projects.editor_tabs.selected.is_some()
        || crate::features::workspace::tabs::showing(&app.peek())
    {
        app.with_mut(|state| {
            crate::features::workspace::tabs::show_chat(state);
            state.projects.editor_tabs.show_chat();
        });
    }
}

/// Shows an Editor tab. Its chat becomes the active one first.
pub(crate) fn select_tab(mut app: Signal<AppState>, id: u64) {
    let Some(owner) = app.peek().projects.editor_tabs.tab(id).map(|tab| tab.owner) else {
        return;
    };
    let active = crate::features::chat_sessions::active_owner(&app.peek());
    if active != Some(owner) {
        crate::features::chat_sessions::select(app, owner);
    }
    app.with_mut(|state| {
        if crate::features::chat_sessions::active_owner(state) == Some(owner) {
            crate::features::workspace::tabs::show_chat(state);
            state.projects.editor_tabs.select(id);
        }
    });
}

/// Closes an Editor tab. Its files stay in the store with their unsaved edits.
pub(crate) fn close_tab(mut app: Signal<AppState>, id: u64) {
    app.write().projects.editor_tabs.close(id);
    forget_views(&[id]);
}

/// Closing a chat drops its Editor tabs.
pub(crate) fn forget_owner(
    mut app: Signal<AppState>,
    owner: crate::features::chat_sessions::EditorOwner,
) {
    let removed = app.write().projects.editor_tabs.remove_owner(owner);
    forget_views(&removed);
}

fn forget_views(views: &[u64]) {
    if views.is_empty() {
        return;
    }
    let Some(mut store) = crate::features::workspace::editor_store() else {
        return;
    };
    let mut state = store.write();
    for view in views {
        state.forget_tab(*view);
    }
}

/// The main view of a selected Editor tab. File models stay in the editor store,
/// so switching tabs or chats keeps unsaved text and Undo.
#[component]
pub(crate) fn EditorTabView(
    app: Signal<AppState>,
    tab: u64,
    #[props(default)] phone: bool,
) -> Element {
    let (label, scope, ready, pending, value, busy, blocked) = {
        let state = app.read();
        let tab = state.projects.editor_tabs.tab(tab);
        let label = tab.map(|t| t.label.clone()).unwrap_or_default();
        let scope = tab.and_then(|t| tab_scope(&state, t.id));
        let ready = scope.as_ref().is_some_and(|scope| scope.current(&state));
        let pending = tab.and_then(|t| t.pending_path.clone());
        let value = tab.and_then(|t| project_value(&state, &t.project));
        let busy = state.projects.pending.is_some();
        let blocked = super::blocker(&state);
        (label, scope, ready, pending, value, busy, blocked)
    };
    let store = crate::features::workspace::editor_store();
    // A queued link waits for both the previous open and native composition to finish.
    let (opening, composing) = match (store, scope.as_ref()) {
        (Some(store), Some(scope)) => {
            let state = store.read();
            let opening = state.view(scope).is_some_and(|w| w.pending_open.is_some());
            let composing = state
                .selected(scope)
                .is_some_and(|i| state.documents[i].buffer.composing());
            (opening, composing)
        }
        _ => (false, false),
    };
    // A link's file opens once its project is the selected one, then leaves the queue.
    use_effect(use_reactive(
        (&ready, &pending, &opening, &composing),
        move |(ready, pending, opening, composing)| {
            let Some(path) = pending.filter(|_| ready && !opening && !composing) else {
                return;
            };
            let Some(scope) = tab_scope(&app.peek(), tab).filter(|s| s.current(&app.peek())) else {
                return;
            };
            let Some(store) = store else {
                return;
            };
            if controller::open_path(app, store, scope, path) {
                app.write().projects.editor_tabs.take_pending(tab);
            }
        },
    ));
    rsx! {
        style { dangerous_inner_html: include_str!("editor/editor.css") }
        Div { class: "kanto-ide-tab", aria_label: "Editor",
            if let (Some(scope), Some(store)) = (scope, store) {
                EditorPane { app, scope: Some(scope), store, active: true, phone,
                    on_back: move |_| show_chat(app) }
            } else if busy {
                // The editor is on its way: the one spinner, centred where the editor opens.
                crate::components::shared::loading::Loading { label: "Opening {label}", class: "h-full" }
            } else {
                Div { class: "p-4 text-sm",
                    if let Some(value) = value {
                        Button { class: "kanto-button", r#type: "button", disabled: blocked.is_some(),
                            onclick: move |_| super::select_value(app, value.clone(), || {}),
                            "Open {label}"
                        }
                        if let Some(reason) = blocked {
                            p { class: "text-kanto-muted", role: "status", "{reason}" }
                        }
                    } else {
                        p { class: "text-kanto-muted", role: "status", "That project isn't on this machine." }
                    }
                }
            }
            // The chat strip owns tab switching on desktop. A phone has no strip: the
            // tools panel's bottom bar leads back to the chat and the other tools.
            if phone {
                crate::features::workspace::PhoneEditorBar { app }
            }
        }
    }
}

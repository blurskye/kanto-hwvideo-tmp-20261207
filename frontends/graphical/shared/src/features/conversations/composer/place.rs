//! Project | access on a computer: one pill like agent | model and one panel
//! like the model panel. The projects on the left, the chat's temp folder
//! first; the access levels in a column on the right. A chat that has started
//! keeps its project: picking another opens a new chat there.
use super::{
    access::{self, Store},
    context::option_hint,
    layout::{self, Label, Slot},
    restore_mounted_focus,
    runtime::{bounded, reveal_delta},
};
use crate::components::desktop::navigation::picker_key;
use crate::features::attachments::workspace;
use crate::features::conversations::try_start_new_chat;
use crate::features::projects;
use crate::features::provider_catalog::state::RuntimePickerView;
use crate::features::run_view;
use crate::features::settings::kit::SkIcon;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Input};
use dioxus::html::geometry::PixelsVector2D;
use dioxus::prelude::*;
use kanto_client::projects::ProjectConnection;
use kanto_contracts::runs::access::AccessScope;
use std::collections::BTreeMap;
use std::rc::Rc;

/// A chat without a project ("Chat") works in its own temp folder.
pub(crate) const CHAT: &str = "Chat";
const LIST: &str = "place-options";
const SCOPES: [AccessScope; 4] = [
    AccessScope::ReadOnly,
    AccessScope::WorkspaceWrite,
    AccessScope::AutoReview,
    AccessScope::FullAccess,
];

#[derive(Clone, Debug, PartialEq)]
struct Row {
    value: String,
    name: String,
    path: String,
}

/// Chat (with its folder, once known) first, then every project, matching
/// the search on name or path.
fn rows(state: &AppState, query: &str, temp: &str) -> Vec<Row> {
    let needle = query.trim().to_lowercase();
    std::iter::once(Row {
        value: String::new(),
        name: CHAT.into(),
        path: temp.to_owned(),
    })
    .chain(projects::catalog(state).into_iter().map(|project| Row {
        value: projects::key(&project),
        name: project.title,
        path: project.location.unwrap_or_default(),
    }))
    .filter(|row| {
        needle.is_empty()
            || format!("{} {}", row.name, row.path)
                .to_lowercase()
                .contains(&needle)
    })
    .collect()
}

/// The machine the temp folder was read from.
fn machine(state: &AppState) -> Option<String> {
    state
        .auth
        .binding
        .as_ref()
        .map(|binding| binding.runtime_id.clone())
}

/// The pill's project: Chat when the chat has none, never "No project".
fn project_label(state: &AppState) -> String {
    if projects::selected_value(state).is_empty() {
        CHAT.into()
    } else {
        projects::selected_label(state)
    }
}

/// The access the chat runs with now: its own, else what a new chat in its
/// project starts with. Never unknown, so a project always names its access.
fn effective_access(store: Option<Store>, state: &AppState) -> AccessScope {
    store
        .and_then(|store| store.view(state).0)
        .or_else(|| access::remembered_or_default(state))
        .unwrap_or_default()
}

/// The pill's access: "Write", since the project already says where.
fn pill_access(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::WorkspaceWrite => "Write",
        scope => access::label(scope),
    }
}

/// A row's tooltip: why it is locked, that it opens a new chat, or its path.
fn row_title(row: &Row, current: &str, started: bool, locked: Option<&str>) -> String {
    match locked {
        Some(reason) => reason.to_owned(),
        None if started && row.value != current => "Opens a new chat here".to_owned(),
        None => row.path.clone(),
    }
}

#[component]
pub(crate) fn PlacePicker(mut app: Signal<AppState>, started: bool) -> Element {
    // A pending "choose project" request opens the panel as it mounts.
    let mut open = use_signal(|| app.peek().runtime.picker == Some(RuntimePickerView::Project));
    let mut highlight = use_signal(|| {
        let state = app.peek();
        let current = projects::selected_value(&state);
        rows(&state, "", "")
            .iter()
            .position(|row| row.value == current)
            .unwrap_or(0)
    });
    // Where chats with no project work on a machine, read once per machine.
    let mut temp_folder = use_signal(|| None::<(Option<String>, String)>);
    let mut asking_temp = use_signal(|| false);
    let mut query = use_signal(String::new);
    let mut composing = use_signal(|| false);
    let mut choosing = use_signal(|| false);
    let mut trigger = use_signal(|| None::<MountedEvent>);
    let mut root = use_signal(|| None::<MountedEvent>);
    let mut list_node = use_signal(|| None::<MountedEvent>);
    let mut row_nodes = use_signal(BTreeMap::<String, MountedEvent>::new);
    let mut reveal = use_signal(|| None::<String>);
    let mut placement = use_signal(|| None::<layout::MenuPlacement>);
    let geometry = try_use_context::<layout::ComposerLayout>();
    let store = try_use_context::<Store>();
    let viewport = try_use_context::<crate::platform::viewport::Viewport>();
    let appearance = try_use_context::<crate::features::appearance::Appearance>();

    let close = use_callback(move |focus: bool| {
        open.set(false);
        query.set(String::new());
        if focus {
            restore_mounted_focus(trigger.peek().clone());
        }
    });
    // Chat's path: the chat's own folder once it has one, else the machine's
    // temp folder. A failed read shows no path and is asked again next open.
    let ask_temp = use_callback(move |()| {
        workspace::read(app);
        let at = machine(&app.peek());
        let known = temp_folder
            .peek()
            .as_ref()
            .is_some_and(|(machine, _)| *machine == at);
        if known || *asking_temp.peek() {
            return;
        }
        asking_temp.set(true);
        let source = run_view::capture(app);
        source.clone().spawn(async move {
            let result = async { source.owner_endpoint()?.temp_folder().await }.await;
            if let Ok(mut asking) = asking_temp.try_write() {
                *asking = false;
            }
            if let (Ok(path), Ok(mut folder)) = (result, temp_folder.try_write()) {
                *folder = Some((at, path));
            }
        });
    });
    let show = use_callback(move |()| {
        ask_temp.call(());
        let (at, current) = {
            let state = app.peek();
            let current = projects::selected_value(&state);
            let at = rows(&state, "", "")
                .iter()
                .position(|row| row.value == current);
            (at.unwrap_or(0), current)
        };
        query.set(String::new());
        highlight.set(at);
        reveal.set(Some(current));
        open.set(true);
    });
    let choose = use_callback(move |value: String| {
        let (current, locked) = {
            let state = app.peek();
            (
                projects::selected_value(&state),
                projects::directory_locked(&state),
            )
        };
        if value == current {
            close.call(true);
            return;
        }
        if started {
            // The chat keeps its project; the other one gets a new chat.
            close.call(false);
            if try_start_new_chat(app) && projects::selected_value(&app.peek()) != value {
                projects::select_value(app, value, || {});
            }
            return;
        }
        if locked {
            return;
        }
        projects::select_value(app, value, || {});
        close.call(true);
    });
    let add = use_callback(move |()| {
        close.call(false);
        projects::open_create(app);
    });
    let pick = use_callback(move |scope: AccessScope| {
        let (new_chat, current) = {
            let state = app.peek();
            (
                state.chat.selected_chat == 0,
                effective_access(store, &state),
            )
        };
        if current == scope {
            close.call(true);
            return;
        }
        access::select(app, scope);
        if new_chat {
            close.call(true);
        } else if store.is_some_and(|store| store.view(&app.peek()).1) {
            // A saved chat closes once the change is confirmed; a failure is a toast.
            choosing.set(true);
        }
    });

    use_effect(move || {
        let (loading, modal, request) = {
            let state = app.read();
            (
                state.chat.loading_chat,
                state.ui.active_modal.is_some(),
                state.runtime.picker == Some(RuntimePickerView::Project),
            )
        };
        if loading || modal {
            if *open.peek() {
                close.call(false);
            }
            return;
        }
        if request {
            app.write().runtime.picker = None;
            if !*open.peek() {
                show.call(());
            }
        }
    });
    let chat = app.read().chat.selected_chat;
    let mut shown_chat = use_signal(|| chat);
    use_effect(use_reactive!(|chat| {
        if *shown_chat.peek() != chat {
            shown_chat.set(chat);
            if *open.peek() {
                close.call(false);
            }
        }
    }));

    // Keeps the highlighted row in view by scrolling only the list.
    use_effect(move || {
        let Some(target) = reveal() else { return };
        let Some(row) = row_nodes.read().get(&target).cloned() else {
            return;
        };
        let Some(list) = list_node.read().clone() else {
            return;
        };
        reveal.set(None);
        let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
        spawn(async move {
            let (Ok(row), Ok(frame), Ok(offset)) = (
                row.get_client_rect().await,
                list.get_client_rect().await,
                list.get_scroll_offset().await,
            ) else {
                return;
            };
            if let Some(delta) = reveal_delta(
                (row.origin.y, row.origin.y + row.size.height),
                (frame.origin.y, frame.origin.y + frame.size.height),
                scale,
            ) {
                let _ = list
                    .scroll(
                        PixelsVector2D::new(offset.x, offset.y + delta),
                        ScrollBehavior::Instant,
                    )
                    .await;
            }
        });
    });

    // The panel opens above the pill from its left edge, as wide and tall as there is room.
    let _placement = use_resource(move || {
        let active = open();
        let anchor = root();
        let window = viewport.map(|v| (v.0)()).unwrap_or((1200.0, 800.0));
        let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
        let _ = geometry.map(|layout| (layout.revision)());
        async move {
            if !active {
                return;
            }
            let Some(anchor) = anchor else { return };
            let Ok(rect) = anchor.get_client_rect().await else {
                return;
            };
            let next = layout::place_placement(
                layout::Bounds {
                    left: rect.origin.x / scale,
                    right: (rect.origin.x + rect.size.width) / scale,
                    top: rect.origin.y / scale,
                    bottom: (rect.origin.y + rect.size.height) / scale,
                },
                window,
            );
            if *placement.peek() != Some(next) {
                placement.set(Some(next));
            }
        }
    });

    let state = app.read();
    let (pending, error) = store
        .map(|store| {
            let (_, pending, error) = store.view(&state);
            (pending, error)
        })
        .unwrap_or((false, None));
    let saved = error.is_none();
    use_effect(use_reactive!(|(pending, saved)| {
        if *choosing.peek() && !pending {
            choosing.set(false);
            if saved {
                close.call(true);
            }
        }
    }));
    let is_open = open();
    let project = project_label(&state);
    let current = projects::selected_value(&state);
    let effective = effective_access(store, &state);
    let access_value = pill_access(effective);
    let temp = workspace::scratch_path(&state)
        .or_else(|| {
            let here = machine(&state);
            temp_folder()
                .filter(|(machine, _)| *machine == here)
                .map(|(_, path)| path)
        })
        .unwrap_or_default();
    let listed = Rc::new(if is_open {
        rows(&state, &query(), &temp)
    } else {
        Vec::new()
    });
    // A new chat waits for what holds its project; a started chat never moves.
    let locked = if started {
        None
    } else {
        projects::blocker(&state)
    };
    let running = state.chat.pending_run_chat_id.is_some();
    // As the mock: the levels wait only for a run, typing or a change in flight.
    let access_blocked = store.is_none()
        || pending
        || running
        || state.chat.loading_chat
        || state.chat.runtime_unread
        || state.chat.draft_activity.composing;
    let loading = state.chat.loading_chat;
    drop(state);
    let add_index = listed.len();
    let highlighted = highlight().min(add_index);
    let key_rows = listed.clone();
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion((a.system)()));
    let room = placement()
        .map(|p| {
            format!(
                "--runtime-room:{}px;--runtime-height:{}px;",
                p.room, p.height
            )
        })
        .unwrap_or_default();
    let aria = format!("Project: {project}, access: {}", access::label(effective));

    rsx! {
        Div { class: "composer-place", "data-reduced": reduced.to_string(), style: "{room}",
            onmounted: move |node| root.set(Some(node)),
            onresize: move |event: ResizeEvent| if let (Some(geometry), Ok(size)) = (geometry, event.data().get_border_box_size()) {
                geometry.measure(Some(Slot::Access), size.width);
            },
            onkeydown: move |event: KeyboardEvent| {
                if open() && !event.is_composing() && event.key() == Key::Escape {
                    event.prevent_default();
                    event.stop_propagation();
                    close.call(true);
                }
            },
            if is_open {
                Button { class: "runtime-dismiss", r#type: "button", tabindex: "-1", aria_hidden: "true", aria_label: "Close",
                    onclick: move |_| close.call(false),
                }
            }
            Button { class: if is_open { "runtime-trigger place-trigger expanded" } else { "runtime-trigger place-trigger" },
                r#type: "button", aria_label: "{aria}", title: "Project and access",
                aria_haspopup: "dialog", aria_expanded: is_open.to_string(), disabled: loading,
                onmounted: move |node| trigger.set(Some(node)),
                onclick: move |_| if open() { close.call(true) } else { show.call(()) },
                onkeydown: move |event: KeyboardEvent| if !open() && matches!(event.key(), Key::ArrowUp | Key::ArrowDown) {
                    event.prevent_default();
                    show.call(());
                },
                span { class: "place-icon", aria_hidden: "true", SkIcon { name: "folder", size: 14 } }
                span { class: "project-label",
                    onresize: move |event: ResizeEvent| if let (Some(geometry), Ok(size)) = (geometry, event.data().get_border_box_size()) {
                        geometry.measure_label(Label::Project, size.width);
                    },
                    "{project}"
                }
                span { class: "runtime-separator", aria_hidden: "true", "|" }
                span { class: "place-icon", aria_hidden: "true", SkIcon { name: "shield", size: 14 } }
                span { class: "composer-access-value",
                    onresize: move |event: ResizeEvent| if let (Some(geometry), Ok(size)) = (geometry, event.data().get_border_box_size()) {
                        geometry.measure_label(Label::Access, size.width);
                    },
                    "{access_value}"
                }
                SkIcon { name: "chevron", size: 12 }
            }
            if is_open {
                Div { class: "runtime-menu runtime-panel place-panel with-side", role: "dialog", tabindex: "-1", aria_label: "Project and access",
                    div { class: "runtime-panel-body",
                        div { class: "runtime-panel-main",
                            div { class: "runtime-panel-search",
                                SkIcon { name: "search", size: 14 }
                                Input { r#type: "search", role: "combobox", aria_autocomplete: "list", aria_expanded: "true",
                                    aria_controls: LIST, aria_label: "Search projects",
                                    aria_activedescendant: format!("{LIST}-{highlighted}"),
                                    placeholder: "Search projects…", autocomplete: "off", spellcheck: "false", autofocus: true,
                                    value: "{query}",
                                    oncompositionstart: move |_| composing.set(true),
                                    oncompositionend: move |_| composing.set(false),
                                    oninput: move |event: FormEvent| {
                                        query.set(event.value());
                                        highlight.set(0);
                                    },
                                    onkeydown: move |event: KeyboardEvent| {
                                        if event.is_composing() || composing() { return; }
                                        let key = picker_key(event.key(), event.modifiers());
                                        match key {
                                            Key::ArrowDown | Key::ArrowUp => {
                                                let step = if key == Key::ArrowDown { 1 } else { -1 };
                                                if let Some(next) = bounded(highlighted, step, key_rows.len() + 1) {
                                                    highlight.set(next);
                                                    if let Some(row) = key_rows.get(next) { reveal.set(Some(row.value.clone())); }
                                                }
                                            }
                                            Key::Enter => {
                                                if !event.is_auto_repeating() {
                                                    if highlighted == key_rows.len() {
                                                        add.call(());
                                                    } else if let Some(row) = key_rows.get(highlighted).filter(|_| locked.is_none()) {
                                                        choose.call(row.value.clone());
                                                    }
                                                }
                                            }
                                            _ => return,
                                        }
                                        event.prevent_default();
                                        event.stop_propagation();
                                    },
                                }
                                if !query().is_empty() {
                                    Button { class: "runtime-panel-search-clear", r#type: "button", tabindex: "-1", aria_label: "Clear search",
                                        onclick: move |_| {
                                            query.set(String::new());
                                            highlight.set(0);
                                            crate::primitives::focus::request("Search projects");
                                        },
                                        SkIcon { name: "x", size: 13 }
                                    }
                                }
                            }
                            h3 { class: "runtime-group-name", "Project" }
                            div { class: "runtime-options", id: LIST, role: "listbox", aria_label: "Projects",
                                onmounted: move |node| list_node.set(Some(node)),
                                for (index, row) in listed.iter().enumerate() {
                                    Button { key: "{row.value}", id: "{LIST}-{index}",
                                        class: if index == highlighted { "runtime-option highlighted" } else { "runtime-option" },
                                        r#type: "button", role: "option", tabindex: "-1",
                                        aria_selected: (row.value == current).to_string(),
                                        disabled: locked.is_some(),
                                        title: row_title(row, &current, started, locked),
                                        onmounted: { let value = row.value.clone(); move |node: MountedEvent| { row_nodes.write().insert(value.clone(), node); } },
                                        onmouseenter: move |_| highlight.set(index),
                                        onclick: { let value = row.value.clone(); move |event: MouseEvent| {
                                            event.stop_propagation();
                                            choose.call(value.clone());
                                        } },
                                        span { "{row.name}" }
                                        if !row.path.is_empty() {
                                            small { class: "runtime-option-from place-path", "{row.path}" }
                                        }
                                        span { class: "runtime-option-check",
                                            if row.value == current { SkIcon { name: "check", size: 13 } }
                                        }
                                    }
                                }
                                if listed.is_empty() {
                                    p { class: "runtime-empty", "No results found." }
                                }
                            }
                            div { class: "place-foot",
                                Button { id: "{LIST}-{add_index}",
                                    class: if highlighted == add_index { "runtime-option place-add highlighted" } else { "runtime-option place-add" },
                                    r#type: "button", tabindex: "-1",
                                    onmouseenter: move |_| highlight.set(add_index),
                                    onclick: move |event: MouseEvent| {
                                        event.stop_propagation();
                                        add.call(());
                                    },
                                    SkIcon { name: "plus", size: 13 }
                                    span { "Add project…" }
                                }
                            }
                        }
                        div { class: "runtime-side", role: "group", aria_label: "Access",
                            div { class: "runtime-side-head", span { "Access" } }
                            div { class: "runtime-side-options", role: "listbox", aria_label: "Access levels",
                                for scope in SCOPES {
                                    Button { key: "{access::label(scope)}", class: "runtime-option", r#type: "button", role: "option", tabindex: "-1",
                                        aria_selected: (scope == effective).to_string(),
                                        disabled: access_blocked,
                                        title: if running { "Available when this run finishes" } else { option_hint(scope) },
                                        onclick: move |event: MouseEvent| {
                                            event.stop_propagation();
                                            pick.call(scope);
                                        },
                                        span { "{access::label(scope)}" }
                                        span { class: "runtime-option-check",
                                            if scope == effective { SkIcon { name: "check", size: 13 } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(value: &str, name: &str, path: &str) -> Row {
        Row {
            value: value.into(),
            name: name.into(),
            path: path.into(),
        }
    }

    #[test]
    fn temp_comes_first_and_search_matches_names_and_paths() {
        let mut state = AppState::default();
        state
            .projects
            .registered
            .push(kanto_contracts::projects::ProjectDirectory {
                id: "lab".into(),
                label: "Research lab".into(),
                path: "/projects/research-lab".into(),
                record_id: None,
            });
        assert_eq!(
            rows(&state, "", "/tmp/kanto"),
            [
                row("", CHAT, "/tmp/kanto"),
                row("d:lab", "Research lab", "/projects/research-lab")
            ]
        );
        assert_eq!(rows(&state, " RESEARCH-LAB ", "/tmp/kanto").len(), 1);
        assert_eq!(rows(&state, "chat", ""), [row("", CHAT, "")]);
        // Chat's folder is searchable like a project's path.
        assert_eq!(rows(&state, "TMP/KANTO", "/tmp/kanto").len(), 1);
        assert!(rows(&state, "nothing", "/tmp/kanto").is_empty());
        // No project reads as Chat in the pill.
        assert_eq!(project_label(&state), CHAT);
    }

    #[test]
    fn a_started_chat_offers_the_other_projects_as_new_chats() {
        let lab = row("d:lab", "Research lab", "/projects/research-lab");
        let chat = row("", CHAT, "");
        assert_eq!(row_title(&lab, "", false, None), "/projects/research-lab");
        assert_eq!(row_title(&lab, "", true, None), "Opens a new chat here");
        assert_eq!(row_title(&chat, "", true, None), "");
        assert_eq!(
            row_title(
                &lab,
                "",
                false,
                Some("Remove attachments before changing projects.")
            ),
            "Remove attachments before changing projects."
        );
    }

    #[test]
    fn the_pill_says_write_for_workspace_write() {
        assert_eq!(pill_access(AccessScope::WorkspaceWrite), "Write");
        assert_eq!(pill_access(AccessScope::FullAccess), "Full access");
        assert_eq!(pill_access(AccessScope::ReadOnly), "Read only");
    }
}

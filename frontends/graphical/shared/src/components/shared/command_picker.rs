use crate::components::shared::icons::IconClose;
use crate::primitives::controls::{Button, Div, Input, Section};
use dioxus::prelude::*;
use std::{collections::BTreeMap, rc::Rc};

use kanto_frontend_shared::commands::shortcut_bindings::{Resolution, ShortcutSequence};
use kanto_frontend_shared::commands::shortcuts::{
    shortcut_catalog, EffectiveBinding, ShortcutAction, ShortcutContext, SHORTCUTS,
};

use crate::components::desktop::navigation;
use crate::models::AppState;
use crate::models::CommandSurface;

#[derive(Clone, Copy)]
enum Command {
    Shortcut(ShortcutAction),
    Desktop(ShortcutAction),
}
impl Command {
    fn run(self, app: Signal<AppState>, on_action: EventHandler<ShortcutAction>) {
        match self {
            Self::Shortcut(action) => on_action.call(action),
            Self::Desktop(action) => navigation::run(action, app, on_action),
        }
    }
}
fn command_title(action: ShortcutAction, fallback: &'static str) -> &'static str {
    match action {
        ShortcutAction::CommandPalette => "All commands",
        ShortcutAction::ToggleSidebar => "Sidebar",
        ShortcutAction::OpenSettings => "Settings",
        ShortcutAction::ShowShortcuts => "All shortcuts",
        ShortcutAction::ToggleTools => "Cycle tool view",
        _ => fallback,
    }
}

#[component]
pub(crate) fn ShortcutListener(
    mut app: Signal<AppState>,
    on_action: EventHandler<ShortcutAction>,
    #[props(default = false)] mobile_sidebar: bool,
) -> Element {
    let focus = crate::primitives::focus::current();
    let keys = focus.clone();
    let shortcuts = crate::features::shortcuts::current();
    let mut leader = use_signal(|| false);
    let mut keyboard = use_signal(ShortcutSequence::default);
    use_hook(|| {
        dioxus::core::provide_root_context(Leader {
            open: leader,
            mobile: mobile_sidebar,
        })
    });
    let focus_owner = focus.clone();
    let last_focus = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(0)));
    use_effect(move || {
        let moved =
            last_focus.replace(focus_owner.shortcut_focus()) != focus_owner.shortcut_focus_id();
        let state = app.read();
        if moved
            || shortcut_surface_open(&state, mobile_sidebar)
            || crate::primitives::focus::modal_open()
            || shortcuts.is_some_and(|state| (state.recording)())
        {
            leader.set(false);
        }
    });
    let dispatch = use_callback(move |action| {
        if navigation::PANEL_ACTIONS.contains(&action) {
            navigation::run(action, app, on_action);
        } else if navigation::ACTIONS.contains(&action) {
            if mobile_sidebar {
                use kanto_frontend_shared::presentation::subagent_bar::AgentMove;
                crate::features::conversations::subagent_bar::move_current(
                    app,
                    if action == ShortcutAction::MainChat {
                        AgentMove::Main
                    } else {
                        AgentMove::Next
                    },
                );
            } else {
                navigation::run(action, app, on_action);
            }
        } else {
            on_action.call(action);
        }
    });
    let handler = use_callback(move |event: KeyboardEvent| {
        if event.is_composing() || shortcuts.is_some_and(|state| *state.recording.peek()) {
            keyboard.write().cancel();
            leader.set(false);
            return;
        }
        if !event.default_action_enabled() {
            return;
        }
        if crate::features::workspace::terminal_shortcut(app, &event, mobile_sidebar) {
            keyboard.write().cancel();
            leader.set(false);
            return;
        }
        if event.is_auto_repeating() {
            return;
        }
        keys.invalidate();
        let state = app.read();
        let bindings = shortcuts
            .map(|state| state.value.read().clone())
            .unwrap_or_default();
        let context = ShortcutContext {
            editable: keys.editable(),
            surface_open: shortcut_surface_open(&state, mobile_sidebar)
                || crate::primitives::focus::modal_open(),
            run_active: state.chat.pending_run_chat_id == Some(state.chat.selected_chat as i64),
        };
        drop(state);
        if !*leader.peek() {
            keyboard.write().cancel();
        }
        let key = event.key().to_string();
        let result = keyboard.write().resolve(
            &bindings,
            crate::platform::input::shortcut_platform(),
            context,
            keys.shortcut_focus_id(),
            key_binding(&event, &key),
            |action| available(action, mobile_sidebar),
        );
        leader.set(result == Resolution::LeaderPending);
        if result != Resolution::Pass {
            event.prevent_default();
        }
        if let Resolution::Action(action) = result {
            dispatch.call(action);
        }
    });
    let id = use_hook(|| focus.listen(handler));
    use_drop(move || focus.unlisten(id));
    rsx! {
        if mobile_sidebar {
            PhoneLeaderMenu { open: leader, on_action: dispatch }
        } else if !mobile_sidebar {
            navigation::LeaderMenu { open: leader, on_action: dispatch }
        }
    }
}

fn available(action: ShortcutAction, mobile: bool) -> bool {
    match action {
        ShortcutAction::SearchProjects => false,
        ShortcutAction::Leader | ShortcutAction::MainChat | ShortcutAction::NextSubagent => true,
        ShortcutAction::AddSelection => crate::features::shortcuts::selection_supported(mobile),
        _ if navigation::PANEL_ACTIONS.contains(&action) => {
            !mobile
                && try_consume_context::<Signal<AppState>>()
                    .is_some_and(|app| navigation::panel_ready(action, &app.peek()))
        }
        _ if navigation::ACTIONS.contains(&action) => !mobile,
        _ => SHORTCUTS.iter().any(|spec| spec.action == action),
    }
}

#[derive(Clone, Copy)]
struct Leader {
    open: Signal<bool>,
    mobile: bool,
}

fn key_binding<'a>(event: &KeyboardEvent, key: &'a str) -> EffectiveBinding<'a> {
    let modifiers = event.modifiers();
    EffectiveBinding {
        key,
        control: modifiers.contains(Modifiers::CONTROL),
        meta: modifiers.contains(Modifiers::META),
        alt: modifiers.contains(Modifiers::ALT),
        shift: modifiers.contains(Modifiers::SHIFT),
    }
}

/// A web page with the keyboard keeps everything except the typed app bindings.
pub(crate) fn app_key(event: &KeyboardEvent) -> bool {
    let leader = try_consume_context::<Leader>();
    if leader.is_some_and(|leader| leader.open.try_peek().is_ok_and(|open| *open)) {
        return true;
    }
    let mobile = leader.is_some_and(|leader| leader.mobile);
    let mut context = ShortcutContext {
        editable: true,
        ..Default::default()
    };
    if let Some(app) = try_consume_context::<Signal<AppState>>() {
        let state = app.peek();
        context.run_active =
            state.chat.pending_run_chat_id == Some(state.chat.selected_chat as i64);
        context.surface_open = shortcut_surface_open(&state, mobile);
    }
    context.surface_open |= crate::primitives::focus::modal_open();
    ShortcutSequence::default().resolve(
        &crate::features::shortcuts::effective(),
        crate::platform::input::shortcut_platform(),
        context,
        0,
        key_binding(event, &event.key().to_string()),
        |action| available(action, mobile),
    ) != Resolution::Pass
}

#[component]
fn PhoneLeaderMenu(mut open: Signal<bool>, on_action: EventHandler<ShortcutAction>) -> Element {
    crate::features::back::use_back_handler(move || {
        if !open() {
            return false;
        }
        open.set(false);
        true
    });
    rsx! {
        if open() {
            Button { class: "desktop-leader-dismiss", tabindex: "-1", aria_hidden: "true", aria_label: "Close key menu", onclick: move |_| open.set(false) }
            LeaderRows { class: "phone-leader-menu", desktop: false, on_action: move |action| { open.set(false); on_action.call(action); } }
        }
    }
}

#[component]
pub(crate) fn LeaderRows(
    class: &'static str,
    desktop: bool,
    /// The desktop menu's presence phase, for its pop in and out.
    #[props(default)]
    phase: &'static str,
    #[props(default)] reduced: bool,
    on_action: EventHandler<ShortcutAction>,
) -> Element {
    let bindings = crate::features::shortcuts::effective();
    let platform = crate::platform::input::shortcut_platform();
    let label = bindings
        .label(ShortcutAction::Leader, platform)
        .unwrap_or_default();
    // The mock's groups: Tabs, then Website or Editor for the tab the panel shows,
    // then General. Main chat keeps its key but has no row, as in the mock.
    let group_of = |category: &'static str| match category {
        "Tabs" | "Website" | "Editor" => category,
        _ => "General",
    };
    let rows = move |group: &'static str| {
        shortcut_catalog().filter_map(move |spec| {
            let action = spec.action;
            let key = action.leader_key()?;
            (action != ShortcutAction::MainChat
                && group_of(spec.category) == group
                && available(action, !desktop))
            .then_some((key, action))
        })
    };
    rsx! {
        style { dangerous_inner_html: include_str!("leader.css") }
        Div { class, role: "status", aria_label: "{label} menu", "data-phase": (!phase.is_empty()).then_some(phase),
            "data-reduced": reduced.then_some("true"), inert: (phase == "leaving").then_some(""),
            for group in ["Tabs", "Website", "Editor", "General"] {
                if (group == "General" || desktop) && rows(group).next().is_some() {
                    section { h2 { "{group}" }
                        for (key, action) in rows(group) {
                            Button { class: "desktop-leader-row", onclick: move |_| on_action.call(action),
                                kbd { "{key}" } span { "{command_title(action, navigation::title(action))}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn shortcut_surface_open(state: &AppState, mobile_sidebar: bool) -> bool {
    state.ui.command_surface.is_some()
        || state.runtime.picker.is_some()
        || state.ui.active_modal.is_some()
        || (mobile_sidebar && state.ui.sidebar_open)
}

#[component]
pub(crate) fn CommandPicker(
    mut app: Signal<AppState>,
    on_action: EventHandler<ShortcutAction>,
    #[props(default)] mobile: bool,
) -> Element {
    let surface = app.read().ui.command_surface;
    let mut highlighted = use_signal(|| 0_usize);
    let mut mounted = use_signal(BTreeMap::<usize, Rc<MountedData>>::new);
    use_effect(use_reactive!(|surface| {
        let _ = surface;
        highlighted.set(0);
    }));
    let open = surface.is_some();
    let Some(surface) = crate::primitives::motion::use_retained(surface) else {
        return rsx! {};
    };
    let platform = crate::platform::input::shortcut_platform();
    let bindings = crate::features::shortcuts::effective();
    let run_active =
        app.read().chat.pending_run_chat_id == Some(app.read().chat.selected_chat as i64);
    let query = app.read().ui.command_query.clone();
    let needle = query.trim().to_ascii_lowercase();
    let mut commands = SHORTCUTS
        .iter()
        .copied()
        .filter(|spec| spec.action != ShortcutAction::SearchProjects)
        .filter(|spec| {
            if spec.action == ShortcutAction::AddSelection
                && !crate::features::shortcuts::selection_supported(mobile)
            {
                return false;
            }
            if surface == CommandSurface::Palette {
                if matches!(
                    spec.action,
                    ShortcutAction::SurfaceClose | ShortcutAction::CommandPalette
                ) {
                    return false;
                }
                if spec.action == ShortcutAction::RunStop && !run_active {
                    return false;
                }
            }
            needle.is_empty()
                || (if mobile {
                    spec.title
                } else {
                    command_title(spec.action, spec.title)
                })
                .to_ascii_lowercase()
                .contains(&needle)
                || spec.description.to_ascii_lowercase().contains(&needle)
                || spec.category.to_ascii_lowercase().contains(&needle)
                || spec.action.id().to_ascii_lowercase().contains(&needle)
        })
        .take(if mobile && surface == CommandSurface::Palette {
            10
        } else {
            usize::MAX
        })
        .map(|spec| {
            (
                Command::Shortcut(spec.action),
                if mobile {
                    spec.title
                } else {
                    command_title(spec.action, spec.title)
                },
                bindings.label(spec.action, platform),
            )
        })
        .collect::<Vec<_>>();
    if !mobile {
        commands.extend(
            navigation::ACTIONS
                .into_iter()
                .chain(
                    navigation::PANEL_ACTIONS
                        .into_iter()
                        .filter(|action| navigation::panel_ready(*action, &app.read())),
                )
                .filter(|action| {
                    needle.is_empty()
                        || navigation::title(*action)
                            .to_ascii_lowercase()
                            .contains(&needle)
                })
                .map(|action| {
                    (
                        Command::Desktop(action),
                        navigation::title(action),
                        bindings.label(action, platform).or_else(|| {
                            Some(format!(
                                "{} {}",
                                bindings.label(ShortcutAction::Leader, platform)?,
                                action.leader_key()?
                            ))
                        }),
                    )
                }),
        );
    }
    let keyboard_commands = commands.clone();
    let selected = highlighted().min(commands.len().saturating_sub(1));
    let title = if surface == CommandSurface::Palette {
        "Commands"
    } else {
        "Keyboard shortcuts"
    };
    let placeholder = if surface == CommandSurface::Palette {
        "Search commands…"
    } else {
        "Search shortcuts…"
    };

    rsx! {
        crate::primitives::motion::Presented { open,
        Div {
            class: "kanto-search-overlay fixed inset-0 z-[6000] flex items-center justify-center p-3",
            style: if mobile { "" } else { "--kanto-scrim:rgb(0 0 0 / .16)" },
            role: "presentation",
            onclick: move |_| close_command_surface(app),
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default();
                event.stop_propagation();
                close_command_surface(app);
            },
            Section {
                id: "kanto-command-dialog",
                class: if mobile { "kanto-search" } else { "kanto-search desktop-command-palette" },
                role: "dialog",
                aria_modal: "true",
                aria_label: title,
                onclick: move |event: MouseEvent| event.stop_propagation(),
                Div { class: "kanto-search-input-row",
                    Input {
                        class: "kanto-search-input",
                        r#type: "text", role: "combobox", aria_autocomplete: "list", aria_expanded: "true",
                        aria_controls: "kanto-command-results",
                        aria_activedescendant: (!commands.is_empty()).then(||format!("kanto-command-row-{selected}")),
                        aria_label: placeholder.trim_end_matches('…'),
                        placeholder,
                        autofocus: true,
                        value: "{query}",
                        oninput: move |event: FormEvent| { app.write().ui.command_query = event.value(); highlighted.set(0); },
                        onkeydown: move |event: KeyboardEvent| match if mobile { event.key() } else { navigation::picker_key(event.key(), event.modifiers()) } {
                            Key::ArrowDown | Key::ArrowUp => {
                                event.prevent_default();
                                if keyboard_commands.is_empty() { return; }
                                let index = if (if mobile { event.key() } else { navigation::picker_key(event.key(), event.modifiers()) }) == Key::ArrowDown { (selected + 1).min(keyboard_commands.len() - 1) } else { selected.saturating_sub(1) };
                                highlighted.set(index);
                                if let Some(node) = mounted.peek().get(&index).cloned() {
                                    spawn(async move {
                                        let _ = node.scroll_to_with_options(ScrollToOptions {
                                            behavior:ScrollBehavior::Instant,vertical:ScrollLogicalPosition::Nearest,horizontal:ScrollLogicalPosition::Nearest,
                                        }).await;
                                    });
                                }
                            }
                            Key::Enter => {
                                event.prevent_default();
                                if let Some((command, _, _)) = keyboard_commands.get(selected) {
                                    close_command_surface(app);
                                    command.run(app, on_action);
                                }
                            }
                            Key::Escape => {
                                event.prevent_default();
                                event.stop_propagation();
                                close_command_surface(app);
                            }
                            _ => {}
                        },
                    }
                    if mobile { Button {class:"kanto-search-close",r#type:"button",aria_label:"Close {title}",onclick:move |_|close_command_surface(app),IconClose {}} }
                }
                Div { class: "kanto-search-results", id: "kanto-command-results", role: "listbox", aria_label: title,
                    if commands.is_empty() {
                        Div { class: "kanto-search-empty", role: "status", "No matching commands." }
                    }
                    for (index, (command, title, shortcut)) in commands.into_iter().enumerate() {
                        Div {key:"{title}",role:"presentation",
                        if index == 0 {h2 {class:"kanto-search-heading",role:"presentation",if surface == CommandSurface::Palette {"Commands"} else {"Keyboard shortcuts"}}}
                        Button {
                            class: "kanto-search-row", id:"kanto-command-row-{index}", tabindex:"-1",
                            r#type: "button",
                            role: "option",
                            aria_selected: index == selected,
                            onmounted:move |event:MountedEvent|{mounted.write().insert(index,event.data());},
                            onmouseenter: move |_| highlighted.set(index),
                            onclick: move |_| {
                                close_command_surface(app);
                                command.run(app, on_action);
                            },
                            span {class:"kanto-search-icon",aria_hidden:"true"}
                            span {class:"kanto-search-title","{title}"}
                            if let Some(label) = shortcut {
                                kbd { class: "kanto-search-shortcut", "{label}" }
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

fn close_command_surface(mut app: Signal<AppState>) {
    app.with_mut(|state| {
        state.ui.command_surface = None;
        state.ui.command_query.clear();
    });
    crate::primitives::focus::current().restore();
}

pub(crate) fn remember_command_focus() {
    crate::primitives::focus::current().remember();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_palette_uses_compact_search_rows_without_descriptions_or_footer() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.ui.command_surface = Some(CommandSurface::Palette);
                state
            });
            rsx! { CommandPicker {app,on_action:|_|{}} }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("desktop-command-palette"));
        assert!(html.contains("role=\"presentation\">Commands</h2>"));
        assert_eq!(
            html.matches("role=\"option\"").count(),
            SHORTCUTS.len() - 4 + navigation::ACTIONS.len()
        );
        assert!(html.contains("kanto-search-shortcut"));
        assert!(!html.contains("Search projects"));
        assert!(!available(ShortcutAction::SearchProjects, false));
        assert!(!available(ShortcutAction::SearchProjects, true));
        assert!(!html.contains("Shortcuts pause while you type"));
        assert!(!html.contains("<footer"));
    }

    #[test]
    fn hidden_mobile_sidebar_is_not_a_desktop_escape_surface() {
        let mut state = AppState::default();
        state.ui.sidebar_open = true;

        assert!(!shortcut_surface_open(&state, false));
        assert!(shortcut_surface_open(&state, true));

        state.ui.active_modal = Some(crate::models::ModalView::Search);
        assert!(shortcut_surface_open(&state, false));
    }
}

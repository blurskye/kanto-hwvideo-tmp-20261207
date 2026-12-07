//! Desktop workspace choices. Phone chrome keeps its separate composition.
use super::{launch_blocker, offered, state, tab_id, Scope, Tool};
use crate::{
    components::shared::icons::LineIcon,
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use std::rc::Rc;

fn shortcut(tool: Tool) -> &'static str {
    match tool {
        Tool::Browser => "B",
        Tool::Terminal => "T",
        Tool::Editor => "E",
        Tool::Subagents => "S",
        Tool::Desktop => "D",
        Tool::Chats => "C",
        Tool::Projects => "P",
        Tool::Activity => "A",
    }
}

/// A row of the empty panel's New tab list.
pub(super) fn surface_id(pane: u64, tool: Tool) -> String {
    format!("workspace-{pane}-surface-{}", shortcut(tool))
}
/// A row of the + menu.
fn choice_id(pane: u64, tool: Tool) -> String {
    format!("workspace-{pane}-choice-{}", shortcut(tool))
}

/// The tool's Lucide icon: Globe, Terminal, Code, Monitor and Users.
#[component]
pub(super) fn ToolIcon(tool: Tool, #[props(default = 15)] size: u32) -> Element {
    rsx! {
        LineIcon { size,
            match tool {
                Tool::Browser => rsx! {
                    circle { cx: "12", cy: "12", r: "10" }
                    path { d: "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20" }
                    path { d: "M2 12h20" }
                },
                Tool::Terminal => rsx! {
                    path { d: "M12 19h8" }
                    path { d: "m4 17 6-6-6-6" }
                },
                Tool::Editor => rsx! {
                    path { d: "m16 18 6-6-6-6" }
                    path { d: "m8 6-6 6 6 6" }
                },
                Tool::Desktop => rsx! {
                    rect { x: "2", y: "3", width: "20", height: "14", rx: "2" }
                    path { d: "M8 21h8" }
                    path { d: "M12 17v4" }
                },
                Tool::Subagents => rsx! {
                    path { d: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" }
                    path { d: "M16 3.128a4 4 0 0 1 0 7.744" }
                    path { d: "M22 21v-2a4 4 0 0 0-3-3.87" }
                    circle { cx: "9", cy: "7", r: "4" }
                },
                Tool::Chats => rsx! {
                    path { d: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" }
                },
                Tool::Projects => rsx! {
                    path { d: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" }
                },
                Tool::Activity => rsx! {
                    path { d: "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2" }
                },
            }
        }
    }
}

#[component]
pub(super) fn TabIcon(
    tool: Tool,
    icon: Option<String>,
    #[props(default)] loading: bool,
) -> Element {
    let mut failed = use_signal(|| None::<String>);
    if loading && tool == Tool::Browser {
        // As in a browser, a loading page's site icon turns into the spinner.
        return rsx! {
            i { class: "k-spinner", role: "img", aria_label: "Loading", style: "--mark: 12px; margin: 1px;" }
        };
    }
    let source = icon.filter(|icon| {
        tool == Tool::Browser
            && icon.starts_with("data:image/")
            && failed.read().as_ref() != Some(icon)
    });
    rsx! {
        if let Some(source) = source {
            img { width: "14", height: "14", src: source.clone(), alt: "", draggable: "false",
                referrerpolicy: "no-referrer", onerror: move |_| failed.set(Some(source.clone())) }
        } else {
            ToolIcon { tool, size: 14 }
        }
    }
}

/// Ctrl+T opens the panel's New tab menu, as the + button does.
pub(crate) fn opens_new_tab(event: &KeyboardEvent) -> bool {
    event.modifiers() == Modifiers::CONTROL
        && !event.is_composing()
        && event.key().to_string().eq_ignore_ascii_case("t")
}

/// Opens the surface whose letter was pressed. True when the key was used.
pub(super) fn open_shortcut(
    app: Signal<AppState>,
    scope: &Scope,
    pane: u64,
    event: &KeyboardEvent,
) -> bool {
    if event.is_composing()
        || event
            .modifiers()
            .intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT)
    {
        return false;
    }
    let key = event.key().to_string();
    let tools = offered(&app.peek());
    let Some(tool) = tools
        .into_iter()
        .find(|tool| key.eq_ignore_ascii_case(shortcut(*tool)))
    else {
        return false;
    };
    if !open(app, scope, pane, tool) {
        return false;
    }
    event.prevent_default();
    event.stop_propagation();
    true
}

fn open(mut app: Signal<AppState>, scope: &Scope, pane: u64, tool: Tool) -> bool {
    let snapshot = app.peek();
    if !scope.current(&snapshot)
        || state::blocked(&snapshot)
        || launch_blocker(&snapshot, scope, tool, false).is_some()
    {
        return false;
    }
    drop(snapshot);
    let Some(next) = app.write().workspace.add(scope, tool) else {
        return false;
    };
    crate::primitives::focus::current().request(&tab_id(pane, next));
    true
}

/// The tools a new tab can show. A tool that can't open here says why in its
/// row, in the words the + menu and the phone use.
#[component]
pub(super) fn Surfaces(
    app: Signal<AppState>,
    scope: Scope,
    pane: u64,
    enabled: bool,
    composing: bool,
    menu: bool,
    #[props(default)] leaving: bool,
    #[props(default)] leftward: bool,
    on_pick: EventHandler<()>,
) -> Element {
    let key_scope = scope.clone();
    let tools = offered(&app.read());
    let notes: Vec<_> = tools
        .iter()
        .map(|tool| launch_blocker(&app.read(), &scope, *tool, false))
        .collect();
    let choices: Vec<_> = tools
        .iter()
        .zip(&notes)
        .filter_map(|(tool, note)| note.is_none().then_some(*tool))
        .collect();
    let key_choices = choices.clone();
    let mut highlighted = use_signal(|| 0_usize);
    let heading = format!("workspace-{pane}-surfaces-title");
    rsx! {
        Div { class: if menu { "kanto-workspace-new-menu" } else { "kanto-desktop-surfaces" },
            "data-focus-region": (!menu).then_some("true"), "data-focus-main": (!menu).then_some("true"),
            "data-leaving": leaving.to_string(), "data-leftward": leftward.to_string(),
            role: if menu { "menu" } else { "group" },
            aria_label: if menu { Some("New tab") } else { None },
            aria_labelledby: if menu { None } else { Some(heading.clone()) },
            inert: if leaving { Some("") } else { None },
            onkeydown: move |event: KeyboardEvent| {
                if !enabled || composing || event.is_composing() || event.modifiers().intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT) { return; }
                if menu && !key_choices.is_empty() {
                    let key = event.key().to_string();
                    let next = match event.key() {
                        Key::ArrowDown => Some((highlighted() + 1) % key_choices.len()),
                        Key::ArrowUp => Some((highlighted() + key_choices.len() - 1) % key_choices.len()),
                        Key::Home => Some(0),
                        Key::End => Some(key_choices.len() - 1),
                        _ if key == "j" => Some((highlighted() + 1) % key_choices.len()),
                        _ if key == "k" => Some((highlighted() + key_choices.len() - 1) % key_choices.len()),
                        _ => None,
                    };
                    if let Some(next) = next {
                        event.prevent_default(); event.stop_propagation(); highlighted.set(next);
                        crate::primitives::focus::current().request(&choice_id(pane, key_choices[next]));
                        return;
                    }
                }
                if open_shortcut(app, &key_scope, pane, &event) { on_pick.call(()); }
            },
            if !menu { h2 { id: heading, "New tab" } }
            for (index, (tool, note)) in tools.iter().copied().zip(notes).enumerate() {
                {
                    let available = note.is_none();
                    let scope = scope.clone();
                    // A bot chat's lists follow the tools, after a divider.
                    let divider = tool.place() && index > 0 && !tools[index - 1].place();
                    rsx! {
                        if divider { div { key: "divider-{index}", class: "kanto-workspace-new-divider", role: "separator" } }
                        // The empty panel lists the same tools; distinct ids keep the menu's focus in the menu.
                        Button { key: "{tool.label()}", id: if menu { choice_id(pane, tool) } else { surface_id(pane, tool) },
                            r#type: "button", role: if menu { "menuitem" } else { "button" },
                            disabled: !enabled || composing || !available,
                            onfocus: { let choices = choices.clone(); move |_| {
                                if let Some(index) = choices.iter().position(|choice| *choice == tool) { highlighted.set(index); }
                            } },
                            onclick: move |_| { if open(app, &scope, pane, tool) { on_pick.call(()); } },
                            ToolIcon { tool }
                            span { "{tool.label()}" }
                            if let Some(reason) = note {
                                small { "{reason}" }
                            } else { kbd { "{shortcut(tool)}" } }
                        }
                    }
                }
            }
        }
    }
}

/// The menu's own width (`.kanto-workspace-new-menu` min-width), to tell
/// whether it fits right of the + button.
const MENU_WIDTH: f64 = 190.0;
const MENU_EXIT_MS: u64 = 120;

#[component]
pub(super) fn NewTab(
    app: Signal<AppState>,
    scope: Scope,
    pane: u64,
    enabled: bool,
    composing: bool,
    /// No tabs: the panel lists the choices itself, so the button is hidden.
    empty: bool,
    reduced: bool,
    /// Owned by the pane, so Ctrl+T anywhere in it opens this menu.
    expanded: Signal<bool>,
) -> Element {
    let mut expanded = expanded;
    let trigger = format!("workspace-{pane}-new");
    let escape_trigger = trigger.clone();
    let close_trigger = trigger.clone();
    // The menu stays a moment after closing so it can fade out.
    let mut shown = use_signal(|| false);
    let mut leftward = use_signal(|| false);
    let mut button = use_signal(|| None::<Rc<MountedData>>);
    let viewport = try_consume_context::<crate::platform::viewport::MeasuredViewport>();
    let scale = try_consume_context::<crate::features::appearance::Appearance>()
        .map(|appearance| (appearance.scale)())
        .unwrap_or(1.0);
    use_effect(use_reactive!(|enabled, composing, empty| {
        if !enabled || composing || empty {
            expanded.set(false);
        }
    }));
    let focus_scope = scope.clone();
    use_effect(use_reactive!(|reduced| {
        if expanded() {
            shown.set(true);
            // With the + near the panel's right edge the menu opens leftward.
            if let Some(button) = button.peek().clone() {
                spawn(async move {
                    let Ok(rect) = button.get_client_rect().await else {
                        return;
                    };
                    let width = viewport.and_then(|viewport| *viewport.0.peek());
                    leftward.set(
                        width.is_some_and(|(width, _)| rect.origin.x + MENU_WIDTH * scale > width),
                    );
                });
            }
            let app = app.peek();
            if let Some(tool) = offered(&app)
                .into_iter()
                .find(|tool| launch_blocker(&app, &focus_scope, *tool, false).is_none())
            {
                crate::primitives::focus::current().request(&choice_id(pane, tool));
            }
        } else if *shown.peek() {
            if reduced {
                shown.set(false);
            } else {
                spawn(async move {
                    futures_timer::Delay::new(std::time::Duration::from_millis(MENU_EXIT_MS)).await;
                    if !*expanded.peek() {
                        shown.set(false);
                    }
                });
            }
        }
    }));
    rsx! {
        Div { class: "kanto-workspace-new-wrap",
            onkeydown: move |event: KeyboardEvent| {
                if event.is_composing() || composing || !expanded() { return; }
                if event.key() == Key::Escape {
                    event.prevent_default(); event.stop_propagation(); expanded.set(false);
                    crate::primitives::focus::current().request(&escape_trigger);
                }
            },
            if expanded() {
                Button { class: "kanto-workspace-menu-backdrop", aria_label: "Close new tab menu", tabindex: "-1",
                    onclick: move |_| { expanded.set(false); crate::primitives::focus::current().request(&close_trigger); } }
            }
            Button { id: trigger, class: "kanto-workbench-new-tab", r#type: "button", aria_label: "New tab", title: "New tab",
                hidden: empty, aria_haspopup: "menu", aria_expanded: expanded().to_string(), disabled: !enabled || composing,
                onmounted: move |event: MountedEvent| button.set(Some(event.data())),
                onclick: move |_| expanded.set(!expanded()),
                LineIcon { size: 16,
                    path { d: "M5 12h14" }
                    path { d: "M12 5v14" }
                }
            }
            if shown() {
                Surfaces { app, scope, pane, enabled, composing, menu: true, leaving: !expanded(), leftward: leftward(),
                    on_pick: move |_| expanded.set(false) }
            }
        }
    }
}

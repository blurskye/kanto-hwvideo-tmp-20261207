//! Desktop pane focus and the single-key menu. Actions reuse the feature owners.
use crate::{models::AppState, primitives::controls::Button};
use dioxus::prelude::*;
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;

use self::ShortcutAction::*;

pub(crate) const ACTIONS: [ShortcutAction; 14] = [
    FocusLeft,
    FocusDown,
    FocusUp,
    FocusRight,
    NewTab,
    CloseTab,
    PreviousTab,
    NextTab,
    TogglePanel,
    FocusAddress,
    MainChat,
    NextSubagent,
    ShowSubagents,
    OpenDashboard,
];

/// The leader's Website and Editor keys: offered only while the open panel shows
/// that kind of tab (mock `leaderGroups`).
pub(crate) const PANEL_ACTIONS: [ShortcutAction; 9] = [
    PageBack,
    PageForward,
    PageReload,
    FocusFiles,
    GoToFile,
    PreviousFile,
    NextFile,
    CloseFile,
    TerminalBelow,
];

/// Whether a panel key applies to what the panel shows right now.
pub(crate) fn panel_ready(action: ShortcutAction, state: &AppState) -> bool {
    use crate::features::workspace::Tool;
    let wanted = match action {
        PageBack | PageForward | PageReload => Tool::Browser,
        FocusFiles | GoToFile | PreviousFile | NextFile | CloseFile | TerminalBelow => Tool::Editor,
        _ => return false,
    };
    crate::features::workspace::shown_tool(state) == Some(wanted)
}

pub(crate) fn title(action: ShortcutAction) -> &'static str {
    match action {
        TogglePanel => "Side panel",
        FocusAddress => "Address bar",
        _ => kanto_frontend_shared::commands::shortcuts::shortcut_spec(action).title,
    }
}

pub(crate) fn run(
    action: ShortcutAction,
    app: Signal<AppState>,
    on_action: EventHandler<ShortcutAction>,
) {
    let focus = crate::primitives::focus::current();
    if focus.within("Chat workspace") && !crate::features::workspace::tabs::showing(&app.peek()) {
        match action {
            NewTab => {
                crate::features::workspace::new_tab(app);
                return;
            }
            CloseTab => {
                crate::features::workspace::close_active_tab(app);
                return;
            }
            PreviousTab | NextTab => {
                crate::features::workspace::move_tab(app, action == PreviousTab);
                return;
            }
            _ => {}
        }
    }
    match action {
        NewTab => on_action.call(ShortcutAction::NewChat),
        CloseTab => crate::features::chat_sessions::close_current_tab(app),
        PreviousTab | NextTab => {
            crate::features::chat_sessions::move_current_tab(app, action == PreviousTab)
        }
        OpenDashboard => on_action.call(OpenDashboard),
        ShowSubagents => {
            let owner = app.peek().chat.selected_chat;
            crate::features::workspace::open_subagents(app, owner);
        }
        PageBack | PageForward | PageReload | FocusFiles | GoToFile | PreviousFile | NextFile
        | CloseFile => {
            use crate::features::workspace::panel_keys::{send, PanelKey};
            if panel_ready(action, &app.peek()) {
                send(match action {
                    PageBack => PanelKey::Back,
                    PageForward => PanelKey::Forward,
                    PageReload => PanelKey::Reload,
                    FocusFiles => PanelKey::Files,
                    GoToFile => PanelKey::GoToFile,
                    PreviousFile => PanelKey::PreviousFile,
                    NextFile => PanelKey::NextFile,
                    _ => PanelKey::CloseFile,
                });
            }
        }
        TerminalBelow => crate::features::workspace::toggle_terminal_below(app),
        TogglePanel => crate::features::workspace::toggle(app),
        FocusAddress => crate::features::workspace::focus_address(app),
        MainChat | NextSubagent => {
            use kanto_frontend_shared::presentation::subagent_bar::AgentMove;
            let step = if matches!(action, MainChat) {
                AgentMove::Main
            } else {
                AgentMove::Next
            };
            crate::features::conversations::subagent_bar::move_current(app, step);
        }
        // Panes are found by where they sit on screen (mock panes.ts).
        FocusLeft | FocusDown | FocusUp | FocusRight => {
            use crate::primitives::focus::Direction;
            focus.move_pane(match action {
                FocusLeft => Direction::Left,
                FocusDown => Direction::Down,
                FocusUp => Direction::Up,
                _ => Direction::Right,
            });
        }
        _ => {}
    }
}

/// Pickers use the same directional keys as desktop pane navigation.
pub(crate) fn picker_key(key: Key, modifiers: Modifiers) -> Key {
    if modifiers == Modifiers::CONTROL {
        match key.to_string().as_str() {
            "h" => return Key::ArrowLeft,
            "j" => return Key::ArrowDown,
            "k" => return Key::ArrowUp,
            "l" => return Key::ArrowRight,
            _ => {}
        }
    }
    key
}

#[component]
pub(crate) fn LeaderMenu(
    mut open: Signal<bool>,
    on_action: EventHandler<ShortcutAction>,
) -> Element {
    crate::features::back::use_back_handler(move || {
        if open() {
            open.set(false);
            true
        } else {
            false
        }
    });
    // It pops in and out like the mock's other menus (160 in, 120 out).
    let presence = crate::primitives::motion::use_presence(open());
    let reduced = crate::features::appearance::motion_reduced();
    if !presence.mounted() {
        return rsx! {};
    }
    rsx! {
        if open() {
            Button { class: "desktop-leader-dismiss", tabindex: "-1", aria_hidden: "true", aria_label: "Close key menu", onclick: move |_| open.set(false) }
        }
        crate::components::shared::command_picker::LeaderRows { class: "desktop-leader-menu", desktop: true,
            phase: presence.as_str(), reduced,
            on_action: move |action| { open.set(false); on_action.call(action); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_directions_use_control_without_stealing_text_or_other_modifiers() {
        for (letter, arrow) in [
            ("h", Key::ArrowLeft),
            ("j", Key::ArrowDown),
            ("k", Key::ArrowUp),
            ("l", Key::ArrowRight),
        ] {
            assert_eq!(
                picker_key(Key::Character(letter.into()), Modifiers::CONTROL),
                arrow
            );
            assert_eq!(
                picker_key(Key::Character(letter.into()), Modifiers::empty()),
                Key::Character(letter.into())
            );
            assert_eq!(
                picker_key(
                    Key::Character(letter.into()),
                    Modifiers::CONTROL | Modifiers::ALT
                ),
                Key::Character(letter.into())
            );
        }
    }

    #[test]
    fn menu_renders_only_connected_actions() {
        fn fixture() -> Element {
            let open = use_signal(|| true);
            rsx! { LeaderMenu { open, on_action: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Ctrl+Space menu"));
        assert!(html.contains("Previous tab"));
        assert!(html.contains("All commands"));
        assert!(html.contains("Address bar"));
        // As the mock: g and u for subagents; Main chat stays a key, not a row.
        assert!(!html.contains("Main chat"));
        assert!(html.contains("Next subagent"));
        assert!(html.contains("Show subagents"));
        assert!(html.contains("Dashboard"));
        assert!(html.contains("Add project"));
        // No panel is open, so the Website and Editor groups stay out.
        assert!(!html.contains(">Website<") && !html.contains(">Editor<"));
        assert_eq!(html.matches("class=\"desktop-leader-row\"").count(), 16);
    }
}
